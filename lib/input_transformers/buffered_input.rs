// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements buffered input

use std::{collections::HashMap, sync::Arc, time::Duration};

use tokio::sync::mpsc;
use tracing::*;
use uuid::Uuid;

use crate::{
    ContiguousLinesChunk, ContiguousMatcherLinesChunkBuilder, DataContainer,
    GenericInputTransformerMessage, GenericMatcherMessage, MatchWithPatternSets,
};

const MAX_CHUNK_SIZE: usize = 256 * 1024; // 256KB
const MIN_CHUNK_SIZE: usize = 64 * 1024; // 64KB
const AVG_CHUNK_SIZE: usize = 128 * 1024; // 128KB
const FEEDER_FLUSH_INTERVAL_SECS: u64 = 15;

/// BufferedInputInputTransformer buffers the lines coming in for each pattern set.
/// They may be transmitted to the matcher out-of-order.
///
/// If lines are sent individually or as a collection, they will be accumulated until
/// the combined length is greater than `avg_chunk_size`. If a chunk sent consists
/// of multiple lines:
/// - if combined length is greater than max_block_size, the chunk will be transmitted
///   in parts
/// - if combined length is smaller than min_block_size, the chunk will be accumulated
///   just like individual lines are
///
/// Any data that is sent to this transforme _must_ consist of complete lines.  
/// Any line split between `data` in different messages will result in UB.  
/// Generally, `DataContainer::UnprocessedBytes` has the potential for this, so
/// we'll just panic if that type of data is sent.
///
/// TIP: if you have lines that are split between `data` in different messages,
///      use the `plaintext_chunker` input transformer before this transformer
pub struct BufferedInputInputTransformer {
    message_receiver: mpsc::Receiver<GenericInputTransformerMessage>,
    message_sender: mpsc::Sender<GenericMatcherMessage>,
    max_chunk_size: usize,
    avg_chunk_size: usize,
    min_chunk_size: usize,
    feeder_flush_interval_secs: u64,
}

impl BufferedInputInputTransformer {
    /// Create a new instance of the BufferedInputInputTransformer
    pub fn new(
        message_receiver: mpsc::Receiver<GenericInputTransformerMessage>,
        message_sender: mpsc::Sender<GenericMatcherMessage>,
        // avg_chunk_size: usize,
        // feeder_flush_interval_secs: u64,
    ) -> Self {
        Self {
            message_receiver,
            message_sender,
            max_chunk_size: MAX_CHUNK_SIZE,
            avg_chunk_size: AVG_CHUNK_SIZE,
            min_chunk_size: MIN_CHUNK_SIZE,
            feeder_flush_interval_secs: FEEDER_FLUSH_INTERVAL_SECS,
        }
    }

    /// Start the transformer
    pub async fn run_transformer(&mut self) {
        info!("receiving input data and transforming...");

        // this is to store (metadata_origin, match_with_pattern_sets, chunk_builder)
        let mut pattern_set_chunk_map: HashMap<
            Arc<Uuid>,
            (
                Arc<String>,
                Arc<MatchWithPatternSets>,
                ContiguousMatcherLinesChunkBuilder,
            ),
        > = HashMap::new();

        let mut feeder_flush_interval =
            tokio::time::interval(Duration::from_secs(self.feeder_flush_interval_secs));

        loop {
            tokio::select! {
                biased;
                // WARN: not the best logic, as the tick in not tracked per match_with_pattern_sets,
                // so we might end up clearing chunks unnessessarily
                _ = feeder_flush_interval.tick() => {
                    for (metadata_input_uuid, (metadata_origin, match_with_pattern_sets, chunk_builder)) in pattern_set_chunk_map.drain() {
                        if chunk_builder.combined_length() > 0 {
                            self.message_sender.send(GenericMatcherMessage {
                                match_with_pattern_sets,
                                lines_chunk: chunk_builder.build(),
                                metadata_origin,
                                metadata_input_uuid,
                            }).await.unwrap(); //TODO:  handle error scenario
                        }
                    }
                }
                // message_receiver.recv is cancel-safe
                message = self.message_receiver.recv() => {
                    match message {
                        Some(GenericInputTransformerMessage { match_with_pattern_sets, data, metadata_origin, metadata_input_uuid }) => {
                            let (metadata_origin, match_with_pattern_sets, chunk_builder) = pattern_set_chunk_map
                                .entry(metadata_input_uuid.clone())
                                .or_insert_with(|| (metadata_origin.clone(), match_with_pattern_sets.clone(), ContiguousMatcherLinesChunkBuilder::new(Some(self.avg_chunk_size), None)));
                            let metadata_origin = metadata_origin.clone();

                            match data {
                                DataContainer::SingleLine(line) => {
                                    chunk_builder.push_single_line(&line);
                                },
                                DataContainer::SingleLinesCollection(multiple_lines) => {
                                    chunk_builder.push_single_lines_collection(multiple_lines);
                                },
                                DataContainer::ProcessedContiguousLines(processed_lines) => {
                                    if processed_lines.combined_length() < self.min_chunk_size {
                                        chunk_builder.push_unprocessed_contiguous_lines(processed_lines.lines_buffer());
                                    } else if processed_lines.combined_length() > self.max_chunk_size {
                                        for lines_chunk in processed_lines.split_into_chunks(self.avg_chunk_size) {
                                            self.message_sender.send(GenericMatcherMessage {
                                                match_with_pattern_sets: match_with_pattern_sets.clone(),
                                                lines_chunk,
                                                metadata_origin: metadata_origin.clone(),
                                                metadata_input_uuid: metadata_input_uuid.clone(),
                                            }).await.unwrap(); //TODO:  handle error scenario
                                        }
                                        continue;
                                    } else {
                                        self.message_sender.send(GenericMatcherMessage {
                                            match_with_pattern_sets: match_with_pattern_sets.clone(),
                                            lines_chunk: processed_lines,
                                            metadata_origin,
                                            metadata_input_uuid,
                                        }).await.unwrap(); //TODO:  handle error scenario
                                        continue;
                                    }
                                },
                                DataContainer::UnprocessedContiguousLines(lines_buffer) => {
                                    if lines_buffer.len() < self.min_chunk_size {
                                        chunk_builder.push_unprocessed_contiguous_lines(&lines_buffer);
                                    } else if lines_buffer.len() > self.max_chunk_size {
                                        let lines_buffer = ContiguousLinesChunk::from(DataContainer::UnprocessedContiguousLines(lines_buffer));
                                        for lines_chunk in lines_buffer.split_into_chunks(self.avg_chunk_size) {
                                            self.message_sender.send(GenericMatcherMessage {
                                                match_with_pattern_sets: match_with_pattern_sets.clone(),
                                                lines_chunk,
                                                metadata_origin: metadata_origin.clone(),
                                                metadata_input_uuid: metadata_input_uuid.clone(),
                                            }).await.unwrap(); //TODO:  handle error scenario
                                        }
                                        continue;
                                    } else {
                                        self.message_sender.send(GenericMatcherMessage {
                                            match_with_pattern_sets: match_with_pattern_sets.clone(),
                                            lines_chunk: ContiguousLinesChunk::from(DataContainer::UnprocessedContiguousLines(lines_buffer)),
                                            metadata_origin,
                                            metadata_input_uuid,
                                        }).await.unwrap(); //TODO:  handle error scenario
                                        continue;
                                    }
                                },
                                DataContainer::UnprocessedBytes(_) => unreachable!("BufferedInputInputTransformer should never be sent UnprocessedBytes"),
                            }

                            if chunk_builder.combined_length() >= self.avg_chunk_size {
                                let (metadata_origin, match_with_pattern_sets, chunk_builder) = pattern_set_chunk_map.remove(&metadata_input_uuid).unwrap();
                                self.message_sender.send(GenericMatcherMessage {
                                    match_with_pattern_sets,
                                    lines_chunk: chunk_builder.build(),
                                    metadata_origin,
                                    metadata_input_uuid,
                                }).await.unwrap(); //TODO:  handle error scenario
                            }
                        }
                        None => {
                            // no more data, clear buckets and return
                            for (metadata_input_uuid, (metadata_origin, match_with_pattern_sets, chunk_builder)) in pattern_set_chunk_map.drain() {
                                if chunk_builder.combined_length() > 0 {
                                    self.message_sender.send(GenericMatcherMessage {
                                        match_with_pattern_sets,
                                        lines_chunk: chunk_builder.build(),
                                        metadata_origin,
                                        metadata_input_uuid,
                                    }).await.unwrap(); //TODO:  handle error scenario
                                }
                            }
                            break;
                        }
                    }
                }
            } // end of tokio::select
        }

        info!("no more data to transform. stopping transformer");
    }
}
