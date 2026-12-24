// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The rules of `DocumentStream` (WP-09 S1 T-01; ADR-009 recommendation,
//! items 1 to 7; streaming section 5).

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use rivqen_model::error::ErrorCode;
use rivqen_stream::{DocumentStream, ReadOutcome, StreamLimits, StreamState};

const KIB: usize = 1024;

fn stream(prefix: usize, chunk: usize) -> DocumentStream {
    DocumentStream::new(StreamLimits {
        prefix_buffer_bytes: prefix,
        max_chunk_bytes: chunk,
    })
}

/// Bytes 0, 1, 2, ... (mod 251), so that order errors show.
fn doc(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

// --- bound ---------------------------------------------------------------

#[test]
fn stream_bound_default_limits() {
    let mut s = stream(512 * KIB, 64 * KIB);
    assert_eq!(s.free(), 576 * KIB);
    let body = doc(1024 * KIB);
    assert_eq!(s.write(&body), 576 * KIB);
    assert_eq!(s.free(), 0);
    assert_eq!(s.write(&body), 0);
    let mut buf = vec![0u8; 1024 * KIB];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(64 * KIB));
    assert_eq!(buf[..64 * KIB], body[..64 * KIB]);
    assert_eq!(s.free(), 64 * KIB);
    assert_eq!(s.write(&body[576 * KIB..]), 64 * KIB);
    assert_eq!(s.free(), 0);
}

#[test]
fn stream_bound_is_prefix_plus_chunk() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(20)), 12);
    assert_eq!(s.free(), 0);
    // A prefix of 0 still holds one chunk.
    let mut s = stream(0, 4);
    assert_eq!(s.write(&doc(20)), 4);
}

#[test]
fn stream_bound_sum_saturates() {
    let mut s = stream(usize::MAX, 4);
    assert_eq!(s.free(), usize::MAX);
    assert_eq!(s.write(&doc(10)), 10);
    assert_eq!(s.free(), usize::MAX - 10);
}

// --- write ---------------------------------------------------------------

#[test]
fn stream_write_takes_what_fits_in_order() {
    let mut s = stream(6, 2);
    let body = doc(12);
    assert_eq!(s.write(&body[..5]), 5);
    assert_eq!(s.free(), 3);
    assert_eq!(s.write(&body[5..]), 3);
    let mut buf = [0u8; 2];
    let mut got = Vec::new();
    while let ReadOutcome::Bytes(n) = s.read(&mut buf) {
        got.extend_from_slice(&buf[..n]);
    }
    assert_eq!(got, body[..8]);
}

#[test]
fn stream_write_empty_slice_gives_zero() {
    let mut s = stream(6, 2);
    assert_eq!(s.write(&[]), 0);
    assert_eq!(s.available(), 0);
    assert_eq!(s.copied_bytes(), 0);
    assert_eq!(s.state(), StreamState::Open);
}

#[test]
fn stream_write_full_gives_zero() {
    let mut s = stream(2, 2);
    assert_eq!(s.write(&doc(4)), 4);
    assert_eq!(s.write(&doc(1)), 0);
    assert_eq!(s.state(), StreamState::Open);
}

#[test]
fn stream_write_after_finish_gives_zero() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(3)), 3);
    s.finish();
    assert_eq!(s.free(), 0);
    assert_eq!(s.write(&doc(3)), 0);
    assert_eq!(s.available(), 3);
}

#[test]
fn stream_write_after_fail_gives_zero() {
    let mut s = stream(8, 4);
    s.fail(ErrorCode::TransportDisconnected);
    assert_eq!(s.free(), 0);
    assert_eq!(s.write(&doc(3)), 0);
    assert_eq!(s.copied_bytes(), 0);
}

#[test]
fn stream_write_after_close_gives_zero() {
    let mut s = stream(8, 4);
    s.close();
    assert_eq!(s.free(), 0);
    assert_eq!(s.write(&doc(3)), 0);
    assert_eq!(s.copied_bytes(), 0);
}

// --- read ----------------------------------------------------------------

#[test]
fn stream_read_at_most_max_chunk() {
    let mut s = stream(16, 4);
    assert_eq!(s.write(&doc(10)), 10);
    let mut buf = [0u8; 100];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
    assert_eq!(buf[..4], doc(4)[..]);
    assert_eq!(buf[4], 0, "no byte after the count");
}

#[test]
fn stream_read_at_most_buf_len() {
    let mut s = stream(16, 4);
    assert_eq!(s.write(&doc(10)), 10);
    let mut buf = [0u8; 3];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(3));
    assert_eq!(buf, [0, 1, 2]);
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(3));
    assert_eq!(buf, [3, 4, 5]);
}

#[test]
fn stream_read_at_most_pending() {
    let mut s = stream(16, 8);
    assert_eq!(s.write(&doc(2)), 2);
    let mut buf = [9u8; 8];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(2));
    assert_eq!(buf, [0, 1, 9, 9, 9, 9, 9, 9]);
    assert_eq!(s.read(&mut buf), ReadOutcome::Pending);
}

#[test]
fn stream_read_empty_buf_gives_pending_when_bytes_wait() {
    let mut s = stream(16, 8);
    assert_eq!(s.write(&doc(5)), 5);
    s.finish();
    assert_eq!(s.read(&mut []), ReadOutcome::Pending);
    assert_eq!(s.available(), 5, "no byte left the stream");
    assert_eq!(s.copied_bytes(), 5);
}

#[test]
fn stream_read_available_matches_next_read() {
    let mut s = stream(16, 4);
    assert_eq!(s.available(), 0);
    assert_eq!(s.write(&doc(6)), 6);
    assert_eq!(s.available(), 4);
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
    assert_eq!(s.available(), 2);
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(2));
    assert_eq!(s.available(), 0);
}

#[test]
fn stream_read_keeps_order_across_wrap() {
    // Interleave so that the ring buffer wraps.
    let mut s = stream(5, 2);
    let body = doc(200);
    let mut sent = 0;
    let mut got = Vec::new();
    let mut buf = [0u8; 3];
    while got.len() < body.len() {
        sent += s.write(&body[sent..(sent + 4).min(body.len())]);
        if let ReadOutcome::Bytes(n) = s.read(&mut buf) {
            got.extend_from_slice(&buf[..n]);
        }
    }
    assert_eq!(got, body);
}

// --- end -----------------------------------------------------------------

#[test]
fn stream_end_pending_when_open_and_empty() {
    let mut s = stream(8, 4);
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Pending);
    assert_eq!(s.write(&doc(2)), 2);
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(2));
    assert_eq!(s.read(&mut buf), ReadOutcome::Pending);
    assert_eq!(s.state(), StreamState::Open);
}

#[test]
fn stream_end_only_after_the_last_byte() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(6)), 6);
    s.finish();
    assert_eq!(s.state(), StreamState::Finished);
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(2));
    assert_eq!(s.read(&mut buf), ReadOutcome::End);
}

#[test]
fn stream_end_for_ever() {
    let mut s = stream(8, 4);
    s.finish();
    let mut buf = [0u8; 4];
    for _ in 0..5 {
        assert_eq!(s.read(&mut buf), ReadOutcome::End);
    }
    assert_eq!(s.read(&mut []), ReadOutcome::End);
    s.finish();
    assert_eq!(s.read(&mut buf), ReadOutcome::End);
    assert_eq!(s.state(), StreamState::Finished);
}

#[test]
fn stream_end_then_fail_keeps_end() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(1)), 1);
    s.finish();
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(1));
    assert_eq!(s.read(&mut buf), ReadOutcome::End);
    s.fail(ErrorCode::IntegrityError);
    assert_eq!(s.state(), StreamState::Finished);
    assert_eq!(s.read(&mut buf), ReadOutcome::End);
}

// --- fail ----------------------------------------------------------------

#[test]
fn stream_fail_never_end() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(6)), 6);
    s.fail(ErrorCode::TransportDisconnected);
    assert_eq!(
        s.state(),
        StreamState::Failed(ErrorCode::TransportDisconnected)
    );
    assert_eq!(s.available(), 0, "pending bytes are dropped");
    let mut buf = [0u8; 4];
    let failed = ReadOutcome::Failed(ErrorCode::TransportDisconnected);
    assert_eq!(s.read(&mut buf), failed);
    assert_eq!(buf, [0; 4], "no byte after a fail");
    // A later finish or fail changes nothing: the first code stays.
    s.finish();
    s.fail(ErrorCode::IntegrityError);
    assert_eq!(s.read(&mut buf), failed);
    assert_eq!(s.read(&mut []), failed);
    assert_eq!(
        s.state(),
        StreamState::Failed(ErrorCode::TransportDisconnected)
    );
}

#[test]
fn stream_fail_after_finish_before_end() {
    // The core checks the whole document after `finish`: a failed check
    // must reach the reader as an error, never as an end (ADR-009 item 5).
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(6)), 6);
    s.finish();
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
    s.fail(ErrorCode::IntegrityError);
    assert_eq!(
        s.read(&mut buf),
        ReadOutcome::Failed(ErrorCode::IntegrityError)
    );
}

#[test]
fn stream_fail_after_finish_with_no_byte_left() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(2)), 2);
    s.finish();
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(2));
    // The reader did not see End yet.
    s.fail(ErrorCode::IntegrityError);
    assert_eq!(
        s.read(&mut buf),
        ReadOutcome::Failed(ErrorCode::IntegrityError)
    );
}

#[test]
fn stream_new_zero_chunk_fails_closed() {
    let mut s = stream(64, 0);
    assert_eq!(s.state(), StreamState::Failed(ErrorCode::ConfigInvalid));
    assert_eq!(s.free(), 0);
    assert_eq!(s.write(&doc(4)), 0);
    let mut buf = [0u8; 4];
    assert_eq!(
        s.read(&mut buf),
        ReadOutcome::Failed(ErrorCode::ConfigInvalid)
    );
    assert_eq!(s.limits().max_chunk_bytes, 0, "limits as given");
}

// --- close ---------------------------------------------------------------

#[test]
fn stream_close_drops_the_buffer() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(6)), 6);
    s.close();
    assert_eq!(s.state(), StreamState::Closed);
    assert_eq!(s.available(), 0);
    assert_eq!(s.free(), 0);
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Closed);
    assert_eq!(buf, [0; 4]);
    assert_eq!(s.read(&mut []), ReadOutcome::Closed);
}

#[test]
fn stream_close_twice_is_the_same() {
    let mut s = stream(8, 4);
    assert_eq!(s.write(&doc(3)), 3);
    s.close();
    let first = format!("{s:?}");
    s.close();
    assert_eq!(format!("{s:?}"), first);
    assert_eq!(s.read(&mut [0u8; 4]), ReadOutcome::Closed);
}

#[test]
fn stream_close_wins_over_every_state() {
    let mut buf = [0u8; 4];
    let mut finished = stream(8, 4);
    finished.finish();
    let mut ended = stream(8, 4);
    ended.finish();
    assert_eq!(ended.read(&mut buf), ReadOutcome::End);
    let mut failed = stream(8, 4);
    failed.fail(ErrorCode::TimeoutTotal);
    for mut s in [finished, ended, failed] {
        s.close();
        assert_eq!(s.state(), StreamState::Closed);
        assert_eq!(s.read(&mut buf), ReadOutcome::Closed);
    }
}

#[test]
fn stream_close_then_finish_or_fail_changes_nothing() {
    let mut s = stream(8, 4);
    s.close();
    s.finish();
    assert_eq!(s.state(), StreamState::Closed);
    s.fail(ErrorCode::TimeoutTotal);
    assert_eq!(s.state(), StreamState::Closed);
    assert_eq!(s.read(&mut [0u8; 4]), ReadOutcome::Closed);
}

// --- copied bytes --------------------------------------------------------

#[test]
fn stream_copied_bytes_counts_write_and_read_once() {
    let mut s = stream(8, 4);
    assert_eq!(s.copied_bytes(), 0);
    assert_eq!(s.write(&doc(20)), 12);
    assert_eq!(s.copied_bytes(), 12, "only the bytes taken");
    let mut buf = [0u8; 3];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(3));
    assert_eq!(s.copied_bytes(), 15);
    assert_eq!(s.read(&mut []), ReadOutcome::Pending);
    assert_eq!(s.copied_bytes(), 15, "no copy, no count");
    s.close();
    assert_eq!(s.copied_bytes(), 15, "close keeps the count");
}

// --- limits and Debug ----------------------------------------------------

#[test]
fn stream_limits_as_given() {
    let limits = StreamLimits {
        prefix_buffer_bytes: 512 * KIB,
        max_chunk_bytes: 16 * KIB,
    };
    assert_eq!(DocumentStream::new(limits).limits(), limits);
}

#[test]
fn stream_debug_exact_text() {
    let mut s = stream(8, 4);
    // Bytes of a document with a marker that must never show in Debug.
    assert_eq!(s.write(b"SECRETab"), 8);
    let mut buf = [0u8; 4];
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
    let text = format!("{s:?}");
    assert_eq!(
        text,
        "DocumentStream { state: Open, end_read: false, pending: 4, bound: 12, copied_bytes: 12, \
         limits: StreamLimits { prefix_buffer_bytes: 8, max_chunk_bytes: 4 } }"
    );
    assert!(!text.contains("SECRET"));
    s.finish();
    assert_eq!(s.read(&mut buf), ReadOutcome::Bytes(4));
    assert_eq!(s.read(&mut buf), ReadOutcome::End);
    assert_eq!(
        format!("{s:?}"),
        "DocumentStream { state: Finished, end_read: true, pending: 0, bound: 12, copied_bytes: 16, \
         limits: StreamLimits { prefix_buffer_bytes: 8, max_chunk_bytes: 4 } }"
    );
    let mut f = stream(8, 4);
    f.fail(ErrorCode::IntegrityError);
    assert_eq!(
        format!("{f:?}"),
        "DocumentStream { state: Failed(IntegrityError), end_read: false, pending: 0, bound: 12, \
         copied_bytes: 0, limits: StreamLimits { prefix_buffer_bytes: 8, max_chunk_bytes: 4 } }"
    );
}
