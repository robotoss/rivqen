// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The status codes of the byte channel and the numbers of the catalog
//! codes (WP-09 S1 T-06).
//!
//! The one place of these values: `include/rivqen_stream.h` has the same
//! names and values, and the test `ffi_header` checks that the two are
//! equal. The values are a proposal for the ABI record (Q-A of WP-09): a
//! change is one edit here and one in the header.
//!
//! A status of 0 or more says that the stream can still give or take bytes
//! later; a negative status says that it never will (or that the call was
//! wrong). So a failure is never [`END`] (ADR-009 item 5).

use rivqen_model::error::ErrorCode;

/// The call moved bytes (`read`, `write`) or gave the count (`available`),
/// or the stream is closed (`close`).
pub const OK: i32 = 0;
/// `read`: every byte of the complete document was read; every later read
/// gives `END` again. `write`: the stream is complete and takes no byte.
pub const END: i32 = 1;
/// `read`: no byte now and no end. `write`: the buffer of the stream is
/// full. Call again after the next network event or the next read
/// (ADR-009 item 3). Never the answer to a capacity or a length of 0.
pub const PENDING: i32 = 2;
/// The handle names no stream of the registry: it was closed, or the
/// registry never gave it (FFI-02).
pub const CLOSED: i32 = -1;
/// The producer failed the stream. The out value is the number of the
/// catalog code ([`error_number`]). Every later `read` gives the same.
pub const FAILED: i32 = -2;
/// A null pointer, a capacity or a length of 0, or a length above
/// `isize::MAX`. The stream does not change.
pub const INVALID_ARGUMENT: i32 = -3;
/// A panic was caught at the boundary, now or in an earlier call. The
/// registry is closed for ever: every later call on it gives `PANIC`
/// (fail closed, DL-243, DL-244).
pub const PANIC: i32 = -4;

/// Every status with its name in the header (without the prefix
/// `RQ_STREAM_`).
pub const STATUSES: [(&str, i32); 7] = [
    ("OK", OK),
    ("END", END),
    ("PENDING", PENDING),
    ("CLOSED", CLOSED),
    ("FAILED", FAILED),
    ("INVALID_ARGUMENT", INVALID_ARGUMENT),
    ("PANIC", PANIC),
];

/// The number of a catalog code in the out value of [`FAILED`]: 1 to 20
/// in the order of [`ErrorCode::ALL`] of today. A number never changes its
/// code; a new code gets the next free number. The header has each number
/// as `RQ_STREAM_ERROR_<code>`.
#[must_use]
pub const fn error_number(code: ErrorCode) -> usize {
    match code {
        ErrorCode::ProtocolUnsupported => 1,
        ErrorCode::ManifestInvalid => 2,
        ErrorCode::PatchInvalid => 3,
        ErrorCode::IntegrityError => 4,
        ErrorCode::PatchContentRejected => 5,
        ErrorCode::RqpMarkupLimit => 6,
        ErrorCode::CacheCorrupted => 7,
        ErrorCode::AuthPartitionChanged => 8,
        ErrorCode::TlsError => 9,
        ErrorCode::OriginNotAllowed => 10,
        ErrorCode::WebviewCapabilityMissing => 11,
        ErrorCode::TransportDisconnected => 12,
        ErrorCode::MemoryBudgetExceeded => 13,
        ErrorCode::PatchTooLarge => 14,
        ErrorCode::DocumentTooLarge => 15,
        ErrorCode::TimeoutFirstByte => 16,
        ErrorCode::TimeoutTotal => 17,
        ErrorCode::ConfigInvalid => 19,
        ErrorCode::StorageUnavailable => 20,
        // 18 is INTERNAL_ERROR. A code that this table does not know yet
        // (`ErrorCode` is `non_exhaustive`) also reads as INTERNAL_ERROR:
        // still a failure, never an end. For the 20 codes of today only
        // `InternalError` comes here: the test
        // `ffi_stream_error_numbers_cover_the_catalog` checks that every
        // code of `ErrorCode::ALL` has its own number, so a new code fails
        // that test first.
        _ => 18,
    }
}
