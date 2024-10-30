// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Module for reading from unix domain socket and feeding data to the matcher

use bytes::BytesMut;
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt as _, net::UnixStream, sync::mpsc};
use tokio_util::sync::CancellationToken;
use tracing::*;

use crate::{
    DataContainer, GenericInputTransformerMessage, MatchWithPatternSets, SharedBytesSlice,
};

const MAX_FEEDER_SLICE_SIZE: usize = 128 * 1024; // 128KB
const FEEDER_FLUSH_INTERVAL_SECS: u64 = 15;

/// UnixSocketClient connects to a unix domain socket to get data
/// on the connections and feed the data to the matcher
pub struct UnixSocketClient {
    path: String,
    match_with_pattern_sets: Arc<MatchWithPatternSets>,
}

impl UnixSocketClient {
    /// Create a new instance of the UnixSocketClient with the given path,
    /// data format and the pattern sets that the matcher should match
    /// the incoming data with.
    pub fn new(path: String, match_with_pattern_sets: Vec<String>) -> Self {
        let match_with_pattern_sets = Arc::new(match match_with_pattern_sets.len() {
            0 => MatchWithPatternSets::Default,
            1 => MatchWithPatternSets::Single(match_with_pattern_sets[0].clone()),
            _ => MatchWithPatternSets::Multiple(match_with_pattern_sets),
        });

        Self {
            path,
            match_with_pattern_sets,
        }
    }

    /// Connect to the unix socket and feed the incoming data to the matcher
    pub async fn connect_and_feed(
        &self,
        origin: String,
        input_stream_sink_chan: mpsc::Sender<GenericInputTransformerMessage>,
        cancel_token: CancellationToken,
    ) {
        let origin = Arc::new(origin);
        let input_uuid = Arc::new(uuid::Uuid::new_v4());
        let mut stream = match UnixStream::connect(&self.path).await {
            Ok(stream) => stream,
            Err(error) => {
                error!(%error, "error connecting to socket path");
                return;
            }
        };

        let mut bytes_sent = 0usize;
        let mut chunk_num = 0usize;
        let mut internal_buffer = BytesMut::with_capacity(MAX_FEEDER_SLICE_SIZE);

        info!("reading from stream, buffering (processing) and sending data to matcher");
        loop {
            let flush_timeout = tokio::time::sleep(Duration::from_secs(FEEDER_FLUSH_INTERVAL_SECS));
            tokio::select! {
                biased; // always check for cancellation first
                _ = cancel_token.cancelled() => {
                    warn!("cancellation requested. stopping reading from stream and flushing internal buffer");
                    if !internal_buffer.is_empty() {
                        input_stream_sink_chan
                            .send(GenericInputTransformerMessage {
                                match_with_pattern_sets: self.match_with_pattern_sets.clone(),
                                metadata_origin: origin.clone(),
                                data: DataContainer::UnprocessedBytes(SharedBytesSlice::from(internal_buffer.split().freeze())),
                                metadata_input_uuid: input_uuid.clone(),
                            })
                            .await
                            .expect("error sending data to matcher");
                    }
                    break;
                }
                _ = flush_timeout => {
                    trace!("flushing internal buffer");
                    if !internal_buffer.is_empty() {
                        input_stream_sink_chan
                            .send(GenericInputTransformerMessage {
                                match_with_pattern_sets: self.match_with_pattern_sets.clone(),
                                metadata_origin: origin.clone(),
                                data: DataContainer::UnprocessedBytes(SharedBytesSlice::from(internal_buffer.split().freeze())),
                                metadata_input_uuid: input_uuid.clone(),
                            })
                            .await
                            .expect("error sending data to matcher");
                    }
                }
                res = stream.read_buf(&mut internal_buffer) => {
                    match res {
                        Ok(len) => {
                            if internal_buffer.len() > MAX_FEEDER_SLICE_SIZE || len == 0 {
                                let chunk = internal_buffer.split().freeze();
                                let chunk_len = chunk.len();
                                let data = DataContainer::UnprocessedBytes(SharedBytesSlice::from(chunk));

                                if let Err(error) = input_stream_sink_chan
                                    .send(GenericInputTransformerMessage {
                                        match_with_pattern_sets: self.match_with_pattern_sets.clone(),
                                        metadata_origin: origin.clone(),
                                        data,
                                        metadata_input_uuid: input_uuid.clone(),
                                    }).await
                                {
                                    panic!("error in sending chunk to matcher: {}", error);
                                } else {
                                    trace!(chunk_num, "sent chunk to matcher");
                                    bytes_sent += chunk_len;
                                    chunk_num += 1;
                                }
                            }

                            if len == 0 {
                                info!("EOF received on stream. terminating connection");
                                break;
                            }
                        }
                        Err(error) => {
                            error!(%error, "error reading from stream");
                            warn!("stopping processing stream");
                            break; // stop receiving anymore data
                        }
                    }
                }
            }
        }
        info!(
            bytes_sent,
            "stopped processing stream and sending data to matcher"
        );
    }
}
