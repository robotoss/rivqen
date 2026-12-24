// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The value types of the document stream (WP-09 S1 contract; the architect
//! owns this file).

use rivqen_model::error::ErrorCode;

/// The two limits of one stream (resource limits: `prefixBufferBytes`,
/// `maxChunkBytes`). The session builds it from the checked limits of the
/// engine configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamLimits {
    /// The size of the prefix buffer in bytes.
    pub prefix_buffer_bytes: usize,
    /// The largest chunk in bytes.
    pub max_chunk_bytes: usize,
}

/// The result of one `read` into a buffer of the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadOutcome {
    /// This many bytes (1 or more) are now at the start of the buffer.
    Bytes(usize),
    /// No byte now and no end: the reader waits for the next network event.
    Pending,
    /// Every byte of the complete document was read. Every later read
    /// gives `End` again.
    End,
    /// The producer failed with this catalog code. The reader got no end
    /// and gets none. Every later read gives the same value.
    Failed(ErrorCode),
    /// The reader closed the stream before. Every later read gives
    /// `Closed`.
    Closed,
}

/// Where a stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamState {
    /// The producer can write.
    Open,
    /// The producer finished; the reader can still read pending bytes.
    Finished,
    /// The producer failed with this catalog code.
    Failed(ErrorCode),
    /// The reader closed the stream; the buffer is dropped.
    Closed,
}
