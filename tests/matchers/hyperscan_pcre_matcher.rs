// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Hyperscan PCRE matcher tests

use std::{collections::BTreeMap, sync::Arc};

use maplit::hashmap;
use quick_query::{
    matchers::{HyperscanDBSerde, HyperscanPCREMatcher, PCREPatternMatcher},
    CaptureGroupDatatype, ContiguousLinesChunk, DataContainer, GenericMatcherMessage,
    MatchWithPatternSets, SharedBytesSlice,
};

#[tokio::test]
async fn overall_sample_matcher_test() {
    let (matcher_sender, matcher_receiver) = tokio::sync::mpsc::channel(32);
    let mut matcher = HyperscanPCREMatcher::new(1);
    let mut pcre_pattern_matchers_1 = BTreeMap::new();
    pcre_pattern_matchers_1.insert(
        Arc::new("p1".to_string()),
        PCREPatternMatcher::new(
            r#".*us\s(?P<onething>.*)"#,
            &hashmap! {
                "onething".to_string() => CaptureGroupDatatype::String,
            },
        )
        .unwrap(),
    );
    pcre_pattern_matchers_1.insert(
        Arc::new("p2".to_string()),
        PCREPatternMatcher::new(
            r#"^(?P<twothing>.*)am.*$"#,
            &hashmap! {
                "twothing".to_string() => CaptureGroupDatatype::String,
            },
        )
        .unwrap(),
    );
    matcher
        .add_pattern_set(
            "test11".to_string(),
            pcre_pattern_matchers_1,
            HyperscanDBSerde::Disabled,
            HyperscanDBSerde::Disabled,
        )
        .await
        .unwrap();

    let mut pcre_pattern_matchers_2 = BTreeMap::new();
    pcre_pattern_matchers_2.insert(
        Arc::new("pat1".to_string()),
        PCREPatternMatcher::new(
            r#".*lus(?P<nothing>.*)or.*"#,
            &hashmap! {
                "nothing".to_string() => CaptureGroupDatatype::String,
            },
        )
        .unwrap(),
    );
    matcher
        .add_pattern_set(
            "test12".to_string(),
            pcre_pattern_matchers_2,
            HyperscanDBSerde::Disabled,
            HyperscanDBSerde::Disabled,
        )
        .await
        .unwrap();

    let default_pattern_sets = matcher
        .patterns()
        .iter()
        .map(|kv| kv.key().clone())
        .collect();
    matcher.set_default_match_with_pattern_sets(default_pattern_sets);

    let (writer1_sender, mut writer1_receiver) = tokio::sync::mpsc::channel(32);
    let (writer2_sender, mut writer2_receiver) = tokio::sync::mpsc::channel(32);

    tokio::spawn(async move {
        matcher
            .match_and_write(
                matcher_receiver,
                &hashmap! {
                    "test11".to_string() => vec![writer1_sender],
                    "test12".to_string() => vec![writer2_sender]
                },
            )
            .await;
    });

    let match_with_pattern_sets = Arc::new(MatchWithPatternSets::Default);
    let origin = Arc::new("test_origin".to_string());
    let test_string = r#"
Lorem ipsum dolor sit amet, consectetur adipiscing elit.
In dignissim felis vel quam lacinia faucibus.
Nunc sed ante in metus pretium laoreet quis et dolor.
Aenean non augue facilisis, aliquam sem ut, maximus velit.
Mauris id nisl id eros bibendum ornare.
Etiam luctus tellus eu tellus auctor, non mattis lectus porttitor.
Nullam sed arcu efficitur tellus tempor mollis nec vitae magna.
Sed sed nisl ut ex tincidunt facilisis.
Etiam congue enim nec tellus mollis, quis porttitor nisi iaculis."#;

    matcher_sender
        .send(GenericMatcherMessage {
            match_with_pattern_sets,
            metadata_origin: origin,
            lines_chunk: ContiguousLinesChunk::from(DataContainer::UnprocessedBytes(
                SharedBytesSlice::from(test_string.as_bytes()),
            )),
            metadata_input_uuid: Arc::new(uuid::Uuid::new_v4()),
        })
        .await
        .unwrap();
    drop(matcher_sender);

    let mut writer_received_values = vec![];
    loop {
        if let Some(message) = writer1_receiver.recv().await {
            writer_received_values.push(message);
        } else if let Some(message) = writer2_receiver.recv().await {
            writer_received_values.push(message);
        } else {
            break;
        }
    }

    insta::assert_ron_snapshot!(writer_received_values, {
        // "." takes all values in one `Content` and sorts through them
        "." => test_utilities::insta_extended_sorted_redaction(),
        // "[]" takes each key one at a time, then sorts the ".match_pattern_schemas"
        "[].match_pattern_schemas" => test_utilities::insta_extended_sorted_redaction(),
        // "[]" takes each key one at a time, then sorts the ".captured_data"
        "[].captured_data" => test_utilities::insta_extended_sorted_redaction(),
    });
}
