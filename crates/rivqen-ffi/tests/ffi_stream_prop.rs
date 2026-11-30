// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Properties of the C ABI byte channel through its exports (WP-09 S1
//! T-06; ADR-009 verification 1 and 2).
//!
//! Under Miri a case takes about a thousand times longer: the case count is
//! small there and full on the host.

#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation
)]

use std::ptr;

use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use rivqen_ffi::abi::status::{CLOSED, END, FAILED, INVALID_ARGUMENT, OK, PENDING, error_number};
use rivqen_ffi::abi::{
    RegistryError, StreamRegistry, rq_stream_available, rq_stream_close, rq_stream_read,
    rq_stream_write,
};
use rivqen_ffi::handle::Handle;
use rivqen_model::error::ErrorCode;
use rivqen_stream::StreamLimits;

const CASES: u32 = if cfg!(miri) { 4 } else { 256 };

/// The canary bytes after the `cap` bytes of a read buffer.
const CANARY: usize = 4;

/// `rq_stream_read` with `cap` bytes of a buffer that has [`CANARY`] more
/// bytes; checks that the export wrote only inside `cap`. A null buffer
/// when `null` is set.
fn read(reg: &StreamRegistry, h: u64, cap: usize, null: bool) -> (i32, usize, Vec<u8>) {
    let mut buf = vec![0xa5u8; cap + CANARY];
    let at = if null {
        ptr::null_mut()
    } else {
        buf.as_mut_ptr()
    };
    let mut n = usize::MAX;
    // SAFETY: the registry is live; `buf` is null or a live buffer of
    // `cap + CANARY` initialized bytes; `n` is a live, aligned local.
    let status = unsafe { rq_stream_read(ptr::from_ref(reg), h, at, cap, &raw mut n) };
    let given = if status == OK { n } else { 0 };
    assert!(given <= cap);
    assert!(
        buf[given..].iter().all(|b| *b == 0xa5),
        "only inside the count"
    );
    buf.truncate(given);
    (status, n, buf)
}

/// `rq_stream_write` of `bytes`; a null buffer with the same length when
/// `null` is set.
fn write(reg: &StreamRegistry, h: u64, bytes: &[u8], null: bool) -> (i32, usize) {
    let at = if null { ptr::null() } else { bytes.as_ptr() };
    let mut n = usize::MAX;
    // SAFETY: the registry is live; `at` is null or a live slice of
    // `bytes.len()` bytes; `n` is a live, aligned local.
    let status = unsafe { rq_stream_write(ptr::from_ref(reg), h, at, bytes.len(), &raw mut n) };
    (status, n)
}

fn close(reg: &StreamRegistry, h: u64) -> i32 {
    // SAFETY: the registry is live.
    unsafe { rq_stream_close(ptr::from_ref(reg), h) }
}

fn available(reg: &StreamRegistry, h: u64) -> (i32, usize) {
    let mut n = usize::MAX;
    // SAFETY: the registry is live; `n` is a live, aligned local.
    let status = unsafe { rq_stream_available(ptr::from_ref(reg), h, &raw mut n) };
    (status, n)
}

fn limits() -> impl Strategy<Value = StreamLimits> {
    (0usize..48, 1usize..24).prop_map(|(prefix, chunk)| StreamLimits {
        prefix_buffer_bytes: prefix,
        max_chunk_bytes: chunk,
    })
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: CASES,
        rng_seed: RngSeed::Fixed(61),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// ADR-009 verification 1 through the exports: for any write sizes, any
    /// `cap` and any interleaving, the bytes read equal the bytes written,
    /// in order; each byte is copied once in and once out.
    #[test]
    fn ffi_stream_prop_bytes_equal(
        limits in limits(),
        doc in prop::collection::vec(any::<u8>(), 0..600),
        ops in prop::collection::vec((any::<bool>(), 1usize..80), 0..200),
    ) {
        let reg = StreamRegistry::new(1);
        let h = reg.open(limits).unwrap().raw();
        let bound = limits.prefix_buffer_bytes + limits.max_chunk_bytes;
        let mut at = 0usize;
        let mut got = Vec::new();
        let drain = |cap: usize, got: &mut Vec<u8>| -> i32 {
            let (status, n, bytes) = read(&reg, h, cap, false);
            if status == OK {
                assert!(n >= 1 && n <= cap.min(limits.max_chunk_bytes));
                got.extend_from_slice(&bytes);
            } else {
                assert_eq!(n, 0);
            }
            status
        };
        for (is_write, size) in ops {
            if is_write {
                let end = (at + size).min(doc.len());
                if end == at {
                    continue;
                }
                let pending = at - got.len();
                match write(&reg, h, &doc[at..end], false) {
                    (OK, n) => {
                        prop_assert!(n >= 1 && n <= end - at);
                        prop_assert!(pending + n <= bound);
                        at += n;
                    }
                    (PENDING, 0) => prop_assert_eq!(pending, bound),
                    other => prop_assert!(false, "write {:?}", other),
                }
            } else {
                let status = drain(size, &mut got);
                prop_assert!(status == OK || status == PENDING);
            }
        }
        // The rest: write it all, reading when the stream is full.
        let mut steps = 0usize;
        while at < doc.len() {
            steps += 1;
            prop_assert!(steps < 10_000, "bounded");
            match write(&reg, h, &doc[at..], false) {
                (OK, n) => at += n,
                (PENDING, 0) => { prop_assert_eq!(drain(7, &mut got), OK); }
                other => prop_assert!(false, "write {:?}", other),
            }
        }
        reg.finish(h_of(h)).unwrap();
        loop {
            steps += 1;
            prop_assert!(steps < 20_000, "bounded");
            match drain(5, &mut got) {
                OK => {}
                END => break,
                other => prop_assert!(false, "read {}", other),
            }
        }
        prop_assert_eq!(&got, &doc);
        prop_assert_eq!(reg.copied_bytes(h_of(h)), Ok(2 * doc.len() as u64));
        prop_assert_eq!(close(&reg, h), OK);
    }

    /// Any order of calls, also on closed and forged handles and with bad
    /// arguments: no panic, the registry never breaks, every status is a
    /// known one, and the stream rules hold (a failure is never END, END
    /// only after `finish`, CLOSED after `close`).
    #[test]
    fn ffi_stream_prop_any_call_order_no_panic(
        ops in prop::collection::vec(op(), 0..120),
    ) {
        let reg = StreamRegistry::new(3);
        let mut streams: Vec<Model> = Vec::new();
        for op in ops {
            let pick = |i: usize| (!streams.is_empty()).then(|| i % streams.len());
            match op {
                Op::Open(limits) => {
                    match reg.open(limits) {
                        Ok(h) => streams.push(Model::new(h.raw(), limits)),
                        Err(e) => prop_assert_eq!(e, RegistryError::Full),
                    }
                }
                Op::Write(i, len, null) => {
                    let Some(i) = pick(i) else { continue };
                    let bytes = vec![0x3c; len];
                    let (status, n) = write(&reg, streams[i].handle, &bytes, null);
                    streams[i].after_write(status, n, len, null)?;
                }
                Op::Read(i, cap, null) => {
                    let Some(i) = pick(i) else { continue };
                    let (status, n, _) = read(&reg, streams[i].handle, cap, null);
                    streams[i].after_read(status, n, cap, null)?;
                }
                Op::Available(i) => {
                    let Some(i) = pick(i) else { continue };
                    let (status, n) = available(&reg, streams[i].handle);
                    streams[i].after_available(status, n)?;
                }
                Op::Close(i) => {
                    let Some(i) = pick(i) else { continue };
                    let status = close(&reg, streams[i].handle);
                    let want = if streams[i].closed { CLOSED } else { OK };
                    prop_assert_eq!(status, want);
                    streams[i].closed = true;
                }
                Op::Finish(i) => {
                    let Some(i) = pick(i) else { continue };
                    let m = &mut streams[i];
                    let r = reg.finish(h_of(m.handle));
                    if m.closed {
                        prop_assert_eq!(r, Err(RegistryError::UnknownHandle));
                    } else {
                        prop_assert_eq!(r, Ok(()));
                        if m.failed.is_none() {
                            m.finished = true;
                        }
                    }
                }
                Op::Fail(i, code) => {
                    let Some(i) = pick(i) else { continue };
                    let m = &mut streams[i];
                    let r = reg.fail(h_of(m.handle), code);
                    if m.closed {
                        prop_assert_eq!(r, Err(RegistryError::UnknownHandle));
                    } else {
                        prop_assert_eq!(r, Ok(()));
                        if m.failed.is_none() && !m.end_seen {
                            m.failed = Some(error_number(code));
                            m.pending = 0;
                        }
                    }
                }
                Op::Forged(raw) => {
                    if streams.iter().any(|m| m.handle == raw && !m.closed) {
                        continue;
                    }
                    prop_assert_eq!(read(&reg, raw, 4, false).0, CLOSED);
                    prop_assert_eq!(write(&reg, raw, b"ab", false), (CLOSED, 0));
                    prop_assert_eq!(available(&reg, raw), (CLOSED, 0));
                    prop_assert_eq!(close(&reg, raw), CLOSED);
                }
            }
            prop_assert!(!reg.is_broken());
            let live = streams.iter().filter(|m| !m.closed).count();
            prop_assert_eq!(reg.live_streams(), Ok(live));
        }
    }
}

fn h_of(raw: u64) -> Handle {
    Handle::from_raw(raw)
}

#[derive(Debug, Clone)]
enum Op {
    Open(StreamLimits),
    /// Stream index, length (0 to 40), null buffer.
    Write(usize, usize, bool),
    /// Stream index, capacity (0 to 40), null buffer.
    Read(usize, usize, bool),
    Available(usize),
    Close(usize),
    Finish(usize),
    Fail(usize, ErrorCode),
    Forged(u64),
}

fn op() -> impl Strategy<Value = Op> {
    let null = prop_oneof![9 => Just(false), 1 => Just(true)];
    prop_oneof![
        1 => (0usize..16, 0usize..8).prop_map(|(p, c)| Op::Open(StreamLimits {
            prefix_buffer_bytes: p,
            max_chunk_bytes: c,
        })),
        4 => (any::<usize>(), 0usize..40, null.clone()).prop_map(|(i, l, n)| Op::Write(i, l, n)),
        4 => (any::<usize>(), 0usize..40, null).prop_map(|(i, c, n)| Op::Read(i, c, n)),
        1 => any::<usize>().prop_map(Op::Available),
        1 => any::<usize>().prop_map(Op::Close),
        1 => any::<usize>().prop_map(Op::Finish),
        1 => (any::<usize>(), prop::sample::select(ErrorCode::ALL.to_vec()))
            .prop_map(|(i, c)| Op::Fail(i, c)),
        1 => prop_oneof![(0u64..8, 0u64..3).prop_map(|(s, g)| (g << 24) | s), any::<u64>()]
            .prop_map(Op::Forged),
    ]
}

/// What the test knows of one stream.
struct Model {
    handle: u64,
    chunk: usize,
    bound: usize,
    /// Bytes written and not read yet.
    pending: usize,
    finished: bool,
    /// The catalog number of the first failure.
    failed: Option<usize>,
    end_seen: bool,
    closed: bool,
}

impl Model {
    fn new(handle: u64, limits: StreamLimits) -> Self {
        let zero_chunk = limits.max_chunk_bytes == 0;
        Self {
            handle,
            chunk: limits.max_chunk_bytes,
            bound: limits.prefix_buffer_bytes + limits.max_chunk_bytes,
            pending: 0,
            finished: false,
            failed: zero_chunk.then(|| error_number(ErrorCode::ConfigInvalid)),
            end_seen: false,
            closed: false,
        }
    }

    /// The answer of a call on a stream that is closed or failed, if any.
    fn ended(&self) -> Option<(i32, usize)> {
        if self.closed {
            Some((CLOSED, 0))
        } else {
            self.failed.map(|number| (FAILED, number))
        }
    }

    fn after_write(
        &mut self,
        status: i32,
        n: usize,
        len: usize,
        null: bool,
    ) -> Result<(), TestCaseError> {
        // The export checks its arguments before the handle and the state.
        if len == 0 || null {
            prop_assert_eq!((status, n), (INVALID_ARGUMENT, 0));
        } else if let Some(want) = self.ended() {
            prop_assert_eq!((status, n), want);
        } else if self.finished {
            prop_assert_eq!((status, n), (END, 0));
        } else if self.pending == self.bound {
            prop_assert_eq!((status, n), (PENDING, 0));
        } else {
            prop_assert_eq!((status, n), (OK, len.min(self.bound - self.pending)));
            self.pending += n;
        }
        Ok(())
    }

    fn after_read(
        &mut self,
        status: i32,
        n: usize,
        cap: usize,
        null: bool,
    ) -> Result<(), TestCaseError> {
        if cap == 0 || null {
            prop_assert_eq!((status, n), (INVALID_ARGUMENT, 0));
        } else if let Some(want) = self.ended() {
            prop_assert_eq!((status, n), want);
        } else if self.pending > 0 {
            prop_assert_eq!((status, n), (OK, cap.min(self.chunk).min(self.pending)));
            self.pending -= n;
        } else if self.finished {
            prop_assert_eq!((status, n), (END, 0));
            self.end_seen = true;
        } else {
            prop_assert_eq!((status, n), (PENDING, 0));
        }
        prop_assert!(
            !(self.failed.is_some() && status == END),
            "a failure is never END"
        );
        Ok(())
    }

    fn after_available(&self, status: i32, n: usize) -> Result<(), TestCaseError> {
        let want = self.ended().unwrap_or((OK, self.pending.min(self.chunk)));
        prop_assert_eq!((status, n), want);
        Ok(())
    }
}
