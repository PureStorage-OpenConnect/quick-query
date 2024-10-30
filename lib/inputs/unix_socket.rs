// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Module for reading from unix domain socket and feeding data to the matcher

use bytes::BytesMut;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::AsyncReadExt as _,
    net::{UnixListener, UnixStream},
    sync::mpsc,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::*;

use crate::{
    DataContainer, GenericInputTransformerMessage, MatchWithPatternSets, SharedBytesSlice,
};

const MAX_FEEDER_SLICE_SIZE: usize = 128 * 1024; // 128KB
const FEEDER_FLUSH_INTERVAL_SECS: u64 = 15;

/// UnixSockFeeder uses a unix domain socket server to get data
/// on incoming connections and feed the data to the matcher
pub struct UnixSockFeeder {
    path: String,
    match_with_pattern_sets: Arc<MatchWithPatternSets>,
}

impl UnixSockFeeder {
    /// Create a new instance of the UnixSockFeeder with the given path,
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

    /// Run the unix socket server, accept incoming connections and feed
    /// the data coming from the connections to the matcher
    pub async fn run_server_and_feed(
        &self,
        input_stream_sink_chan_generator: impl Fn() -> mpsc::Sender<GenericInputTransformerMessage>,
        tracker: TaskTracker,
        cancel_token: CancellationToken,
        // connection made are spawned as tasks and are tracked
        // under the parent span
        parent_span: Span,
    ) {
        // delete the socket file if it already exists
        if let Err(error) = std::fs::remove_file(&self.path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                error!(%error, "error removing existing socket file");
                return;
            }
        } else {
            warn!("removed existing socket file");
        }

        let listener = match UnixListener::bind(&self.path) {
            Ok(listener) => listener,
            Err(error) => {
                error!(%error, "error binding to socket path");
                return;
            }
        };
        let local_addr = listener.local_addr().map_or_else(
            |error| {
                warn!(%error, "error getting local address");
                "unknown peer".to_string()
            },
            |addr| {
                addr.as_pathname().map_or_else(
                    || "unknown peer".to_string(),
                    |path| path.to_string_lossy().to_string(),
                )
            },
        );

        info!(local_addr, "listening for incoming connections");
        loop {
            tokio::select! {
                biased;
                _ = cancel_token.cancelled() => {
                    info!("cancellation requested. stop listening");
                    break;
                }
                // listener.accept is cancel-safe
                result = listener.accept() => {
                    match result {
                        Ok((socket, peer_addr)) => {
                            let peer_addr = if let Some(path) = peer_addr.as_pathname() {
                                Some(path.to_string_lossy().to_string())
                            } else {
                                None
                            };
                            info!(peer_addr, "accepted connection from peer");
                            let match_with_pattern_sets = self.match_with_pattern_sets.clone();
                            tracker.spawn(Self::receive_and_forward_data_to_matcher(
                                socket,
                                match_with_pattern_sets,
                                input_stream_sink_chan_generator(),
                                cancel_token.clone()
                            ).instrument(
                                error_span!(
                                    parent: &parent_span,
                                    "Feeder",
                                    mode = "UnixSock",
                                    role = "conn",
                                    peer_addr,
                                )
                            ));
                        }
                        Err(error) => {
                            error!(%error, "error accepting connection");
                        }
                    }
                }
            }
        }
    }

    async fn receive_and_forward_data_to_matcher(
        mut socket: UnixStream,
        match_with_pattern_sets: Arc<MatchWithPatternSets>,
        input_stream_sink_chan: mpsc::Sender<GenericInputTransformerMessage>,
        cancel_token: CancellationToken,
    ) {
        let mut bytes_sent = 0usize;
        let mut chunk_num = 0usize;
        let peer_addr = socket.peer_addr().map_or_else(
            |_| "unknown peer".to_string(),
            |addr| {
                addr.as_pathname().map_or_else(
                    || "unknown peer".to_string(),
                    |path| path.to_string_lossy().to_string(),
                )
            },
        );
        let origin = Arc::new(format!("unixsock-plaintext-{}", peer_addr));
        let input_uuid = Arc::new(uuid::Uuid::new_v4());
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
                                match_with_pattern_sets: match_with_pattern_sets.clone(),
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
                                match_with_pattern_sets: match_with_pattern_sets.clone(),
                                metadata_origin: origin.clone(),
                                data: DataContainer::UnprocessedBytes(SharedBytesSlice::from(internal_buffer.split().freeze())),
                                metadata_input_uuid: input_uuid.clone(),
                            })
                            .await
                            .expect("error sending data to matcher");
                    }
                }
                res = socket.read_buf(&mut internal_buffer) => {
                    match res {
                        Ok(len) => {
                            if internal_buffer.len() > MAX_FEEDER_SLICE_SIZE || len == 0 {
                                let chunk = internal_buffer.split().freeze();
                                let chunk_len = chunk.len();
                                let data = DataContainer::UnprocessedBytes(SharedBytesSlice::from(chunk));

                                if let Err(error) = input_stream_sink_chan
                                    .send(GenericInputTransformerMessage {
                                        match_with_pattern_sets: match_with_pattern_sets.clone(),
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
