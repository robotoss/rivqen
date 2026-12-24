// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Properties of `DocumentStream` (WP-09 S1 T-01; ADR-009 verification 1 to
//! 3; streaming section 5). Small limits so that the bound, the wrap of the
//! ring buffer and an empty buffer happen often.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use rivqen_model::error::ErrorCode;
use rivqen_stream::{DocumentStream, ReadOutcome, StreamLimits, StreamState};

fn config() -> ProptestConfig {
    ProptestConfig {
        // Match the byte channel properties under the interpreter.
        cases: if cfg!(miri) { 4 } else { 512 },
        rng_seed: RngSeed::Fixed(9),
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn doc(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// One call of a producer or a reader.
#[derive(Debug, Clone)]
enum Op {
    /// Write the next bytes of the document, this many at most.
    Write(usize),
    /// Read with a buffer of this size.
    Read(usize),
    Finish,
    Fail(ErrorCode),
    Close,
}

fn code() -> impl Strategy<Value = ErrorCode> {
    prop::sample::select(ErrorCode::ALL.to_vec())
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (0usize..40).prop_map(Op::Write),
        6 => (0usize..40).prop_map(Op::Read),
        1 => Just(Op::Finish),
        1 => code().prop_map(Op::Fail),
        1 => Just(Op::Close),
    ]
}

/// Writes and reads only.
fn io_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0usize..40).prop_map(Op::Write),
        (0usize..40).prop_map(Op::Read),
    ]
}

fn limits() -> impl Strategy<Value = StreamLimits> {
    (0usize..48, 1usize..16).prop_map(|(prefix, chunk)| StreamLimits {
        prefix_buffer_bytes: prefix,
        max_chunk_bytes: chunk,
    })
}

/// Checks one read against the rules and gives the bytes it read.
fn check_read(
    s: &mut DocumentStream,
    size: usize,
    chunk: usize,
) -> Result<(ReadOutcome, Vec<u8>), TestCaseError> {
    let available = s.available();
    let mut buf = vec![0u8; size];
    let out = s.read(&mut buf);
    if let ReadOutcome::Bytes(n) = out {
        prop_assert!(n >= 1 && n <= size.min(chunk));
        prop_assert!(n == available.min(size));
        return Ok((out, buf[..n].to_vec()));
    }
    Ok((out, Vec::new()))
}

proptest! {
    #![proptest_config(config())]

    /// ADR-009 verification 1: the bytes read equal the bytes written, in
    /// order, for any write sizes, read buffer sizes and interleaving.
    #[test]
    fn stream_prop_bytes_equal_for_any_split(
        limits in limits(),
        len in 0usize..600,
        ops in prop::collection::vec(io_op(), 0..80),
        tail_read in 1usize..40,
    ) {
        let body = doc(len);
        let mut s = DocumentStream::new(limits);
        let mut sent = 0usize;
        let mut got = Vec::new();
        let chunk = limits.max_chunk_bytes;
        for op in ops {
            match op {
                Op::Write(n) => {
                    let end = (sent + n).min(body.len());
                    let free = s.free();
                    let taken = s.write(&body[sent..end]);
                    prop_assert_eq!(taken, (end - sent).min(free));
                    sent += taken;
                }
                Op::Read(size) => {
                    let (out, bytes) = check_read(&mut s, size, chunk)?;
                    prop_assert_ne!(out, ReadOutcome::End);
                    got.extend(bytes);
                }
                Op::Finish | Op::Fail(_) | Op::Close => unreachable!(),
            }
        }
        // Drive the rest: write what fits, read one chunk. Each round moves
        // at least one byte, so the loop is bounded.
        let mut rounds = 0;
        while sent < body.len() {
            sent += s.write(&body[sent..]);
            let (out, bytes) = check_read(&mut s, tail_read, chunk)?;
            prop_assert!(matches!(out, ReadOutcome::Bytes(_)));
            got.extend(bytes);
            rounds += 1;
            prop_assert!(rounds <= body.len() + 1);
        }
        s.finish();
        loop {
            let (out, bytes) = check_read(&mut s, tail_read, chunk)?;
            got.extend(bytes);
            if out == ReadOutcome::End {
                break;
            }
            prop_assert!(matches!(out, ReadOutcome::Bytes(_)));
            rounds += 1;
            prop_assert!(rounds <= 2 * body.len() + 2);
        }
        prop_assert_eq!(&got, &body);
        prop_assert_eq!(s.copied_bytes(), 2 * body.len() as u64);
        prop_assert_eq!(s.read(&mut [0u8; 8]), ReadOutcome::End);
    }

    /// ADR-009 verification 3: with a slow reader, pending bytes never go
    /// above `prefix_buffer_bytes + max_chunk_bytes`, after every call.
    #[test]
    fn stream_prop_bound_holds(
        limits in limits(),
        ops in prop::collection::vec(
            prop_oneof![4 => (0usize..60).prop_map(Op::Write), 1 => (0usize..8).prop_map(Op::Read)],
            0..120,
        ),
    ) {
        let bound = limits.prefix_buffer_bytes + limits.max_chunk_bytes;
        let mut s = DocumentStream::new(limits);
        let mut pending = 0usize;
        for op in ops {
            match op {
                Op::Write(n) => pending += s.write(&doc(n)),
                Op::Read(size) => {
                    if let (ReadOutcome::Bytes(n), _) =
                        check_read(&mut s, size, limits.max_chunk_bytes)?
                    {
                        pending -= n;
                    }
                }
                Op::Finish | Op::Fail(_) | Op::Close => unreachable!(),
            }
            prop_assert!(pending <= bound);
            prop_assert_eq!(s.free(), bound - pending);
            prop_assert_eq!(s.available(), pending.min(limits.max_chunk_bytes));
        }
    }

    /// ADR-009 verification 2: a fail at any position before the reader saw
    /// `End` gives no `End` after it; every later read gives the first code.
    #[test]
    fn stream_prop_fail_never_end(
        limits in limits(),
        before in prop::collection::vec(io_op(), 0..40),
        finish_first in any::<bool>(),
        first in code(),
        after in prop::collection::vec(any_op(), 0..40),
    ) {
        let mut s = DocumentStream::new(limits);
        let body = doc(200);
        for op in before {
            match op {
                Op::Write(n) => {
                    let _ = s.write(&body[..n]);
                }
                Op::Read(size) => {
                    let mut buf = vec![0u8; size];
                    prop_assert_ne!(s.read(&mut buf), ReadOutcome::End);
                }
                Op::Finish | Op::Fail(_) | Op::Close => unreachable!(),
            }
        }
        if finish_first {
            s.finish();
        }
        s.fail(first);
        prop_assert_eq!(s.state(), StreamState::Failed(first));
        for op in after {
            match op {
                Op::Write(n) => prop_assert_eq!(s.write(&body[..n]), 0),
                Op::Read(size) => {
                    let mut buf = vec![0u8; size];
                    prop_assert_eq!(s.read(&mut buf), ReadOutcome::Failed(first));
                }
                Op::Finish => s.finish(),
                Op::Fail(c) => s.fail(c),
                // A close is the only change after a fail.
                Op::Close => {
                    s.close();
                    prop_assert_eq!(s.read(&mut [0u8; 4]), ReadOutcome::Closed);
                    break;
                }
            }
            prop_assert_eq!(s.available(), 0);
        }
    }

    /// Any call sequence, also after close and with a zero chunk or a huge
    /// prefix, never panics; the outcome rules hold for every read.
    #[test]
    fn stream_prop_no_panic(
        prefix in prop_oneof![0usize..48, Just(usize::MAX)],
        chunk in prop_oneof![0usize..16, Just(usize::MAX)],
        ops in prop::collection::vec(any_op(), 0..120),
    ) {
        let mut s = DocumentStream::new(StreamLimits {
            prefix_buffer_bytes: prefix,
            max_chunk_bytes: chunk,
        });
        let body = doc(64);
        let mut ended = false;
        let mut closed = false;
        for op in ops {
            match op {
                Op::Write(n) => {
                    let n = s.write(&body[..n.min(body.len())]);
                    if closed || ended {
                        prop_assert_eq!(n, 0);
                    }
                }
                Op::Read(size) => {
                    let (out, _) = check_read(&mut s, size, chunk)?;
                    if closed {
                        prop_assert_eq!(out, ReadOutcome::Closed);
                    } else if ended {
                        prop_assert_eq!(out, ReadOutcome::End);
                    }
                    ended |= out == ReadOutcome::End;
                }
                Op::Finish => s.finish(),
                Op::Fail(c) => s.fail(c),
                Op::Close => {
                    s.close();
                    closed = true;
                }
            }
            let text = format!("{s:?}");
            prop_assert!(text.starts_with("DocumentStream { state: "), "{}", text);
        }
    }
}
