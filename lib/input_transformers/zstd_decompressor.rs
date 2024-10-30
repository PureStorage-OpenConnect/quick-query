// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements the Zstd decompressor
//!
//! - if stream is incomplete, then error will be returned
//! - multiple files can be sent over a single the stream

use std::sync::OnceLock;

use async_compression::tokio::bufread::ZstdDecoder;
use bytes::BytesMut;
use tokio::{
    io::AsyncReadExt,
    sync::mpsc::{self},
};
use tokio_util::io::StreamReader;
use tracing::*;

use crate::{DataContainer, GenericInputTransformerMessage, SharedBytesSlice};

// (13 is the ratio factor we've observed in the decompresion of ZSTD, for chunks of 128 KB)
const DEFAULT_DECODED_BUFFER_PREDICTED_SIZE: usize = 128 * 1024 * 13; // = 128KB * 13 = 2MB

/// TODO
pub struct ZstdDecompressorInputTransformer {
    message_receiver: mpsc::Receiver<GenericInputTransformerMessage>,
    message_sender: mpsc::Sender<GenericInputTransformerMessage>,
    /// the decoded buffer will be maintained at the predicted size,
    /// in order to prevent frequent allocations by the Zstd decoder
    decoded_buffer_predicted_size: usize,
}

impl ZstdDecompressorInputTransformer {
    /// Create a new instance of the BufferedInputInputTransformer
    pub fn new(
        message_receiver: mpsc::Receiver<GenericInputTransformerMessage>,
        message_sender: mpsc::Sender<GenericInputTransformerMessage>,
        decoded_buffer_predicted_size: Option<usize>,
    ) -> Self {
        Self {
            message_receiver,
            message_sender,
            decoded_buffer_predicted_size: decoded_buffer_predicted_size
                .unwrap_or(DEFAULT_DECODED_BUFFER_PREDICTED_SIZE),
        }
    }

    /// Start the transformer
    pub async fn run_transformer(&mut self) {
        info!("receiving input data and transforming...");

        let mut total_data_sent = 0usize;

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
            let total_data_received = 0usize;
            let mut total_data_received = scopeguard::guard(total_data_received, |total_data_received| {
                debug!(?total_data_received, "total data received (i.e. compressed data)");
            });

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
                    DataContainer::SingleLine(_) => unreachable!("ZstdDecompressorInputTransformer should not receive DataContainer::SingleLine"),
                    DataContainer::SingleLinesCollection(_) => unreachable!("ZstdDecompressorInputTransformer should not receive DataContainer::MultipleSingleLines"),
                    DataContainer::ProcessedContiguousLines(_) => unreachable!("ZstdDecompressorInputTransformer should not receive DataContainer::ProcessedContiguousLines"),
                    DataContainer::UnprocessedContiguousLines(_) => unreachable!("ZstdDecompressorInputTransformer should not receive DataContainer::UnprocessedContiguousLines"),
                    DataContainer::UnprocessedBytes(data) => {
                        *total_data_received += data.0.len();
                        yield Ok(std::io::Cursor::new(data.0));
                    },
                }
            }
        };

        // WARNING: It seem like ZstdDecoder silently ignores all the frames
        // that comes after the first frame in a zstd stream, if
        // `multiple_members` is not set to `true`.
        // Also, setting `multiple_members` to `true` doesn't mean you can send multiple files.
        // It looks like the decoder just stops getting data after the first file, and seems to
        // be in some kind of deadlock.
        let mut decoder = ZstdDecoder::new(StreamReader::new(read_stream));
        decoder.multiple_members(true);
        tokio::pin!(decoder);

        let mut buf = BytesMut::with_capacity(self.decoded_buffer_predicted_size);
        loop {
            match decoder.read_buf(&mut buf).await {
                Ok(len) => {
                    if len == 0 {
                        break;
                    }
                    let data = buf.split().freeze();

                    total_data_sent += data.len();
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
                        .unwrap(); //TODO: handle error

                    buf.reserve(self.decoded_buffer_predicted_size - buf.len());
                }
                Err(e) => {
                    error!("error decompressing data: {}", e);
                    break;
                }
            }
        }

        debug!(?total_data_sent, "total data sent (i.e. decompressed data)");
        info!("no more data to transform. stopping transformer");
    }
}
