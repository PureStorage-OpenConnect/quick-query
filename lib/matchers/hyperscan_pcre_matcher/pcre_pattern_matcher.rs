// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! module with the implementation of the PCRE pattern matcher

use anyhow::{bail, Result};
use std::collections::HashMap;
use tracing::*;

use crate::{
    CaptureGroup, CaptureGroupDatatype, CapturedGroupValue, CapturedGroupValues,
    MatchPatternCaptureGroups, SharedBytesSlice,
};

/// A map of capture group names to their respective data types
/// for a pattern
pub type CaptureGroupNameDatatypeMap = HashMap<String, CaptureGroupDatatype>;

/// A pattern matcher that uses PCRE to match patterns and
/// capture values from the input data, based on specified
/// capture groups.
#[derive(Clone, Debug)]
pub struct PCREPatternMatcher {
    /// The capture groups present in the regex.
    /// NOTE: THEY ARE IN THE ORDER IN WHICH THEY OCCUR IN THE REGEX
    pub(crate) match_pattern_capture_groups: MatchPatternCaptureGroups,
    pub(crate) pcre_regex: pcre2::bytes::Regex,
}

impl PCREPatternMatcher {
    pub fn new(
        regex_pattern: impl AsRef<str> + std::fmt::Debug + std::fmt::Display,
        capture_groups_data_types_map: &CaptureGroupNameDatatypeMap,
    ) -> Result<Self> {
        let pcre_regex = match pcre2::bytes::RegexBuilder::new()
            .multi_line(true)
            .jit(true)
            .build(regex_pattern.as_ref())
        {
            Ok(pcre_regex) => pcre_regex,
            Err(error) => {
                error!(regex = %regex_pattern, %error, "error building regex with PCRE");
                bail!("error building regex with PCRE: {}", error)
            }
        };

        // we keep track of the capture groups present in capture_groups_data_types_map
        // that were found in the regex. This is to ensure that all the capture groups
        // defined in the regex are present in the user-defined schema (data types map)
        let mut capture_groups_data_types_found = vec![];

        let mut ordered_capture_info_schema = vec![];
        // check if all capture groups captured by the regex are defined
        // in the user-defined schema. If they are not, then they will
        // not be extracted and written to the output. So, warning is issued
        for capture in pcre_regex.capture_names() {
            if let Some(capture) = capture {
                if capture_groups_data_types_map.contains_key(capture) {
                    ordered_capture_info_schema.push(CaptureGroup {
                        name: capture.to_string(),
                        data_type: capture_groups_data_types_map[capture],
                    });
                    capture_groups_data_types_found.push(capture);
                } else {
                    warn!(
                        capture_group = %capture,
                        regex = %regex_pattern,
                        "capture group found in regex is not defined in var_schema. \
                        it will be ignored and not written to output"
                    );
                    // thiserror: data type missing
                }
            }
        }

        for capture_group in capture_groups_data_types_map.keys() {
            if !capture_groups_data_types_found.contains(&capture_group) {
                warn!(
                    capture_group = %capture_group,
                    regex = %regex_pattern,
                    "capture group defined in var_schema is not found in regex. \
                    it will not be extracted and written to output"
                );
                // thiserror: extra data type
            }
        }

        Ok(Self {
            match_pattern_capture_groups: ordered_capture_info_schema,
            pcre_regex,
        })
    }

    /// match a line with the pattern and returns the combined length
    /// of all the captured group values combined
    pub(crate) fn match_line_and_insert_captured_values(
        &self,
        line: SharedBytesSlice,
        captured_group_values: &mut CapturedGroupValues,
    ) -> Result<u64> {
        if let Ok(captures) = self.pcre_regex.captures(line.as_ref()) {
            let captures = if let Some(captures) = captures {
                captures
            } else {
                // let line = std::str::from_utf8(line.as_ref())
                //     .unwrap_or("<error converting line to valid UTF-8 string>");
                // trace!(
                //     regex = %&self.pcre_regex.as_str(), pattern_key = %self.schema.moniker, %line,
                //     "internal error: no captures found in line (contact dev team). \
                //     can happen if regex internally matches newline"
                // );
                bail!("internal error: no captures found in line")
                // TODO: thiserror: no captures found
            };
            let mut captured_len = 0u64;
            captured_group_values.reserve(self.match_pattern_capture_groups.len());
            for capture_group_key in &self.match_pattern_capture_groups {
                if let Some(capture) = captures.name(&capture_group_key.name) {
                    captured_group_values.push(CapturedGroupValue::ArcRefString(
                        line.0.clone().map(|line| unsafe {
                            captured_len += (capture.end() - capture.start()) as u64;
                            std::str::from_utf8_unchecked(
                                &line.as_ref()[capture.start()..capture.end()],
                            )
                        }),
                    ));
                } else {
                    // it is assumed that the name is valid, and it just happens to have
                    // not matched anything, as the name itself is obtained from PCRE
                    // in the `new` function
                    captured_group_values.push(CapturedGroupValue::None);
                }
            }
            Ok(captured_len)
        } else {
            // let line = std::str::from_utf8(line.as_ref())
            //     .unwrap_or("<error converting line to valid UTF-8 string>");
            // error!(
            //     regex = %&self.pcre_regex.as_str(), pattern_key = %self.schema.moniker, %line,
            //     "error running PCRE regex capture on input line",
            // );
            bail!("error running PCRE regex capture on input line")
            // TODO: thiserror: error running PCRE regex capture
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use maplit::hashmap;
    use rstest::*;
    use tracing_test::traced_test;

    #[test]
    fn pattern_build_success() {
        let regex = r#"^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\d \d{2}:\d{2}:\d{2})\s(?P<hostname>[\w.-]+)\s(?P<program>[\w-]+)\[(?P<pid>[0-9]+)\]:\sAccepted (?P<auth_method>\w+) for (?P<user>\S+) from (?P<client_ip>\S+) port (?P<client_port>[0-9]+)"#;

        let capture_groups_data_types_map = hashmap! {
            "user".to_string() => CaptureGroupDatatype::String,
            "client_ip".to_string() => CaptureGroupDatatype::String,
            "client_port".to_string() => CaptureGroupDatatype::String,
            "timestamp".to_string() => CaptureGroupDatatype::TimestampSyslog,
            "hostname".to_string() => CaptureGroupDatatype::String,
            "program".to_string() => CaptureGroupDatatype::String,
            "pid".to_string() => CaptureGroupDatatype::Integer,
            "auth_method".to_string() => CaptureGroupDatatype::String,
        };

        insta::assert_debug_snapshot!(PCREPatternMatcher::new(
            regex,
            &capture_groups_data_types_map
        ));
    }

    #[test]
    fn pattern_fail_to_build() {
        let regex = r#"^(?P<timestam\d{4}-\d{2}-\d{2}\\\\{2}:\d{2}:d{2.\d{6})"#;
        insta::assert_debug_snapshot!(PCREPatternMatcher::new(regex, &HashMap::new()));
    }

    /// some capture groups are missing in capture_groups_data_types_map
    #[test]
    #[traced_test]
    fn capture_groups_missing() {
        let regex = r#"^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\d \d{2}:\d{2}:\d{2})\s(?P<hostname>[\w.-]+)\s(?P<program>[\w-]+)\[(?P<pid>[0-9]+)\]:\sAccepted (?P<auth_method>\w+) for (?P<user>\S+) from (?P<client_ip>\S+) port (?P<client_port>[0-9]+)"#;

        let capture_groups_data_types_map = hashmap! {
            "client_ip".to_string() => CaptureGroupDatatype::String,
            "user".to_string() => CaptureGroupDatatype::String,
        };

        insta::assert_debug_snapshot!(PCREPatternMatcher::new(
            regex,
            &capture_groups_data_types_map
        ));

        logs_assert(|lines| {
            let lines = lines
                .iter()
                .filter_map(|s| {
                    let (_timestamp, s) = s.split_once(' ').unwrap_or(("", s));
                    if s.contains("it will be ignored and not written to output") {
                        Some(s)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            insta::assert_ron_snapshot!(lines, {
                // "." takes all the lines in one `Content` and sorts through them
                "." => test_utilities::insta_extended_sorted_redaction()
            });
            Ok(())
        });
    }

    /// some capture groups are missing in pattern
    #[test]
    #[traced_test]
    fn unknown_capture_groups_present() {
        let regex = r#"^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\d \d{2}:\d{2}:\d{2})\s(?P<hostname>[\w.-]+)\s(?P<program>[\w-]+)\[(?P<pid>[0-9]+)\]:\sAccepted (?P<auth_method>\w+) for (?P<user>\S+) from (?P<client_ip>\S+) port (?P<client_port>[0-9]+)"#;

        let capture_groups_data_types_map = hashmap! {
            "user".to_string() => CaptureGroupDatatype::String,
            "client_ip".to_string() => CaptureGroupDatatype::String,
            "client_port".to_string() => CaptureGroupDatatype::String,
            "timestamp".to_string() => CaptureGroupDatatype::TimestampSyslog,
            "hostname".to_string() => CaptureGroupDatatype::String,
            "program".to_string() => CaptureGroupDatatype::String,
            "pid".to_string() => CaptureGroupDatatype::Integer,
            "auth_method".to_string() => CaptureGroupDatatype::String,

            // missing
            "something".to_string() => CaptureGroupDatatype::Double,
            "byebye".to_string() => CaptureGroupDatatype::Boolean,
        };

        insta::assert_debug_snapshot!(PCREPatternMatcher::new(
            regex,
            &capture_groups_data_types_map
        ));

        logs_assert(|lines| {
            let lines = lines
                .iter()
                .filter_map(|s| {
                    let (_timestamp, s) = s.split_once(' ').unwrap_or(("", s));
                    if s.contains("it will not be extracted and written to output") {
                        Some(s)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            insta::assert_ron_snapshot!(lines, {
                // "." takes all the lines in one `Content` and sorts through them
                "." => test_utilities::insta_extended_sorted_redaction()
            });
            Ok(())
        });
    }

    #[fixture]
    pub fn test_pcre_pattern_matcher() -> PCREPatternMatcher {
        let regex = r#"^(?P<timestamp>[A-Z][a-z]{2} [ 0-9]\d \d{2}:\d{2}:\d{2})\s(?P<hostname>[\w.-]+)\s(?P<program>[\w-]+)\[(?P<pid>[0-9]+)\]:\sAccepted (?P<auth_method>\w+) for (?P<user>\S+) from (?P<client_ip>\S+) port (?P<client_port>[0-9]+)"#;

        let capture_groups_data_types_map = hashmap! {
            "user".to_string() => CaptureGroupDatatype::String,
            "client_ip".to_string() => CaptureGroupDatatype::String,
            "client_port".to_string() => CaptureGroupDatatype::String,
            "timestamp".to_string() => CaptureGroupDatatype::TimestampSyslog,
            "hostname".to_string() => CaptureGroupDatatype::String,
            "program".to_string() => CaptureGroupDatatype::String,
            "pid".to_string() => CaptureGroupDatatype::Integer,
            "auth_method".to_string() => CaptureGroupDatatype::String,
        };

        PCREPatternMatcher::new(regex, &capture_groups_data_types_map).unwrap()
    }

    #[rstest]
    #[case::yes_match("yes_match", "May 11 15:17:02 host-a sshd[10973]: Accepted publickey for alice from 198.51.100.7 port 50022 ssh2")]
    #[case::no_match("no_match", "May 11 15:17:02 sshd[10973]: Accepted publickey for alice from 198.51.100.7 port 50022 ssh2")]
    fn match_line_and_get_captured_values(
        test_pcre_pattern_matcher: PCREPatternMatcher,
        #[case] case_id: &str,
        #[case] line: String,
    ) {
        let mut captured_group_values: CapturedGroupValues = vec![];
        match test_pcre_pattern_matcher.match_line_and_insert_captured_values(
            SharedBytesSlice::from(line),
            &mut captured_group_values,
        ) {
            Ok(bytes_extracted) => {
                test_utilities::set_snapshot_suffix!("{case_id}");
                insta::assert_debug_snapshot!((captured_group_values, bytes_extracted));
            }
            Err(e) => {
                test_utilities::set_snapshot_suffix!("{case_id}");
                insta::assert_debug_snapshot!(e);
            }
        }
    }

    #[fixture]
    pub fn test_pcre_pattern_matcher2() -> PCREPatternMatcher {
        let regex = r#"(?P<v1>a|(?P<v3>z))&&(?P<v2>bc)"#;

        let capture_groups_data_types_map = hashmap! {
            "v1".to_string() => CaptureGroupDatatype::String,
            "v2".to_string() => CaptureGroupDatatype::String,
            "v3".to_string() => CaptureGroupDatatype::String,
        };

        PCREPatternMatcher::new(regex, &capture_groups_data_types_map).unwrap()
    }

    #[rstest]
    #[case::yes_match("yes_match", "a&&bc")]
    fn match_line_and_get_captured_values2(
        test_pcre_pattern_matcher2: PCREPatternMatcher,
        #[case] case_id: &str,
        #[case] line: String,
    ) {
        let mut captured_group_values: CapturedGroupValues = vec![];
        match test_pcre_pattern_matcher2.match_line_and_insert_captured_values(
            SharedBytesSlice::from(line),
            &mut captured_group_values,
        ) {
            Ok(bytes_extracted) => {
                test_utilities::set_snapshot_suffix!("{case_id}");
                insta::assert_debug_snapshot!((captured_group_values, bytes_extracted));
            }
            Err(e) => {
                test_utilities::set_snapshot_suffix!("{case_id}");
                insta::assert_debug_snapshot!(e);
            }
        }
    }
}
