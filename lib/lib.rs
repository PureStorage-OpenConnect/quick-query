// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Quick Query (QQ) is a high performance, high throughput, and low latency
//! data processor that uses Hyperscan and PCRE for regex matching.
//!
//! This is the library version of QQ, that provides the interfaces for
//! the various components of QQ (inputs, matchers, outputs) to be implemented,
//! and interact with each other in the desired manner.
//!
//! The library also includes all the default plugins for inputs, matchers, outputs:
//! inputs: RegularFiles, Stdin, TCPSocket, UnixSocket
//! matchers: HyperscanPCREMatcher
//! outputs: Faker, SQLite, Serializer
//!
//! References:
//! - [select in tokio (info on cancellation safety)](https://docs.rs/tokio/latest/tokio/macro.select.html)
//!
//! WARNINGS:
//! - make sure you don't use a metrics exporter that clears state at some point (resetting counters, etc.)
//!   refer https://github.com/metrics-rs/metrics/issues/314

pub mod input_transformers;
pub mod inputs;
pub mod matchers;
pub mod outputs;

use owning_ref::ArcRef;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use strum::Display;
use uuid::Uuid;

// TODO: parse int_size, float_size
#[derive(PartialEq, Eq, Debug, Clone, Copy, Display, Serialize, Deserialize)]
pub enum CaptureGroupDatatype {
    String,
    Boolean,
    Integer,
    UnsignedInteger,
    Double,
    /// ISO 8601 style timestamp, like `2023-10-10 13:55:36.123456`  
    /// (see [`outputs::value_parsers::parse_timestamp_iso`])
    TimestampIso,
    /// Syslog (RFC 3164) timestamp, like `May 11 15:17:02`  
    /// (see [`outputs::value_parsers::parse_timestamp_syslog`])
    TimestampSyslog,
    /// Common Log Format timestamp, like `10/Oct/2023:13:55:36 +0000`  
    /// (see [`outputs::value_parsers::parse_timestamp_clf`])
    TimestampClf,
}

/// stores info about a single named capture group in a regex pattern
#[derive(PartialEq, Eq, Debug, Clone, Serialize, Deserialize)]
pub struct CaptureGroup {
    name: String,
    data_type: CaptureGroupDatatype,
}

/// The capture groups of a regex pattern (in a specific order).
///
/// This is equivalent to the schema (column names) of a database table.
pub type MatchPatternCaptureGroups = Vec<CaptureGroup>;

/// The value of a captured group in a regex pattern, when it is
/// matched with some string.  
///
/// We can store the value in any format that is convenient for us.
#[derive(Clone)]
pub enum CapturedGroupValue {
    ArcRefString(ArcRef<'static, dyn AsRef<[u8]> + Send + Sync, str>),
    String(Arc<String>),
    None,
}

impl std::fmt::Debug for CapturedGroupValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // print the string in quotes
            CapturedGroupValue::ArcRefString(s) => f.write_fmt(format_args!("\"{}\"", s.as_ref())),
            // print the string in quotes
            CapturedGroupValue::String(s) => f.write_fmt(format_args!("\"{}\"", s)),
            // print the None without quotes
            CapturedGroupValue::None => f.write_str("None"),
        }
    }
}

impl Serialize for CapturedGroupValue {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            CapturedGroupValue::ArcRefString(s) => serializer.serialize_str(s.as_ref()),
            CapturedGroupValue::String(s) => serializer.serialize_str(s.as_str()),
            CapturedGroupValue::None => serializer.serialize_none(),
        }
    }
}

impl<'de> Deserialize<'de> for CapturedGroupValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Ok(CapturedGroupValue::String(Arc::new(s)))
    }
}

/// The list of captured data from a regex pattern, when it is matched with
/// a string.
///
/// This is equivalent to a single row (ordered list of values) in a database table.
pub type CapturedGroupValues = Vec<CapturedGroupValue>;

/// The moniker of a pattern is a unique identifier determined by the user.
///
/// This is equivalent to the name of a database table.
pub type MatchPatternMoniker = Arc<String>;

/// The generic writer message that is sent from a matcher to a writer.  
/// It can be cheaply cloned.
///
/// NOTE: based on one's requirements, this can be extended to include more fields,
/// or a different type of message can be formed for one's own use case.
///
/// NOTE: this couples inputs, matcher and outputs; see `metadata_origin`.  
/// See the field `metadata_origin` for more info.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GenericWriterMessage {
    /// a map of the moniker of the pattern to the schema of that pattern
    /// (consists of the capture groups of that pattern, including their names and datatypes)
    pub match_pattern_schemas: Arc<HashMap<MatchPatternMoniker, MatchPatternCaptureGroups>>,
    /// the data that has been captured.
    ///
    /// it is a map of the moniker of the pattern to the list of captured data
    /// from each matched string
    ///
    /// When we apply a regex pattern on multiple strings, rather than storing the
    /// captured data from each string along with the pattern moniker or the
    /// corresponding schema ([`MatchPatternCaptureGroups`]), we bunch them together,
    /// and map them to their pattern moniker.
    pub captured_data: Arc<HashMap<MatchPatternMoniker, Vec<CapturedGroupValues>>>,
    /// NOTE: design limitation.
    ///
    /// Our intention is to send the "origin" of data as metadata to
    /// the writers (like sqlite can add it to each table).  
    /// By adding `origin` directly into `GenericMatcherMessage` and
    /// `GenericWriterMessage`, we are indirectly linking all inputs,
    /// HyperscanPCREMatcher and outputs tightly (reducing modularity).
    ///
    /// Currently, there are no other consumers of QQ as a library in a way
    /// that is different from the way the authors use it, so this works for now.  
    /// But, the PROPER way of doing it would be to use `dyn` (trait objects)
    /// here, in the "generic" messages, and for each plugin
    /// (input, matcher, writer) to apply trait constraints on the type of
    /// messages they accept, and call the trait functions to get pass metadata
    /// that they want to pass
    pub metadata_origin: Arc<String>,
}

/// The name of a set of patterns
pub type MatchPatternSetMoniker = String;

/// select the appropriate set of patterns sets to match the input data with
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MatchWithPatternSets {
    /// match with the default pattern sets
    Default,
    /// match with a single pattern set
    Single(MatchPatternSetMoniker),
    /// match with multiple pattern sets
    Multiple(Vec<MatchPatternSetMoniker>),
}

/// A slice of bytes that can be shared by cloning, with the ability to create
/// clones that point to the same underlying bytes, OR a **subset** of the bytes,
/// since this is backed by an `ArcRef`.
pub struct SharedBytesSlice(ArcRef<'static, dyn AsRef<[u8]> + Send + Sync, [u8]>);

impl SharedBytesSlice {
    pub fn from<T: AsRef<[u8]> + Send + Sync + 'static>(bytes: T) -> Self {
        let chunk = ArcRef::new(Arc::new(bytes) as Arc<dyn AsRef<[u8]> + Send + Sync>);
        let chunk: ArcRef<'static, dyn AsRef<[u8]> + Send + Sync, [u8]> = chunk.map(|x| x.as_ref());
        Self(chunk)
    }

    /// gives back references to lines found in the buffer, where lines are determined
    /// by `\n`. The last element in the buffer may not have a `\n` at tsplithe end.
    pub fn lines_ref<'a>(&'a self) -> Vec<&'a [u8]> {
        // let buffer = ;
        // TODO: this should be set via some global const that is easy to change
        // let predicted_line_count = buffer.len() / 150;
        // let mut refs = Vec::with_capacity(predicted_line_count);
        // for line in buffer.split_inclusive(|x| *x == b'\n') {
        //     refs.push(&line[..line.len()]);
        // }
        self.0.as_ref().split_inclusive(|x| *x == b'\n').collect()
    }

    /// same as `lines_ref`, but the lines are shallow clones of the original buffer
    pub fn lines(&self) -> Vec<SharedBytesSlice> {
        let buffer = &self.0;
        // TODO: this should be set via some global const that is easy to change
        let predicted_line_count = buffer.len() / 150;
        let mut lines = Vec::with_capacity(predicted_line_count);
        let mut next_start_pos = 0usize;
        for line in buffer.split_inclusive(|x| *x == b'\n') {
            let line_len = line.len();
            lines.push(SharedBytesSlice(
                buffer
                    .clone()
                    .map(|x| &x[next_start_pos..next_start_pos + line_len]),
            ));
            next_start_pos += line_len;
        }
        lines
    }

    /// creates chunks that are shallow clones of the original buffer, where each chunk
    /// may be slightly larger than the approximate chunk size provided. Lines are
    /// *not* split between 2 chunks
    ///
    /// - this function is O(n), so use it only if you aren't doing another similar
    ///   operation in another area (like doing `ContiguousLinesChunk::from(
    ///   DataContainer::UnprocessedContiguousLines(lines_buffer))` which is also O(n))
    pub fn split_into_chunks_of_lines(
        &self,
        approximate_chunk_size: usize,
    ) -> Vec<SharedBytesSlice> {
        let mut chunks = Vec::with_capacity(self.0.as_ref().len() / approximate_chunk_size + 1);
        let mut current_chunk_len = 0usize;
        let mut current_chunk_start_pos = 0usize;
        let lines_ref = self.lines_ref();
        for (i, line) in lines_ref.iter().enumerate() {
            current_chunk_len += line.len();
            if current_chunk_len >= approximate_chunk_size || i == lines_ref.len() - 1 {
                chunks.push(SharedBytesSlice(self.0.clone().map(|x| {
                    &x[current_chunk_start_pos..current_chunk_start_pos + current_chunk_len]
                })));
                current_chunk_start_pos += current_chunk_len;
                current_chunk_len = 0;
            }
        }
        chunks
    }
}

impl std::ops::Deref for SharedBytesSlice {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

/// A chunk of multiple matcher lines
///
/// - they may or may not end with `\n`
pub struct SingleLinesCollection {
    lines: Vec<SharedBytesSlice>,
    /// this must always be equal to the sum of the lengths of `lines`
    combined_length: usize,
}

impl SingleLinesCollection {
    pub fn new(with_capacity: Option<usize>) -> Self {
        let lines = Vec::with_capacity(with_capacity.unwrap_or(1024));
        let combined_length = 0;
        Self {
            lines,
            combined_length,
        }
    }

    pub fn push_matcher_lines(&mut self, lines: Vec<SharedBytesSlice>) {
        self.combined_length += lines.iter().map(|l| l.as_ref().len()).sum::<usize>();
        self.lines.extend(lines);
    }

    pub fn push_matcher_line(&mut self, line: SharedBytesSlice) {
        let length = line.len();
        self.lines.push(line);
        self.combined_length += length;
    }

    pub fn lines(&self) -> &Vec<SharedBytesSlice> {
        &self.lines
    }

    pub fn combined_length(&self) -> usize {
        self.combined_length
    }

    /// consume and return the lines, lengths, and total length
    pub fn consume(self) -> (Vec<SharedBytesSlice>, usize) {
        (self.lines, self.combined_length)
    }
}

/// A chunk of contiguous matcher lines
///
/// This necessarily copies data from whatever buffers you provide to it, so keep any overhead
/// of copying in mind
///
/// lines are guaranteed to be separated by `\n` and the last line will end with `\n`
/// TODO: warning: check for line length! (like >128KiB.OR don't check here and check elsewhere)
pub struct ContiguousMatcherLinesChunkBuilder {
    lines_buffer: Vec<u8>,
    line_limits: Vec<(usize, usize)>,
    lengths: Vec<usize>,
}

impl ContiguousMatcherLinesChunkBuilder {
    /// creates a new builder with option to reserve space in the `Vec`s used.
    pub fn new(probable_combined_length: Option<usize>, probable_num_lines: Option<usize>) -> Self {
        Self {
            lines_buffer: Vec::with_capacity(probable_combined_length.unwrap_or(128 * 1024)),
            line_limits: Vec::with_capacity(probable_num_lines.unwrap_or(1024)),
            lengths: Vec::with_capacity(probable_num_lines.unwrap_or(1024)),
        }
    }

    /// pushes a chunk of multiple matcher lines
    ///
    /// NOTE: this should be considered heavy on performance, since
    /// it is copying data around
    pub fn push_single_lines_collection(
        &mut self,
        single_lines_collection: SingleLinesCollection,
    ) -> &mut Self {
        self.lines_buffer
            .reserve(single_lines_collection.combined_length);
        self.line_limits
            .reserve(single_lines_collection.lines.len());
        self.lengths.reserve(single_lines_collection.lines.len());
        let mut next_start_pos = self.lines_buffer.len();
        for line in single_lines_collection.lines.iter() {
            let line = line.as_ref();
            let mut line_length = line.len();
            self.lines_buffer.extend_from_slice(line);
            if !line.ends_with(b"\n") {
                self.lines_buffer.push(b'\n');
                line_length += 1;
            }
            self.line_limits
                .push((next_start_pos, next_start_pos + line_length));
            self.lengths.push(line_length);
            next_start_pos += line_length;
        }
        self
    }

    /// This function basically takes any unprocessed buffer, discovers the lines in them
    /// using `\n` as the line separator
    ///
    /// NOTE: this should be considered heavy on performance, since
    /// it is copying data around
    pub fn push_unprocessed_contiguous_lines(
        &mut self,
        chunk_with_multiple_lines: &SharedBytesSlice,
    ) -> &mut Self {
        self.lines_buffer.reserve(chunk_with_multiple_lines.len());
        let mut next_start_pos = self.lines_buffer.len();
        for line in chunk_with_multiple_lines.split_inclusive(|&b| b == b'\n') {
            let mut line_len = line.len();
            self.lines_buffer.extend_from_slice(line);
            if !line.ends_with(b"\n") {
                self.lines_buffer.push(b'\n');
                line_len += 1;
            }
            self.line_limits
                .push((next_start_pos, next_start_pos + line_len));
            self.lengths.push(line_len);
            next_start_pos += line_len;
        }
        self
    }

    /// pushes a single line
    ///
    /// NOTE: this should be considered heavy on performance, since
    /// it is copying data around
    pub fn push_single_line(&mut self, line: &SharedBytesSlice) -> &mut Self {
        let next_start_pos = self.lines_buffer.len();
        let mut line_len = line.len();
        self.lines_buffer.extend_from_slice(line.as_ref());
        if !line.ends_with(b"\n") {
            self.lines_buffer.push(b'\n');
            line_len += 1;
        }
        self.line_limits
            .push((next_start_pos, next_start_pos + line_len));
        self.lengths.push(line_len);
        self
    }

    pub fn build(self) -> ContiguousLinesChunk {
        let lines_buffer =
            ArcRef::new(Arc::new(self.lines_buffer) as Arc<dyn AsRef<[u8]> + Send + Sync>);
        let lines_buffer = SharedBytesSlice(lines_buffer.map(|x| x.as_ref()));
        ContiguousLinesChunk {
            lines_buffer,
            line_limits: self.line_limits,
            lengths: self.lengths,
        }
    }

    /// length of all lines lines combined
    pub fn combined_length(&self) -> usize {
        self.lines_buffer.len()
    }
}

/// A chunk of contiguous matcher lines
///
/// `HyperscanPCREMatcher` effectively consumes data in this format
///
/// - last line may or may not end with `\n`
pub struct ContiguousLinesChunk {
    lines_buffer: SharedBytesSlice,
    line_limits: Vec<(usize, usize)>,
    lengths: Vec<usize>,
}

impl From<DataContainer> for ContiguousLinesChunk {
    /// - `DataContainer::UnprocessedBytes` will be treated the same as `DataContainer::UnprocessedContiguousLines`
    fn from(data: DataContainer) -> Self {
        match data {
            DataContainer::SingleLine(line) => {
                let mut builder =
                    ContiguousMatcherLinesChunkBuilder::new(Some(line.len()), Some(1));
                builder.push_single_line(&line);
                builder.build()
            }
            DataContainer::SingleLinesCollection(multiple_lines) => {
                let mut builder = ContiguousMatcherLinesChunkBuilder::new(
                    Some(multiple_lines.combined_length()),
                    Some(multiple_lines.lines.len()),
                );
                builder.push_single_lines_collection(multiple_lines);
                builder.build()
            }
            DataContainer::UnprocessedContiguousLines(shared_bytes_slice)
            | DataContainer::UnprocessedBytes(shared_bytes_slice) => {
                let mut line_limits = vec![];
                let mut lengths = vec![];
                let mut next_start_pos = 0usize;
                for line in shared_bytes_slice.split_inclusive(|&b| b == b'\n') {
                    let line_len = line.len();
                    line_limits.push((next_start_pos, next_start_pos + line_len));
                    lengths.push(line_len);
                    next_start_pos += line_len;
                }

                Self {
                    lines_buffer: shared_bytes_slice,
                    line_limits,
                    lengths,
                }
            }
            DataContainer::ProcessedContiguousLines(contiguous_lines_chunk) => {
                contiguous_lines_chunk
            }
        }
    }
}

impl ContiguousLinesChunk {
    pub fn lines_ref<'a>(&'a self) -> Vec<&'a [u8]> {
        let buffer = self.lines_buffer.0.as_ref();
        let mut refs = Vec::with_capacity(self.line_count());
        for (start, end) in self.line_limits.iter() {
            refs.push(&buffer[*start..*end]);
        }
        refs
    }

    pub fn line_ref<'a>(&'a self, index: usize) -> &'a [u8] {
        let buffer = self.lines_buffer.0.as_ref();
        &buffer[self.line_limits[index].0..self.line_limits[index].1]
    }

    pub fn lines(&self) -> Vec<SharedBytesSlice> {
        let buffer = &self.lines_buffer.0;
        let mut lines = Vec::with_capacity(self.line_count());
        for (start, end) in self.line_limits.iter() {
            lines.push(SharedBytesSlice(buffer.clone().map(|x| &x[*start..*end])));
        }
        lines
    }

    pub fn line(&self, index: usize) -> SharedBytesSlice {
        let buffer = &self.lines_buffer.0;
        SharedBytesSlice(
            buffer
                .clone()
                .map(|x| &x[self.line_limits[index].0..self.line_limits[index].1]),
        )
    }

    pub fn line_count(&self) -> usize {
        self.line_limits.len()
    }

    pub fn line_limits(&self) -> &Vec<(usize, usize)> {
        &self.line_limits
    }

    pub fn lengths(&self) -> &Vec<usize> {
        &self.lengths
    }

    pub fn lines_buffer(&self) -> &SharedBytesSlice {
        &self.lines_buffer
    }

    pub fn combined_length(&self) -> usize {
        self.lines_buffer.len()
    }

    pub fn split_into_chunks(&self, approximate_chunk_size: usize) -> Vec<Self> {
        let mut chunks = Vec::with_capacity(self.combined_length() / approximate_chunk_size + 1);
        let mut current_chunk_length = 0usize;
        let mut current_chunk_metadata_start_index = 0usize;
        let mut current_chunk_start_offset = 0usize;
        for (i, length) in self.lengths.iter().enumerate() {
            current_chunk_length += length;
            if current_chunk_length >= approximate_chunk_size || i == self.lengths.len() - 1 {
                let current_chunk_end_offset = current_chunk_start_offset + current_chunk_length;
                let shared_bytes_slice = self
                    .lines_buffer
                    .0
                    .clone()
                    .map(|x| &x[current_chunk_start_offset..current_chunk_end_offset]);

                let lengths = self.lengths[current_chunk_metadata_start_index..=i].to_vec();
                let line_limits = self.line_limits[current_chunk_metadata_start_index..=i]
                    .iter()
                    .map(|(x, y)| {
                        (
                            *x - current_chunk_start_offset,
                            *y - current_chunk_start_offset,
                        )
                    })
                    .collect();

                chunks.push(Self {
                    lines_buffer: SharedBytesSlice(shared_bytes_slice),
                    line_limits,
                    lengths,
                });

                current_chunk_start_offset = current_chunk_end_offset;
                current_chunk_length = 0;
                current_chunk_metadata_start_index = i + 1;
            }
        }
        chunks
    }
}

/// The container that carries the data between different entites (input, transformer, matcher)
pub enum DataContainer {
    /// A single line (array of bytes)
    ///
    /// - This may or may not end with `\n`
    /// - `len` function gives you length of line
    SingleLine(SharedBytesSlice),
    /// A collection of `SingleLine`s
    ///
    /// The main intention of this is to easily track the combined length of all the lines
    ///
    /// - you can construct it by appending `SingleLine`s
    /// - `combined_length` gives you the combined length of all the lines
    SingleLinesCollection(SingleLinesCollection),
    /// An array of bytes containing multiple lines
    ///
    /// It is unprocessed, as in it doesn't already have the metadata required by matcher.
    ///
    /// - This may or may not end with `\n`
    /// - `len` function gives you length of line
    UnprocessedContiguousLines(SharedBytesSlice),
    /// An array of bytes containing multiple lines
    ///
    /// - It is usually constructed using `ContiguousMatcherLinesChunkBuilder`, and is optimized to
    ///   record metadata that will be used by the matcher as and when lines are added to it.
    /// - you can also create it from `UnprocessedContiguousLines`
    /// - Lines are guaranteed to be separated by `\n` and the last line will end with `\n`
    ProcessedContiguousLines(ContiguousLinesChunk),
    /// unprocessed bytes (like, chunk of bytes from a file in gz/zstd format),
    /// or simply use it to pass along whatever data you want to
    /// (as long as you know how to work with it)
    UnprocessedBytes(SharedBytesSlice),
}

/// The message that is sent from an input to an input transformer,
/// or from an input transformer to another input transformer
pub struct GenericInputTransformerMessage {
    pub match_with_pattern_sets: Arc<MatchWithPatternSets>,
    /// data is used to carry the data between different entites (input, transformer, matcher)
    pub data: DataContainer,
    /// NOTE: design limitation.
    ///
    /// Our intention is to send the "origin" of data as metadata to
    /// the writers (like sqlite can add it to each table).  
    /// By adding `origin` directly into `GenericMatcherMessage` and
    /// `GenericWriterMessage`, we are indirectly linking all inputs,
    /// HyperscanPCREMatcher and outputs tightly (reducing modularity).
    ///
    /// Currently, there are no other consumers of QQ as a library in a way
    /// that is different from the way the authors use it, so this works for now.  
    /// But, the PROPER way of doing it would be to use `dyn` (trait objects)
    /// here, in the "generic" messages, and for each plugin
    /// (input, matcher, writer) to apply trait constraints on the type of
    /// messages they accept, and call the trait functions to get pass metadata
    /// that they want to pass.  
    pub metadata_origin: Arc<String>,
    pub metadata_input_uuid: Arc<Uuid>,
}

/// The message that is sent from the input to the matcher.
///
/// NOTE: this couples inputs, matcher and outputs; see `metadata_origin`.
/// See the field `metadata_origin` for more info.
pub struct GenericMatcherMessage {
    pub match_with_pattern_sets: Arc<MatchWithPatternSets>,
    /// chunk with lines and corresponding metadata
    pub lines_chunk: ContiguousLinesChunk,
    /// Our intention is to send the "origin" of data as metadata to
    /// the writers (like sqlite can add it to each table).  
    /// By adding `origin` directly into `GenericMatcherMessage` and
    /// `GenericWriterMessage`, we are indirectly linking all inputs,
    /// HyperscanPCREMatcher and outputs tightly (reducing modularity).
    ///
    /// Currently, there are no other consumers of QQ as a library in a way
    /// that is different from the way the authors use it, so this works for now.  
    /// But, the PROPER way of doing it would be to use `dyn` (trait objects)
    /// here, in the "generic" messages, and for each plugin
    /// (input, matcher, writer) to apply trait constraints on the type of
    /// messages they accept, and call the trait functions to get pass metadata
    /// that they want to pass.  
    pub metadata_origin: Arc<String>,
    pub metadata_input_uuid: Arc<Uuid>,
}
