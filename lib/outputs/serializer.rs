// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements serializer

use anyhow::{bail, Result};
use std::{collections::HashMap, io::Write};
use tokio::{io::AsyncWriteExt, sync::mpsc};
use tracing::*;

use crate::{
    CaptureGroupDatatype, CapturedGroupValue, GenericWriterMessage, MatchPatternCaptureGroups,
    MatchPatternMoniker,
};

const MAX_FEEDER_SLICE_SIZE: usize = 128 * 1024; // 128KB

/// SerializerWriter is a writer that serializes the captured data
/// into a custom CSV format and writes it to disk.
/// The format is as follows:
/// - tables.csv: table_name, table_id
/// - values.csv: table_id, column1, column2, ...
pub struct SerializerWriter {
    tables_file: tokio::fs::File,
    values_file: tokio::fs::File,
    current_id: usize,
    /// table name -> table ID
    tables: HashMap<String, usize>,
    message_receiver: mpsc::Receiver<GenericWriterMessage>,
}

impl SerializerWriter {
    /// Create a new instance of the SerializerWriter
    pub async fn new(
        tables_filepath: &str,
        values_filepath: &str,
        message_receiver: mpsc::Receiver<GenericWriterMessage>,
    ) -> Result<Self> {
        let tables_file = match tokio::fs::File::create(tables_filepath).await {
            Ok(file) => file,
            Err(error) => {
                error!(%error, "error creating tables file");
                bail!("error creating tables file");
            }
        };
        let values_file = match tokio::fs::File::create(values_filepath).await {
            Ok(file) => file,
            Err(error) => {
                error!(%error, "error creating values file");
                bail!("error creating values file");
            }
        };
        Ok(Self {
            tables_file,
            values_file,
            current_id: 0,
            tables: HashMap::new(),
            message_receiver,
        })
    }

    async fn get_table_entry(
        &mut self,
        match_pattern_moniker: &MatchPatternMoniker,
        capture_groups: &MatchPatternCaptureGroups,
    ) -> usize {
        let table_name = match_pattern_moniker;
        let id_res = self.tables.get(table_name.as_ref());
        match id_res {
            Some(id) => return *id,
            None => {
                let table_info = r#""origin" string"#;
                let table_info = format!(
                    "{}, {}",
                    table_info,
                    capture_groups
                        .iter()
                        .map(|capture| format!(r#""{}" {}"#, capture.name, capture.data_type))
                        .collect::<Vec<String>>()
                        .join(", ")
                );
                //write tablename and id to file
                if let Err(error) = self
                    .tables_file
                    .write_all(format!("{},{}\n", table_name, self.current_id).as_bytes())
                    .await
                {
                    error!(%error, %table_name, "error writing table entry to file");
                }
                //write table_info to file
                if let Err(error) = self
                    .tables_file
                    .write_all(format!("{}\n\n", table_info).as_bytes())
                    .await
                {
                    error!(%error, %table_name, "error writing table info to file");
                }
                let id = self.current_id;
                self.current_id += 1;
                self.tables.insert(table_name.to_string(), id);
                id
            }
        }
    }

    /// Start the writer
    pub async fn write_captured_data(&mut self) {
        info!("writing captured data");
        while let Some(message) = self.message_receiver.recv().await {
            // we create a buffer with a capacity of MAX_FEEDER_SLICE_SIZE since that will be the
            // maximum size of the buffer we will need for a given message (as that is the most data
            // that will be extracted from a single message, IF a log line only matches a pattern once).
            // if it is larger than this, then there will be a slight perf hit as the buffer will be
            // reallocated.
            let mut writer_vec: Vec<u8> = Vec::with_capacity(MAX_FEEDER_SLICE_SIZE);
            for (match_pattern_moniker, rows) in message.captured_data.iter() {
                let match_pattern_capture_groups = message
                    .match_pattern_schemas
                    .get(match_pattern_moniker)
                    .unwrap(); // the message sender should ensure that this is present
                let table_id = self
                    .get_table_entry(match_pattern_moniker, match_pattern_capture_groups)
                    .await;
                for row in rows {
                    // if following write is an error, then print to stdout and ignore
                    if let Err(error) = write!(writer_vec, "{},", table_id) {
                        error!(%error, "error writing table ID");
                        return;
                    }
                    if let Err(error) = write!(writer_vec, r#""{}","#, message.metadata_origin) {
                        error!(%error, "error writing metadata origin");
                        return;
                    }
                    for cell in row.iter().zip(match_pattern_capture_groups.iter()) {
                        let (captured_value, capture_group) = cell;
                        let writer_result;
                        match capture_group.data_type {
                            CaptureGroupDatatype::String => match captured_value {
                                CapturedGroupValue::String(s) => {
                                    writer_result = write!(writer_vec, r#""{}""#, s);
                                }
                                CapturedGroupValue::ArcRefString(s) => {
                                    writer_result = write!(writer_vec, r#""{}""#, s.as_ref());
                                }
                                CapturedGroupValue::None => {
                                    writer_result = write!(writer_vec, "NULL");
                                }
                            },
                            _ => match captured_value {
                                CapturedGroupValue::String(s) => {
                                    writer_result = write!(writer_vec, "{}", s);
                                }
                                CapturedGroupValue::ArcRefString(s) => {
                                    writer_result = write!(writer_vec, "{}", s.as_ref());
                                }
                                CapturedGroupValue::None => {
                                    writer_result = write!(writer_vec, "NULL");
                                }
                            },
                        }
                        if let Err(error) = writer_result {
                            error!(%error, "error writing captured data");
                            return;
                        }
                        if let Err(error) = write!(writer_vec, "," /* separator */) {
                            error!(%error, "error writing captured data");
                            return;
                        }
                    }
                    writer_vec.pop(); // remove trailing comma
                    writeln!(writer_vec).unwrap();
                }
            }
            self.values_file.write_all(&writer_vec).await.unwrap();
        }
        info!("no more captured data to write. stopping writer");
    }
}
