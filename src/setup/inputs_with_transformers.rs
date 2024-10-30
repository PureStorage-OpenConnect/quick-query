// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! setup inputs and their transformers **together**
//!
//! this is used to make it easier to setup inputs and their transformers

use crate::config::{
    GenericInputDataFormat, InputsWithInputTransformersType, TCPSocketInputDataFormat,
};
use quick_query::{
    input_transformers::{
        GzipDecompressorInputTransformer, PlaintextChunkerInputTransformer,
        ZstdDecompressorInputTransformer,
    },
    inputs::{RegularFileFeeder, StdinFeeder, TCPSockFeeder, UnixSockFeeder, UnixSocketClient},
    GenericInputTransformerMessage,
};
use std::collections::HashMap;
use tokio::sync::mpsc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::*;

fn setup_plaintext_chunker_input_transformer(
    transformer_stream_sink: mpsc::Sender<GenericInputTransformerMessage>,
    transformer_stream_source_chan_size: usize,
    start_span: &Span,
    tracker: &TaskTracker,
) -> mpsc::Sender<GenericInputTransformerMessage> {
    let (plaintext_chunker_tx, plaintext_chunker_rx) =
        mpsc::channel(transformer_stream_source_chan_size);
    let mut plaintext_chunker_partitioner =
        PlaintextChunkerInputTransformer::new(plaintext_chunker_rx, transformer_stream_sink);
    {
        let start_span = start_span.clone();
        tracker.spawn(
            async move {
                plaintext_chunker_partitioner.run_transformer().await;
            }
            .instrument(
                error_span!(parent: start_span, "input transformer", typ = "PlaintextChunker",),
            ),
        );
        info!("PlaintextChunker input transformer setup completed");
    }
    plaintext_chunker_tx
}

fn setup_zstd_decompressor_input_transformer(
    transformer_stream_sink: mpsc::Sender<GenericInputTransformerMessage>,
    transformer_stream_source_chan_size: usize,
    start_span: &Span,
    tracker: &TaskTracker,
) -> mpsc::Sender<GenericInputTransformerMessage> {
    let (zstd_decompressor_tx, zstd_decompressor_rx) =
        mpsc::channel(transformer_stream_source_chan_size);
    let mut zstd_input_transformer =
        ZstdDecompressorInputTransformer::new(zstd_decompressor_rx, transformer_stream_sink, None);
    {
        let start_span = start_span.clone();
        tracker.spawn(
            async move {
                zstd_input_transformer.run_transformer().await;
            }
            .instrument(
                error_span!(parent: start_span, "input transformer", typ = "ZstdDecompressor",),
            ),
        );
        info!("ZstdDecompressor input transformer setup completed");
    }
    zstd_decompressor_tx
}

fn setup_gzip_decompressor_input_transformer(
    transformer_stream_sink: mpsc::Sender<GenericInputTransformerMessage>,
    transformer_stream_source_chan_size: usize,
    start_span: &Span,
    tracker: &TaskTracker,
) -> mpsc::Sender<GenericInputTransformerMessage> {
    let (gzip_decompressor_tx, gzip_decompressor_rx) =
        mpsc::channel(transformer_stream_source_chan_size);
    let mut gzip_input_transformer =
        GzipDecompressorInputTransformer::new(gzip_decompressor_rx, transformer_stream_sink);
    {
        let start_span = start_span.clone();
        tracker.spawn(
            async move {
                gzip_input_transformer.run_transformer().await;
            }
            .instrument(
                error_span!(parent: start_span, "input transformer", typ = "GzipDecompressor",),
            ),
        );
        info!("GzipDecompressor input transformer setup completed");
    }
    gzip_decompressor_tx
}

fn setup_generic_data_format_input_transformer(
    data_format: &GenericInputDataFormat,
    transformer_stream_sink: mpsc::Sender<GenericInputTransformerMessage>,
    start_span: &Span,
    tracker: &TaskTracker,
) -> mpsc::Sender<GenericInputTransformerMessage> {
    let source_to_chunker_chan_size = match data_format {
        GenericInputDataFormat::PlainText {
            input_stream_sink_chan_size,
        } => input_stream_sink_chan_size,
        GenericInputDataFormat::Zstd {
            transformer_sink_chan_size,
            ..
        } => transformer_sink_chan_size,
        GenericInputDataFormat::Gzip {
            transformer_sink_chan_size,
            ..
        } => transformer_sink_chan_size,
    };
    let plaintext_chunker_tx = setup_plaintext_chunker_input_transformer(
        transformer_stream_sink,
        *source_to_chunker_chan_size,
        start_span,
        tracker,
    );

    // TODO: write comments explaining flow of data
    match data_format {
        GenericInputDataFormat::PlainText { .. } => plaintext_chunker_tx,
        GenericInputDataFormat::Zstd {
            input_stream_to_transformer_source_chan_size,
            ..
        } => setup_zstd_decompressor_input_transformer(
            plaintext_chunker_tx,
            *input_stream_to_transformer_source_chan_size,
            start_span,
            tracker,
        ),
        GenericInputDataFormat::Gzip {
            input_stream_to_transformer_source_chan_size,
            ..
        } => setup_gzip_decompressor_input_transformer(
            plaintext_chunker_tx,
            *input_stream_to_transformer_source_chan_size,
            start_span,
            tracker,
        ),
    }
}

pub async fn setup_inputs_with_transformers(
    inputs_with_transformers: &HashMap<String, InputsWithInputTransformersType>,
    // TODO: need to finish this part to use the vec and stuff (refer other parts of code)
    buffered_input_tx: mpsc::Sender<GenericInputTransformerMessage>,
    tracker: &TaskTracker,
    cancel_token: &CancellationToken,
    start_span: &Span,
) {
    info!("setting up inputs");
    for (input_name, input) in inputs_with_transformers {
        match input {
            InputsWithInputTransformersType::RegularFiles { files, match_with_pattern_sets, data_format, input_stream_mmap_chunk_size_mb } => async {
                info!("setting up input");
                for file in files {
                    // TODO: write comments explaining flow of data
                    let reg_file_feeder_output_chan = setup_generic_data_format_input_transformer(
                        data_format,
                        buffered_input_tx.clone(),
                        start_span,
                        tracker,
                    );

                    let match_with_pattern_sets = match_with_pattern_sets.clone();
                    if match_with_pattern_sets.len() == 0 {
                        info!(%file, "file will be matched with all pattern sets");
                    } else {
                        info!(?match_with_pattern_sets, %file, "file will be matched with pattern sets");
                    }
                    let file = file.clone();
                    let cancel_token = cancel_token.clone();
                    let data_format = data_format.clone();
                    let feeder_mmap_chunk_size = input_stream_mmap_chunk_size_mb * 1024 * 1024;
                    tracker.spawn(
                        async move {
                            info!(typ = "RegularFiles", %data_format, %file, "input info");
                            RegularFileFeeder::new(file, match_with_pattern_sets).read_and_feed(reg_file_feeder_output_chan, feeder_mmap_chunk_size, cancel_token).await;
                        }
                        .instrument(error_span!(parent: start_span, "input", %input_name)),
                    );
                }
                info!("input setup completed");
            }.instrument(error_span!("input_setup", typ = %input)).await,
            InputsWithInputTransformersType::Stdin { match_with_pattern_sets, data_format } => async {
                info!("setting up input");

                // TODO: write comments explaining flow of data
                let stdin_feeder_output_chan = setup_generic_data_format_input_transformer(
                    data_format,
                    buffered_input_tx.clone(),
                    start_span,
                    tracker,
                );

                let match_with_pattern_sets = match_with_pattern_sets.clone();
                if match_with_pattern_sets.len() == 0 {
                    info!("data sent from stdin will be matched with all pattern sets");
                } else {
                    info!(?match_with_pattern_sets, "data sent from stdin will be matched with pattern sets");
                }
                let cancel_token = cancel_token.clone();
                let data_format = data_format.clone();
                tracker.spawn(
                    async move {
                        info!(typ = "Stdin", %data_format, "input info");
                        StdinFeeder::new(match_with_pattern_sets).read_data_and_feed(stdin_feeder_output_chan, cancel_token).await;
                    }
                    .instrument(error_span!(parent: start_span, "input", %input_name)),
                );
                info!("input setup completed");
            }.instrument(error_span!("input_setup", typ = %input)).await,
            InputsWithInputTransformersType::TCPSocket { bind_ip, bind_port, data_format, match_with_pattern_sets } => async {
                info!("setting up input");

                let input_stream_sink_chan_generator = {
                    let buffered_input_tx = buffered_input_tx.clone();
                    let data_format = data_format.clone();
                    let tracker = tracker.clone();
                    let start_span = start_span.clone();

                    move || {
                        let buffered_input_tx = buffered_input_tx.clone();
                        let tracker = tracker.clone();
                        let start_span = start_span.clone();
                        let data_format = data_format.clone();


                        let tcp_feeder_output_chan = match data_format {
                            TCPSocketInputDataFormat::PlainText {  .. } | TCPSocketInputDataFormat::Zstd { .. } | TCPSocketInputDataFormat::Gzip {.. } => {
                                let data_format = match data_format {
                                    TCPSocketInputDataFormat::PlainText { input_stream_sink_chan_size } => GenericInputDataFormat::PlainText { input_stream_sink_chan_size },
                                    TCPSocketInputDataFormat::Gzip { input_stream_to_transformer_source_chan_size, transformer_sink_chan_size } => GenericInputDataFormat::Gzip { input_stream_to_transformer_source_chan_size, transformer_sink_chan_size },
                                    TCPSocketInputDataFormat::Zstd { input_stream_to_transformer_source_chan_size, transformer_sink_chan_size } => GenericInputDataFormat::Zstd { input_stream_to_transformer_source_chan_size, transformer_sink_chan_size },
                                    _ => unreachable!(),
                                };
                                setup_generic_data_format_input_transformer(&data_format, buffered_input_tx, &start_span, &tracker)
                            }
                            TCPSocketInputDataFormat::FluentBitMsgPack | TCPSocketInputDataFormat::FluentBitMsgPackWithTag => {
                                buffered_input_tx
                            }
                        };

                        tcp_feeder_output_chan
                    }
                };

                let bind_ip = bind_ip.clone();
                let bind_port = bind_port.clone();
                let match_with_pattern_sets = match_with_pattern_sets.clone();
                let data_format = data_format.clone();
                let cancel_token = cancel_token.clone();
                let tracker_clone = tracker.clone();
                let start_span_clone = start_span.clone();
                match data_format {
                    TCPSocketInputDataFormat::FluentBitMsgPackWithTag => {
                        info!("data sent on socket will be matched with pattern sets based on 'tag' field");
                    }
                    _ => {
                        if match_with_pattern_sets.len() == 0 {
                            info!("data sent on socket will be matched with all pattern sets");
                        } else {
                            info!(?match_with_pattern_sets, "data sent on socket will be matched with pattern sets");
                        }
                    }
                }
                tracker.spawn(async move {
                    TCPSockFeeder::new(bind_ip, bind_port, data_format.into(), match_with_pattern_sets)
                        .run_server_and_feed(input_stream_sink_chan_generator, tracker_clone, cancel_token, start_span_clone).await;
                }.instrument(error_span!(parent: start_span,
                    "input", typ = "TCP", %data_format, role = "server", %bind_port)));
                info!("input setup completed");
            }.instrument(error_span!("input_setup", typ = %input, %bind_port)).await,
            InputsWithInputTransformersType::UnixSocket { path, data_format, match_with_pattern_sets } => async {
                info!("setting up input");

                let input_stream_sink_chan_generator = {
                    let buffered_input_tx = buffered_input_tx.clone();
                    let data_format = data_format.clone();
                    let tracker = tracker.clone();
                    let start_span = start_span.clone();

                    move || {
                        let buffered_input_tx = buffered_input_tx.clone();
                        let tracker = tracker.clone();
                        let start_span = start_span.clone();
                        let data_format = data_format.clone();

                        let unix_feeder_output_chan = setup_generic_data_format_input_transformer(
                            &data_format,
                            buffered_input_tx,
                            &start_span,
                            &tracker,
                        );

                        unix_feeder_output_chan
                    }
                };

                let path_clone = path.clone();
                let data_format = data_format.clone();
                let match_with_pattern_sets = match_with_pattern_sets.clone();
                if match_with_pattern_sets.len() == 0 {
                    info!("data sent on socket will be matched with all pattern sets");
                } else {
                    info!(?match_with_pattern_sets, "data sent on socket will be matched with pattern sets");
                }
                let cancel_token = cancel_token.clone();
                let tracker_clone = tracker.clone();
                let start_span_clone = start_span.clone();
                tracker.spawn(
                    async move {
                        UnixSockFeeder::new(path_clone, match_with_pattern_sets).run_server_and_feed(input_stream_sink_chan_generator, tracker_clone, cancel_token, start_span_clone)
                            .await;
                    }
                    .instrument(error_span!(parent: start_span,
                    "input", typ = "UnixSock", %data_format, role = "server", %path)),
                );
                info!("input setup completed");
            }.instrument(error_span!("input_setup", typ = %input, %path)).await,
            InputsWithInputTransformersType::UnixSocketClient { path, origin, data_format, match_with_pattern_sets } => async {
                info!("setting up input");

                // TODO: write comments explaining flow of data
                let reg_file_feeder_output_chan = setup_generic_data_format_input_transformer(
                    data_format,
                    buffered_input_tx.clone(),
                    start_span,
                    tracker,
                );

                let match_with_pattern_sets = match_with_pattern_sets.clone();
                if match_with_pattern_sets.len() == 0 {
                    info!("data sent on socket will be matched with all pattern sets");
                } else {
                    info!(?match_with_pattern_sets, "data sent on socket will be matched with pattern sets");
                }
                let path = path.clone();
                let origin = origin.clone();
                let cancel_token = cancel_token.clone();
                let data_format = data_format.clone();
                tracker.spawn(
                    async move {
                        info!(typ = "Unix Socket Client", %data_format, %path, %origin, "input info");
                        UnixSocketClient::new(path, match_with_pattern_sets).connect_and_feed(origin, reg_file_feeder_output_chan, cancel_token).await;
                    }
                    .instrument(error_span!(parent: start_span, "input", %input_name)),
                );
                info!("input setup completed");
            }.instrument(error_span!("input_setup", typ = %input)).await,
        }
    }
}
