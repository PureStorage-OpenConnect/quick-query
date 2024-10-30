// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Module for reading from TCP connections and feeding data to the matcher

mod fluentbit_msgpack;
mod fluentbit_msgpack_helper;
mod fluentbit_tagged_msgpack;
mod plain_text;

use std::{net::IpAddr, sync::Arc};
use strum::Display;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::*;

use crate::{GenericInputTransformerMessage, MatchWithPatternSets};

#[derive(Debug, Clone, Copy, Display, PartialEq)]
pub enum TCPSocketInputDataFormat {
    /// the data sent over the input socket or file is in a format where
    /// we'll just pass it through to the next input_stream_sink
    #[strum(to_string = "Other")]
    BinaryBlob,
    /// the data sent over the TCP socket is in messagepack format,
    /// and each message is tagged with a tagthat indicates the pattern set.  
    /// The tag is optional, and if not present, the message is matched
    /// with all pattern sets.
    ///
    /// this format is only valid for TCP sockets.
    #[strum(to_string = "FluentBit MsgPack (tag)")]
    FluentBitMsgPackWithTag,
    /// the data sent over the TCP socket is in messagepack format.
    /// this format is only valid for TCP sockets.  
    /// pattern_sets must be specified in the input configuration,
    /// or else the data will be matched with all pattern sets.
    ///
    /// this format is only valid for TCP sockets.
    #[strum(to_string = "FluentBit MsgPack")]
    FluentBitMsgPack,
}

/// TCPSockFeeder creates a TCP server to get data
/// on incoming connections and feed the data to the matcher
pub struct TCPSockFeeder {
    bind_ip: IpAddr,
    bind_port: u16,
    data_format: TCPSocketInputDataFormat,
    match_with_pattern_sets: Arc<MatchWithPatternSets>,
}

impl TCPSockFeeder {
    /// Create a new instance of the TCPSockFeeder with the given ip address,
    /// and port to bind to, the data format and the pattern sets that the
    /// matcher should match the incoming data with.
    pub fn new(
        bind_ip: IpAddr,
        bind_port: u16,
        data_format: TCPSocketInputDataFormat,
        match_with_pattern_sets: Vec<String>,
    ) -> Self {
        let match_with_pattern_sets = Arc::new(match match_with_pattern_sets.len() {
            0 => MatchWithPatternSets::Default,
            1 => MatchWithPatternSets::Single(match_with_pattern_sets[0].clone()),
            _ => MatchWithPatternSets::Multiple(match_with_pattern_sets),
        });

        Self {
            bind_ip,
            bind_port,
            data_format,
            match_with_pattern_sets,
        }
    }

    /// Run the tcp server, accept incoming connections and feed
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
        let listener = match TcpListener::bind((self.bind_ip, self.bind_port)).await {
            Ok(l) => l,
            Err(error) => {
                error!(%error, "error binding to TCP endpoint");
                return;
            }
        };
        let local_addr = listener.local_addr().map_or_else(
            |error| {
                warn!(%error, "error getting local address");
                "unknown peer".to_string()
            },
            |addr| addr.to_string(),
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
                            info!(%peer_addr, "accepted connection from peer");
                            let match_with_pattern_sets = self.match_with_pattern_sets.clone();
                            tracker.spawn(Self::receive_and_forward_to_matcher(
                                socket,
                                self.data_format,
                                match_with_pattern_sets.clone(),
                                input_stream_sink_chan_generator(),
                                cancel_token.clone()
                            ).instrument(
                                error_span!(
                                    parent: &parent_span,
                                    "Feeder",
                                    mode = "TCP",
                                    role = "conn",
                                    data_format = %self.data_format,
                                    %peer_addr,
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

    async fn receive_and_forward_to_matcher(
        socket: TcpStream,
        data_format: TCPSocketInputDataFormat,
        match_with_pattern_sets: Arc<MatchWithPatternSets>,
        input_stream_sink_chan: mpsc::Sender<GenericInputTransformerMessage>,
        cancel_token: CancellationToken,
    ) {
        let bytes_sent = match data_format {
            TCPSocketInputDataFormat::BinaryBlob => {
                plain_text::receive_and_forward_data_to_matcher(
                    socket,
                    match_with_pattern_sets,
                    input_stream_sink_chan,
                    cancel_token,
                )
                .await
            }
            TCPSocketInputDataFormat::FluentBitMsgPackWithTag => {
                fluentbit_tagged_msgpack::receive_and_forward_data_to_matcher(
                    socket,
                    input_stream_sink_chan,
                    cancel_token,
                )
                .await
            }
            TCPSocketInputDataFormat::FluentBitMsgPack => {
                fluentbit_msgpack::receive_and_forward_data_to_matcher(
                    socket,
                    match_with_pattern_sets,
                    input_stream_sink_chan,
                    cancel_token,
                )
                .await
            }
        };
        info!(
            bytes_sent,
            "stopped processing stream and sending data to matcher"
        );
    }
}
