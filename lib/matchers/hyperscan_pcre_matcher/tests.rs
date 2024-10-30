// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

use maplit::hashmap;
use rstest::*;

use super::*;

#[rstest]
#[case::just_before_newline(
    "just_before_newline",
    r#"abcd
efgh"#,
    r#"^abc(?P<one>.*)"#, // regex
    hashmap! { // capture groups along with their data types
        "one".to_string() => CaptureGroupDatatype::String
    }
)]
#[case::syslog_line(
    "syslog_line",
    r#"May 11 15:17:02 host-a sshd[10973]: Accepted publickey for alice from 198.51.100.7 port 50022 ssh2
May 11 15:17:05 host-a CRON[10980]: pam_unix(cron:session): session opened for user root by (uid=0)"#,
    r#"^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\d \d{2}:\d{2}:\d{2})\s(?P<hostname>[\w.-]+)\s(?P<program>[\w./-]+)\[(?P<pid>[0-9]+)\]:\s(?P<message>.+)"#, // regex
    hashmap! { // capture groups along with their data types
        "timestamp".to_string() => CaptureGroupDatatype::TimestampSyslog,
        "hostname".to_string() => CaptureGroupDatatype::String,
        "program".to_string() => CaptureGroupDatatype::String,
        "pid".to_string() => CaptureGroupDatatype::Integer,
        "message".to_string() => CaptureGroupDatatype::String
    }
)]
#[tokio::test]
async fn specific_pattern_matcher_test(
    #[case] case_id: &str,
    #[case] test_string: &str,
    #[case] regex: &str,
    #[case] capture_group_datatype_map: CaptureGroupNameDatatypeMap,
) {
    use crate::{ContiguousLinesChunk, DataContainer, SharedBytesSlice};

    let (matcher_sender, matcher_receiver) = tokio::sync::mpsc::channel(32);
    let mut matcher = HyperscanPCREMatcher::new(1);

    let mut pcre_pattern_matchers = BTreeMap::new();
    pcre_pattern_matchers.insert(
        Arc::new("test_pattern".to_string()),
        PCREPatternMatcher::new(regex, &capture_group_datatype_map).unwrap(),
    );

    matcher
        .add_pattern_set(
            "test_pattern_set".to_string(),
            pcre_pattern_matchers,
            HyperscanDBSerde::Disabled,
            HyperscanDBSerde::Disabled,
        )
        .await
        .unwrap();

    let (writer_sender, mut writer_receiver) = tokio::sync::mpsc::channel(32);
    let mut writer_map = HashMap::new();
    writer_map.insert("test_pattern_set".to_string(), vec![writer_sender]);

    let default_pattern_sets = matcher
        .patterns()
        .iter()
        .map(|kv| kv.key().clone())
        .collect();
    matcher.set_default_match_with_pattern_sets(default_pattern_sets);

    tokio::spawn(async move {
        matcher.match_and_write(matcher_receiver, &writer_map).await;
    });

    let match_with_pattern_sets = Arc::new(MatchWithPatternSets::Default);
    let origin = Arc::new("test_origin".to_string());
    let test_string = test_string.to_string();

    matcher_sender
        .send(GenericMatcherMessage {
            match_with_pattern_sets,
            metadata_origin: origin,
            lines_chunk: ContiguousLinesChunk::from(DataContainer::UnprocessedBytes(
                SharedBytesSlice::from(test_string),
            )),
            metadata_input_uuid: Arc::new(uuid::Uuid::new_v4()),
        })
        .await
        .unwrap();
    drop(matcher_sender);

    let mut writer_received_values = vec![];
    while let Some(message) = writer_receiver.recv().await {
        writer_received_values.push(message);
    }

    test_utilities::set_snapshot_suffix!("{case_id}");
    insta::assert_ron_snapshot!(writer_received_values, {
        // "." takes all values in one `Content` and sorts through them
        "." => test_utilities::insta_extended_sorted_redaction(),
        // "[]" takes each key one at a time, then sorts the ".match_pattern_schemas"
        "[].match_pattern_schemas" => test_utilities::insta_extended_sorted_redaction(),
        // "[]" takes each key one at a time, then sorts the ".captured_data"
        "[].captured_data" => test_utilities::insta_extended_sorted_redaction(),
    });
}

#[fixture]
fn test_pcre_pattern_matchers(
    #[default(
        vec![(
            "p1", // match pattern moniker
            r#".*us\s(?P<onething>.*)"#, // regex pattern
            hashmap! { //capture groups, along with their datatypes
                "onething".to_string() => CaptureGroupDatatype::String
            }
        )]
    )]
    patterns: Vec<(&str, &str, CaptureGroupNameDatatypeMap)>,
) -> BTreeMap<Arc<String>, PCREPatternMatcher> {
    let mut pcre_pattern_matchers = BTreeMap::new();
    for (name, pattern, capture_group_datatype_map) in patterns {
        pcre_pattern_matchers.insert(
            Arc::new(name.to_string()),
            PCREPatternMatcher::new(pattern, &capture_group_datatype_map).unwrap(),
        );
    }
    pcre_pattern_matchers
}

#[rstest]
#[case::just_after_newline(
    "just_after_newline",
    r#"abcd
efgh"#,
    vec![ // pattern_set_name, pcre_pattern_matchers
        ("test_pattern_set_1", test_pcre_pattern_matchers(
            vec![(
                    "test_pattern_1",
                    r#"^(?P<two>.*)fgh"#,
                    hashmap! {
                        "two".to_string() => CaptureGroupDatatype::String
                    }
            )]
        ))
    ]
)]
#[tokio::test]
async fn specific_pattern_sets_matcher_test(
    #[case] case_id: &str,
    #[case] test_string: &str,
    #[case] pattern_sets: Vec<(&str, BTreeMap<Arc<String>, PCREPatternMatcher>)>,
) {
    use crate::{ContiguousLinesChunk, DataContainer, SharedBytesSlice};

    let (matcher_sender, matcher_receiver) = tokio::sync::mpsc::channel(32);
    let mut matcher = HyperscanPCREMatcher::new(1);
    let (writer_sender, mut writer_receiver) = tokio::sync::mpsc::channel(32);
    let mut writer_map = HashMap::new();
    for (pattern_set_name, pcre_pattern_matchers) in pattern_sets {
        matcher
            .add_pattern_set(
                pattern_set_name.to_string(),
                pcre_pattern_matchers,
                HyperscanDBSerde::Disabled,
                HyperscanDBSerde::Disabled,
            )
            .await
            .unwrap();
        writer_map.insert(pattern_set_name.to_string(), vec![writer_sender.clone()]);
    }
    let default_pattern_sets = matcher
        .patterns()
        .iter()
        .map(|kv| kv.key().clone())
        .collect();
    matcher.set_default_match_with_pattern_sets(default_pattern_sets);
    drop(writer_sender);

    tokio::spawn(async move {
        matcher.match_and_write(matcher_receiver, &writer_map).await;
    });

    let match_with_pattern_sets = Arc::new(MatchWithPatternSets::Default);
    let origin = Arc::new("test_origin".to_string());
    let test_string = test_string.to_string();

    matcher_sender
        .send(GenericMatcherMessage {
            match_with_pattern_sets,
            metadata_origin: origin,
            lines_chunk: ContiguousLinesChunk::from(DataContainer::UnprocessedBytes(
                SharedBytesSlice::from(test_string),
            )),
            metadata_input_uuid: Arc::new(uuid::Uuid::new_v4()),
        })
        .await
        .unwrap();
    drop(matcher_sender);

    let mut writer_received_values = vec![];
    while let Some(message) = writer_receiver.recv().await {
        writer_received_values.push(message);
    }

    test_utilities::set_snapshot_suffix!("{case_id}");
    insta::assert_ron_snapshot!(writer_received_values, {
        // "." takes all values in one `Content` and sorts through them
        "." => test_utilities::insta_extended_sorted_redaction(),
        // "[]" takes each key one at a time, then sorts the ".match_pattern_schemas"
        "[].match_pattern_schemas" => test_utilities::insta_extended_sorted_redaction(),
        // "[]" takes each key one at a time, then sorts the ".captured_data"
        "[].captured_data" => test_utilities::insta_extended_sorted_redaction(),
    });
}
