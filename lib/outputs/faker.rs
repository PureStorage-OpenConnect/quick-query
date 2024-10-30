// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements fake writer

use tokio::sync::mpsc;
use tracing::*;

use crate::GenericWriterMessage;

/// FakeWriter is a fake writer that discards all data it receives
pub struct FakeWriter {
    //TODO: add UUID to identify individual writers
    message_receiver: mpsc::Receiver<GenericWriterMessage>,
}

impl FakeWriter {
    /// Create a new instance of the FakeWriter
    pub fn new(message_receiver: mpsc::Receiver<GenericWriterMessage>) -> Self {
        Self { message_receiver }
    }

    /// Start the writer
    pub async fn write_captured_data(&mut self) {
        info!("receiving captured data");
        warn!("captured data will be discarded");
        while let Some(_) = self.message_receiver.recv().await {}
        info!("no more data to write. stopping writer");
    }
}
