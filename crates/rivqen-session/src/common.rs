// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The types that the legacy session and the RQP session share (WP-08 S4
//! contract): the time of a call (H-162), the ids of a session and of an
//! exchange, and the kinds of a transport failure.

use rivqen_model::limits::ResourceLimits;
use rivqen_model::time::{Instant, UnixTime};

/// The time of one call: the monotonic time for the timers and the diff
/// age (CL-04, CL-28), the wall time for the cache (store time, response
/// time, the end of a disabled period).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    /// Milliseconds on the monotonic clock of the adapter.
    pub mono: Instant,
    /// Seconds since the Unix epoch.
    pub wall: UnixTime,
}

/// The id of a session of one engine. Ids are never used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub u64);

/// The id of one request of a session (one per `Send`). A refresh sends a
/// new exchange; the answers of an older exchange are ignored (CL-35).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExchangeId(pub u64);

/// Why a request failed (CL-13 item 1, CL-18, CL-33).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportError {
    /// The connection was refused.
    Refused,
    /// A connection error other than TLS.
    Connection,
    /// A TLS error.
    Tls,
    /// A read error (before the head: CL-18; after it: CL-33).
    Read,
}

/// The deadlines of the network waits of a session, in milliseconds
/// (FSM-05; resource limits section 1: `timeoutConnect`,
/// `timeoutFirstByte`, `timeoutTotal`; DL-254).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deadlines {
    /// From the send of a request to its response head: the adapter cannot
    /// tell the connection from the first byte, so the smaller of
    /// `timeoutConnect` + `timeoutFirstByte` and `timeoutTotal`.
    pub head_ms: u64,
    /// From the send of a request to the end of its body (`timeoutTotal`).
    pub total_ms: u64,
    /// The progress deadline of a body that streams to the web view
    /// (DL-254): from its head or its last body byte to the next body byte
    /// (`timeoutFirstByte`). Only the legacy session reads it (a streamed
    /// legacy body, session FSM section 5); the RQP session buffers.
    pub progress_ms: u64,
}

impl Deadlines {
    /// The deadlines of checked resource limits.
    #[must_use]
    pub const fn from_limits(limits: &ResourceLimits) -> Self {
        let head = limits
            .timeout_connect_ms
            .saturating_add(limits.timeout_first_byte_ms);
        let total = limits.timeout_total_ms;
        Self {
            head_ms: if head < total { head } else { total },
            total_ms: total,
            progress_ms: limits.timeout_first_byte_ms,
        }
    }
}
