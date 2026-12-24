// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The C ABI byte channel of `rivqen-ffi` with arbitrary call sequences
//! (WP-09 S1, T-06; ADR-009 verification 4; FFI boundary section 8).
//!
//! The target calls the four exports from Rust, as a foreign caller does,
//! and `finish` and `fail` of the registry, as the core does. A model of
//! one stream checks every answer.
//!
//! # Input
//!
//! Two bytes set the limits of the first stream (prefix 0 to 4095 bytes,
//! chunk 0 to 255 bytes; a chunk of 0 makes a stream that starts failed).
//! Then steps, at most [`MAX_STEPS`]: one byte selects the step (modulo 8),
//! the next bytes are its arguments (a missing byte is 0).
//!
//! | Step | Arguments | Call |
//! |---|---|---|
//! | 0 | length (u16, at most [`MAX_LEN`]), flags (bit 0: null buffer) | `rq_stream_write` |
//! | 1 | capacity (u16, at most [`MAX_LEN`]), flags (bit 0: null buffer, bit 1: null out) | `rq_stream_read` |
//! | 2 | code (modulo 20) | `StreamRegistry::fail` |
//! | 3 | — | `StreamRegistry::finish` |
//! | 4 | — | `rq_stream_close` |
//! | 5 | raw value (u64; see below) | every export with a forged handle |
//! | 6 | — | `rq_stream_available` |
//! | 7 | prefix (u8), chunk (u8) | close the stream, open a new one |
//!
//! Step 5 turns the raw value into a forged handle. Bits 56 and 57 of the
//! value choose the kind: 0, the raw value itself; 1, a handle that the
//! target closed before (the list index is bits 0 to 31; after a new stream
//! took the slot, it is a stale generation); 2, the live handle with one
//! slot bit (0 to 23) flipped; 3, the live handle with one bit of the
//! generation or the top bit (24 to 63) flipped. The bit index is bits 32 to
//! 39 of the value, modulo the field. Without a live stream, kinds 2 and 3
//! flip a bit of the last closed handle.
//!
//! The document byte at position `i` is `(i * 31 + 7) mod 251`, so the
//! target checks the order of the bytes without a copy of the document.
//!
//! # Invariants beyond "no panic"
//!
//! - The bytes read are the bytes written, in order (ADR-009 item 7).
//! - `read` writes only inside `cap` and only the bytes that it gives;
//!   `write` takes at most `len` bytes and never more than the bound
//!   `prefix + chunk` waits.
//! - A failure is never `END`; `END` comes only after `finish` and the last
//!   byte, then for ever; a `fail` after `END` has no effect (DL-249).
//! - A capacity or a length of 0 and a null pointer give
//!   `INVALID_ARGUMENT`, never `PENDING` (DL-249).
//! - A closed or forged handle gives `CLOSED` from every export (FFI-02) and
//!   changes no live stream (the live count and `copied_bytes` stay).
//! - The registry never breaks (no caught panic), and `copied_bytes`
//!   counts each byte once per direction.
#![no_main]

use std::ptr;

use libfuzzer_sys::fuzz_target;
use rivqen_ffi::abi::status::{CLOSED, END, FAILED, INVALID_ARGUMENT, OK, PENDING, error_number};
use rivqen_ffi::abi::{
    RegistryError, StreamRegistry, rq_stream_available, rq_stream_close, rq_stream_read,
    rq_stream_write,
};
use rivqen_ffi::handle::Handle;
use rivqen_model::error::ErrorCode;
use rivqen_stream::{DocumentStream, ReadOutcome, StreamLimits};

/// The most steps of one input.
const MAX_STEPS: usize = 4096;
/// The largest length or capacity of one step.
const MAX_LEN: usize = 8192;
/// Bytes after `cap` that `read` must not touch.
const CANARY: usize = 8;

/// The input as a stream of bytes; a missing byte is 0.
struct Input<'a> {
    bytes: &'a [u8],
}

impl Input<'_> {
    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn byte(&mut self) -> u8 {
        match self.bytes.split_first() {
            Some((first, rest)) => {
                self.bytes = rest;
                *first
            }
            None => 0,
        }
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.byte(), self.byte()])
    }

    fn u64(&mut self) -> u64 {
        let mut raw = [0u8; 8];
        for b in &mut raw {
            *b = self.byte();
        }
        u64::from_le_bytes(raw)
    }
}

/// The document byte at `position`.
fn doc_byte(position: u64) -> u8 {
    // The value is below 251, so the cast keeps it.
    (position.wrapping_mul(31).wrapping_add(7) % 251) as u8
}

/// The most closed handles that the target keeps.
const MAX_CLOSED: usize = 64;

/// A forged handle of the kind that bits 56 and 57 of `raw` choose.
fn forge(raw: u64, m: &Model, closed: &[Handle]) -> u64 {
    let pick = |list: &[Handle]| {
        let index = usize::try_from(raw & 0xffff_ffff).unwrap_or(0) % list.len().max(1);
        list.get(index).copied()
    };
    match (raw >> 56) & 3 {
        1 => pick(closed).map_or(raw, Handle::raw),
        kind => {
            let base = if m.closed {
                closed.last().copied().unwrap_or(m.handle)
            } else {
                m.handle
            }
            .raw();
            let pos = (raw >> 32) & 0xff;
            if kind == 2 {
                base ^ (1 << (pos % 24))
            } else if kind == 3 {
                base ^ (1 << (24 + pos % 40))
            } else {
                raw
            }
        }
    }
}

/// What the target knows of the current stream.
struct Model {
    handle: Handle,
    chunk: usize,
    bound: usize,
    /// Bytes taken by `write` (the next document position to write).
    written: u64,
    /// Bytes given by `read` (the next document position to read).
    read: u64,
    finished: bool,
    /// The catalog number of the first failure.
    failed: Option<usize>,
    end_seen: bool,
    closed: bool,
}

impl Model {
    fn open(registry: &StreamRegistry, prefix: usize, chunk: usize) -> Self {
        let limits = StreamLimits {
            prefix_buffer_bytes: prefix,
            max_chunk_bytes: chunk,
        };
        // The registry has room for two streams and holds at most one.
        let handle = registry.open(limits).expect("a free slot");
        Self {
            handle,
            chunk,
            bound: prefix + chunk,
            written: 0,
            read: 0,
            finished: false,
            failed: (chunk == 0).then(|| error_number(ErrorCode::ConfigInvalid)),
            end_seen: false,
            closed: false,
        }
    }

    fn pending(&self) -> usize {
        usize::try_from(self.written - self.read).expect("pending fits usize")
    }

    /// The answer of a call on a closed or failed stream.
    fn ended(&self) -> Option<(i32, usize)> {
        if self.closed {
            Some((CLOSED, 0))
        } else {
            self.failed.map(|number| (FAILED, number))
        }
    }
}

fn write(registry: &StreamRegistry, raw: u64, bytes: &[u8], null: bool) -> (i32, usize) {
    let buf = if null { ptr::null() } else { bytes.as_ptr() };
    let mut n = usize::MAX;
    // SAFETY: the registry is live for the call; `buf` is null or a live
    // slice of `bytes.len()` initialized bytes that the library does not
    // own; `n` is a live, aligned local.
    let status =
        unsafe { rq_stream_write(ptr::from_ref(registry), raw, buf, bytes.len(), &raw mut n) };
    (status, n)
}

/// `rq_stream_read` with `cap`; gives the status, the out value and the
/// bytes. Checks that nothing past the given bytes changed.
fn read(
    registry: &StreamRegistry,
    raw: u64,
    cap: usize,
    null_buf: bool,
    null_out: bool,
) -> (i32, usize, Vec<u8>) {
    let mut buf = vec![0xa5u8; cap + CANARY];
    let at = if null_buf {
        ptr::null_mut()
    } else {
        buf.as_mut_ptr()
    };
    let mut n = usize::MAX;
    let out = if null_out {
        ptr::null_mut()
    } else {
        &raw mut n
    };
    // SAFETY: the registry is live for the call; `at` is null or a live
    // buffer of `cap + CANARY` initialized bytes; `out` is null or a live,
    // aligned local; they do not overlap.
    let status = unsafe { rq_stream_read(ptr::from_ref(registry), raw, at, cap, out) };
    let given = if status == OK { n } else { 0 };
    assert!(given <= cap, "read gave more than cap");
    assert!(
        buf[given..].iter().all(|b| *b == 0xa5),
        "read wrote past the bytes that it gave"
    );
    buf.truncate(given);
    (status, n, buf)
}

fn close(registry: &StreamRegistry, raw: u64) -> i32 {
    // SAFETY: the registry is live for the call.
    unsafe { rq_stream_close(ptr::from_ref(registry), raw) }
}

fn available(registry: &StreamRegistry, raw: u64) -> (i32, usize) {
    let mut n = usize::MAX;
    // SAFETY: the registry is live for the call; `n` is a live, aligned
    // local.
    let status = unsafe { rq_stream_available(ptr::from_ref(registry), raw, &raw mut n) };
    (status, n)
}

fn step_write(registry: &StreamRegistry, m: &mut Model, len: usize, null: bool) {
    let bytes: Vec<u8> = (0..len as u64).map(|i| doc_byte(m.written + i)).collect();
    let got = write(registry, m.handle.raw(), &bytes, null);
    let want = if len == 0 || null {
        (INVALID_ARGUMENT, 0)
    } else if let Some(ended) = m.ended() {
        ended
    } else if m.finished {
        (END, 0)
    } else if m.pending() == m.bound {
        (PENDING, 0)
    } else {
        (OK, len.min(m.bound - m.pending()))
    };
    assert_eq!(got, want, "write of {len} bytes");
    if got.0 == OK {
        m.written += got.1 as u64;
        assert!(m.pending() <= m.bound, "the bound holds");
    }
}

fn step_read(registry: &StreamRegistry, m: &mut Model, cap: usize, null_buf: bool, null_out: bool) {
    let (status, n, bytes) = read(registry, m.handle.raw(), cap, null_buf, null_out);
    if cap == 0 || null_buf || null_out {
        assert_eq!(status, INVALID_ARGUMENT, "bad read arguments");
        if !null_out {
            assert_eq!(n, 0);
        }
        return;
    }
    let want = if let Some(ended) = m.ended() {
        ended
    } else if m.pending() > 0 {
        (OK, cap.min(m.chunk).min(m.pending()))
    } else if m.finished {
        (END, 0)
    } else {
        (PENDING, 0)
    };
    assert_eq!((status, n), want, "read with cap {cap}");
    assert!(
        !(m.failed.is_some() && status == END),
        "a failure is never END"
    );
    match status {
        OK => {
            for (i, b) in bytes.iter().enumerate() {
                assert_eq!(*b, doc_byte(m.read + i as u64), "bytes in order");
            }
            m.read += n as u64;
        }
        END => m.end_seen = true,
        _ => {}
    }
}

fn step_forged(registry: &StreamRegistry, m: &Model, raw: u64) {
    if raw == m.handle.raw() && !m.closed {
        return;
    }
    let live_before = registry.live_streams();
    let copied_before = (!m.closed).then(|| registry.copied_bytes(m.handle));
    let mut buf = [0u8; 4];
    let mut n = usize::MAX;
    // SAFETY: the registry is live; `buf` is a live local of 4 bytes; `n` is
    // a live, aligned local.
    let status = unsafe {
        rq_stream_read(
            ptr::from_ref(registry),
            raw,
            buf.as_mut_ptr(),
            4,
            &raw mut n,
        )
    };
    assert_eq!((status, n), (CLOSED, 0), "forged read");
    assert_eq!(
        write(registry, raw, b"ab", false),
        (CLOSED, 0),
        "forged write"
    );
    assert_eq!(available(registry, raw), (CLOSED, 0), "forged available");
    assert_eq!(close(registry, raw), CLOSED, "forged close");
    assert_eq!(buf, [0; 4]);
    assert_eq!(
        registry.live_streams(),
        live_before,
        "forged call kept streams"
    );
    if !m.closed {
        assert_eq!(
            Some(registry.copied_bytes(m.handle)),
            copied_before,
            "forged call kept the live stream"
        );
    }
}

/// Keeps a handle that the target closed.
fn remember(closed: &mut Vec<Handle>, handle: Handle) {
    if closed.len() == MAX_CLOSED {
        closed.remove(0);
    }
    closed.push(handle);
}

/// Exercise the complete document handle and an abandoned input with the
/// same arbitrary bytes. Keep the work per input bounded even at chunk 1.
fn document_and_drain(data: &[u8], chunk: usize) {
    let bytes = &data[..data.len().min(MAX_LEN)];
    let registry = StreamRegistry::new(1);
    let handle = registry.open_document(bytes.to_vec(), chunk).unwrap();
    let mut dst = [std::mem::MaybeUninit::<u8>::uninit(); 256];
    let mut n = 0;
    // SAFETY: the registry is live and dst and n are disjoint local outputs.
    let status = unsafe {
        rq_stream_read(
            &registry,
            handle.raw(),
            dst.as_mut_ptr().cast(),
            dst.len(),
            &raw mut n,
        )
    };
    if chunk == 0 {
        assert_eq!(status, FAILED);
        return;
    }
    assert_eq!(
        (status, n),
        (
            if bytes.is_empty() { END } else { OK },
            bytes.len().min(chunk)
        )
    );
    // SAFETY: the read above wrote n bytes (zero on END).
    assert_eq!(unsafe { dst[..n].assume_init_ref() }, &bytes[..n]);
    assert_eq!(registry.copied_bytes(handle), Ok(n as u64));
    let mut input = DocumentStream::new(StreamLimits {
        prefix_buffer_bytes: n,
        max_chunk_bytes: chunk,
    });
    let taken = input.write(bytes);
    input.discard_input();
    assert_eq!(input.write(bytes), taken);
    assert_eq!(input.read_uninit(&mut dst), ReadOutcome::Pending);
    assert_eq!(input.copied_bytes(), taken as u64);
}

/// What `request_drain` learns from the actions of the engine.
struct Watch {
    /// The first request of the session.
    request: u64,
    /// The time at which the core stopped reading `request`: the session
    /// closed, or the core sent another request (the fallback). The engine
    /// then starts the discarding drain of the input (DL-262).
    stopped: Option<u64>,
    /// The last `ScheduleTimer` deadline.
    timer: Option<u64>,
}

impl Watch {
    fn note(&mut self, actions: &[rivqen_ffi::control::FfiAction], mono: u64) {
        use rivqen_ffi::control::FfiAction;
        for action in actions {
            match action {
                FfiAction::SessionClosed => {
                    self.stopped.get_or_insert(mono);
                }
                FfiAction::SendHttpRequest { request, .. } if *request != self.request => {
                    self.stopped.get_or_insert(mono);
                }
                FfiAction::ScheduleTimer { deadline_ms } => self.timer = Some(*deadline_ms),
                _ => {}
            }
        }
    }
}

/// Exercise the engine drain as well as the stream in isolation. Reserve
/// a selector so the cheap handle model still gets most executions.
///
/// The rules (FFI boundary section 8.4, "Request lifetime"; section 10.2,
/// rules 4 and 5; DL-274 (3), DL-262): the engine puts no deadline of its
/// own on a request, the core deadlines decide. The drain deadline of the
/// engine (`timeoutFirstByte` after the core stopped reading) only ends a
/// discarding input. So:
///
/// - while the core reads, the input stays open at `timeoutFirstByte` and
///   later: it accepts bytes and the core drains them;
/// - after the core ends the request (its total deadline, or a cut) at
///   time `t`, the input gives `CLOSED` at the latest at
///   `t + timeoutFirstByte`;
/// - the input never gives `END` (no terminal event of the SDK comes).
fn request_drain(data: &[u8]) {
    use rivqen_ffi::control::{
        FfiAction, FfiCredentials, FfiEngine, FfiEvent, FfiNow, FfiOpenRequest, FfiResponseHead,
        ffi_abi_version, ffi_default_engine_config,
    };
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec!["https://example.com".into()];
    let timeout = config.limits.timeout_first_byte_ms;
    let total = config.limits.timeout_total_ms;
    let engine = FfiEngine::new(config, ffi_abi_version(), None).unwrap();
    let at = |mono_ms| FfiNow {
        mono_ms,
        wall_s: 1_800_000_000,
    };
    let now = at(0);
    let url = String::from("https://example.com/catalog");
    let opened = engine
        .open(
            now,
            FfiOpenRequest {
                url: url.clone(),
                anonymous: false,
                network_valid: true,
                platform_fields: vec![],
            },
            vec![1; 32],
            vec![2; 32],
            None,
        )
        .unwrap();
    let (request, stream) = opened
        .actions
        .iter()
        .find_map(|action| match action {
            FfiAction::SendHttpRequest {
                request,
                body_stream,
                ..
            } => Some((*request, *body_stream)),
            _ => None,
        })
        .unwrap();
    let mut w = Watch {
        request,
        stopped: None,
        timer: None,
    };
    w.note(&opened.actions, 0);
    let head = FfiResponseHead {
        request,
        status: 200,
        fields: vec![],
        final_url: url,
        redirected: false,
        fields_visible: true,
        credentials: FfiCredentials::Absent,
    };
    let actions = engine
        .handle(now, opened.session, FfiEvent::HttpResponseHead { head })
        .unwrap();
    w.note(&actions, 0);
    for bytes in data.chunks(MAX_LEN).take(16) {
        // A reading input and a discarding one both take every byte: the
        // bound is `prefix + chunk`, far above MAX_LEN, and the core drains
        // the input after each chunk.
        assert_eq!(
            write(engine.registry(), stream, bytes, false),
            (OK, bytes.len())
        );
        let actions = engine
            .handle(now, opened.session, FfiEvent::HttpBodyAvailable { request })
            .unwrap();
        w.note(&actions, 0);
        assert_eq!(available(engine.registry(), stream), (OK, 0));
    }
    let tick = |mono: u64| {
        engine
            .handle(
                at(mono),
                opened.session,
                FfiEvent::Tick { deadline_ms: mono },
            )
            .unwrap()
    };
    // At timeoutFirstByte the engine has no deadline of its own: the input
    // of a reading core is still open and takes more bytes (DL-274 (3)).
    let actions = tick(timeout);
    w.note(&actions, timeout);
    let state = available(engine.registry(), stream);
    match w.stopped {
        // The drain deadline of a discard that started at 0 is at
        // timeoutFirstByte (DL-262).
        Some(0) => assert_eq!(state, (CLOSED, 0), "the drain deadline at {timeout}"),
        Some(_) => assert_eq!(state, (OK, 0), "a drain that just started"),
        None => {
            assert_eq!(state, (OK, 0), "no FFI deadline at {timeout} (DL-274 (3))");
            assert_eq!(write(engine.registry(), stream, &[7], false), (OK, 1));
            let actions = engine
                .handle(
                    at(timeout),
                    opened.session,
                    FfiEvent::HttpBodyAvailable { request },
                )
                .unwrap();
            w.note(&actions, timeout);
            assert_eq!(available(engine.registry(), stream), (OK, 0));
        }
    }
    // Follow the timers of the session until the input closes. The core
    // ends the request by its total deadline; the input closes by the drain
    // deadline after that. Each step moves the time forward, so the loop
    // ends.
    let mut mono = timeout;
    loop {
        let state = available(engine.registry(), stream);
        assert_ne!(state.0, END, "an input never gives END");
        if state == (CLOSED, 0) {
            let t = w
                .stopped
                .expect("the input closes only after the core stopped reading");
            assert!(mono <= t + timeout, "closed at {mono}, stop at {t}");
            break;
        }
        assert_eq!(state, (OK, 0), "an open input at {mono}");
        if let Some(t) = w.stopped {
            assert!(mono < t + timeout, "open at {mono} after the stop at {t}");
        } else {
            assert!(
                mono <= total,
                "the core ends the request by its total deadline"
            );
        }
        // The next time: the session timer, or the drain deadline (an early
        // tick arms the next deadline).
        let next = [w.timer, w.stopped.map(|t| t + timeout)]
            .into_iter()
            .flatten()
            .filter(|t| *t > mono)
            .min()
            .unwrap_or(total.max(mono) + 1);
        mono = next;
        let actions = tick(mono);
        w.note(&actions, mono);
    }
}

fn run(data: &[u8]) {
    if data.first() == Some(&0xff) {
        request_drain(data);
    }
    let mut input = Input { bytes: data };
    let registry = StreamRegistry::new(2);
    let prefix = usize::from(input.u16() & 0x0fff);
    let chunk = usize::from(input.byte());
    document_and_drain(input.bytes, chunk);
    let mut m = Model::open(&registry, prefix, chunk);
    // The handles that the target closed.
    let mut closed: Vec<Handle> = Vec::new();
    let mut steps = 0;
    while !input.is_empty() && steps < MAX_STEPS {
        steps += 1;
        match input.byte() % 8 {
            0 => {
                let len = usize::from(input.u16()) % (MAX_LEN + 1);
                let null = input.byte() & 1 == 1;
                step_write(&registry, &mut m, len, null);
            }
            1 => {
                let cap = usize::from(input.u16()) % (MAX_LEN + 1);
                let flags = input.byte();
                step_read(&registry, &mut m, cap, flags & 1 == 1, flags & 2 == 2);
            }
            2 => {
                let code = ErrorCode::ALL[usize::from(input.byte()) % ErrorCode::ALL.len()];
                let result = registry.fail(m.handle, code);
                if m.closed {
                    assert_eq!(result, Err(RegistryError::UnknownHandle));
                } else {
                    assert_eq!(result, Ok(()));
                    if m.failed.is_none() && !m.end_seen {
                        m.failed = Some(error_number(code));
                        // The stream drops its pending bytes.
                        m.read = m.written;
                    }
                }
            }
            3 => {
                let result = registry.finish(m.handle);
                if m.closed {
                    assert_eq!(result, Err(RegistryError::UnknownHandle));
                } else {
                    assert_eq!(result, Ok(()));
                    if m.failed.is_none() {
                        m.finished = true;
                    }
                }
            }
            4 => {
                let want = if m.closed { CLOSED } else { OK };
                assert_eq!(close(&registry, m.handle.raw()), want, "close");
                if !m.closed {
                    remember(&mut closed, m.handle);
                }
                m.closed = true;
            }
            5 => {
                let raw = input.u64();
                let forged = forge(raw, &m, &closed);
                step_forged(&registry, &m, forged);
            }
            6 => {
                let want = m.ended().unwrap_or((OK, m.pending().min(m.chunk)));
                assert_eq!(available(&registry, m.handle.raw()), want, "available");
            }
            _ => {
                if !m.closed {
                    let copied = registry.copied_bytes(m.handle).expect("live");
                    if m.failed.is_none() {
                        assert_eq!(copied, m.written + m.read, "one copy per direction");
                    }
                    assert_eq!(close(&registry, m.handle.raw()), OK);
                    remember(&mut closed, m.handle);
                }
                let old = m.handle.raw();
                let prefix = usize::from(input.byte()) * 16;
                let chunk = usize::from(input.byte());
                m = Model::open(&registry, prefix, chunk);
                step_forged(&registry, &m, old);
            }
        }
        assert!(!registry.is_broken(), "no caught panic");
        let live = usize::from(!m.closed);
        assert_eq!(registry.live_streams(), Ok(live));
    }
}

fuzz_target!(|data: &[u8]| run(data));
