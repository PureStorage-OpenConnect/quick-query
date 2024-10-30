// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! The default input plugins to use in QQ
//!
//! The current default input plugins are:
//! - QQHyperscanPCREMatcher

mod hyperscan_pcre_matcher;

pub use hyperscan_pcre_matcher::*;
