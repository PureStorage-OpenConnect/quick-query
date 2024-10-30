// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! This module contains the implementation to process the plain text TCP socket input.

use bytes::BytesMut;
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt as _, net::TcpStream, sync::mpsc};
use tokio_util::sync::CancellationToken;
use tracing::*;

use crate::{
    DataContainer, GenericInputTransformerMessage, MatchWithPatternSets, SharedBytesSlice,
};

const MAX_FEEDER_SLICE_SIZE: usize = 128 * 1024; // 128KB
const FEEDER_FLUSH_INTERVAL_SECS: u64 = 15;

pub async fn receive_and_forward_data_to_matcher(
    mut socket: TcpStream,
    match_with_pattern_sets: Arc<MatchWithPatternSets>,
    input_stream_sink_chan: mpsc::Sender<GenericInputTransformerMessage>,
    cancel_token: CancellationToken,
) -> usize {
    let mut bytes_sent = 0usize;
    let mut chunk_no = 0usize;
    let peer_addr = socket
        .peer_addr()
        .map_or_else(|_| "unknown peer".to_string(), |addr| addr.to_string());
    let origin = Arc::new(format!("tcp-plaintext-{}", peer_addr));
    let input_uuid = Arc::new(uuid::Uuid::new_v4());
    let mut internal_buffer = BytesMut::with_capacity(MAX_FEEDER_SLICE_SIZE);

    info!("reading from stream, buffering (processing) and sending data to matcher");
    loop {
        let flush_timeout = tokio::time::sleep(Duration::from_secs(FEEDER_FLUSH_INTERVAL_SECS));
        tokio::select! {
            biased; // always check for cancellation first
            _ = cancel_token.cancelled() =>
                break,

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
                    internal_buffer.clear();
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
                                trace!(chunk_no, "sent chunk to matcher");
                                bytes_sent += chunk_len;
                                chunk_no += 1;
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
        } // end select
    }
    bytes_sent
}
