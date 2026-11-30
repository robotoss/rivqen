// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Rivqen document stream (WP-09 S1 contract; ADR-009, streaming sections 2
//! to 5).
//!
//! One [`DocumentStream`] carries the bytes of one document from a producer
//! (the network body, or a document that the core holds) to one reader (the
//! web view, through the byte channel of the FFI). It is sans-I/O: the
//! producer calls `write`, `finish` or `fail`; the reader calls `read` with
//! a buffer that it owns, or `close`. No call blocks and no call keeps a
//! reference to a buffer of the caller.
//!
//! Rules (ADR-009 recommendation, items 1 to 7):
//!
//! - the stream holds at most `prefix_buffer_bytes + max_chunk_bytes` bytes
//!   that nobody read yet; `write` takes only the bytes that fit
//!   (backpressure);
//! - a read with no byte and no end gives [`ReadOutcome::Pending`];
//! - a failure is [`ReadOutcome::Failed`], never [`ReadOutcome::End`]: a
//!   body that ends early never looks like a complete document;
//! - the bytes come out in the order of the `write` calls.
//!
//! The public items of [`types`] are the contract of the lanes T-01 and
//! T-06: T-01 writes [`DocumentStream`] in the module `stream`.

#![forbid(unsafe_code)]

mod stream;
pub mod types;

pub use stream::DocumentStream;
pub use types::{ReadOutcome, StreamLimits, StreamState};
