// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Parsers for stuff like:
//! - timestamp [`CaptureGroupDatatype`](crate::CaptureGroupDatatype)s

use chrono::{DateTime, Datelike as _, NaiveDateTime, ParseResult, Utc};
use std::borrow::Cow;

/// Parse an ISO 8601 like timestamp (`%Y-%m-%d %H:%M:%S%.f`) into UTC
///
/// - `T` is also accepted as the date/time separator, and `,` as the fractional seconds
///   separator (Java based loggers use these)
/// - an optional `Z` or numeric UTC offset (`+0100`, `+01:00`, `+01`) is applied if present,
///   else we assume the time is in UTC
pub fn parse_timestamp_iso(s: &str) -> ParseResult<DateTime<Utc>> {
    // we only allocate if the timestamp is not already in the default format
    let s = if s.get(10..11) == Some("T") || s.contains(',') {
        Cow::Owned(s.replacen('T', " ", 1).replace(',', "."))
    } else {
        Cow::Borrowed(s)
    };
    let s = s.strip_suffix('Z').unwrap_or(&s);
    match NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f") {
        Ok(time) => Ok(time.and_utc()),
        Err(_) => DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f%#z")
            .map(|time| time.with_timezone(&Utc)),
    }
}

/// Parse a syslog (RFC 3164) timestamp (`%b %e %H:%M:%S%.f`) into UTC
///
/// WARNINGS:
/// - the year is not part of a syslog timestamp, so we assume the current year (UTC).
///   so `Feb 29` fails to parse in non-leap years, and lines from December parsed in
///   January get a date in the future
/// - the time is assumed to be in UTC
pub fn parse_timestamp_syslog(s: &str) -> ParseResult<DateTime<Utc>> {
    let s = format!("{} {}", Utc::now().year(), s);
    NaiveDateTime::parse_from_str(&s, "%Y %b %e %H:%M:%S%.f").map(|time| time.and_utc())
}

/// Parse a Common Log Format timestamp (`%d/%b/%Y:%H:%M:%S %z`) into UTC
///
/// this is the format used by Apache httpd and nginx access logs
pub fn parse_timestamp_clf(s: &str) -> ParseResult<DateTime<Utc>> {
    DateTime::parse_from_str(s, "%d/%b/%Y:%H:%M:%S %z").map(|time| time.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::SecondsFormat;
    use rstest::*;

    fn to_rfc3339(parsed: ParseResult<DateTime<Utc>>) -> Option<String> {
        parsed
            .ok()
            .map(|time| time.to_rfc3339_opts(SecondsFormat::AutoSi, true))
    }

    #[rstest]
    #[case::space_micros("2023-10-10 13:55:36.123456", Some("2023-10-10T13:55:36.123456Z"))]
    #[case::no_fraction("2023-10-10 13:55:36", Some("2023-10-10T13:55:36Z"))]
    #[case::t_comma_millis("2023-10-10T13:55:36,123", Some("2023-10-10T13:55:36.123Z"))]
    #[case::zulu("2023-10-10T13:55:36.5Z", Some("2023-10-10T13:55:36.500Z"))]
    #[case::offset("2023-10-10T15:55:36+02:00", Some("2023-10-10T13:55:36Z"))]
    #[case::invalid("10/Oct/2023:13:55:36 +0000", None)]
    fn timestamp_iso(#[case] s: &str, #[case] expected: Option<&str>) {
        assert_eq!(to_rfc3339(parse_timestamp_iso(s)).as_deref(), expected);
    }

    #[rstest]
    #[case::two_digit_day("May 11 15:17:02", Some("05-11T15:17:02Z"))]
    #[case::space_padded_day("May  1 15:17:02", Some("05-01T15:17:02Z"))]
    #[case::invalid("2023-10-10 13:55:36", None)]
    fn timestamp_syslog(#[case] s: &str, #[case] expected: Option<&str>) {
        // the year is not part of a syslog timestamp, so the current year is assumed
        let expected = expected.map(|time| format!("{}-{time}", Utc::now().year()));
        assert_eq!(to_rfc3339(parse_timestamp_syslog(s)), expected);
    }

    #[rstest]
    #[case::utc("10/Oct/2023:13:55:36 +0000", Some("2023-10-10T13:55:36Z"))]
    #[case::offset("10/Oct/2023:13:55:36 -0700", Some("2023-10-10T20:55:36Z"))]
    #[case::invalid("May 11 15:17:02", None)]
    fn timestamp_clf(#[case] s: &str, #[case] expected: Option<&str>) {
        assert_eq!(to_rfc3339(parse_timestamp_clf(s)).as_deref(), expected);
    }
}
