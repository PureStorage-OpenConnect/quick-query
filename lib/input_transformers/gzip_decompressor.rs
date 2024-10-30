// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements the GZIP decompressor
//!
//! - if stream is incomplete, then error will be returned
//! - multiple files can be sent over a single the stream

use std::sync::OnceLock;

use async_compression::tokio::bufread::GzipDecoder;
use bytes::BytesMut;
use tokio::{io::AsyncReadExt, sync::mpsc};
use tokio_util::io::StreamReader;
use tracing::*;

use crate::{DataContainer, GenericInputTransformerMessage, SharedBytesSlice};

const MAX_CHUNK_SIZE: usize = 128 * 1024; // 128KB

/// TODO
pub struct GzipDecompressorInputTransformer {
    message_receiver: mpsc::Receiver<GenericInputTransformerMessage>,
    message_sender: mpsc::Sender<GenericInputTransformerMessage>,
    max_chunk_size: usize,
}

impl GzipDecompressorInputTransformer {
    /// Create a new instance of the BufferedInputInputTransformer
    pub fn new(
        message_receiver: mpsc::Receiver<GenericInputTransformerMessage>,
        message_sender: mpsc::Sender<GenericInputTransformerMessage>,
        // max_chunk_size: usize,
    ) -> Self {
        Self {
            message_receiver,
            message_sender,
            max_chunk_size: MAX_CHUNK_SIZE,
        }
    }

    /// Start the transformer
    pub async fn run_transformer(&mut self) {
        info!("receiving input data and transforming...");

        // TODO: this may be optimized further, since we don't expect following to change, so we reuse
        let match_with_pattern_sets_val = OnceLock::new();
        let metadata_origin_val = OnceLock::new();
        let metadata_input_uuid_val = OnceLock::new();

        let message_receiver_ref = &mut self.message_receiver;
        let match_with_pattern_sets_val_ref = &match_with_pattern_sets_val;
        let metadata_origin_val_ref = &metadata_origin_val;
        let metadata_input_uuid_ref = &metadata_input_uuid_val;

        let read_stream = async_stream::stream! {
            if false { // just a weird way to ensure the `Err` type is known to compiler
                yield Err(std::io::Error::from(std::io::ErrorKind::Other));
            }
            while let Some(GenericInputTransformerMessage {
                match_with_pattern_sets,
                data,
                metadata_origin,
                metadata_input_uuid,
            }) = message_receiver_ref.recv().await
            {
                match_with_pattern_sets_val_ref.get_or_init(|| {
                    match_with_pattern_sets.clone()
                });
                metadata_origin_val_ref.get_or_init(|| {
                    metadata_origin.clone()
                });
                metadata_input_uuid_ref.get_or_init(|| {
                    metadata_input_uuid.clone()
                });

                match data {
                    DataContainer::SingleLine(_) => unreachable!("GzipDecompressorInputTransformer should not receive DataContainer::SingleLine"),
                    DataContainer::SingleLinesCollection(_) => unreachable!("GzipDecompressorInputTransformer should not receive DataContainer::MultipleSingleLines"),
                    DataContainer::ProcessedContiguousLines(_) => unreachable!("GzipDecompressorInputTransformer should not receive DataContainer::ProcessedContiguousLines"),
                    DataContainer::UnprocessedContiguousLines(_) => unreachable!("GzipDecompressorInputTransformer should not receive DataContainer::UnprocessedContiguousLines"),
                    DataContainer::UnprocessedBytes(data) => {
                        // TODO: check if better with tokio::cursor
                        yield Ok(std::io::Cursor::new(data.0));
                    },
                }
            }
        };
        let mut decoder = GzipDecoder::new(StreamReader::new(read_stream));
        decoder.multiple_members(true);
        tokio::pin!(decoder);

        let mut buf = BytesMut::with_capacity(self.max_chunk_size);
        loop {
            match decoder.read_buf(&mut buf).await {
                Ok(len) => {
                    if len == 0 {
                        break;
                    }
                    let data = buf.split().freeze();

                    self.message_sender
                        .send(GenericInputTransformerMessage {
                            match_with_pattern_sets: match_with_pattern_sets_val
                                .get()
                                .unwrap()
                                .clone(),
                            data: DataContainer::UnprocessedBytes(SharedBytesSlice::from(data)),
                            metadata_origin: metadata_origin_val.get().unwrap().clone(),
                            metadata_input_uuid: metadata_input_uuid_val.get().unwrap().clone(),
                        })
                        .await
                        .unwrap();
                }
                Err(e) => {
                    error!("error decompressing data: {}", e);
                    break;
                }
            }
        }

        info!("no more data to transform. stopping transformer");
    }
}
