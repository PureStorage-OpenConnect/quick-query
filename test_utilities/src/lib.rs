// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

use insta::{
    dynamic_redaction,
    internals::{Content, ContentPath, Redaction},
};

/// this macro can help customize the snapshot suffix for `insta::assert*`s.
///
/// # Usage
///
/// Arguments to the macro are provided in the same order as in `format!`
/// ```
/// set_snapshot_suffix!("{}-{}", a, b);
/// ```
#[macro_export]
macro_rules! set_snapshot_suffix {
    ($($expr:expr),*) => {
        let mut settings = insta::Settings::clone_current();
        settings.set_snapshot_suffix(format!($($expr,)*));
        let _guard = settings.bind_to_scope();
    }
}

/// this function adds a `timestamp` filter to `insta::Settings`
pub fn add_timestamp_filter(settings: &mut insta::Settings) {
    settings.add_filter(
        r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{6}Z",
        "[TIMESTAMP]",
    );
}

/// Create a redaction that sorts the content.  
/// It is the extended (fixed) version of [`insta::sorted_redaction`]
///
pub fn insta_extended_sorted_redaction() -> Redaction {
    fn sort(mut value: Content, _path: ContentPath) -> Content {
        match value.resolve_inner_mut() {
            Content::Seq(ref mut val)
            | Content::Tuple(ref mut val)
            | Content::TupleVariant(_, _, _, ref mut val)
            | Content::TupleStruct(_, ref mut val) => {
                val.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            }
            Content::Map(ref mut val) => {
                val.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            }
            Content::Struct(_, ref mut fields)
            | Content::StructVariant(_, _, _, ref mut fields) => {
                fields.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            }
            _ => {}
        }
        value
    }
    dynamic_redaction(sort)
}

/// Create a redaction that prints the content using `{:?}`
/// and then returns the value unchanged
///
/// This is just a test function for you to figure out what the content is,
/// when you're confused.
pub fn insta_print_redaction_content_value() -> Redaction {
    fn get_value(value: Content, _path: ContentPath) -> Content {
        println!("{:?}", value);
        value
    }
    dynamic_redaction(get_value)
}
