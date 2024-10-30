// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! tests for the example configs, and that all the committed grok derived signatures compile
//! and match their examples

use quick_query::{
    matchers::{HyperscanDBSerde, HyperscanPCREMatcher, PCREPatternMatcher},
    outputs::value_parsers::{parse_timestamp_clf, parse_timestamp_iso, parse_timestamp_syslog},
    ContiguousLinesChunk, DataContainer, GenericMatcherMessage, MatchWithPatternSets,
    SharedBytesSlice,
};
use rstest::*;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::Arc,
};

use super::*;

const GROK_PATTERNS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/test_patterns/grok");

/// the example configs must parse and validate, and all their pattern files must exist
///
/// NOTE: `config/sample_detailed_config.ron` is not tested, as it lists all the alternatives of
/// each field (it is a reference, not a valid config)
#[rstest]
#[case::test_config("config/test_config.ron")]
#[case::example_run_config("config/example_run_config.ron")]
#[case::build_protos_config("config/build_protos_config.ron")]
fn example_configs_are_valid(#[case] config_file: &str) {
    let config_file = Path::new(env!("CARGO_MANIFEST_DIR")).join(config_file);
    let qq_config: QQConfig =
        ron::de::from_str(&std::fs::read_to_string(&config_file).unwrap()).unwrap();
    validate_qq_config(&qq_config).unwrap();
    for (pattern_set_name, pattern_set) in &qq_config.matcher.pattern_sets {
        for file in &pattern_set.files {
            let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
            assert!(
                file.is_file(),
                "{pattern_set_name}: pattern file {} not found",
                file.display()
            );
        }
    }
}

/// both pattern file formats (JSON and RON) must be supported, and the sample pattern files
/// (which describe the same patterns) must give the same patterns
#[tokio::test]
async fn sample_patterns_files_json_and_ron_are_equivalent() {
    let pattern_sets = ["json", "ron"]
        .into_iter()
        .map(|format| {
            (
                format.to_string(),
                MatchPatternSet {
                    files: vec![format!(
                        "{}/config/sample_patterns_file.{format}",
                        env!("CARGO_MANIFEST_DIR")
                    )],
                },
            )
        })
        .collect();
    let patterns_sets_in_config = read_patterns_from_patterns_files(&pattern_sets).await;

    let json_patterns = &patterns_sets_in_config["json"];
    let ron_patterns = &patterns_sets_in_config["ron"];
    assert_eq!(json_patterns.len(), 2);
    assert_eq!(json_patterns, ron_patterns);
    for pattern_info in json_patterns {
        let regex = pcre2::bytes::Regex::new(&pattern_info.search).unwrap();
        let example = pattern_info.example.as_ref().unwrap();
        assert!(
            regex.is_match(example.as_bytes()).unwrap(),
            "{}: example does not match",
            pattern_info.moniker
        );
    }
}

/// the pattern sets (one per grok file) of all the grok derived signatures
async fn grok_pattern_sets() -> HashMap<MatchPatternSetMoniker, Vec<PatternInfo>> {
    let mut pattern_sets = HashMap::new();
    for entry in std::fs::read_dir(GROK_PATTERNS_DIR).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("ron") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap().to_string();
        pattern_sets.insert(
            name,
            MatchPatternSet {
                files: vec![path.to_str().unwrap().to_string()],
            },
        );
    }
    read_patterns_from_patterns_files(&pattern_sets).await
}

/// whether the integer can be parsed (with an optional hex, octal or binary prefix), same as the
/// DynamicProtoFaker
fn parse_int_with_radix<T>(
    value: &str,
    from_str_radix: fn(&str, u32) -> Result<T, std::num::ParseIntError>,
) -> bool {
    let (digits, radix) = match value.get(..2) {
        Some("0x" | "0X") => (&value[2..], 16),
        Some("0o" | "0O") => (&value[2..], 8),
        Some("0b" | "0B") => (&value[2..], 2),
        _ => (value, 10),
    };
    from_str_radix(digits, radix).is_ok()
}

/// whether the captured value can be parsed as the given datatype
fn parses_as(datatype: CaptureGroupDatatype, value: &str) -> bool {
    match datatype {
        CaptureGroupDatatype::String => true,
        CaptureGroupDatatype::Boolean => {
            value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("false")
                || value == "0"
                || value == "1"
        }
        CaptureGroupDatatype::Int => parse_int_with_radix(value, i64::from_str_radix),
        CaptureGroupDatatype::Uint => parse_int_with_radix(value, u64::from_str_radix),
        CaptureGroupDatatype::Double => value.parse::<f64>().is_ok(),
        CaptureGroupDatatype::TimestampIso => parse_timestamp_iso(value).is_ok(),
        CaptureGroupDatatype::TimestampSyslog => parse_timestamp_syslog(value).is_ok(),
        CaptureGroupDatatype::TimestampClf => parse_timestamp_clf(value).is_ok(),
    }
}

/// guards the grok derived signature set: there must be at least 500 signatures, with unique
/// keys, that all compile with PCRE, and every `example` must match its own pattern (with the
/// captured values being parsable as the datatypes in `var_schema`)
#[tokio::test]
async fn grok_signatures_match_their_examples() {
    let pattern_sets = grok_pattern_sets().await;
    let total_patterns: usize = pattern_sets.values().map(|p| p.len()).sum();
    assert!(
        total_patterns >= 500,
        "expected at least 500 grok signatures, found {total_patterns}"
    );

    let mut keys = HashSet::new();
    let mut errors = vec![];
    for (pattern_set_name, pattern_infos) in &pattern_sets {
        for pattern_info in pattern_infos {
            let key = &pattern_info.moniker;
            if !keys.insert(key.clone()) {
                errors.push(format!("{pattern_set_name}/{key}: duplicate key"));
            }
            let capture_groups_data_types_map = pattern_info
                .schema
                .iter()
                .map(|(name, datatype)| (name.clone(), (*datatype).into()))
                .collect();
            if PCREPatternMatcher::new(&pattern_info.search, &capture_groups_data_types_map)
                .is_err()
            {
                errors.push(format!(
                    "{pattern_set_name}/{key}: does not compile with PCRE"
                ));
                continue;
            }
            let Some(example) = &pattern_info.example else {
                continue;
            };
            let regex = pcre2::bytes::RegexBuilder::new()
                .multi_line(true)
                .build(&pattern_info.search)
                .unwrap();
            let Some(captures) = regex.captures(example.as_bytes()).unwrap() else {
                errors.push(format!("{pattern_set_name}/{key}: example does not match"));
                continue;
            };
            for (capture_group_name, datatype) in &pattern_info.schema {
                let Some(value) = captures.name(capture_group_name) else {
                    continue;
                };
                let value = std::str::from_utf8(value.as_bytes()).unwrap();
                if !parses_as(*datatype, value) {
                    errors.push(format!(
                        "{pattern_set_name}/{key}: captured value {value:?} of \
                        {capture_group_name} is not a valid {datatype}"
                    ));
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// all grok derived signatures must compile with Hyperscan, and Hyperscan + PCRE must find
/// every pattern in its own example
///
/// NOTE: we HAVE to check this explicitly, as patterns that fail to compile with Hyperscan are
/// silently removed from the pattern set
#[tokio::test]
async fn grok_signatures_compile_with_hyperscan() {
    let pattern_sets = grok_pattern_sets().await;

    let (matcher_sender, matcher_receiver) = tokio::sync::mpsc::channel(32);
    let mut matcher = HyperscanPCREMatcher::new(1);
    let (writer_sender, mut writer_receiver) = tokio::sync::mpsc::channel(1024);
    let mut writer_map = HashMap::new();
    let mut expected_matches = HashSet::new();
    let mut examples = vec![];
    for (pattern_set_name, pattern_infos) in &pattern_sets {
        let mut pcre_pattern_matchers = BTreeMap::new();
        for pattern_info in pattern_infos {
            let capture_groups_data_types_map = pattern_info
                .schema
                .iter()
                .map(|(name, datatype)| (name.clone(), (*datatype).into()))
                .collect();
            pcre_pattern_matchers.insert(
                Arc::new(pattern_info.moniker.clone()),
                PCREPatternMatcher::new(&pattern_info.search, &capture_groups_data_types_map)
                    .unwrap(),
            );
            if let Some(example) = &pattern_info.example {
                expected_matches.insert(pattern_info.moniker.clone());
                examples.push(example.clone());
            }
        }
        matcher
            .add_pattern_set(
                pattern_set_name.clone(),
                pcre_pattern_matchers,
                HyperscanDBSerde::Disabled,
                HyperscanDBSerde::Disabled,
            )
            .await
            .unwrap();
        writer_map.insert(pattern_set_name.clone(), vec![writer_sender.clone()]);
    }
    drop(writer_sender);

    // patterns that failed to compile with Hyperscan are missing in the matcher
    let mut missing_patterns = vec![];
    for (pattern_set_name, pattern_infos) in &pattern_sets {
        let compiled_patterns = matcher.patterns().get(pattern_set_name).unwrap().clone();
        for pattern_info in pattern_infos {
            if !compiled_patterns.contains(&Arc::new(pattern_info.moniker.clone())) {
                missing_patterns.push(format!("{pattern_set_name}/{}", pattern_info.moniker));
            }
        }
    }
    assert!(
        missing_patterns.is_empty(),
        "patterns that failed to compile with Hyperscan:\n{}",
        missing_patterns.join("\n")
    );

    let default_pattern_sets = pattern_sets.keys().cloned().collect();
    matcher.set_default_match_with_pattern_sets(default_pattern_sets);
    tokio::spawn(async move {
        matcher.match_and_write(matcher_receiver, &writer_map).await;
    });

    examples.sort();
    examples.dedup();
    let lines = examples.join("\n") + "\n";
    matcher_sender
        .send(GenericMatcherMessage {
            match_with_pattern_sets: Arc::new(MatchWithPatternSets::Default),
            metadata_origin: Arc::new("test_origin".to_string()),
            lines_chunk: ContiguousLinesChunk::from(DataContainer::UnprocessedBytes(
                SharedBytesSlice::from(lines),
            )),
            metadata_input_uuid: Arc::new(uuid::Uuid::new_v4()),
        })
        .await
        .unwrap();
    drop(matcher_sender);

    let mut matched_patterns = HashSet::new();
    while let Some(message) = writer_receiver.recv().await {
        for moniker in message.captured_data.keys() {
            matched_patterns.insert(moniker.to_string());
        }
    }
    let mut unmatched_patterns = expected_matches
        .difference(&matched_patterns)
        .cloned()
        .collect::<Vec<_>>();
    unmatched_patterns.sort();
    assert!(
        unmatched_patterns.is_empty(),
        "patterns that did not match their example with Hyperscan + PCRE:\n{}",
        unmatched_patterns.join("\n")
    );
}
