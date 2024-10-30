// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements the the PlainTextChunker, which chunks the input

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use bytes::BytesMut;
use tokio::sync::mpsc;
use tracing::*;

use crate::{
    ContiguousMatcherLinesChunkBuilder, DataContainer, GenericInputTransformerMessage,
    MatchWithPatternSets, SharedBytesSlice,
};

const MIN_CHUNK_SIZE: usize = 64 * 1024; // 64KB
const AVG_CHUNK_SIZE: usize = 128 * 1024; // 128KB
const FEEDER_FLUSH_INTERVAL_SECS: u64 = 15;

type LineLength = usize;
// type BlockSize = usize;

// /// An error occurred while encoding or decoding a line.
// /// NOTE: Some errors are recoverable
// #[derive(thiserror::Error, Debug)]
// pub enum LinesBlockCodecError {
//     /// The maximum line length was exceeded. (line length, max length).
//     /// NOTE: This error is recoverable. The line exceeding the limit is discarded.
//     /// NOTE: The next value from FramedRead will be None,
//     /// and then normal operation will resume.
//     #[error("line length ({0}) exceeded block size ({1})")]
//     LineLengthExceededBlockSize(LineLength, BlockSize),
//     /// An IO error occurred.
//     #[error(transparent)]
//     Io(#[from] std::io::Error),
// }

enum PlaintextChunkerInputTransformerState {
    Normal,
    /// In DiscardIncomingLine state, the entire `internal_buffer` is to be discarded
    DiscardingIncomingLine(LineLength),
}

impl PlaintextChunkerInputTransformerState {
    fn is_discarding(&self) -> bool {
        matches!(
            self,
            PlaintextChunkerInputTransformerState::DiscardingIncomingLine(_)
        )
    }
}

/// TODO: finish comment
///
/// This transformer gets data that may have lines split over multiple
/// messages, buffers them, and sends them as `DataContainer::`  
/// Buffers of lines may be transmitted out-of-order.
///
/// The functionality of this transformer hasn't been integrated into
/// `BufferedInputInputTransformer`, as this transformer has to be applicable
/// to a specific stream of data(for in order consumption).
///
/// `DataContainer::UnprocessedBytes` is treated as if potentially containing
/// lines split over multiple messages.
///
/// Internally, we maintain 2 "buffers". A `chunk_builder` and an `internal_buffer`.
///
/// TODO: for now we'll use `max_chunk_size` as the limit for line length
/// TODO: reduce duplication of code in the `impl`
pub struct PlaintextChunkerInputTransformer {
    stream_source: mpsc::Receiver<GenericInputTransformerMessage>,
    stream_sink: mpsc::Sender<GenericInputTransformerMessage>,
    avg_chunk_size: usize,
    min_chunk_size: usize,
    feeder_flush_interval_secs: u64,
    state: PlaintextChunkerInputTransformerState,
}

impl PlaintextChunkerInputTransformer {
    /// Create a new instance of the BufferedInputInputTransformer
    pub fn new(
        stream_source: mpsc::Receiver<GenericInputTransformerMessage>,
        stream_sink: mpsc::Sender<GenericInputTransformerMessage>,
        // max_chunk_size: usize,
        // feeder_flush_interval_secs: u64,
    ) -> Self {
        Self {
            stream_source,
            stream_sink,
            avg_chunk_size: AVG_CHUNK_SIZE,
            min_chunk_size: MIN_CHUNK_SIZE,
            feeder_flush_interval_secs: FEEDER_FLUSH_INTERVAL_SECS,
            state: PlaintextChunkerInputTransformerState::Normal,
        }
    }

    /// Start the transformer
    pub async fn run_transformer(&mut self) {
        info!("receiving input data and transforming...");

        // TODO: this may be optimized further, since we don't expect following to change, so we reuse
        let match_with_pattern_sets_val: OnceLock<Arc<MatchWithPatternSets>> = OnceLock::new();
        let metadata_origin_val: OnceLock<Arc<String>> = OnceLock::new();
        let metadata_input_uuid_val: OnceLock<Arc<uuid::Uuid>> = OnceLock::new();

        let mut feeder_flush_interval =
            tokio::time::interval(Duration::from_secs(self.feeder_flush_interval_secs));

        let mut chunk_builder = Box::new(ContiguousMatcherLinesChunkBuilder::new(
            Some(self.avg_chunk_size),
            None,
        ));
        // TODO: see if we need to manually reserve for intern_buffer in various places,to keep perf up
        let mut internal_buffer = BytesMut::with_capacity(self.avg_chunk_size);
        let mut internal_buffer_contains_partial_line = false;

        let mut total_length_received = 0usize;
        let mut total_length_sent = 0usize;
        loop {
            tokio::select! {
                biased;
                // WARN: not the best logic, as the tick in not tracked per match_with_pattern_sets,
                // so we might end up clearing chunks unnessessarily
                _ = feeder_flush_interval.tick() => {
                    if !self.state.is_discarding() && internal_buffer.len() > 0 {
                        if let Some(pos) = internal_buffer.iter().rposition(|&c| c == b'\n') {
                            let chunk = internal_buffer.split_to(pos + 1).freeze();
                            total_length_sent += chunk.len() as usize;
                            let data = DataContainer::UnprocessedContiguousLines(SharedBytesSlice::from(chunk));
                            self.stream_sink.send(GenericInputTransformerMessage {
                                match_with_pattern_sets: match_with_pattern_sets_val.get().unwrap().clone(),
                                data,
                                metadata_origin: metadata_origin_val.get().unwrap().clone(),
                                metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                            }).await.unwrap(); //TODO:  handle error scenario
                        }
                    }
                    if chunk_builder.combined_length() > 0 {
                        let new_chunk_builder = ContiguousMatcherLinesChunkBuilder::new(
                            Some(self.avg_chunk_size),
                            None,
                        );
                        let chunk_builder = std::mem::replace(&mut *chunk_builder, new_chunk_builder);
                        let data = chunk_builder.build();
                        total_length_sent += data.combined_length();
                        self.stream_sink.send(GenericInputTransformerMessage {
                            // `match_with_pattern_sets_val` should not be null, as `chunk` only gets created
                            // after `match_with_pattern_sets_val` is set
                            match_with_pattern_sets: match_with_pattern_sets_val.get().unwrap().clone(),
                            data: DataContainer::ProcessedContiguousLines(data),
                            // `metadata_origin_val` should not be null, as `chunk` only gets created
                            // after `metadata_origin_val` is set
                            metadata_origin: metadata_origin_val.get().unwrap().clone(),
                            metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                        }).await.unwrap(); //TODO:  handle error scenario
                    }
                }
                // message_receiver.recv is cancel-safe
                message = self.stream_source.recv() => {
                    match message {
                        Some(GenericInputTransformerMessage {
                            match_with_pattern_sets,
                            data,
                            metadata_origin,
                            metadata_input_uuid,
                        }) => {
                            match_with_pattern_sets_val.get_or_init(|| {
                                match_with_pattern_sets.clone()
                            });
                            metadata_origin_val.get_or_init(|| {
                                metadata_origin.clone()
                            });
                            metadata_input_uuid_val.get_or_init(|| {
                                metadata_input_uuid.clone()
                            });

                            match data {
                                DataContainer::SingleLine(_) => todo!(),
                                DataContainer::SingleLinesCollection(_) => todo!(),
                                DataContainer::ProcessedContiguousLines(_) => todo!(),
                                DataContainer::UnprocessedContiguousLines(_) => todo!(),
                                DataContainer::UnprocessedBytes(mut data_buffer) => {
                                    total_length_received += data_buffer.len() as usize;

                                    if let PlaintextChunkerInputTransformerState::DiscardingIncomingLine(ref mut discarding_len) = self.state {
                                        if let Some(pos) = data_buffer.iter().position(|&c| c == b'\n') {
                                            data_buffer = SharedBytesSlice(data_buffer.0.map(|buf| &buf[pos + 1..]));
                                            *discarding_len += pos + 1;
                                            error!(length = %discarding_len, "discarded line!");
                                            self.state = PlaintextChunkerInputTransformerState::Normal;
                                        } else {
                                            *discarding_len += data_buffer.len();
                                            continue; // try for newline in next message
                                        }
                                    }

                                    if data_buffer.len() < self.min_chunk_size {
                                        internal_buffer.extend_from_slice(&data_buffer);
                                        if !data_buffer.ends_with(b"\n") {
                                            internal_buffer_contains_partial_line = true;
                                        }
                                    } else {

                                        // if we have hugeslice A, which has some traling bytes that belong to a line in hugeslice B,
                                        // when hugeslice B comes in, rather than copying ALL of B into the internal_buffer in which
                                        // we store the last (partial) line from Hugesize A, we'll simply store the rest of the
                                        // partial line (found in B), into the internal_buffer, and trasmit the rest of Hugeslice B
                                        // as it is.
                                        // This will result in out-of-order transmission of lines, which we're okay with.
                                        // This prevents making huge copies again and again

                                        if internal_buffer_contains_partial_line {
                                            if let Some(pos) = data_buffer.iter().position(|&c| c == b'\n') {
                                                internal_buffer.extend_from_slice(&data_buffer[..=pos]);
                                                internal_buffer_contains_partial_line = false;
                                                data_buffer = SharedBytesSlice(data_buffer.0.map(|buf| &buf[pos + 1..]));
                                            } else {
                                                // internal buffer contains partial line
                                                internal_buffer.extend_from_slice(&data_buffer);
                                                data_buffer = SharedBytesSlice(data_buffer.0.map(|buf| &buf[0..0])); // no bytes
                                            }
                                        }
                                        if data_buffer.len() > 0 {
                                            if !data_buffer.ends_with(b"\n") {
                                                if let Some(pos) = data_buffer.iter().rposition(|&c| c == b'\n') {
                                                    internal_buffer.extend_from_slice(&data_buffer[pos + 1..]);
                                                    data_buffer = SharedBytesSlice(data_buffer.0.map(|buf| &buf[..=pos]));
                                                    internal_buffer_contains_partial_line = true;
                                                }
                                            }
                                            self.stream_sink.send(GenericInputTransformerMessage {
                                                match_with_pattern_sets: match_with_pattern_sets.clone(),
                                                data: DataContainer::UnprocessedContiguousLines(data_buffer),
                                                metadata_origin: metadata_origin.clone(),
                                                metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                                            }).await.unwrap(); //TODO:  handle error scenario
                                        }
                                    }
                                },
                            }

                            if internal_buffer.len() >= self.avg_chunk_size {
                                if let Some(pos) = internal_buffer.iter().rposition(|&c| c == b'\n') {
                                    let chunk = internal_buffer.split_to(pos + 1).freeze();
                                    total_length_sent += chunk.len() as usize;
                                    let data = DataContainer::UnprocessedContiguousLines(SharedBytesSlice::from(chunk));
                                    self.stream_sink.send(GenericInputTransformerMessage {
                                        match_with_pattern_sets: match_with_pattern_sets.clone(),
                                        data,
                                        metadata_origin: metadata_origin.clone(),
                                        metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                                    }).await.unwrap(); //TODO:  handle error scenario
                                } else {
                                    // TODO: log that the log line is too long...
                                    // we start discarding the current line if it exceeds max_chunk_size
                                    self.state = PlaintextChunkerInputTransformerState::DiscardingIncomingLine(internal_buffer.split().len());
                                    internal_buffer_contains_partial_line = false;
                                }
                            }

                            if chunk_builder.combined_length() >= self.avg_chunk_size {
                                let new_chunk_builder = ContiguousMatcherLinesChunkBuilder::new(
                                    Some(self.avg_chunk_size),
                                    None,
                                );
                                let chunk_builder = std::mem::replace(&mut *chunk_builder, new_chunk_builder);
                                let data = chunk_builder.build();
                                total_length_sent += data.combined_length();
                                self.stream_sink.send(GenericInputTransformerMessage {
                                    // `match_with_pattern_sets_val` should not be null, as `chunk` only gets created
                                    // after `match_with_pattern_sets_val` is set
                                    match_with_pattern_sets: match_with_pattern_sets_val.get().unwrap().clone(),
                                    data: DataContainer::ProcessedContiguousLines(data),
                                    // `metadata_origin_val` should not be null, as `chunk` only gets created
                                    // after `metadata_origin_val` is set
                                    metadata_origin: metadata_origin_val.get().unwrap().clone(),
                                    metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                                }).await.unwrap(); //TODO:  handle error scenario
                            }
                        }
                        None => {
                            // no more data, clear and return
                            if !self.state.is_discarding() && internal_buffer.len() > 0 {
                                // regardless of partial line being present in buffer, we just send it
                                let chunk = internal_buffer.freeze();
                                total_length_sent += chunk.len() as usize;
                                let data = DataContainer::UnprocessedContiguousLines(SharedBytesSlice::from(chunk));
                                self.stream_sink.send(GenericInputTransformerMessage {
                                    match_with_pattern_sets: match_with_pattern_sets_val.get().unwrap().clone(),
                                    data,
                                    metadata_origin: metadata_origin_val.get().unwrap().clone(),
                                    metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                                }).await.unwrap(); //TODO:  handle error scenario
                            }
                            if chunk_builder.combined_length() > 0 {
                                let data = chunk_builder.build();
                                total_length_sent += data.combined_length();
                                self.stream_sink.send(GenericInputTransformerMessage {
                                    // `match_with_pattern_sets_val` should not be null, as `chunk` only gets created
                                    // after `match_with_pattern_sets_val` is set
                                    match_with_pattern_sets: match_with_pattern_sets_val.get().unwrap().clone(),
                                    data: DataContainer::ProcessedContiguousLines(data),
                                    // `metadata_origin_val` should not be null, as `chunk` only gets created
                                    // after `metadata_origin_val` is set
                                    metadata_origin: metadata_origin_val.get().unwrap().clone(),
                                    metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                                }).await.unwrap(); //TODO:  handle error scenario
                            }
                            break;
                        }
                    }
                }
            } // end of tokio::select
        }

        info!(
            ?total_length_received,
            ?total_length_sent,
            "no more data to transform. stopping transformer"
        );
    }
}
