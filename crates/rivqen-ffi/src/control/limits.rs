// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The bounds of the engine object (WP-09 S2 T-05).

use rivqen_model::limits::ResourceLimits;
use rivqen_stream::StreamLimits;

/// The most sessions in the table of one engine (the `MAX_HANDLES` of the
/// core facade). Only `cancel` frees an entry (R-9).
pub const SESSIONS: usize = 2048;
/// The most open input streams of one session.
pub const INPUT_STREAMS: usize = 8;
/// The most output streams (documents and intercept answers) of one
/// session that the reader did not close.
pub const OUTPUT_STREAMS: usize = 8;
/// The most lookups of one session that wait for `CacheLookupDone`.
pub const LOOKUPS: usize = 4;
/// The smallest and the largest capacity of the stream registry.
pub const REGISTRY_MIN: usize = 4;
/// See [`REGISTRY_MIN`].
pub const REGISTRY_MAX: usize = 64;

/// The capacity of the registry: `maxActiveSessions` × 4, from
/// [`REGISTRY_MIN`] to [`REGISTRY_MAX`] (R-10 interim: the ×4 rule).
#[must_use]
pub fn registry_capacity(max_active_sessions: u32) -> usize {
    usize::try_from(max_active_sessions)
        .unwrap_or(usize::MAX)
        .saturating_mul(4)
        .clamp(REGISTRY_MIN, REGISTRY_MAX)
}

/// The stream sizes of an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizes {
    /// An input stream: `prefixBufferBytes` + `maxChunkBytes`.
    pub input: StreamLimits,
    /// Complete intercept answers use `maxDocumentBytes` for the size check.
    /// Live answers use the same prefix and chunk as `input`.
    pub intercept: StreamLimits,
}

impl Sizes {
    /// The sizes of `limits`; `None` when a limit does not fit `usize`.
    #[must_use]
    pub fn of(limits: &ResourceLimits) -> Option<Self> {
        let chunk = usize::try_from(limits.max_chunk_bytes).ok()?;
        Some(Self {
            input: StreamLimits {
                prefix_buffer_bytes: usize::try_from(limits.prefix_buffer_bytes).ok()?,
                max_chunk_bytes: chunk,
            },
            intercept: StreamLimits {
                prefix_buffer_bytes: usize::try_from(limits.max_document_bytes).ok()?,
                max_chunk_bytes: chunk,
            },
        })
    }
}
