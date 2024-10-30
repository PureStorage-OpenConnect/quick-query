// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! This module contains the implementation to process the FluentBit msgpack (with tag) TCP socket input.

use anyhow::Result;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{net::TcpStream, sync::mpsc};
use tokio_stream::StreamExt;
use tokio_util::codec::Decoder;
use tokio_util::sync::CancellationToken;
use tracing::*;

use super::fluentbit_msgpack_helper::{
    FLBEventDataWithOptionalTag, FLBEventMessageWithOptionalTag,
};
use crate::{
    DataContainer, GenericInputTransformerMessage, MatchWithPatternSets, SharedBytesSlice,
};

const MAX_FEEDER_SLICE_SIZE: usize = 128 * 1024; // 128KB
const FEEDER_FLUSH_INTERVAL_SECS: u64 = 15;
const MAX_FLB_MESSAGE_SIZE: usize = 128 * 1024; // 128KB

pub async fn receive_and_forward_data_to_matcher(
    socket: TcpStream,
    input_stream_sink_chan: mpsc::Sender<GenericInputTransformerMessage>,
    cancel_token: CancellationToken,
) -> usize {
    let mut bytes_sent = 0usize;
    let mut chunk_no = 0usize;
    let peer_addr = socket
        .peer_addr()
        .map_or_else(|_| "unknown peer".to_string(), |addr| addr.to_string());
    let origin = Arc::new(format!("tcp-fluentbit-{}", peer_addr));
    let input_uuid = Arc::new(uuid::Uuid::new_v4());

    info!("reading from stream, deserializing, buffering and sending data to matcher");
    let pattern_set_chunk_stream = tag_based_chunked_timeout_stream(
        socket,
        MAX_FLB_MESSAGE_SIZE,
        MAX_FEEDER_SLICE_SIZE,
        FEEDER_FLUSH_INTERVAL_SECS,
    );
    tokio::pin!(pattern_set_chunk_stream);
    loop {
        tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                // we don't flush the internal buffer as it is tedious to implement
                // and we can afford to lose data as part of the contract on cancellation
                warn!("cancellation requested. stopping reading from stream \
                and NOT flushing internal buffer");
                break;
            }
            // stream.next is cancel-safe
            stream_val = pattern_set_chunk_stream.next() => {
                match stream_val {
                    Some(Ok((match_with_pattern_sets, chunk))) => {
                        let chunk_len = chunk.len() as u64;
                        let data = DataContainer::UnprocessedContiguousLines(SharedBytesSlice::from(chunk));

                        tokio::select! {
                            biased; // always check for cancellation first
                            _ = cancel_token.cancelled() => {
                                warn!("cancellation requested; not sending processed chunk to matcher");
                                break; // stop feeding
                            }
                            // matcher.send is not cancel-safe, but since the contract on cancellation
                            // is that we terminate transmission mid-way, so we can afford to lose
                            // the one extra chunk that was to be sent, should cancellation occur
                            result = input_stream_sink_chan
                                .send(GenericInputTransformerMessage {
                                    match_with_pattern_sets,
                                    metadata_origin: origin.clone(),
                                    data,
                                    metadata_input_uuid: input_uuid.clone(),
                                }) => {
                                if let Err(error) = result {
                                    panic!("error in sending chunk to matcher: {}", error);
                                } else {
                                    trace!(chunk_no, "sent chunk to matcher");
                                    bytes_sent += chunk_len as usize;
                                    chunk_no += 1;
                                }
                            }
                        }
                    }
                    Some(Err(error)) => {
                        error!(%error, "error processing stream");
                        warn!("stopping processing stream");
                        break;
                    }
                    None => {
                        info!("EOF received on stream. terminating connection");
                        break;
                    }
                }
            }
        }
    }
    bytes_sent
}

fn tag_based_chunked_timeout_stream(
    socket: TcpStream,
    max_flb_message_size: usize,
    max_chunk_size: usize,
    feeder_flush_interval_secs: u64,
) -> impl futures::Stream<Item = Result<(Arc<MatchWithPatternSets>, Box<[u8]>)>> {
    let messagepack_codec =
        tokio_rmp_codec::MessagePackCodec::<FLBEventMessageWithOptionalTag>::with_max_message_length(
            max_flb_message_size,
        );
    let fluentbit_messages_frames = messagepack_codec.framed(socket);
    let (_, mut fluentbit_messages_stream) = {
        use futures::StreamExt;
        fluentbit_messages_frames.split()
    };

    let mut pattern_set_chunk_map = {
        let mut pattern_set_chunk_map: HashMap<Arc<MatchWithPatternSets>, Vec<u8>> = HashMap::new();
        pattern_set_chunk_map.insert(
            Arc::new(MatchWithPatternSets::Default),
            Vec::with_capacity(max_chunk_size),
        );
        pattern_set_chunk_map
    };

    let mut feeder_flush_interval =
        tokio::time::interval(Duration::from_secs(feeder_flush_interval_secs));

    async_stream::stream! {
        loop {
            tokio::select! {
                biased;
                _ = feeder_flush_interval.tick() => {
                    // TODO: see if the drain method would be more useful here (and other places below)
                    for (match_with_pattern_sets, chunk) in &mut pattern_set_chunk_map {
                        if !chunk.is_empty() {
                            // empty the chunk to create a boxed slice
                            yield Ok((match_with_pattern_sets.clone(), chunk.drain(..).collect::<Box<[u8]>>()));
                        }
                    }
                }
                // fluentbit_messages_stream.next is cancel-safe
                stream_val = fluentbit_messages_stream.next() => {
                    match stream_val {
                        Some(Ok(FLBEventMessageWithOptionalTag { data: FLBEventDataWithOptionalTag { tag, log }, .. })) => {
                            let match_with_pattern_sets = match tag {
                                Some(tag) => MatchWithPatternSets::Single(tag),
                                None => MatchWithPatternSets::Default,
                            };
                            let match_with_pattern_sets = Arc::new(match_with_pattern_sets);
                            let chunk = pattern_set_chunk_map
                                .entry(match_with_pattern_sets.clone())
                                .or_insert_with(|| Vec::with_capacity(max_chunk_size));
                            chunk.extend_from_slice(&log.as_bytes());
                            chunk.extend_from_slice(&[b'\n']);
                            if chunk.len() >= max_chunk_size {
                                yield Ok((match_with_pattern_sets.clone(), chunk.drain(..).collect::<Box<[u8]>>()));
                            }
                        }
                        Some(Err(error)) => {
                            if let tokio_rmp_codec::MessagePackCodecError::MessageLengthExceededLimit(msg_len, limit) = error {
                                error!(msg_len, limit, "fluentbit message length exceeded limit");
                                warn!("discarding message and continuing with next message");
                            } else {
                                yield Err(error.into());
                            }
                        }
                        None => {
                            // EOF
                            for (match_with_pattern_sets, chunk) in &mut pattern_set_chunk_map {
                                if !chunk.is_empty() {
                                    // empty the chunk to create a boxed slice
                                    yield Ok((match_with_pattern_sets.clone(), chunk.drain(..).collect::<Box<[u8]>>()));
                                }
                            }
                            break;
                        }
                    }
                }
            } // end of tokio::select
        }
    } // end of async_stream::stream
}
