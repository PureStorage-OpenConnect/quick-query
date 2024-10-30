// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! The default input plugins to use in QQ
//!
//! The current default input plugins are:
//! - RegularFiles
//! - Stdin
//! - TCPSocket
//! - UnixSocket

mod lines_block_codec;
mod regular_files;
mod stdin;
mod tcp_socket;
mod unix_socket;
mod unix_socket_client;

pub use lines_block_codec::*;
pub use regular_files::*;
pub use stdin::*;
pub use tcp_socket::*;
pub use unix_socket::*;
pub use unix_socket_client::*;
