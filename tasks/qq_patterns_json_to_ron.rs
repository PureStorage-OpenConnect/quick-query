#!/usr/bin/env rust-script

//! This is a regular crate doc comment, but it also contains a partial
//! Cargo manifest.  Note the use of a *fenced* code block, and the
//! `cargo` "language".
//!
//! ```cargo
//! [dependencies]
//! ron = "=0.9.0-alpha.0"
//! serde_json = "*"
//! serde = { version = "1", features = ["derive"] }
//! ```

// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

// WARNING: THIS SCRIPT MUST BE KEPT "UP-TO-DATE" I.E. IN SYNC WITH THE CONFIGURATION
// USED BY QQ ITSELF. (`src/configs.rs` at the time of writing this comment)

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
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

/// A map of capture group names to their respective data types
/// for a pattern. (we use BTreeMap to preserve the order)
pub type CaptureGroupNameDatatypeMap = BTreeMap<String, CaptureGroupDatatype>;

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(rename_all = "lowercase")]
pub enum SearchStrategy {
    Text,
    Re,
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
        return Ok(BTreeMap::new());
    }
    let map: CaptureGroupNameDatatypeMap = serde_json::from_str(&var_schema)
        .map_err(|error| {
            eprintln!(
                "error deserializing var_schema '{}' (JSON): {}",
                var_schema, error
            );
            error
        })
        .map_err(serde::de::Error::custom)?;
    Ok(map)
}

/// Converts the QQ'spattern info from JSON format to our preferred RON format
fn convert_json_to_ron(json_string: &str) -> String {
    let pattern_infos: Vec<PatternInfoOldJSONFormat> = serde_json::from_str(json_string).unwrap();

    ron::ser::to_string_pretty(
        &pattern_infos,
        ron::ser::PrettyConfig::default().escape_strings(false),
    )
    .unwrap()
}

fn main() {
    // first argument: the path to the JSON file
    // second argument: the path to the RON file
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: {} <input_json_file> <output_ron_file>", args[0]);
        std::process::exit(1);
    }
    let json_string = std::fs::read_to_string(&args[1]).unwrap();
    let ron_string = convert_json_to_ron(&json_string);
    std::fs::write(&args[2], ron_string).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_convert_json_to_ron() {
        let example_qq_patterns_json_string = r#"
        [
     {
      "key": "sshd_accepted",
      "search": "^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\\d \\d{2}:\\d{2}:\\d{2})\\s(?P<hostname>[\\w.-]+)\\s(?P<program>[\\w-]+)\\[(?P<pid>[0-9]+)\\]:\\sAccepted (?P<v0>\\w+) for (?P<v1>\\S+) from (?P<v2>\\S+) port (?P<v3>[0-9]+) (?P<v4>\\S+)",
      "type": "re",
      "example": "May 11 15:17:02 host-a sshd[10973]: Accepted publickey for alice from 198.51.100.7 port 50022 ssh2",
      "var_schema": "{\"v0\": \"str\", \"v1\": \"str\", \"v2\": \"str\", \"v3\": \"int\", \"v4\": \"str\", \"timestamp\": \"timestamp_syslog\", \"hostname\": \"str\", \"program\": \"str\", \"pid\": \"int\"}"
     }
     ]
        "#;

        let expected_ron_string = r##"[
    (
        type: re,
        search: r#"^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\d \d{2}:\d{2}:\d{2})\s(?P<hostname>[\w.-]+)\s(?P<program>[\w-]+)\[(?P<pid>[0-9]+)\]:\sAccepted (?P<v0>\w+) for (?P<v1>\S+) from (?P<v2>\S+) port (?P<v3>[0-9]+) (?P<v4>\S+)"#,
        example: Some("May 11 15:17:02 host-a sshd[10973]: Accepted publickey for alice from 198.51.100.7 port 50022 ssh2"),
        key: "sshd_accepted",
        var_schema: {
            "hostname": string,
            "pid": int,
            "program": string,
            "timestamp": timestampsyslog,
            "v0": string,
            "v1": string,
            "v2": string,
            "v3": int,
            "v4": string,
        },
    ),
]"##;

        let converted_ron_string = convert_json_to_ron(example_qq_patterns_json_string);

        assert_eq!(expected_ron_string, converted_ron_string);
    }
}
