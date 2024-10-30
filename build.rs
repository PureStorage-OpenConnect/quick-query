// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

use anyhow::{anyhow, bail, Context as _, Result};
use log::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    env,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};
use strum::Display;

fn main() -> Result<()> {
    // TODO:  re run if env var changes
    // TODO: do proper error handling.  we cannot simply log errors. we'll have to exit if error, since this is not long running

    // WARNING: TODO: the code here does not check for valid configuration (which is best moved to a separate crate)
    // SO, there can be a discrimination between stuff in var_schema and regex.

    env_logger::init();

    let static_protobuf_generator_func_map_file =
        Path::new(&env::var("OUT_DIR").unwrap()).join("static_protobuf_generator_func_map.rs");
    let mut static_protobuf_generator_func_map_file =
        BufWriter::new(std::fs::File::create(&static_protobuf_generator_func_map_file).unwrap());
    let mut generator_funcs = Vec::new();

    let mut proto_files_to_compile = vec![];
    let mut prost_build_config = prost_build::Config::new();
    prost_build_config.message_attribute(".", "#[derive(quick_query_macros::CapturedValueWriter)]");

    let proto_files_dir =
        if env::var("QQ_PROTOBUF_OUTPUT_USE_AUTOGEN_PROTO_FILES").unwrap_or("0".to_string()) == "1"
        {
            let qq_config_file =
                env::var("QQ_PROTOBUF_OUTPUT_AUTOGEN_PROTO_FILES_FROM_QQ_CONFIG_FILE")?;
            let protobuf_dir = env::var("OUT_DIR")?;

            let pattern_sets = read_patterns_from_qq_config(qq_config_file.as_str())?;
            pattern_sets
                .iter()
                .for_each(|(pattern_set_name, patterns)| {
                    // TODO: fix this such that pattern_set is taken into account
                    write!(
                        static_protobuf_generator_func_map_file,
                        r#"
mod {} {{
    include!(concat!(env!("OUT_DIR"), "/{}.rs"));
}}
"#,
                        pattern_set_name, pattern_set_name
                    )
                    .unwrap();

                    patterns.iter().for_each(|pattern| {
                        create_protobuf_message(
                            protobuf_dir.as_str(),
                            pattern_set_name,
                            &pattern.moniker,
                            &pattern.schema,
                            &mut prost_build_config,
                            &mut generator_funcs,
                        )
                        .context("error creating protobuf message for pattern") //TODO: make better message
                        .unwrap();

                        proto_files_to_compile.push(format!("{}.proto", pattern.moniker));
                    })
                });

            protobuf_dir
        } else {
            env::var("QQ_PROTO_FILES_DIR_FOR_STATIC_LINKING")?
        };

    write!(
        static_protobuf_generator_func_map_file,
        r#"
pub(crate) static PROTOBUF_GENERATOR_FUNC_MAP: phf::Map<
    &'static str,
    fn(
        ::std::iter::Zip<
            ::std::slice::Iter<crate::CapturedGroupValue>,
            ::std::slice::Iter<crate::CaptureGroup>,
        >,
    ) -> Vec<u8>,
> = phf::phf_map! {{
{}
    }};
"#,
        generator_funcs
            .iter()
            .map(|(package_name, pattern_name)| {
                format!(
                    // "\"{}::{}\" => {})"#,
                    // package_name, pattern_name
                    "\"{}\" => {},\n",
                    pattern_name,
                    format!(
                        "{}::generate_protobuf_message_for_{}",
                        package_name, pattern_name
                    )
                )
            })
            .collect::<Vec<_>>()
            .join("")
    )
    .unwrap();

    // TODO: put the env var in makefile
    let files = std::fs::read_dir(&proto_files_dir)?
        .filter_map(|file| {
            let file_name = file
                .unwrap()
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();

            if proto_files_to_compile.contains(&file_name) {
                Some(file_name)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    info!(
        "compiling protobuf files {:?}",
        files
            .iter()
            .map(|f| format!("{}/{}", proto_files_dir, f))
            .collect::<Vec<_>>(),
    );
    let file_descriptors =
        protox::compile(files, [proto_files_dir.as_str()]).context("protox compilation error")?;

    prost_build_config.compile_fds(file_descriptors)?;
    // prost_build_config.generate(file_descriptors)?;
    Ok(())
}

// TODO: parse int_size, float_size
#[derive(Serialize, Deserialize, PartialEq, Eq, Debug, Clone, Copy, Display)]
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

/// stores info about a single named capture group in a regex pattern
/// WARNING: This has to be kept in sync with library
#[derive(PartialEq, Eq, Debug, Clone, Serialize, Deserialize)]
pub struct CaptureGroup {
    name: String,
    data_type: CaptureGroupDatatype,
}

/// The capture groups of a regex pattern (in a specific order).
///
/// This is equivalent to the schema (column names) of a database table.
/// WARNING: This has to be kept in sync with library
pub type MatchPatternCaptureGroups = Vec<CaptureGroup>;

/// we wanna map QQ data types to these protobuf data types
/// WARNING: This has to be kept in sync with library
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

impl From<CaptureGroupDatatype> for ProtobufDataType {
    fn from(datatype: CaptureGroupDatatype) -> Self {
        match datatype {
            CaptureGroupDatatype::String => ProtobufDataType::String,
            CaptureGroupDatatype::TimestampIso
            | CaptureGroupDatatype::TimestampSyslog
            | CaptureGroupDatatype::TimestampClf => ProtobufDataType::Timestamp,
            CaptureGroupDatatype::Boolean => ProtobufDataType::Bool,
            CaptureGroupDatatype::Int => ProtobufDataType::Int64,
            CaptureGroupDatatype::Uint => ProtobufDataType::Uint64,
            CaptureGroupDatatype::Double => ProtobufDataType::Double,
        }
    }
}

/// A map of capture group names to their respective data types
/// for a pattern
pub type CaptureGroupNameDatatypeMap = HashMap<String, CaptureGroupDatatype>;

fn create_protobuf_message(
    protobuf_dir: &str,
    package_name: &str,
    pattern_name: &str,
    capture_groups: &HashMap<String, CaptureGroupDatatype>,
    prost_build_config: &mut prost_build::Config,
    generator_funcs: &mut Vec<(String, String)>,
) -> Result<()> {
    prost_build_config.message_attribute(
        format!("{}.{}", package_name, pattern_name),
        format!(
            r#"#[quick_query_macros::static_protobuf_generator(key = "{}")]"#,
            pattern_name
        ),
    );
    generator_funcs.push((package_name.to_string(), pattern_name.to_string()));

    let mut proto_fields = vec![];
    for (i, (capture_group_name, capture_group_data_type)) in capture_groups.iter().enumerate() {
        proto_fields.push(format!(
            "{} {} = {};\n",
            ProtobufDataType::from(*capture_group_data_type),
            capture_group_name,
            i + 1
        ));
        prost_build_config.field_attribute(
            format!("{}.{}", pattern_name, capture_group_name),
            format!(
                r#"#[captured_value_datatype = "{}"]"#,
                capture_group_data_type
            ),
        );
    }

    // The protocol buffer string
    let proto_string = format!(
        r#"syntax = "proto3";
import "google/protobuf/timestamp.proto";
package {};
message {} {{
    {}
}}
"#,
        package_name,
        pattern_name,
        proto_fields.join("")
    );

    let proto_file = PathBuf::from(protobuf_dir).join(format!("{}.proto", pattern_name));
    std::fs::write(&proto_file, proto_string)?;

    Ok(())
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
            error!(var_schema:display, error:err; "error deserializing var_schema (JSON)");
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

/// Gets the files to read from the qq config then
/// returns the patternset name along with patterns in that patternset
fn read_patterns_from_qq_config(config_file: &str) -> Result<HashMap<String, Vec<PatternInfo>>> {
    let qq_config: QQConfig = ron::de::from_str(
        &std::fs::read_to_string(config_file)
            .context("error reading from QQ configuration file")?,
    )
    .context("error interpreting QQ configuration file")?;

    let mut error_encountered = false;
    // pattern_sets will always contain all the pattern sets, regardless of
    // whether there are any successfully compiled patterns in a given pattern set
    let patterns_sets_in_config: HashMap<String, Vec<PatternInfo>> = qq_config.matcher.pattern_sets
        .iter() // for each patters set provided in config, read the patterns from the files
        .map(|(match_pattern_set_name, match_pattern_set)| {
            let pattern_infos: Vec<PatternInfo> = match_pattern_set
                .files
                .iter()
                // collect all patterns from all files (within a patternset) into a single Vec
                .flat_map(|file| {
                    info!("reading patterns from {}", file);
                    let pattern_infos: Vec<PatternInfo> = match std::fs::read_to_string(file) {
                        Ok(content) => if file.ends_with(".json") {
                            match serde_json::from_str::<Vec<PatternInfoOldJSONFormat>>(&content) {
                                Ok(pattern_infos) => pattern_infos.into_iter().map(|p| Into::<PatternInfo>::into(p)).collect(),
                                Err(error) => {
                                    error!(error:err; "error deserializing patterns from JSON file. skipping patterns in file");
                                    error_encountered = true;
                                    vec![]
                                }
                            }
                        } else if file.ends_with(".ron") {
                            match ron::de::from_str::<Vec<PatternInfo>>(&content) {
                                Ok(pattern_infos) => pattern_infos,
                                Err(error) => {
                                    error!(error:err; "error deserializing patterns from RON file. skipping patterns in file");
                                    error_encountered = true;
                                    vec![]
                                }
                            }
                        } else {
                            error!("unsupported file format (only JSON/RON are supported). skipping patterns in file");
                            error_encountered = true;
                            vec![]
                        },
                        Err(error) => {
                            error!(error:err; "error reading file. skipping patterns in file");
                            error_encountered = true;
                            vec![]
                        }
                    };
                    pattern_infos
                })
                .collect();
            (match_pattern_set_name.clone(), pattern_infos)
        })
        .collect();

    if error_encountered {
        bail!("errors encountered while parsing patterns from config file");
    } else {
        Ok(patterns_sets_in_config)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MatchPatternSet {
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HyperscanPCREMatcher {
    // pub max_concurrent_hyperscan_database_build_tasks: u8,
    pub pattern_sets: HashMap<String, MatchPatternSet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QQConfig {
    pub matcher: HyperscanPCREMatcher,
}
