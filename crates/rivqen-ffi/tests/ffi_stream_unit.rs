// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Unit tests of the C ABI byte channel through its exports, called from
//! Rust (WP-09 S1 T-06; ADR-009 verification 2 to 4; FFI-01, FFI-02).
//! Miri runs every test of this file (no foreign code). The panic guard
//! tests need the test hook of the crate: they are in `src/abi/tests.rs`.

#![allow(
    unsafe_code,
    clippy::panic,
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation
)]

use std::ptr;

use rivqen_ffi::abi::status::{
    CLOSED, END, FAILED, INVALID_ARGUMENT, OK, PANIC, PENDING, STATUSES, error_number,
};
use rivqen_ffi::abi::{
    RegistryError, StreamRegistry, rq_stream_available, rq_stream_close, rq_stream_read,
    rq_stream_write,
};
use rivqen_ffi::handle::Handle;
use rivqen_model::error::ErrorCode;
use rivqen_stream::StreamLimits;

/// Bound 12: a prefix of 8 bytes and chunks of 4.
const LIMITS: StreamLimits = StreamLimits {
    prefix_buffer_bytes: 8,
    max_chunk_bytes: 4,
};

/// The out value before a call: every export overwrites it.
const UNSET: usize = 0xdead;

/// The largest `isize` plus one: no buffer can be this large.
const OVER: usize = isize::MAX.unsigned_abs() + 1;

/// `rq_stream_read` with a raw `buf` and `cap`. Each caller passes null, or
/// a live local buffer of at least `cap` initialized bytes, or a `cap` that
/// the export refuses before it touches `buf` (the test says which).
fn read_raw(reg: *const StreamRegistry, h: u64, buf: *mut u8, cap: usize) -> (i32, usize) {
    let mut n = UNSET;
    // SAFETY: `reg` is null or a live registry of the caller; `buf` and
    // `cap` as in the comment above; `n` is a live, aligned local.
    let status = unsafe { rq_stream_read(reg, h, buf, cap, &raw mut n) };
    (status, n)
}

/// `rq_stream_read` into all of `buf`.
fn read(reg: &StreamRegistry, h: Handle, buf: &mut [u8]) -> (i32, usize) {
    read_raw(ptr::from_ref(reg), h.raw(), buf.as_mut_ptr(), buf.len())
}

/// `rq_stream_write` with a raw `buf` and `len` (the rule of `read_raw`,
/// for reads).
fn write_raw(reg: *const StreamRegistry, h: u64, buf: *const u8, len: usize) -> (i32, usize) {
    let mut n = UNSET;
    // SAFETY: as in `read_raw`, for reads of `len` bytes.
    let status = unsafe { rq_stream_write(reg, h, buf, len, &raw mut n) };
    (status, n)
}

/// `rq_stream_write` of all of `bytes`.
fn write(reg: &StreamRegistry, h: Handle, bytes: &[u8]) -> (i32, usize) {
    write_raw(ptr::from_ref(reg), h.raw(), bytes.as_ptr(), bytes.len())
}

fn close_raw(reg: *const StreamRegistry, h: u64) -> i32 {
    // SAFETY: `reg` is null or a live registry of the caller.
    unsafe { rq_stream_close(reg, h) }
}

fn close(reg: &StreamRegistry, h: Handle) -> i32 {
    close_raw(ptr::from_ref(reg), h.raw())
}

fn available_raw(reg: *const StreamRegistry, h: u64) -> (i32, usize) {
    let mut n = UNSET;
    // SAFETY: `reg` is null or a live registry of the caller; `n` is a
    // live, aligned local.
    let status = unsafe { rq_stream_available(reg, h, &raw mut n) };
    (status, n)
}

fn available(reg: &StreamRegistry, h: Handle) -> (i32, usize) {
    available_raw(ptr::from_ref(reg), h.raw())
}

/// A registry with one open stream of [`LIMITS`].
fn one_stream() -> (StreamRegistry, Handle) {
    let reg = StreamRegistry::new(4);
    let h = reg.open(LIMITS).unwrap();
    (reg, h)
}

// ---- read ----

#[test]
fn ffi_stream_read_bytes() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"abcdef"), (OK, 6));
    let mut buf = [0u8; 10];
    assert_eq!(read(&reg, h, &mut buf), (OK, 4), "at most max_chunk_bytes");
    assert_eq!(&buf[..4], b"abcd");
    assert_eq!(read(&reg, h, &mut buf), (OK, 2));
    assert_eq!(&buf[..2], b"ef");
    assert_eq!(read(&reg, h, &mut buf), (PENDING, 0));
}

/// The export writes only inside `cap`, and only the bytes that it gives.
#[test]
fn ffi_stream_read_writes_only_inside_cap() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"abcdef"), (OK, 6));
    let mut buf = [0xeeu8; 10];
    let at = buf.as_mut_ptr();
    assert_eq!(read_raw(&raw const reg, h.raw(), at, 3), (OK, 3));
    assert_eq!(
        buf,
        [b'a', b'b', b'c', 0xee, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee]
    );
    assert_eq!(read_raw(&raw const reg, h.raw(), at, 10), (OK, 3));
    assert_eq!(&buf[..3], b"def");
    assert!(buf[3..].iter().all(|b| *b == 0xee));
}

#[test]
fn ffi_stream_read_pending_when_open_and_empty() {
    let (reg, h) = one_stream();
    let mut buf = [0u8; 4];
    for _ in 0..3 {
        assert_eq!(read(&reg, h, &mut buf), (PENDING, 0));
    }
}

#[test]
fn ffi_stream_read_end_then_end_again() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"xyz"), (OK, 3));
    reg.finish(h).unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(read(&reg, h, &mut buf), (OK, 3), "the bytes before the end");
    for _ in 0..3 {
        assert_eq!(read(&reg, h, &mut buf), (END, 0));
    }
    // DL-249: a fail after the reader got END has no effect.
    reg.fail(h, ErrorCode::IntegrityError).unwrap();
    assert_eq!(read(&reg, h, &mut buf), (END, 0));
}

/// ADR-009 item 5: a failure is never END, also after `finish` while bytes
/// wait, and on every later read.
#[test]
fn ffi_stream_read_failed_is_never_end() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"abcdef"), (OK, 6));
    reg.finish(h).unwrap();
    let mut buf = [0u8; 4];
    assert_eq!(read(&reg, h, &mut buf), (OK, 4));
    reg.fail(h, ErrorCode::IntegrityError).unwrap();
    let integrity = error_number(ErrorCode::IntegrityError);
    for _ in 0..3 {
        assert_eq!(read(&reg, h, &mut buf), (FAILED, integrity));
    }
    // The first code stays.
    reg.fail(h, ErrorCode::TimeoutTotal).unwrap();
    assert_eq!(read(&reg, h, &mut buf), (FAILED, integrity));
    reg.finish(h).unwrap();
    assert_eq!(read(&reg, h, &mut buf), (FAILED, integrity));
}

/// DL-249: a capacity of 0 is never a wait, also while bytes wait. The
/// stream does not change.
#[test]
fn ffi_stream_read_cap_zero_is_invalid_argument() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    let mut buf = [0u8; 4];
    let at = buf.as_mut_ptr();
    assert_eq!(
        read_raw(&raw const reg, h.raw(), at, 0),
        (INVALID_ARGUMENT, 0)
    );
    assert_eq!(
        read_raw(&raw const reg, h.raw(), ptr::null_mut(), 0),
        (INVALID_ARGUMENT, 0)
    );
    reg.finish(h).unwrap();
    assert_eq!(
        read_raw(&raw const reg, h.raw(), at, 0),
        (INVALID_ARGUMENT, 0)
    );
    assert_eq!(available(&reg, h), (OK, 2), "nothing was read");
    assert_eq!(reg.copied_bytes(h), Ok(2));
}

#[test]
fn ffi_stream_read_null_pointer_is_invalid_argument() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    assert_eq!(
        read_raw(&raw const reg, h.raw(), ptr::null_mut(), 4),
        (INVALID_ARGUMENT, 0)
    );
    let mut buf = [7u8; 4];
    // SAFETY: the registry is live; `buf` is a live local of 4 bytes; a null
    // `out_len` is allowed by the contract.
    let status = unsafe {
        rq_stream_read(
            &raw const reg,
            h.raw(),
            buf.as_mut_ptr(),
            4,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    assert_eq!(buf, [7; 4], "nothing written without out_len");
    assert_eq!(read(&reg, h, &mut buf), (OK, 2), "the stream did not move");
}

/// A `cap` above `isize::MAX` is refused before the export touches `buf`
/// (the buffer is smaller on purpose).
#[test]
fn ffi_stream_read_cap_over_isize_max_is_invalid_argument() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    let mut buf = [0u8; 4];
    let at = buf.as_mut_ptr();
    for cap in [OVER, usize::MAX] {
        assert_eq!(
            read_raw(&raw const reg, h.raw(), at, cap),
            (INVALID_ARGUMENT, 0)
        );
    }
    assert_eq!(buf, [0; 4]);
    assert_eq!(available(&reg, h), (OK, 2));
}

/// Defense in depth: the export forms a slice over the bytes that it gives
/// only (here 2), not over all of `cap`. The test gives `cap ==
/// isize::MAX` with a 4-byte buffer: that breaks the documented contract,
/// but no Rust rule, because the export never forms the larger slice. Miri
/// runs it and would report a slice past the buffer.
#[test]
fn ffi_stream_read_touches_only_the_given_bytes() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    let mut buf = [0u8; 4];
    let at = buf.as_mut_ptr();
    assert_eq!(read_raw(&raw const reg, h.raw(), at, OVER - 1), (OK, 2));
    assert_eq!(&buf[..2], b"ab");
}

// ---- write ----

#[test]
fn ffi_stream_write_bytes_with_backpressure() {
    let (reg, h) = one_stream();
    let doc: Vec<u8> = (0u8..20).collect();
    assert_eq!(write(&reg, h, &doc), (OK, 12), "the bound is 8 + 4");
    assert_eq!(write(&reg, h, &doc[12..]), (PENDING, 0), "full");
    assert_eq!(available(&reg, h), (OK, 4));
    let mut buf = [0u8; 4];
    assert_eq!(read(&reg, h, &mut buf), (OK, 4));
    assert_eq!(write(&reg, h, &doc[12..]), (OK, 4), "room for 4");
    let mut got = buf.to_vec();
    reg.finish(h).unwrap();
    loop {
        match read(&reg, h, &mut buf) {
            (OK, n) => got.extend_from_slice(&buf[..n]),
            (END, 0) => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(got, doc[..16]);
}

/// The export reads only `len` bytes of the buffer.
#[test]
fn ffi_stream_write_reads_only_len_bytes() {
    let (reg, h) = one_stream();
    let bytes = *b"abcXXXXX";
    assert_eq!(
        write_raw(&raw const reg, h.raw(), bytes.as_ptr(), 3),
        (OK, 3)
    );
    reg.finish(h).unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(read(&reg, h, &mut buf), (OK, 3));
    assert_eq!(&buf[..3], b"abc");
    assert_eq!(read(&reg, h, &mut buf), (END, 0));
}

#[test]
fn ffi_stream_write_after_finish_is_end() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    reg.finish(h).unwrap();
    for _ in 0..2 {
        assert_eq!(write(&reg, h, b"cd"), (END, 0));
    }
    assert_eq!(reg.copied_bytes(h), Ok(2), "nothing taken");
}

#[test]
fn ffi_stream_write_after_fail_is_failed() {
    let (reg, h) = one_stream();
    reg.fail(h, ErrorCode::TransportDisconnected).unwrap();
    let number = error_number(ErrorCode::TransportDisconnected);
    for _ in 0..2 {
        assert_eq!(write(&reg, h, b"cd"), (FAILED, number));
    }
}

#[test]
fn ffi_stream_write_len_zero_is_invalid_argument() {
    let (reg, h) = one_stream();
    let bytes = *b"ab";
    assert_eq!(
        write_raw(&raw const reg, h.raw(), bytes.as_ptr(), 0),
        (INVALID_ARGUMENT, 0)
    );
    assert_eq!(
        write_raw(&raw const reg, h.raw(), ptr::null(), 0),
        (INVALID_ARGUMENT, 0)
    );
    // Also on a full stream: a length of 0 is never a wait.
    assert_eq!(write(&reg, h, &[1; 12]), (OK, 12));
    assert_eq!(
        write_raw(&raw const reg, h.raw(), bytes.as_ptr(), 0),
        (INVALID_ARGUMENT, 0)
    );
    assert_eq!(reg.copied_bytes(h), Ok(12));
}

#[test]
fn ffi_stream_write_null_pointer_is_invalid_argument() {
    let (reg, h) = one_stream();
    assert_eq!(
        write_raw(&raw const reg, h.raw(), ptr::null(), 4),
        (INVALID_ARGUMENT, 0)
    );
    let bytes = *b"ab";
    // SAFETY: the registry is live; `bytes` is a live local of 2 bytes; a
    // null `out_taken` is allowed by the contract.
    let status =
        unsafe { rq_stream_write(&raw const reg, h.raw(), bytes.as_ptr(), 2, ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);
    assert_eq!(reg.copied_bytes(h), Ok(0), "nothing taken");
    assert_eq!(available(&reg, h), (OK, 0));
}

/// A `len` above `isize::MAX` is refused before the export reads `buf`
/// (the buffer is smaller on purpose).
#[test]
fn ffi_stream_write_len_over_isize_max_is_invalid_argument() {
    let (reg, h) = one_stream();
    let bytes = *b"ab";
    for len in [OVER, usize::MAX] {
        assert_eq!(
            write_raw(&raw const reg, h.raw(), bytes.as_ptr(), len),
            (INVALID_ARGUMENT, 0)
        );
    }
    assert_eq!(reg.copied_bytes(h), Ok(0));
}

// ---- handles ----

/// FFI-02: after `close` every export gives CLOSED (out value 0) and every
/// Rust call gives `UnknownHandle`.
#[test]
fn ffi_stream_closed_handle_every_call() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    assert_eq!(reg.live_streams(), Ok(1));
    assert_eq!(close(&reg, h), OK);
    assert_eq!(reg.live_streams(), Ok(0), "the stream is dropped");
    let mut buf = [0u8; 4];
    assert_eq!(read(&reg, h, &mut buf), (CLOSED, 0));
    assert_eq!(write(&reg, h, b"cd"), (CLOSED, 0));
    assert_eq!(available(&reg, h), (CLOSED, 0));
    assert_eq!(reg.finish(h), Err(RegistryError::UnknownHandle));
    assert_eq!(
        reg.fail(h, ErrorCode::InternalError),
        Err(RegistryError::UnknownHandle)
    );
    assert_eq!(reg.copied_bytes(h), Err(RegistryError::UnknownHandle));
}

/// A handle of an older generation of the same slot stays closed when the
/// slot is used again.
#[test]
fn ffi_stream_closed_handle_old_generation() {
    let reg = StreamRegistry::new(1);
    let old = reg.open(LIMITS).unwrap();
    assert_eq!(close(&reg, old), OK);
    let new = reg.open(LIMITS).unwrap();
    assert_ne!(old, new);
    assert_eq!(write(&reg, new, b"ab"), (OK, 2));
    assert_eq!(write(&reg, old, b"cd"), (CLOSED, 0));
    assert_eq!(available(&reg, old), (CLOSED, 0));
    assert_eq!(close(&reg, old), CLOSED);
    assert_eq!(
        available(&reg, new),
        (OK, 2),
        "the new stream is not touched"
    );
}

#[test]
fn ffi_stream_double_close() {
    let (reg, h) = one_stream();
    assert_eq!(close(&reg, h), OK);
    assert_eq!(close(&reg, h), CLOSED);
    assert_eq!(close(&reg, h), CLOSED);
    assert_eq!(reg.live_streams(), Ok(0));
}

/// FFI-02: a value that the registry did not give is a table miss for every
/// export; the live stream does not change.
#[test]
fn ffi_stream_forged_handle() {
    let (reg, h) = one_stream();
    assert_eq!(write(&reg, h, b"ab"), (OK, 2));
    let raw = h.raw();
    let forged = [
        0,
        u64::MAX,
        1 << 63,
        raw | (1 << 63),
        raw + 1,
        raw + (1 << 24),
        0xdead_beef,
    ];
    let mut buf = [0u8; 4];
    for f in forged {
        assert_eq!(
            read_raw(&raw const reg, f, buf.as_mut_ptr(), 4),
            (CLOSED, 0)
        );
        assert_eq!(write_raw(&raw const reg, f, b"cd".as_ptr(), 2), (CLOSED, 0));
        assert_eq!(available_raw(&raw const reg, f), (CLOSED, 0));
        assert_eq!(close_raw(&raw const reg, f), CLOSED);
    }
    assert_eq!(buf, [0; 4]);
    assert_eq!(reg.live_streams(), Ok(1));
    assert_eq!(read(&reg, h, &mut buf), (OK, 2));
}

/// A null registry gives `INVALID_ARGUMENT` from every export, with the out
/// value 0.
#[test]
fn ffi_stream_null_registry() {
    let mut buf = [0u8; 4];
    let null = ptr::null::<StreamRegistry>();
    assert_eq!(
        read_raw(null, 1, buf.as_mut_ptr(), 4),
        (INVALID_ARGUMENT, 0)
    );
    assert_eq!(write_raw(null, 1, b"ab".as_ptr(), 2), (INVALID_ARGUMENT, 0));
    assert_eq!(available_raw(null, 1), (INVALID_ARGUMENT, 0));
    assert_eq!(close_raw(null, 1), INVALID_ARGUMENT);
}

// ---- available ----

/// DL-249: `available` is the count of the next read; it never gives END,
/// so a failure before that read still reaches the reader.
#[test]
fn ffi_stream_available_matches_next_read() {
    let (reg, h) = one_stream();
    assert_eq!(available(&reg, h), (OK, 0));
    assert_eq!(write(&reg, h, b"abcdef"), (OK, 6));
    let mut buf = [0u8; 16];
    assert_eq!(available(&reg, h), (OK, 4));
    assert_eq!(read(&reg, h, &mut buf), (OK, 4));
    assert_eq!(available(&reg, h), (OK, 2));
    reg.finish(h).unwrap();
    assert_eq!(read(&reg, h, &mut buf), (OK, 2));
    assert_eq!(
        available(&reg, h),
        (OK, 0),
        "at the end: OK with 0, not END"
    );
    reg.fail(h, ErrorCode::IntegrityError).unwrap();
    let number = error_number(ErrorCode::IntegrityError);
    assert_eq!(available(&reg, h), (FAILED, number));
    assert_eq!(read(&reg, h, &mut buf), (FAILED, number));
}

#[test]
fn ffi_stream_available_null_out_is_invalid_argument() {
    let (reg, h) = one_stream();
    // SAFETY: the registry is live; a null `out_len` is allowed by the
    // contract.
    let status = unsafe { rq_stream_available(&raw const reg, h.raw(), ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);
}

// ---- the registry and the copies ----

/// ADR-002 copy budget: each byte is copied once into the stream (write)
/// and once out of it (read); the exports make no other copy.
#[test]
fn ffi_stream_one_copy() {
    let reg = StreamRegistry::new(1);
    let h = reg
        .open(StreamLimits {
            prefix_buffer_bytes: 64,
            max_chunk_bytes: 16,
        })
        .unwrap();
    let doc: Vec<u8> = (0..1000u32).map(|i| (i * 31 + 7) as u8).collect();
    let (mut written, mut moved_out) = (0usize, 0usize);
    let mut buf = [0u8; 16];
    let mut got = Vec::new();
    while written < doc.len() {
        match write(&reg, h, &doc[written..(written + 50).min(doc.len())]) {
            (OK, n) => written += n,
            (PENDING, 0) => {}
            other => panic!("write {other:?}"),
        }
        if let (OK, n) = read(&reg, h, &mut buf) {
            moved_out += n;
            got.extend_from_slice(&buf[..n]);
        }
    }
    reg.finish(h).unwrap();
    loop {
        match read(&reg, h, &mut buf) {
            (OK, n) => {
                moved_out += n;
                got.extend_from_slice(&buf[..n]);
            }
            (END, 0) => break,
            other => panic!("read {other:?}"),
        }
    }
    assert_eq!(got, doc);
    assert_eq!(written + moved_out, 2000);
    assert_eq!(reg.copied_bytes(h), Ok(2000), "one copy per direction");
}

#[test]
fn ffi_stream_registry_full() {
    let reg = StreamRegistry::new(2);
    let a = reg.open(LIMITS).unwrap();
    let _b = reg.open(LIMITS).unwrap();
    assert_eq!(reg.open(LIMITS), Err(RegistryError::Full));
    assert_eq!(close(&reg, a), OK);
    assert!(reg.open(LIMITS).is_ok());
    assert_eq!(reg.live_streams(), Ok(2));
}

/// A stream with `max_chunk_bytes == 0` starts failed (DL-249 (2)): the
/// reader gets FAILED with `CONFIG_INVALID`, never a wait for ever.
#[test]
fn ffi_stream_zero_chunk_fails_closed() {
    let reg = StreamRegistry::new(1);
    let h = reg
        .open(StreamLimits {
            prefix_buffer_bytes: 8,
            max_chunk_bytes: 0,
        })
        .unwrap();
    let number = error_number(ErrorCode::ConfigInvalid);
    let mut buf = [0u8; 4];
    assert_eq!(read(&reg, h, &mut buf), (FAILED, number));
    assert_eq!(write(&reg, h, b"ab"), (FAILED, number));
    assert_eq!(available(&reg, h), (FAILED, number));
}

#[test]
fn ffi_stream_registry_error_debug_exact_text() {
    assert_eq!(format!("{:?}", RegistryError::Full), "Full");
    assert_eq!(
        format!("{:?}", RegistryError::UnknownHandle),
        "UnknownHandle"
    );
    assert_eq!(format!("{:?}", RegistryError::Broken), "Broken");
}

/// Every catalog code has its own number from 1 to 20, and a failed stream
/// gives that number through `read`, `write` and `available`.
#[test]
fn ffi_stream_error_numbers_cover_the_catalog() {
    let mut numbers: Vec<usize> = ErrorCode::ALL.iter().map(|c| error_number(*c)).collect();
    assert_eq!(numbers[..3], [1, 2, 3]);
    assert_eq!(error_number(ErrorCode::InternalError), 18);
    assert_eq!(error_number(ErrorCode::StorageUnavailable), 20);
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=20).collect::<Vec<_>>());
    let reg = StreamRegistry::new(1);
    let mut buf = [0u8; 4];
    for code in ErrorCode::ALL {
        let h = reg.open(LIMITS).unwrap();
        reg.fail(h, code).unwrap();
        assert_eq!(read(&reg, h, &mut buf), (FAILED, error_number(code)));
        assert_eq!(write(&reg, h, b"a"), (FAILED, error_number(code)));
        assert_eq!(available(&reg, h), (FAILED, error_number(code)));
        assert_eq!(close(&reg, h), OK);
    }
}

/// The statuses are distinct; the ones that end the stream or refuse the
/// call are negative, so a failure is never END.
#[test]
fn ffi_stream_status_values() {
    assert_eq!(
        STATUSES,
        [
            ("OK", 0),
            ("END", 1),
            ("PENDING", 2),
            ("CLOSED", -1),
            ("FAILED", -2),
            ("INVALID_ARGUMENT", -3),
            ("PANIC", -4),
        ]
    );
    assert_eq!(
        [OK, END, PENDING, CLOSED, FAILED, INVALID_ARGUMENT, PANIC],
        STATUSES.map(|(_, v)| v)
    );
}

#[test]
fn ffi_stream_registry_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<StreamRegistry>();
}

/// One producer thread and one reader thread on one registry: the bytes
/// arrive equal and in order (ADR-009 item 7). Both loops are bounded.
#[test]
fn ffi_stream_two_threads() {
    // Miri runs threads about a thousand times slower: a short document
    // there.
    let size: u32 = if cfg!(miri) { 300 } else { 64 * 1024 };
    let doc: Vec<u8> = (0..size).map(|i| (i * 31 + 7) as u8).collect();
    let reg = StreamRegistry::new(2);
    let h = reg
        .open(StreamLimits {
            prefix_buffer_bytes: 64,
            max_chunk_bytes: 16,
        })
        .unwrap();
    let max_spins = 10_000_000usize;
    let got = std::thread::scope(|scope| {
        let producer = scope.spawn(|| {
            let mut at = 0;
            let mut spins = 0;
            while at < doc.len() {
                match write(&reg, h, &doc[at..(at + 37).min(doc.len())]) {
                    (OK, n) => at += n,
                    (PENDING, 0) => {
                        spins += 1;
                        assert!(spins < max_spins, "producer spins");
                        std::thread::yield_now();
                    }
                    other => panic!("write {other:?}"),
                }
            }
            reg.finish(h).unwrap();
        });
        let reader = scope.spawn(|| {
            let mut got = Vec::with_capacity(doc.len());
            let mut buf = [0u8; 23];
            let mut spins = 0;
            loop {
                match read(&reg, h, &mut buf) {
                    (OK, n) => got.extend_from_slice(&buf[..n]),
                    (END, 0) => break got,
                    (PENDING, 0) => {
                        spins += 1;
                        assert!(spins < max_spins, "reader spins");
                        std::thread::yield_now();
                    }
                    other => panic!("read {other:?}"),
                }
            }
        });
        producer.join().unwrap();
        reader.join().unwrap()
    });
    assert_eq!(got, doc);
    assert_eq!(reg.copied_bytes(h), Ok(2 * u64::from(size)));
    assert!(!reg.is_broken());
}
