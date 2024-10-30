// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module contains the implementation of the regular file input source

use memmap2::MmapOptions;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::*;

use crate::{
    DataContainer, GenericInputTransformerMessage, MatchWithPatternSets, SharedBytesSlice,
};

/// recommended mmap chunk size in MB
pub const REG_FILE_INPUT_STREAM_MMAP_CHUNK_SIZE_MB: usize = 4; // 4MB

/// RegularFileFeeder reads from a regular file and feeds data to the matcher
pub struct RegularFileFeeder {
    filepath: Arc<String>,
    match_with_pattern_sets: Arc<MatchWithPatternSets>,
}

impl RegularFileFeeder {
    /// Create a new instance of the RegularFileFeeder with the given file path
    pub fn new(filepath: String, match_with_pattern_sets: Vec<String>) -> Self {
        let match_with_pattern_sets = Arc::new(match match_with_pattern_sets.len() {
            0 => MatchWithPatternSets::Default,
            1 => MatchWithPatternSets::Single(match_with_pattern_sets[0].clone()),
            _ => MatchWithPatternSets::Multiple(match_with_pattern_sets),
        });

        Self {
            filepath: Arc::new(filepath),
            match_with_pattern_sets,
        }
    }

    /// Feed the content of a regular file to the matcher.
    ///
    /// # Panics
    ///
    /// This function panics if there is an error in sending the chunk to the matcher.
    /// You can use a custom panic hook to catch this panic and handle it appropriately.
    pub async fn read_and_feed(
        &self,
        output_chan: mpsc::Sender<GenericInputTransformerMessage>,
        mmap_chunk_size_bytes: usize,
        cancel_token: CancellationToken,
    ) {
        // file is not owned by mmap, as mmap will work even after file is closed
        let file = match tokio::fs::File::open(self.filepath.as_ref()).await {
            Ok(f) => f,
            Err(error) => {
                error!(%error, "error opening file");
                return;
            }
        };
        let file_length = match file.metadata().await {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                error!(%error, "error getting file metadata");
                return;
            }
        };

        info!("sending file content to matcher...");
        let input_uuid = Arc::new(uuid::Uuid::new_v4());

        // WARNING: DANGER, TODO: check if this algorithm is sound, since it looks like when we mmap in chunks
        // lines might get split across mmaps

        // TODO: re-write comment
        // we mmap chunks of the file, and then break them into further chunks to send
        // to matcher. This is done to make it possible to mmap large chunks at once,
        // but still send small chunks to matcher.
        let mut current_positon = 0u64;
        while current_positon < file_length {
            // mmap a chunk of the file
            let mmap_chunk_size = std::cmp::min(
                (file_length - current_positon) as usize,
                mmap_chunk_size_bytes,
            );
            let mmap = match unsafe {
                MmapOptions::new()
                    .populate()
                    .offset(current_positon)
                    .len(mmap_chunk_size)
                    .map(&file)
            } {
                Ok(mmap) => mmap,
                Err(error) => {
                    error!(%error, "error mapping file to memory");
                    break;
                }
            };
            let data = DataContainer::UnprocessedBytes(SharedBytesSlice::from(mmap));

            tokio::select! {
                biased;
                _ = cancel_token.cancelled() => {
                    warn!("cancellation requested. stopping sending chunks to matcher...");
                    break;
                }
                // matcher.send is not cancel-safe, but since the contract on cancellation
                // is that we terminate transmission mid-way, so we can afford to lose
                // the one extra chunk that was to be sent, should cancellation occur
                result = output_chan
                .send(GenericInputTransformerMessage {
                    match_with_pattern_sets: self.match_with_pattern_sets.clone(),
                    metadata_origin: self.filepath.clone(),
                    data,
                    metadata_input_uuid: input_uuid.clone(),
                }) => {
                    if let Err(e) = result {
                        error!("error in sending chunk to matcher: {}", e);
                        break;
                    } else {
                        current_positon += mmap_chunk_size as u64;
                    }
                }
            }
        }

        if current_positon == file_length {
            info!(%file_length, "feeding terminated: all file content sent");
        } else {
            warn!(
                %file_length,
                bytes_sent = current_positon,
                "file was not transmitted completely",
            );
        }
    }
}
