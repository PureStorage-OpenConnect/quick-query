// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! macros for quick query

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{parse_macro_input, DeriveInput};

/// This macro is used to implement the `CapturedValueWriter` trait
///
/// # Example
///
/// ```rs
/// use quick_query_macros::protobuf_generator;
///
/// #[derive(CapturedValueWriter)]
/// struct TableAbcd;
/// ```
#[proc_macro_derive(CapturedValueWriter, attributes(captured_value_datatype))]
pub fn captured_value_writer(input: TokenStream) -> TokenStream {
    // Parse the input tokens into a syntax tree
    let input = parse_macro_input!(input as DeriveInput);
    let struct_datatype = input.ident;
    let struct_fields = match &input.data {
        syn::Data::Struct(s) => s.fields.iter(),
        _ => panic!("Error: you can only derive CapturedValueWriter on a struct with fields"),
    };

    let mut match_arms = struct_fields.map(|field| {
        let field_name = field.ident.as_ref().unwrap();
        let field_name_string = field_name.to_string();
        let captured_value_datatype_attribute = field.attrs.iter().find_map(|attr| {
            if attr.path().is_ident("captured_value_datatype") {
                Some(attr)
            } else {
                None
            }
        }).expect("Error: expected `captured_value_datatype` helper attribute on field");
        let captured_value_parse_function = match &captured_value_datatype_attribute.meta {
            syn::Meta::Path(_) => panic!("Error: expected form `captured_value_datatype = \"TimestampIso\"`"),
            syn::Meta::List(_) => panic!("Error: expected form `captured_value_datatype = \"TimestampIso\"`"),
            syn::Meta::NameValue(meta_name_value) => {
                match &meta_name_value.value {
                    syn::Expr::Lit(expr_lit) => {
                        match &expr_lit.lit {
                            // TODO: should this be converted into a hashtable lookup?
                            syn::Lit::Str(lit_str) => match lit_str.value().as_str() {
                                "TimestampIso" => format_ident!("parse_as_timestamp_iso"),
                                "TimestampSyslog" => format_ident!("parse_as_timestamp_syslog"),
                                "TimestampClf" => format_ident!("parse_as_timestamp_clf"),
                                "String" => format_ident!("parse_as_string"),
                                "Boolean" => format_ident!("parse_as_bool"),
                                // names are the `Display` of build.rs' `CaptureGroupDatatype` (not the library's)
                                "Int" => format_ident!("parse_as_i64"),
                                "Uint" => format_ident!("parse_as_u64"),
                                "Double" => format_ident!("parse_as_f64"),
                                _other => panic!("Error: {} is an invalid captured_value_datatype", _other),
                            },
                            _ => panic!("Error: expected value for `captured_value_datatype` to be a string literal"),
                        }
                    }
                    _ => panic!("Error: expected value for `captured_value_datatype` to be a string literal"),
                }
            }
        };
        quote! {
            #field_name_string => self.#field_name = #captured_value_parse_function (capture_group_values)
        }
    }).collect::<Vec<_>>();
    match_arms.push(quote! {
        _ => {}
    });

    // Build the output, possibly using quasi-quotation
    let expanded = quote! {
        impl crate::outputs::static_protofaker::CapturedValueWriter for #struct_datatype {
            fn write_captured_values(&mut self, captured_values: ::std::iter::Zip<::std::slice::Iter<crate::CapturedGroupValue>, ::std::slice::Iter<crate::CaptureGroup>>,) {
                use ::tracing::*;
                use crate::CapturedGroupValue;

                fn get_str(capture_group_values: &CapturedGroupValue) -> ::core::option::Option<&str> {
                    match capture_group_values {
                        CapturedGroupValue::String(s) => Some(s.as_ref()),
                        CapturedGroupValue::ArcRefString(s) => Some(s.as_ref()),
                        CapturedGroupValue::None => None,
                    }
                }

                fn to_protobuf_timestamp(
                    s: &str,
                    parsed: ::chrono::ParseResult<::chrono::DateTime<::chrono::Utc>>,
                ) -> ::core::option::Option<prost_types::Timestamp> {
                    match parsed {
                        Ok(utc) => Some(prost_types::Timestamp {
                            seconds: utc.timestamp(),
                            nanos: utc.timestamp_subsec_nanos() as i32,
                        }),
                        Err(error) => {
                            error!(value = %s, %error, "error parsing captured value as timestamp");
                            None
                        }
                    }
                }

                #[allow(dead_code)]
                fn parse_as_timestamp_iso(
                    capture_group_values: &CapturedGroupValue,
                ) -> ::core::option::Option<prost_types::Timestamp> {
                    let s = get_str(capture_group_values)?;
                    to_protobuf_timestamp(s, crate::outputs::value_parsers::parse_timestamp_iso(s))
                }

                #[allow(dead_code)]
                fn parse_as_timestamp_syslog(
                    capture_group_values: &CapturedGroupValue,
                ) -> ::core::option::Option<prost_types::Timestamp> {
                    let s = get_str(capture_group_values)?;
                    to_protobuf_timestamp(s, crate::outputs::value_parsers::parse_timestamp_syslog(s))
                }

                #[allow(dead_code)]
                fn parse_as_timestamp_clf(
                    capture_group_values: &CapturedGroupValue,
                ) -> ::core::option::Option<prost_types::Timestamp> {
                    let s = get_str(capture_group_values)?;
                    to_protobuf_timestamp(s, crate::outputs::value_parsers::parse_timestamp_clf(s))
                }

                #[allow(dead_code)]
                fn parse_as_bool(capture_group_values: &CapturedGroupValue) -> bool {
                    match get_str(capture_group_values) {
                        Some(s) if s.eq_ignore_ascii_case("true") || s == "1" => true,
                        Some(s) if s.eq_ignore_ascii_case("false") || s == "0" => false,
                        Some(s) => {
                            error!(value = %s, "error parsing captured value as bool");
                            false
                        }
                        None => false,
                    }
                }

                #[allow(dead_code)]
                fn parse_as_i64(capture_group_values: &CapturedGroupValue) -> i64 {
                    let Some(s) = get_str(capture_group_values) else {
                        return 0;
                    };
                    // same as the DynamicProtoFaker, we support hex, octal and binary numbers
                    let parsed = if s.starts_with("0x") || s.starts_with("0X") {
                        i64::from_str_radix(&s[2..], 16)
                    } else if s.starts_with("0o") || s.starts_with("0O") {
                        i64::from_str_radix(&s[2..], 8)
                    } else if s.starts_with("0b") || s.starts_with("0B") {
                        i64::from_str_radix(&s[2..], 2)
                    } else {
                        s.parse::<i64>()
                    };
                    parsed.unwrap_or_else(|error| {
                        error!(value = %s, %error, "error parsing captured value as i64");
                        0
                    })
                }

                #[allow(dead_code)]
                fn parse_as_u64(capture_group_values: &CapturedGroupValue) -> u64 {
                    let Some(s) = get_str(capture_group_values) else {
                        return 0;
                    };
                    // same as the DynamicProtoFaker, we support hex, octal and binary numbers
                    let parsed = if s.starts_with("0x") || s.starts_with("0X") {
                        u64::from_str_radix(&s[2..], 16)
                    } else if s.starts_with("0o") || s.starts_with("0O") {
                        u64::from_str_radix(&s[2..], 8)
                    } else if s.starts_with("0b") || s.starts_with("0B") {
                        u64::from_str_radix(&s[2..], 2)
                    } else {
                        s.parse::<u64>()
                    };
                    parsed.unwrap_or_else(|error| {
                        error!(value = %s, %error, "error parsing captured value as u64");
                        0
                    })
                }

                #[allow(dead_code)]
                fn parse_as_f64(capture_group_values: &CapturedGroupValue) -> f64 {
                    let s = get_str(capture_group_values).unwrap_or("0");
                    s.parse::<f64>().unwrap_or_else(|error| {
                        error!(value = %s, %error, "error parsing captured value as f64");
                        0.0
                    })
                }

                #[allow(dead_code)]
                fn parse_as_string(capture_group_values: &CapturedGroupValue) -> ::std::string::String {
                    get_str(capture_group_values).unwrap_or_default().to_string()
                }

                for (capture_group_values, capture_group) in captured_values {
                    match capture_group.name.as_str() {
                        # ( # match_arms ),*
                    }
                }
                // let s = stringify!(# ( # match_arms ),*);
            }
        }
    };

    // Hand the output tokens back to the compiler
    TokenStream::from(expanded)
}

/// This macro is used to generate protobuf code
///
/// # Example
///
/// ```rs
/// #[quick_query_macros::StaticProtobufGenerator(key = "table_abcd")]
/// struct TableAbcd;
/// ```
#[proc_macro_attribute]
pub fn static_protobuf_generator(attr: TokenStream, item: TokenStream) -> TokenStream {
    // Parse the input tokens into a syntax tree
    let input = parse_macro_input!(item as syn::ItemStruct);
    let attr = parse_macro_input!(attr as syn::MetaNameValue);
    let struct_name = &input.ident;
    let message_key = if attr.path.is_ident("key") {
        match &attr.value {
                syn::Expr::Lit(expr_lit) => {
                    match &expr_lit.lit {
                        syn::Lit::Str(lit_str) => lit_str.value(),
                        _ => panic!("Error: expected value for `key` attribute on `StaticProtobufGenerator` to be of form `key = \"table_abcd\"`"),
                    }
                }
                _ => panic!("Error: expected value for `key` attribute on `StaticProtobufGenerator` to be of form `StaticProtobufGenerator(key = \"table_abcd\")`"),
            }
    } else {
        panic!("Error: expected `key` attribute on `StaticProtobufGenerator`, like `key = \"table_abcd\"`")
    };
    let generate_func_name = format_ident!("generate_protobuf_message_for_{}", message_key);

    // WARN: this might be flakey code, as defining this function can cause issue
    // if someone else tries to define function with same name
    let expanded = quote! {
        #input

        pub fn #generate_func_name (
            captured_values: ::std::iter::Zip<::std::slice::Iter<crate::CapturedGroupValue>, ::std::slice::Iter<crate::CaptureGroup>>,
        ) -> Vec<u8> {
            use crate::outputs::static_protofaker::CapturedValueWriter;
            use ::prost::Message as _;

            let mut protobuf_static_message = <#struct_name>::default();
            protobuf_static_message.write_captured_values(captured_values);
            protobuf_static_message.encode_to_vec()
        }
    };

    // Hand the output tokens back to the compiler
    TokenStream::from(expanded)
}
