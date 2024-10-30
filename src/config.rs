// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! This module contains the configuration structs for QQ

#[cfg(test)]
mod tests;

use anyhow::{anyhow, Result};
use clap::Parser as ClapParser;
use quick_query::outputs::GenerateSummary;
use quick_query::MatchPatternSetMoniker;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::convert::Into;
use strum::Display;
use tracing::*;

const DEFAULT_PROCESS_METRICS_COLLECTION_INTERVAL_SECS: u64 = 2;
const DEFAULT_METRICS_EXPORT_INTERVAL_SECS: u64 = 10;

/// A high performance, high throughput, and low latency data processor
///
/// Quick Query (QQ) is a high performance, high throughput, and low latency
/// data processor that uses Hyperscan and PCRE for regex matching.  
/// It offers a simple and easy to use interface for configuring
/// the input and output mechanisms.
#[derive(ClapParser, Debug)]
#[command(version, about, long_about)]
pub struct Args {
    /// The QQ config file path
    #[arg(short, long)]
    pub config: String,
}

// TODO: parse int_size, float_size
#[derive(Serialize, Deserialize, PartialEq, Debug, Clone, Copy, Display)]
#[serde(rename_all = "lowercase")]
pub enum CaptureGroupDatatype {
    #[serde(
        alias = "str",
        alias = "string",
        alias = "variant",
        alias = "int_size",
        alias = "float_size"
    )]
    String,
    #[serde(alias = "bool")]
    Boolean,
    #[serde(alias = "int", alias = "integer")]
    Int,
    #[serde(alias = "hex")]
    Uint,
    #[serde(alias = "float")]
    Double,
    /// ISO 8601 style timestamp, like `2023-10-10 13:55:36.123456`
    #[serde(
        alias = "timestamp",
        alias = "time",
        alias = "date",
        alias = "datetime",
        alias = "timestamp_ntz",
        alias = "timestamp_iso"
    )]
    TimestampIso,
    /// Syslog (RFC 3164) timestamp, like `May 11 15:17:02` (the current year is assumed)
    #[serde(alias = "timestamp_syslog")]
    TimestampSyslog,
    /// Common Log Format timestamp, like `10/Oct/2023:13:55:36 +0000`
    #[serde(alias = "timestamp_clf", alias = "httpdate")]
    TimestampClf,
}

impl Into<quick_query::CaptureGroupDatatype> for CaptureGroupDatatype {
    fn into(self) -> quick_query::CaptureGroupDatatype {
        match self {
            CaptureGroupDatatype::String => quick_query::CaptureGroupDatatype::String,
            CaptureGroupDatatype::Boolean => quick_query::CaptureGroupDatatype::Boolean,
            CaptureGroupDatatype::Int => quick_query::CaptureGroupDatatype::Integer,
            CaptureGroupDatatype::Uint => quick_query::CaptureGroupDatatype::UnsignedInteger,
            CaptureGroupDatatype::Double => quick_query::CaptureGroupDatatype::Double,
            CaptureGroupDatatype::TimestampIso => quick_query::CaptureGroupDatatype::TimestampIso,
            CaptureGroupDatatype::TimestampSyslog => {
                quick_query::CaptureGroupDatatype::TimestampSyslog
            }
            CaptureGroupDatatype::TimestampClf => quick_query::CaptureGroupDatatype::TimestampClf,
        }
    }
}

/// A map of capture group names to their respective data types
/// for a pattern
pub type CaptureGroupNameDatatypeMap = HashMap<String, CaptureGroupDatatype>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MatchPatternSet {
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Display, PartialEq)]
pub enum GenericInputDataFormat {
    /// the data sent over the input stream is in plain text
    #[strum(to_string = "Plain Text")]
    PlainText {
        /// the input stream puts data over this channel, currently to a PlaintextChunker
        #[serde(default = "default_input_stream_sink_chan_size")]
        input_stream_sink_chan_size: usize,
    },
    /// the data sent over the input stream is in gzip compressed format
    #[strum(to_string = "Gzip")]
    Gzip {
        /// the transforer receives the data from this channel, currently from the input stream
        #[serde(default = "default_input_stream_to_transformer_source_chan_size")]
        input_stream_to_transformer_source_chan_size: usize,
        /// the transformed data is sent over this channel, currently to a PlaintextChunker
        #[serde(default = "default_input_stream_sink_chan_size")]
        transformer_sink_chan_size: usize,
    },
    /// the data sent over the input stream is in zstd compressed format
    #[strum(to_string = "Zstd")]
    Zstd {
        /// the transforer receives the data from this channel, currently from the input stream
        #[serde(default = "default_input_stream_to_transformer_source_chan_size")]
        input_stream_to_transformer_source_chan_size: usize,
        /// the transformed data is sent over this channel, currently to a PlaintextChunker
        #[serde(default = "default_input_stream_sink_chan_size")]
        transformer_sink_chan_size: usize,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Display, PartialEq)]
#[non_exhaustive]
pub enum TCPSocketInputDataFormat {
    /// the data sent over the input stream is in plain text
    #[strum(to_string = "Plain Text")]
    PlainText {
        /// the input stream puts data over this channel, currently to a PlaintextChunker
        #[serde(default = "default_input_stream_sink_chan_size")]
        input_stream_sink_chan_size: usize,
    },
    /// the data sent over the input stream is in gzip compressed format
    #[strum(to_string = "Gzip")]
    Gzip {
        /// the transforer receives the data from this channel, currently from the input stream
        #[serde(default = "default_input_stream_to_transformer_source_chan_size")]
        input_stream_to_transformer_source_chan_size: usize,
        /// the transformed data is sent over this channel, currently to a PlaintextChunker
        #[serde(default = "default_input_stream_sink_chan_size")]
        transformer_sink_chan_size: usize,
    },
    /// the data sent over the input stream is in zstd compressed format
    #[strum(to_string = "Zstd")]
    Zstd {
        /// the transforer receives the data from this channel, currently from the input stream
        #[serde(default = "default_input_stream_to_transformer_source_chan_size")]
        input_stream_to_transformer_source_chan_size: usize,
        /// the transformed data is sent over this channel, currently to a PlaintextChunker
        #[serde(default = "default_input_stream_sink_chan_size")]
        transformer_sink_chan_size: usize,
    },
    /// the data sent over the TCP socket is in messagepack format,
    /// and each message is tagged with a tagthat indicates the pattern set.  
    /// The tag is optional, and if not present, the message is matched
    /// with all pattern sets.
    ///
    /// this format is only valid for TCP sockets.
    #[strum(to_string = "FluentBit MsgPack (tag)")]
    FluentBitMsgPackWithTag,
    /// the data sent over the TCP socket is in messagepack format.
    /// this format is only valid for TCP sockets.  
    /// pattern_sets must be specified in the input configuration,
    /// or else the data will be matched with all pattern sets.
    ///
    /// this format is only valid for TCP sockets.
    #[strum(to_string = "FluentBit MsgPack")]
    FluentBitMsgPack,
}

impl Into<quick_query::inputs::TCPSocketInputDataFormat> for TCPSocketInputDataFormat {
    fn into(self) -> quick_query::inputs::TCPSocketInputDataFormat {
        match self {
            TCPSocketInputDataFormat::PlainText { .. }
            | TCPSocketInputDataFormat::Gzip { .. }
            | TCPSocketInputDataFormat::Zstd { .. } => {
                quick_query::inputs::TCPSocketInputDataFormat::BinaryBlob
            }
            TCPSocketInputDataFormat::FluentBitMsgPackWithTag => {
                quick_query::inputs::TCPSocketInputDataFormat::FluentBitMsgPackWithTag
            }
            TCPSocketInputDataFormat::FluentBitMsgPack => {
                quick_query::inputs::TCPSocketInputDataFormat::FluentBitMsgPack
            }
        }
    }
}

fn default_input_stream_to_transformer_source_chan_size() -> usize {
    32
}

/// Inputs are combined with input transformers in expected ways
#[derive(Debug, Clone, Serialize, Deserialize, Display, PartialEq)]
pub enum InputsWithInputTransformersType {
    /// This is the regular file (FD: reg) input type
    #[strum(to_string = "Regular Files (FDs)")]
    RegularFiles {
        /// the file descriptor(s) to be matched
        files: Vec<String>,
        /// the pattern sets to be matched with
        /// (if not specified, all pattern sets are matched)
        #[serde(default = "default_match_with_pattern_sets")]
        match_with_pattern_sets: Vec<String>, //TODO: remove Option, and set default instead
        #[serde(default = "default_generic_input_data_format")]
        data_format: GenericInputDataFormat,
        #[serde(default = "default_reg_file_input_stream_mmap_chunk_size_mb")]
        input_stream_mmap_chunk_size_mb: usize,
    },
    /// This is the standard input (stdin) input type
    #[strum(to_string = "Standard Input (stdin)")]
    Stdin {
        /// the pattern sets to be matched with
        /// (if not specified, all pattern sets are matched)
        #[serde(default = "default_match_with_pattern_sets")]
        match_with_pattern_sets: Vec<String>,
        #[serde(default = "default_stdin_input_data_format")]
        data_format: GenericInputDataFormat,
    },
    /// This is a TCP server to send data over TCP streams
    #[strum(to_string = "TCP Socket")]
    TCPSocket {
        bind_ip: std::net::IpAddr,
        /// the port to listen on
        bind_port: u16,
        #[serde(default = "default_tcp_input_data_format")]
        data_format: TCPSocketInputDataFormat,
        /// the pattern sets to be matched with
        /// (if not specified, all pattern sets are matched)
        #[serde(default = "default_match_with_pattern_sets")]
        match_with_pattern_sets: Vec<String>,
    },
    /// This is a Unix domain socket server to send data over Unix sockets
    #[strum(to_string = "Unix Socket")]
    UnixSocket {
        /// the path to the Unix socket
        path: String,
        #[serde(default = "default_generic_input_data_format")]
        data_format: GenericInputDataFormat,
        /// the pattern sets to be matched with
        /// (if not specified, all pattern sets are matched)
        #[serde(default = "default_match_with_pattern_sets")]
        match_with_pattern_sets: Vec<String>,
    },
    /// We connect to a Unix domain socket server (as a client) to receive data
    #[strum(to_string = "Unix Socket Client")]
    UnixSocketClient {
        /// the path to the Unix socket
        path: String,
        /// the name of the origin (that will appear in output)
        origin: String,
        #[serde(default = "default_generic_input_data_format")]
        data_format: GenericInputDataFormat,
        /// the pattern sets to be matched with
        /// (if not specified, all pattern sets are matched)
        #[serde(default = "default_match_with_pattern_sets")]
        match_with_pattern_sets: Vec<String>,
    },
}

fn default_match_with_pattern_sets() -> Vec<String> {
    Vec::new()
}

fn default_generic_input_data_format() -> GenericInputDataFormat {
    GenericInputDataFormat::PlainText {
        input_stream_sink_chan_size: default_input_stream_sink_chan_size(),
    }
}

fn default_tcp_input_data_format() -> TCPSocketInputDataFormat {
    TCPSocketInputDataFormat::PlainText {
        input_stream_sink_chan_size: default_input_stream_sink_chan_size(),
    }
}

fn default_stdin_input_data_format() -> GenericInputDataFormat {
    GenericInputDataFormat::PlainText {
        input_stream_sink_chan_size: default_input_stream_sink_chan_size(),
    }
}

fn default_reg_file_input_stream_mmap_chunk_size_mb() -> usize {
    quick_query::inputs::REG_FILE_INPUT_STREAM_MMAP_CHUNK_SIZE_MB
}

fn default_input_stream_sink_chan_size() -> usize {
    32
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HyperscanPCREMatcher {
    /// the number of hyperscan matchers available
    /// (for parallel processing of a given pattern set)
    #[serde(default = "default_core_runtime_worker_threads")]
    //TODO: this must be later set to same as core_runtime_worker_threads
    pub max_concurrent_match_tasks: usize,
    // pub max_concurrent_hyperscan_database_build_tasks: u8,
    pub pattern_sets: HashMap<String, MatchPatternSet>,
    pub hyperscan_database_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Display)]
pub enum OutputType {
    #[serde(rename = "Serializer")]
    #[strum(to_string = "Serializer")]
    SerializerOutputType {
        tables_filepath: String,
        values_filepath: String,
        /// only data from these pattern sets is sent to this writer
        #[serde(default = "default_from_pattern_sets")]
        from_pattern_sets: Vec<String>,
        #[serde(default = "default_matcher_to_output_chan_size")]
        matcher_to_output_chan_size: usize,
    },
    #[serde(rename = "Faker")]
    #[strum(to_string = "Faker")]
    FakeWriterOutputType {
        #[serde(default = "default_matcher_to_output_chan_size")]
        matcher_to_output_chan_size: usize,
    }, // TODO: implement match_pattern_sets
    #[serde(rename = "SQLite")]
    #[strum(to_string = "SQLite")]
    SQLiteWriterOutputType {
        db_filepath: String,
        /// only data from these pattern sets is sent to this writer
        #[serde(default = "default_from_pattern_sets")]
        from_pattern_sets: Vec<String>,
        /// Whether WAL is enabled with SQLite database.
        ///
        /// Disabling WAL will journal in-memory, which saves disk I/O
        /// but at the expense of database safety and integrity.
        /// This makes
        /// Refer https://www.sqlite.org/pragma.html#pragma_journal_mode
        ///
        /// Note: WAL is enabled by default, because we set synchronous to NORMAL
        /// Refer https://www.sqlite.org/pragma.html#pragma_synchronous
        #[serde(default = "default_wal")]
        wal: bool,
        #[serde(default = "default_matcher_to_output_chan_size")]
        matcher_to_output_chan_size: usize,
    },
    #[serde(rename = "DynamicProtoFaker")]
    #[strum(to_string = "DynamicProtoFaker")]
    DynamicProtoFakerOutputType {
        /// the directory to store the protobuf files
        protobuf_dir: String,
        /// whether to use existing proto files in the directory
        #[serde(default = "default_use_existing_proto_files")]
        use_existing_proto_files: bool,
        /// whether to print summary of the extracted protobuf data
        #[serde(default = "default_generate_summary")]
        generate_summary: GenerateSummary,
        /// only data from these pattern sets is sent to this writer
        #[serde(default = "default_from_pattern_sets")]
        from_pattern_sets: Vec<String>,
        #[serde(default = "default_matcher_to_output_chan_size")]
        matcher_to_output_chan_size: usize,
    },
    #[serde(rename = "StaticProtoFaker")]
    #[strum(to_string = "StaticProtoFaker")]
    StaticProtoFakerOutputType {
        /// only data from these pattern sets is sent to this writer
        #[serde(default = "default_from_pattern_sets")]
        from_pattern_sets: Vec<String>,
        #[serde(default = "default_matcher_to_output_chan_size")]
        matcher_to_output_chan_size: usize,
    },
}

// Function to return the default value for the `matcher_to_output_chan_size` field
fn default_matcher_to_output_chan_size() -> usize {
    32 // Set the default value to 1000
}

// Function to return the default value for the `from_pattern_sets` field
fn default_from_pattern_sets() -> Vec<String> {
    Vec::new()
}

// Function to return the default value for the `wal` field
fn default_wal() -> bool {
    false // Set the default value to true
}

// Function to return the default value for the `use_existing_proto_files` field
fn default_use_existing_proto_files() -> bool {
    false // Set the default value to true
}

// Function to return the default value for the `generate_summary` field
fn default_generate_summary() -> GenerateSummary {
    GenerateSummary::Disabled
}

/// The type of metrics to be exported
#[derive(Debug, Clone, Serialize, Deserialize, Display)]
pub enum MetricsType {
    /// No metrics are exported
    #[strum(to_string = "none")]
    None,
    /// Metrics are exported in a custom format over TCP.  
    /// They can be viewed with the [`metrics-observer`] tool
    /// that may be bundled with QQ.
    ///
    /// [`metrics-observer`]: https://crates.io/crates/metrics-observer
    #[strum(to_string = "TCP (metrics-observer)")]
    MetricsObserver { port: u16 },
    /// Metrics are printed to stdout at given interval
    #[strum(to_string = "stdout")]
    Stdout { interval_secs: u64 },
    /// Metrics are written to a file at given interval
    #[strum(to_string = "file")]
    File {
        filepath: String,
        interval_secs: u64,
    },
    /// Metrics are exported at given interval in InfluxDB line protocol format
    /// to a given InfluxDB endpoint which specifically has to be exposed
    /// by OpenTelemetry Collector, using the [InfluxDB receiver],
    /// which is configured to listen on the given endpoint.
    ///
    /// The OTEL collector will then export the metrics in OTLP format
    /// to SigNoz's OTEL collector endpoint.
    ///
    /// [InfluxDB receiver]: https://github.com/open-telemetry/opentelemetry-collector-contrib/tree/main/receiver/influxdbreceiver
    #[strum(to_string = "SigNoz")]
    SigNoz {
        endpoint_host: String,
        endpoint_port: u16,
        interval_secs: u64,
    },
}

/// Determine whether process metrics are enabled or disabled
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum ProcessMetrics {
    /// Process metrics are disabled
    Disabled,
    /// Process metrics will be collected at given interval.  
    /// It is recommended to set this to a value greater than 1 second.
    Enabled { interval_secs: u64 },
}

/// Logging type
#[derive(Debug, Clone, Serialize, Deserialize, Display)]
pub enum LoggingType {
    /// No logs are exported
    #[strum(to_string = "none")]
    None,
    #[strum(to_string = "stdout")]
    Stdout,
    #[strum(to_string = "file")]
    File { filepath: String },
    #[strum(to_string = "OpenTelemetry (traces) + stdout")]
    OtelTracesWithStdout {
        endpoint: String,
        batch_export_timeout_secs: u64,
    },
    #[strum(to_string = "OpenTelemetry (logs) + stdout")]
    OtelLogsWithStdout {
        endpoint: String,
        batch_export_timeout_secs: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QQConfig {
    /// The name of the instance. This is only used while exporting
    /// logs and metrics to certain endpoints like signoz, prometheus, etc.
    /// in order to easily identify the source of the logs/metrics.
    ///
    /// A unique instance ID (uuid) will also be generated to identify the
    /// specific instance (run) of QQ.
    #[serde(default = "default_instance_name")]
    pub instance_name: String,
    /// A pre-setup combinations of inputs and respective transformers
    pub inputs_with_transformers: HashMap<String, InputsWithInputTransformersType>,
    pub matcher: HyperscanPCREMatcher,
    pub outputs: HashMap<String, OutputType>,
    #[serde(default = "default_metrics_type")]
    pub metrics: MetricsType,
    #[serde(default = "default_process_metrics")]
    pub process_metrics: ProcessMetrics,
    #[serde(default = "default_logging_type")]
    pub logging: LoggingType,
    #[serde(default = "default_core_runtime_worker_threads")]
    pub core_runtime_worker_threads: usize,
    #[serde(default = "default_core_runtime_worker_threads")]
    // TODO: this must be later set to same as core_runtime_worker_threads
    pub max_concurrent_pattern_compilation_tasks: usize,
    #[serde(default = "default_buffered_input_transformer_source_chan_size")]
    /// all inputs are buffered before being sent to the matcher, through
    /// the buffered input transformer
    pub buffered_input_transformer_source_chan_size: usize,
    /// currently the matcher source is the buffered input transformer
    #[serde(default = "default_matcher_source_chan_size")]
    pub matcher_source_chan_size: usize,
}

/// Function to return the default value for the `instance_name` field
fn default_instance_name() -> String {
    "qq".to_string()
}

/// Function to return the default value for the `metrics` field
fn default_metrics_type() -> MetricsType {
    MetricsType::Stdout {
        interval_secs: DEFAULT_METRICS_EXPORT_INTERVAL_SECS,
    }
}

/// Function to return the default value for the `process_metrics` field
fn default_process_metrics() -> ProcessMetrics {
    ProcessMetrics::Enabled {
        interval_secs: DEFAULT_PROCESS_METRICS_COLLECTION_INTERVAL_SECS,
    }
}

/// Function to return the default value for the `logging` field
fn default_logging_type() -> LoggingType {
    LoggingType::Stdout
}

/// Function to return the default value for the `worker_threads` field
fn default_core_runtime_worker_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |p| p.get())
}

/// Function to return the default value for the `inputs_to_buffered_input_chan` field
fn default_buffered_input_transformer_source_chan_size() -> usize {
    32
}

/// Function to return the default value for the `buffered_input_to_matcher_chan` field
fn default_matcher_source_chan_size() -> usize {
    32
}

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone, Copy, Display)]
#[serde(rename_all = "lowercase")]
pub enum SearchStrategy {
    Text,
    Re,
}

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
pub struct PatternInfo {
    #[serde(rename = "type")]
    pub search_strategy: SearchStrategy,
    pub search: String,
    pub example: Option<String>,
    #[serde(rename = "key")]
    pub moniker: String,
    #[serde(rename = "var_schema")]
    pub schema: CaptureGroupNameDatatypeMap,
}

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
pub struct PatternInfoOldJSONFormat {
    #[serde(rename = "type")]
    pub search_strategy: SearchStrategy,
    pub search: String,
    pub example: Option<String>,
    #[serde(rename = "key")]
    pub moniker: String,
    #[serde(rename = "var_schema", deserialize_with = "json_string_to_hashmap")]
    pub schema: CaptureGroupNameDatatypeMap,
}

fn json_string_to_hashmap<'de, D>(deserializer: D) -> Result<CaptureGroupNameDatatypeMap, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let var_schema: String = Deserialize::deserialize(deserializer)?;
    if var_schema.is_empty() {
        return Ok(HashMap::new());
    }
    let map: CaptureGroupNameDatatypeMap = serde_json::from_str(&var_schema)
        .map_err(|error| {
            error!(%var_schema, %error, "error deserializing var_schema (JSON)");
            // the following error message is propagated, as we already logged the error.
            // also, the line and col corresponsind to the vec entry of the pattern will be
            // appended to the following error message, giving a clearer picture of WHICH KEY
            anyhow!("inspect previous errors. error in var_schema of key")
        })
        .map_err(serde::de::Error::custom)?;
    Ok(map)
}

impl Into<PatternInfo> for PatternInfoOldJSONFormat {
    fn into(self) -> PatternInfo {
        PatternInfo {
            search_strategy: self.search_strategy,
            search: self.search,
            example: self.example,
            moniker: self.moniker,
            schema: self.schema,
        }
    }
}

pub async fn read_patterns_from_patterns_files(
    pattern_sets: &HashMap<String, MatchPatternSet>,
) -> HashMap<MatchPatternSetMoniker, Vec<PatternInfo>> {
    // pattern_sets will always contain all the pattern sets, regardless of
    // whether there are any successfully compiled patterns in a given pattern set
    let patterns_sets_in_config: HashMap<MatchPatternSetMoniker, Vec<PatternInfo>> = pattern_sets
        .iter() // for each patters set provided in config, read the patterns from the files
        .map(|(match_pattern_set_name, match_pattern_set)| {
            let ingest_patterns_span = error_span!("ingest_patterns_set",
                match_pattern_set = %match_pattern_set_name, patterns_file = field::Empty);
            let _ingest_patterns_span_guard = ingest_patterns_span.enter();
            let pattern_infos: Vec<PatternInfo> = match_pattern_set
                .files
                .iter()
                // collect all patterns from all files (within a patternset) into a single Vec
                .flat_map(|file| {
                    let ingest_patterns_span = error_span!("ingest_patterns_file", patterns_file = %file);
                    let _ingest_patterns_span_guard = ingest_patterns_span.enter();
                    let pattern_infos: Vec<PatternInfo> = match std::fs::read_to_string(file) {
                        Ok(content) => if file.ends_with(".json") {
                            match serde_json::from_str::<Vec<PatternInfoOldJSONFormat>>(&content) {
                                Ok(pattern_infos) => pattern_infos.into_iter().map(|p| Into::<PatternInfo>::into(p)).collect(),
                                Err(error) => {
                                    error!(%error,
                                        "error deserializing patterns from JSON file. skipping patterns in file"
                                    );
                                    vec![]
                                }
                            }
                        } else if file.ends_with(".ron") {
                            match ron::de::from_str::<Vec<PatternInfo>>(&content) {
                                Ok(pattern_infos) => pattern_infos,
                                Err(error) => {
                                    error!(%error,
                                        "error deserializing patterns from RON file. skipping patterns in file"
                                    );
                                    vec![]
                                }
                            }
                        } else {
                            error!("unsupported file format (only JSON/RON are supported). skipping patterns in file");
                            vec![]
                        },
                        Err(error) => {
                            error!(%error, "error reading file. skipping patterns in file");
                            vec![]
                        }
                    };
                    pattern_infos
                })
                .collect();
            (match_pattern_set_name.clone(), pattern_infos)
        })
        .collect();
    patterns_sets_in_config
}

pub fn validate_qq_config(qq_config: &QQConfig) -> Result<()> {
    if qq_config.inputs_with_transformers.is_empty() {
        return Err(anyhow!("no inputs specified in QQ configuration"));
    }
    if qq_config.outputs.is_empty() {
        return Err(anyhow!("no outputs specified in QQ configuration"));
    }
    // if qq.matchers.is_empty() {
    //     return Err(anyhow!("no matchers specified in QQ configuration"));
    // }
    // let match_pattern_sets = qq
    //     .match_pattern_sets
    //     .iter()
    //     .map(|match_pattern_set| &match_pattern_set.name)
    //     .collect::<Vec<&MatchPatternSetMoniker>>();

    // // check all inputs and check for incompatible `data_format`
    // for input in &qq.inputs {
    //     match input {
    //         InputsWithInputTransformersType::TCPSocket {
    //             data_format,
    //             match_with_pattern_sets,
    //             ..
    //         } => {
    //             if *data_format == TCPSocketInputDataFormat::FluentBitMsgPackWithTag {
    //                 if match_with_pattern_sets.is_some() {
    //                     return Err(anyhow!(
    //                         "match_with_pattern_sets field doesn't apply to FluentBitMsgPackWithTag \
    //                         format as pattern matching is done based on tags (set optionally)"
    //                     ));
    //                 }
    //             }
    //         }
    //         _ => {}
    //     }
    // }

    // //check if the pattern sets in the input configs are valid
    // for input in &qq.inputs {
    //     match input {
    //         InputsWithInputTransformersType::RegularFiles {
    //             match_with_pattern_sets,
    //             ..
    //         }
    //         | InputsWithInputTransformersType::Stdin {
    //             match_with_pattern_sets,
    //             ..
    //         }
    //         | InputsWithInputTransformersType::TCPSocket {
    //             match_with_pattern_sets,
    //             ..
    //         }
    //         | InputsWithInputTransformersType::UnixSocket {
    //             match_with_pattern_sets,
    //             ..
    //         } => {
    //             if let Some(match_with_pattern_sets) = match_with_pattern_sets {
    //                 for match_pattern_set in match_with_pattern_sets {
    //                     if !match_pattern_sets.contains(&match_pattern_set) {
    //                         //WARNING: temporary disableing
    //                         // return Err(anyhow!(
    //                         //     "pattern set '{}' specified in input configuration not found in match pattern sets",
    //                         //     match_pattern_set
    //                         // ));
    //                     }
    //                 }
    //             }
    //         }
    //     }
    // }

    // //check if the pattern sets in the output configs are valid
    // for output in &qq.outputs {
    //     match output {
    //         OutputType::SerializerOutputType {
    //             from_pattern_sets, ..
    //         }
    //         | OutputType::SQLiteWriterOutputType {
    //             from_pattern_sets, ..
    //         } => {
    //             if let Some(from_pattern_sets) = from_pattern_sets {
    //                 for from_pattern_set in from_pattern_sets {
    //                     if !match_pattern_sets.contains(&from_pattern_set) {
    //                         return Err(anyhow!(
    //                             "pattern set '{}' specified in output configuration not found in match pattern sets",
    //                             from_pattern_set
    //                         ));
    //                     }
    //                 }
    //             }
    //         }
    //         _ => {}
    //     }
    // }

    // for input_transformer in &qq.input_transformers {
    //     if let Some(match_with_pattern_sets) = &input_transformer.match_with_pattern_sets {
    //         for match_pattern_set in match_with_pattern_sets {
    //             if !match_pattern_sets.contains(&match_pattern_set) {
    //                 return Err(anyhow!(
    //                     "pattern set '{}' specified in input transformer configuration not found in match pattern sets",
    //                     match_pattern_set
    //                 ));
    //             }
    //         }
    //     }
    // }

    // if !qq.input_transformers.contains_key("fa_core_transformer_1") {
    //     return Err(anyhow!(
    //         "input transformer 'fa_core_transformer_1' not found"
    //     ));
    // }

    // if !qq
    //     .input_transformers
    //     .contains_key("buffered_input_transformer")
    // {
    //     return Err(anyhow!(
    //         "input transformer 'buffered_input_transformer' not found"
    //     ));
    // }

    Ok(())
}
