// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements protobuf writer that encodes the captured data
//! into a protobuf format corresponding to `var_schema`, gets the length,
//! and then forgets the captured data
//!
//! WARNING
//! - `origin` is ignored (cuz we're not "calculating" it in length)
//!
//! TODO
//! - handle error and logging (right now, there is no proper error logging)

pub mod static_protobuf_generator_func_map {
    include!(concat!(
        env!("OUT_DIR"),
        "/static_protobuf_generator_func_map.rs"
    ));
}

use anyhow::Result;
use metrics::{counter, describe_counter};
use std::{iter::Zip, slice::Iter};
use tokio::sync::mpsc;
use tracing::*;

use crate::{CapturedGroupValue, GenericWriterMessage};

pub trait CapturedValueWriter {
    fn write_captured_values(
        &mut self,
        captured_values: Zip<Iter<CapturedGroupValue>, Iter<crate::CaptureGroup>>,
    );
}

/// StaticProtoFaker is a writer that converts the captured data to protobuf format
///
/// WARNING: same key in different pattern sets are not supported (TODO)
pub struct StaticProtoFaker {
    message_receiver: mpsc::Receiver<GenericWriterMessage>,
}

impl StaticProtoFaker {
    /// Create a new instance of the StaticProtoFaker
    pub async fn new(message_receiver: mpsc::Receiver<GenericWriterMessage>) -> Result<Self> {
        Ok(Self { message_receiver })
    }

    pub async fn write_captured_data(&mut self) {
        info!("writing captured data");

        let mut total_protobuf_data_length = 0u64;
        describe_counter!(
            "qq.protobuf_data_transmitted_length",
            "Number of bytes transmitted in protobuf data"
        );
        let total_protobuf_data_length_counter = counter!("qq.protobuf_data_transmitted_length");

        while let Some(message) = self.message_receiver.recv().await {
            for (match_pattern_moniker, match_entries) in message.captured_data.iter() {
                let match_pattern_capture_groups = message
                    .match_pattern_schemas
                    .get(match_pattern_moniker)
                    .unwrap(); // the message sender should ensure that this is present

                // TODO: the error messages when parsing fails are not informative
                // enough as they don't mention which specific schema key, log line,
                // line number, filename, etc. They only mention table name and value.
                for match_entry in match_entries {
                    // let capture_group_values_iter = match_entry.iter();
                    // let match_pattern_capture_groups_iter = match_pattern_capture_groups.iter();
                    let combined_iter = match_entry.iter().zip(match_pattern_capture_groups);

                    if let Some(generator) =
                        static_protobuf_generator_func_map::PROTOBUF_GENERATOR_FUNC_MAP
                            .get(match_pattern_moniker.as_str())
                    {
                        let encoded_vec = generator(combined_iter);
                        total_protobuf_data_length += encoded_vec.len() as u64;
                        total_protobuf_data_length_counter.absolute(total_protobuf_data_length);
                    } else {
                        error!("NO MATCH!");
                    };
                }
            }
        }
        info!("no more data to write. stopping writer");
        info!(
            total_protobuf_data_length_bytes = total_protobuf_data_length,
            total_protobuf_data_length_KiB = total_protobuf_data_length as f64 / 1024f64,
            total_protobuf_data_length_MiB = total_protobuf_data_length as f64 / 1024f64 / 1024f64,
            total_protobuf_data_length_GiB =
                total_protobuf_data_length as f64 / 1024f64 / 1024f64 / 1024f64,
            "StaticProtoFaker ingestion statistics"
        );
    }
}
