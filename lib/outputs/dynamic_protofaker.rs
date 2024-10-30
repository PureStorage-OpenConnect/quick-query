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

use anyhow::Result;
use metrics::{counter, describe_counter};
use protox::{
    prost::Message,
    prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, Value as ProtoValue},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Write as _, path::PathBuf};
use strum::Display;
use tokio::sync::mpsc;
use tracing::*;

use crate::{
    outputs::value_parsers::{parse_timestamp_clf, parse_timestamp_iso, parse_timestamp_syslog},
    CaptureGroupDatatype, CapturedGroupValue, GenericWriterMessage, MatchPatternCaptureGroups,
    MatchPatternMoniker,
};

/// Summary of the protobuf data processed
#[derive(Debug, Display, Serialize, Deserialize, Clone)]
#[strum(serialize_all = "lowercase")]
pub enum GenerateSummary {
    Disabled,
    File { filepath: String },
    Stdout,
}

/// we wanna map QQ data types to these protobuf data types
#[derive(Debug, Display)]
#[strum(serialize_all = "lowercase")]
enum ProtobufDataType {
    String,
    Bool,
    Int64,
    Uint64,
    Double,
    /// https://protobuf.dev/reference/protobuf/google.protobuf/#timestamp
    #[strum(to_string = "google.protobuf.Timestamp")]
    Timestamp,
}

/// DynamicProtoFaker is a writer that converts the captured data to protobuf format
pub struct DynamicProtoFaker {
    protobuf_dir: String,
    /// whether to use existing proto files in the directory
    use_existing_proto_files: bool,
    /// whether to print summary of the extracted protobuf data
    generate_summary: GenerateSummary,
    /// table name -> message descriptor
    protobuf_message_descriptors: HashMap<String, MessageDescriptor>,
    message_receiver: mpsc::Receiver<GenericWriterMessage>,
    timestamp_message_descriptor: MessageDescriptor,
}

impl From<CaptureGroupDatatype> for ProtobufDataType {
    fn from(datatype: CaptureGroupDatatype) -> Self {
        match datatype {
            CaptureGroupDatatype::String => ProtobufDataType::String,
            CaptureGroupDatatype::TimestampIso
            | CaptureGroupDatatype::TimestampSyslog
            | CaptureGroupDatatype::TimestampClf => ProtobufDataType::Timestamp,
            CaptureGroupDatatype::Boolean => ProtobufDataType::Bool,
            CaptureGroupDatatype::Integer => ProtobufDataType::Int64,
            CaptureGroupDatatype::UnsignedInteger => ProtobufDataType::Uint64,
            CaptureGroupDatatype::Double => ProtobufDataType::Double,
        }
    }
}

impl DynamicProtoFaker {
    /// Create a new instance of the DynamicProtoFaker
    pub async fn new(
        protobuf_dir: &str,
        use_existing_proto_files: bool,
        generate_summary: GenerateSummary,
        message_receiver: mpsc::Receiver<GenericWriterMessage>,
    ) -> Result<Self> {
        tokio::fs::create_dir_all(&protobuf_dir).await?;

        let empty: [&str; 0] = [];
        let file_descriptors = protox::compile(["google/protobuf/timestamp.proto"], empty)?;
        let pool = DescriptorPool::from_file_descriptor_set(file_descriptors)?;
        let timestamp_message_descriptor = pool
            .get_message_by_name("google.protobuf.Timestamp")
            .ok_or_else(|| anyhow::anyhow!("Failed to get message descriptor for timestamp"))?;

        warn!("For timestamp_syslog, DynamicProtoFaker assumes that the year is the current year");
        warn!("For timestamp_syslog, DynamicProtoFaker assumes that the time is in UTC");

        Ok(Self {
            protobuf_dir: protobuf_dir.to_string(),
            use_existing_proto_files,
            generate_summary,
            protobuf_message_descriptors: HashMap::new(),
            message_receiver,
            timestamp_message_descriptor,
        })
    }

    fn create_protobuf_message(
        &mut self,
        match_pattern_moniker: &MatchPatternMoniker,
        capture_groups: &MatchPatternCaptureGroups,
    ) -> String {
        let table_name = &match_pattern_moniker;
        let mut proto_fields = vec![];
        for (i, capture_group) in capture_groups.iter().enumerate() {
            proto_fields.push(format!(
                "{} {} = {};\n",
                ProtobufDataType::from(capture_group.data_type),
                capture_group.name,
                i + 1
            ));
        }

        // The protocol buffer string
        let proto_string = format!(
            r#"syntax = "proto3";
import "google/protobuf/timestamp.proto";
package qq;
message {} {{
    {}
}}
"#,
            table_name,
            proto_fields.join("")
        );

        proto_string
    }

    async fn build_protobuf_message(
        &mut self,
        match_pattern_moniker: &MatchPatternMoniker,
        capture_groups: &MatchPatternCaptureGroups,
    ) -> Result<MessageDescriptor> {
        let table_name = &match_pattern_moniker;
        let proto_file_name = format!("{}.proto", table_name);
        let proto_file = PathBuf::from(&self.protobuf_dir).join(&proto_file_name);
        if !proto_file.exists() || !self.use_existing_proto_files {
            let proto_string = self.create_protobuf_message(match_pattern_moniker, capture_groups);
            tokio::fs::write(&proto_file, proto_string).await?;
        }

        // https://docs.rs/protox/0.6.0/protox/fn.compile.html
        let file_descriptors = protox::compile([&proto_file_name], [&self.protobuf_dir])?;

        let pool = DescriptorPool::from_file_descriptor_set(file_descriptors)?;
        let msg_dsc = pool
            .get_message_by_name(format!("qq.{}", table_name).as_str())
            .ok_or_else(|| {
                anyhow::anyhow!("Failed to get message descriptor for {}", table_name)
            })?;
        Ok(msg_dsc)
    }

    async fn get_protobuf_dynamic_message(
        &mut self,
        match_pattern_moniker: &MatchPatternMoniker,
        capture_groups: &MatchPatternCaptureGroups,
    ) -> Result<DynamicMessage> {
        let table_name = &match_pattern_moniker;
        if !self
            .protobuf_message_descriptors
            .contains_key(table_name.as_ref())
        {
            let m = self
                .build_protobuf_message(match_pattern_moniker, capture_groups)
                .await?;
            self.protobuf_message_descriptors
                .insert(table_name.to_string(), m);
        }

        let msg_dsc = self
            .protobuf_message_descriptors
            .get(table_name.as_ref())
            .unwrap();
        Ok(DynamicMessage::new(msg_dsc.clone()))
    }

    pub async fn write_captured_data(&mut self) {
        info!("writing captured data");

        let mut message_max_size_map = HashMap::new();
        let mut message_count_map = HashMap::new();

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
                    let mut protobuf_dynamic_message = self
                        .get_protobuf_dynamic_message(
                            match_pattern_moniker,
                            match_pattern_capture_groups,
                        )
                        .await
                        .unwrap();
                    for match_field in match_entry
                        .iter()
                        .enumerate()
                        .zip(match_pattern_capture_groups.iter())
                    {
                        let ((i, captured_value), capture_group) = match_field;
                        let i = (i + 1) as u32;
                        match capture_group.data_type {
                            CaptureGroupDatatype::String => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s,
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => continue,
                                }
                                .to_string();
                                protobuf_dynamic_message
                                    .try_set_field_by_number(i, ProtoValue::String(s))
                                    .unwrap();
                            }
                            CaptureGroupDatatype::Integer => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s,
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => continue,
                                };
                                let parsed = if s.starts_with("0x") || s.starts_with("0X") {
                                    i64::from_str_radix(&s[2..], 16)
                                } else if s.starts_with("0o") || s.starts_with("0O") {
                                    i64::from_str_radix(&s[2..], 8)
                                } else if s.starts_with("0b") || s.starts_with("0B") {
                                    i64::from_str_radix(&s[2..], 2)
                                } else {
                                    s.parse::<i64>()
                                };
                                match parsed {
                                    Ok(num) => protobuf_dynamic_message
                                        .try_set_field_by_number(i, ProtoValue::I64(num))
                                        .unwrap(),

                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as i64 in pattern"
                                        );
                                    }
                                }
                            }
                            CaptureGroupDatatype::UnsignedInteger => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s,
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => continue,
                                };
                                let parsed = if s.starts_with("0x") || s.starts_with("0X") {
                                    u64::from_str_radix(&s[2..], 16)
                                } else if s.starts_with("0o") || s.starts_with("0O") {
                                    u64::from_str_radix(&s[2..], 8)
                                } else if s.starts_with("0b") || s.starts_with("0B") {
                                    u64::from_str_radix(&s[2..], 2)
                                } else {
                                    s.parse::<u64>()
                                };
                                match parsed {
                                    Ok(num) => protobuf_dynamic_message
                                        .try_set_field_by_number(i, ProtoValue::U64(num))
                                        .unwrap(),

                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as u64 in pattern"
                                        );
                                    }
                                }
                            }
                            CaptureGroupDatatype::Double => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s,
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => continue,
                                };
                                match s.parse::<f64>() {
                                    Ok(f) => protobuf_dynamic_message
                                        .try_set_field_by_number(i, ProtoValue::F64(f))
                                        .unwrap(),
                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as f64 in pattern"
                                        );
                                    }
                                }
                            }
                            CaptureGroupDatatype::Boolean => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s,
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => continue,
                                };
                                if s.eq_ignore_ascii_case("true") || s == "1" {
                                    protobuf_dynamic_message
                                        .try_set_field_by_number(i, ProtoValue::Bool(true))
                                        .unwrap();
                                } else if s.eq_ignore_ascii_case("false") || s == "0" {
                                    protobuf_dynamic_message
                                        .try_set_field_by_number(i, ProtoValue::Bool(false))
                                        .unwrap();
                                } else {
                                    error!(
                                        pattern = %match_pattern_moniker,
                                        capture_group = %capture_group.name,
                                        value = %s,
                                        "error parsing captured value as Bool in pattern"
                                    );
                                }
                            }
                            CaptureGroupDatatype::TimestampIso
                            | CaptureGroupDatatype::TimestampSyslog
                            | CaptureGroupDatatype::TimestampClf => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s,
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => continue,
                                };
                                let parsed = match capture_group.data_type {
                                    CaptureGroupDatatype::TimestampIso => parse_timestamp_iso(s),
                                    CaptureGroupDatatype::TimestampSyslog => {
                                        parse_timestamp_syslog(s)
                                    }
                                    CaptureGroupDatatype::TimestampClf => parse_timestamp_clf(s),
                                    _ => unreachable!(),
                                };
                                match parsed {
                                    Ok(utc) => {
                                        let mut timestamp_message: DynamicMessage =
                                            DynamicMessage::new(
                                                self.timestamp_message_descriptor.clone(),
                                            );
                                        timestamp_message
                                            .try_set_field_by_name(
                                                "seconds",
                                                ProtoValue::I64(utc.timestamp()),
                                            )
                                            .unwrap();
                                        timestamp_message
                                            .try_set_field_by_name(
                                                "nanos",
                                                ProtoValue::I32(
                                                    utc.timestamp_subsec_nanos() as i32
                                                ),
                                            )
                                            .unwrap();
                                        protobuf_dynamic_message
                                            .try_set_field_by_number(
                                                i,
                                                ProtoValue::Message(timestamp_message),
                                            )
                                            .unwrap();
                                    }
                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as timestamp in pattern"
                                        );
                                    }
                                }
                            }
                        }
                    }
                    let encoded_vec = protobuf_dynamic_message.encode_to_vec();

                    if !matches!(self.generate_summary, GenerateSummary::Disabled) {
                        let entry_size = message_max_size_map
                            .entry(match_pattern_moniker.clone())
                            .or_insert(0);
                        if encoded_vec.len() as u64 > *entry_size {
                            *entry_size = encoded_vec.len() as u64;
                        }

                        let message_count = message_count_map
                            .entry(match_pattern_moniker.clone())
                            .or_insert(0);
                        *message_count += 1;
                    }

                    total_protobuf_data_length += encoded_vec.len() as u64;
                    total_protobuf_data_length_counter.absolute(total_protobuf_data_length);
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
            "DynamicProtoFaker ingestion statistics"
        );

        let mut summary = vec![];
        if !matches!(self.generate_summary, GenerateSummary::Disabled) {
            // pretty-print message_max_size_map
            let _ = writeln!(&mut summary, "-----------------");
            let _ = writeln!(
                &mut summary,
                "table_name -> message_max_size (that has been observed for this entry):"
            );
            let _ = writeln!(&mut summary, "-----------------");
            for (table_name, message_max_size) in message_max_size_map.iter() {
                let _ = writeln!(&mut summary, "{}, {}", table_name, message_max_size);
            }
            let _ = writeln!(&mut summary, "-----------------");

            let _ = writeln!(&mut summary, "-----------------");
            // pretty-print message_count_map
            let _ = writeln!(
                &mut summary,
                "table_name -> message_count (in given input):"
            );
            let _ = writeln!(&mut summary, "-----------------");
            for (table_name, message_count) in message_count_map.iter() {
                let _ = writeln!(&mut summary, "{}, {}", table_name, message_count);
            }
            let _ = writeln!(&mut summary, "-----------------");

            // create map of max possible combined message sizes for each table
            let mut max_possible_total_message_sizes_mb = HashMap::new();
            for (table_name, message_max_size) in message_max_size_map {
                let message_count = message_count_map.get(table_name.as_ref()).unwrap();
                max_possible_total_message_sizes_mb
                    .insert(table_name, message_max_size * message_count);
            }
            // pretty-print max_possible_total_message_sizes
            let _ = writeln!(&mut summary, "-----------------");
            let _ = writeln!(
                &mut summary,
                "table_name -> max_possible_total_message_size (in MB):"
            );
            let _ = writeln!(&mut summary, "-----------------");
            for (table_name, max_possible_total_message_size_mb) in
                max_possible_total_message_sizes_mb
            {
                let _ = writeln!(
                    &mut summary,
                    "{}, {}",
                    table_name,
                    max_possible_total_message_size_mb as f64 / 1024f64 / 1024f64
                );
            }
            let _ = writeln!(&mut summary, "-----------------");
        }

        match &self.generate_summary {
            GenerateSummary::Disabled => {}
            GenerateSummary::Stdout => {
                println!("{}", String::from_utf8_lossy(&summary));
            }
            GenerateSummary::File { filepath } => {
                tokio::fs::write(filepath, summary)
                    .await
                    .expect("failed to write summary file");
            }
        }
    }
}
