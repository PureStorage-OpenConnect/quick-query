// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! This module contains the structs that are used to serialize and deserialize
//! various MessagePack messages that are sent by our specific FluentBit configs.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// This is a struct that is used to work with the `Ext` type in MessagePack
/// NOTE: renaming the container to [`rmp_serde::MSGPACK_EXT_STRUCT_NAME`] is a hack
/// recommended by the `rmp-serde` crate to deserialize MessagePack Extension types.
#[derive(Deserialize, Serialize, Debug)]
#[serde(rename = "_ExtStruct")]
// WARN: as far as I can tell, the serde deserialize and serialize derive macros
// always maintain the order of fields in the structs as defined in the source code
// since they are macros and work before compilation occurs.
// IF there is reordering, then there will be a problem with the deserialization
// as messagepack, at least the "mode" that fluent-bit uses, is not self-describing
// and the order of fields is important.
pub struct MessagePackExt((i8, serde_bytes::ByteBuf));

/// The metadata that is attached to the FluentBit message
#[derive(Deserialize, Serialize, Debug)]
// WARN: as far as I can tell, the serde deserialize and serialize derive macros
// always maintain the order of fields in the structs as defined in the source code
// since they are macros and work before compilation occurs.
// IF there is reordering, then there will be a problem with the deserialization
// as messagepack, at least the "mode" that fluent-bit uses, is not self-describing
// and the order of fields is important.
pub struct FLBEventMetadata {
    /// The timestamp of the event.  
    /// NOTE: we currently don't use this field, so we are not deserializing it
    timestamp: MessagePackExt,
    some_other_map: HashMap<String, String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct FLBEventDataWithOptionalTag {
    pub tag: Option<String>,
    pub log: String,
}

/// The FluentBit message format that is specifically used by QQ  
/// The general format is as specified in [fluent-bit documentation],
/// though it seems to be missing a [`Map`][FLBEventMetadata] field
/// (`some_other_field`).
///
/// [fluent-bit documentation]: https://github.com/fluent/fluent-bit-docs/blob/master/development/msgpack-format.md
#[derive(Deserialize, Serialize, Debug)]
// WARN: as far as I can tell, the serde deserialize and serialize derive macros
// always maintain the order of fields in the structs as defined in the source code
// since they are macros and work before compilation occurs.
// IF there is reordering, then there will be a problem with the deserialization
// as messagepack, at least the "mode" that fluent-bit uses, is not self-describing
// and the order of fields is important.
pub struct FLBEventMessageWithOptionalTag {
    pub metadata: FLBEventMetadata,
    pub data: FLBEventDataWithOptionalTag,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct FLBEventDataWithoutTag {
    pub log: String,
}

/// The FluentBit message format that is specifically used by QQ  
/// The general format is as specified in [fluent-bit documentation],
/// though it seems to be missing a [`Map`][FLBEventMetadata] field
/// (`some_other_field`).
///
/// [fluent-bit documentation]: https://github.com/fluent/fluent-bit-docs/blob/master/development/msgpack-format.md
#[derive(Deserialize, Serialize, Debug)]
// WARN: as far as I can tell, the serde deserialize and serialize derive macros
// always maintain the order of fields in the structs as defined in the source code
// since they are macros and work before compilation occurs.
// IF there is reordering, then there will be a problem with the deserialization
// as messagepack, at least the "mode" that fluent-bit uses, is not self-describing
// and the order of fields is important.
pub struct FLBEventMessageWithoutTag {
    pub metadata: FLBEventMetadata,
    pub data: FLBEventDataWithoutTag,
}
