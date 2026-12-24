// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The hand-written C ABI of `include/rq_bench.h` (CONTRACT.md section 10).
//!
//! `RqBenchStream *` is an opaque handle: its address is a key of the handle table
//! ([`crate::registry`]), made with `ptr::without_provenance_mut`, and it is never
//! dereferenced. A null, closed or forged handle gives [`E_HANDLE`]; `rq_bench_close` twice
//! gives [`E_HANDLE`] the second time.
//!
//! Write direction (WP-09 S1): `rq_bench_open_sink` gives a handle of a sink;
//! `rq_bench_write` copies the caller bytes into the buffer of the sink during the call;
//! `rq_bench_sink_check` checks them against the document rule; `rq_bench_sink_finish` gives
//! the SHA-256 of the received document. A stream handle in a sink call, or a sink handle in a
//! stream call, gives [`E_HANDLE`].

use std::convert::Infallible;
use std::num::NonZeroUsize;
use std::ptr;

use super::{E_ARG, E_NULL, E_PANIC, END, OK, code, fault_point, guard, sink_code, write_code};
use crate::doc::sink::Sink;
use crate::registry;

/// Opaque stream type of the C header. Rust never creates or reads a value of it.
#[repr(C)]
pub struct RqBenchStream {
    _private: [u8; 0],
}

/// Result of one read into a raw caller buffer: a status code and the byte count.
///
/// # Safety
///
/// `buf` is null or valid for writes of `cap` bytes for the whole call.
pub(crate) unsafe fn read_raw(handle: usize, buf: *mut u8, cap: usize) -> (i32, usize) {
    if buf.is_null() {
        return (E_NULL, 0);
    }
    let Some(cap) = NonZeroUsize::new(cap) else {
        return (E_ARG, 0);
    };
    let read = registry::global().with(handle, |stream| {
        stream.read_with(cap, |slice| {
            // SAFETY: `slice.len() <= cap` (contract of `Stream::read_with`); the caller of
            // `read_raw` guarantees that `buf` is valid for writes of `cap` bytes. `slice` is
            // in an immutable static table and `buf` is writable memory, so they do not overlap.
            unsafe { ptr::copy_nonoverlapping(slice.as_ptr(), buf, slice.len()) };
            Ok::<(), Infallible>(())
        })
    });
    match read {
        Err(e) => (code(e), 0),
        Ok(Ok(Some(n))) => (OK, n),
        Ok(Ok(None)) => (END, 0),
        Ok(Err(never)) => match never {},
    }
}

/// Result of one write from a raw caller buffer: a status code. Copies all `len` bytes into the
/// sink of `handle`, or nothing.
///
/// # Safety
///
/// `buf` is null or valid for reads of `len` bytes for the whole call, and does not point into
/// memory that the library owns.
pub(crate) unsafe fn write_raw(handle: usize, buf: *const u8, len: usize) -> i32 {
    if buf.is_null() {
        return E_NULL;
    }
    if len == 0 {
        return E_ARG;
    }
    let written = registry::global().with_sink(handle, |sink| {
        sink.write_with(len, |dst| {
            fault_point();
            // SAFETY: `dst.len() == len` (contract of `Sink::write_with`, which calls this only
            // when `1 <= len <= free()`); the caller of `write_raw` guarantees that `buf` is
            // valid for reads of `len` bytes. `dst` is the buffer of the sink, which the library
            // owns, and the caller guarantees that `buf` does not point into library memory, so
            // the ranges do not overlap.
            unsafe { ptr::copy_nonoverlapping(buf, dst.as_mut_ptr(), dst.len()) };
            Ok::<(), Infallible>(())
        })
    });
    match written {
        Err(e) => code(e),
        Ok(Ok(())) => OK,
        Ok(Err(e)) => write_code(e, |never| match never {}),
    }
}

/// Opens the document of `size` bytes in chunks of `chunk` bytes (`1 ..= 65536`).
/// Returns null for a bad argument or when 1024 streams are open.
#[unsafe(no_mangle)]
pub extern "C" fn rq_bench_open(size: u64, chunk: u32) -> *mut RqBenchStream {
    guard(ptr::null_mut(), || {
        match registry::global().open(size, chunk) {
            Ok(handle) => ptr::without_provenance_mut(handle.get()),
            Err(_) => ptr::null_mut(),
        }
    })
}

/// Copies the next chunk (at most `min(chunk, cap)` bytes) into `buf` and writes its length
/// to `*out_len`. Returns [`OK`], [`END`] (with `*out_len == 0`) or a negative error.
///
/// # Safety
///
/// `buf` is null or valid for writes of `cap` bytes. `out_len` is null or valid for one
/// aligned `size_t` write. `buf` and `out_len` do not overlap. No other thread reads or
/// writes this memory during the call. `s` may be any value. The same text is in
/// `include/rq_bench.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_bench_read(
    s: *mut RqBenchStream,
    buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    guard(E_PANIC, || {
        if out_len.is_null() {
            return E_NULL;
        }
        // SAFETY: the caller of `rq_bench_read` guarantees that `buf` is null or valid for
        // writes of `cap` bytes.
        let (status, n) = unsafe { read_raw(s.addr(), buf, cap) };
        // SAFETY: `out_len` is not null, and the caller guarantees that it is valid for one
        // aligned `size_t` write.
        unsafe { out_len.write(n) };
        status
    })
}

/// Closes the stream. Returns [`OK`], or [`E_HANDLE`] for a null, unknown or closed handle
/// (so a second close is a defined error).
#[unsafe(no_mangle)]
pub extern "C" fn rq_bench_close(s: *mut RqBenchStream) -> i32 {
    guard(E_PANIC, || match registry::global().close(s.addr()) {
        Ok(()) => OK,
        Err(e) => code(e),
    })
}

/// Writes the count of bytes that the Rust side copied out of the stream (or into the sink) to
/// `*out`.
///
/// # Safety
///
/// `out` is null or valid for one aligned `uint64_t` write. No other thread reads or writes
/// this memory during the call. `s` may be any value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_bench_copied(s: *mut RqBenchStream, out: *mut u64) -> i32 {
    guard(E_PANIC, || {
        if out.is_null() {
            return E_NULL;
        }
        match registry::global().copied(s.addr()) {
            Ok(n) => {
                // SAFETY: `out` is not null and the caller guarantees one aligned u64 write.
                unsafe { out.write(n) };
                OK
            }
            Err(e) => code(e),
        }
    })
}

/// Opens a sink for the document of `size` bytes in writes of at most `chunk` bytes
/// (`1 ..= 65536`). Returns null for a bad argument or when 1024 streams and sinks are open.
#[unsafe(no_mangle)]
pub extern "C" fn rq_bench_open_sink(size: u64, chunk: u32) -> *mut RqBenchStream {
    guard(ptr::null_mut(), || {
        fault_point();
        match registry::global().open_sink(size, chunk) {
            Ok(handle) => ptr::without_provenance_mut(handle.get()),
            Err(_) => ptr::null_mut(),
        }
    })
}

/// Copies `len` bytes from `buf` into the sink during the call (one copy) and keeps no pointer.
/// Returns [`OK`] when the sink took all of them. `len` must be `1 ..= free`, where free is the
/// unchecked room of the buffer (`chunk` bytes) and at most the rest of the document; else
/// [`E_ARG`] and nothing is copied. A null `buf` gives [`E_NULL`], also with `len == 0`. After a
/// failed check every write gives [`super::E_DATA`].
///
/// # Safety
///
/// `buf` is null or valid for reads of `len` bytes. `buf` does not point into memory that the
/// library owns. No other thread writes this memory during the call. `s` may be any value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_bench_write(s: *mut RqBenchStream, buf: *const u8, len: usize) -> i32 {
    guard(E_PANIC, || {
        // SAFETY: the caller of `rq_bench_write` guarantees that `buf` is null or valid for
        // reads of `len` bytes, and that it does not point into library memory.
        unsafe { write_raw(s.addr(), buf, len) }
    })
}

/// Checks the written bytes that are not checked yet against the document rule and empties the
/// buffer of the sink. Returns [`OK`], or [`super::E_DATA`] for a wrong byte (now or before).
#[unsafe(no_mangle)]
pub extern "C" fn rq_bench_sink_check(s: *mut RqBenchStream) -> i32 {
    guard(E_PANIC, || {
        fault_point();
        match registry::global().with_sink(s.addr(), Sink::check) {
            Ok(Ok(())) => OK,
            Ok(Err(e)) => sink_code(e),
            Err(e) => code(e),
        }
    })
}

/// Writes the SHA-256 of the received document (32 bytes) to `out` when all `size` bytes are
/// written and checked. Returns [`E_ARG`] when `cap < 32` or the document is not complete, and
/// [`super::E_DATA`] after a failed check.
///
/// # Safety
///
/// `out` is null or valid for writes of `cap` bytes. No other thread reads or writes this
/// memory during the call. `s` may be any value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_bench_sink_finish(
    s: *mut RqBenchStream,
    out: *mut u8,
    cap: usize,
) -> i32 {
    guard(E_PANIC, || {
        fault_point();
        if out.is_null() {
            return E_NULL;
        }
        if cap < 32 {
            return E_ARG;
        }
        match registry::global().with_sink(s.addr(), |sink| sink.finish()) {
            Ok(Ok(digest)) => {
                // SAFETY: `out` is not null and valid for `cap >= 32` bytes (caller); `digest`
                // is a local array, so the ranges do not overlap.
                unsafe { ptr::copy_nonoverlapping(digest.as_ptr(), out, digest.len()) };
                OK
            }
            Ok(Err(e)) => sink_code(e),
            Err(e) => code(e),
        }
    })
}

/// Writes the SHA-256 of the document of `size` bytes (32 bytes) to `out`.
/// Returns [`E_ARG`] when `cap < 32` or `size` is above the limit.
///
/// # Safety
///
/// `out` is null or valid for writes of `cap` bytes. No other thread reads or writes this
/// memory during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_bench_sha256(size: u64, out: *mut u8, cap: usize) -> i32 {
    guard(E_PANIC, || {
        if out.is_null() {
            return E_NULL;
        }
        if cap < 32 {
            return E_ARG;
        }
        let Some(digest) = crate::doc_sha256(size) else {
            return E_ARG;
        };
        // SAFETY: `out` is not null and valid for `cap >= 32` bytes (caller); `digest` is a
        // local array, so the ranges do not overlap.
        unsafe { ptr::copy_nonoverlapping(digest.as_ptr(), out, digest.len()) };
        OK
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests {
    use super::super::{E_DATA, E_HANDLE, inject_panic};
    use super::*;
    use crate::doc::byte_at;

    /// `rq_bench_write` of all of `bytes`.
    fn write(s: *mut RqBenchStream, bytes: &[u8]) -> i32 {
        // SAFETY: `bytes` is a live local slice of `bytes.len()` bytes that the library does not
        // own.
        unsafe { rq_bench_write(s, bytes.as_ptr(), bytes.len()) }
    }

    /// `rq_bench_write` with a raw pointer and length (the contract tests).
    fn write_raw_len(s: *mut RqBenchStream, buf: *const u8, len: usize) -> i32 {
        // SAFETY: each caller passes null, or a live buffer of at least `len` bytes, or a length
        // that the export refuses before it reads (the test says which).
        unsafe { rq_bench_write(s, buf, len) }
    }

    /// `rq_bench_sink_finish` with `cap <= out.len()`; `None` passes null.
    fn finish(s: *mut RqBenchStream, out: Option<&mut [u8]>, cap: usize) -> i32 {
        let out = out.map_or(ptr::null_mut(), |b| {
            assert!(cap <= b.len());
            b.as_mut_ptr()
        });
        // SAFETY: `out` is null or a live local buffer of at least `cap` bytes (asserted).
        unsafe { rq_bench_sink_finish(s, out, cap) }
    }

    fn doc(from: u64, n: usize) -> Vec<u8> {
        (from..from + n as u64).map(byte_at).collect()
    }

    fn copied_of(s: *mut RqBenchStream) -> u64 {
        let mut n = u64::MAX;
        assert_eq!(copied(s, Some(&mut n)), OK);
        n
    }

    /// `rq_bench_read` with `cap <= buf.len()`; `None` passes null.
    fn read_with(
        s: *mut RqBenchStream,
        buf: Option<&mut [u8]>,
        cap: usize,
        out_len: Option<&mut usize>,
    ) -> i32 {
        let buf = buf.map_or(ptr::null_mut(), |b| {
            assert!(cap <= b.len());
            b.as_mut_ptr()
        });
        let out_len = out_len.map_or(ptr::null_mut(), ptr::from_mut);
        // SAFETY: `buf` is null or a live local buffer of at least `cap` bytes (asserted);
        // `out_len` is null or a live, aligned local `usize`.
        unsafe { rq_bench_read(s, buf, cap, out_len) }
    }

    fn read(s: *mut RqBenchStream, buf: &mut [u8]) -> (i32, usize) {
        let mut n = usize::MAX;
        let cap = buf.len();
        let status = read_with(s, Some(buf), cap, Some(&mut n));
        (status, n)
    }

    /// `rq_bench_copied`; `None` passes null.
    fn copied(s: *mut RqBenchStream, out: Option<&mut u64>) -> i32 {
        let out = out.map_or(ptr::null_mut(), ptr::from_mut);
        // SAFETY: `out` is null or a live, aligned local `u64`.
        unsafe { rq_bench_copied(s, out) }
    }

    /// `rq_bench_sha256` with `cap <= out.len()`; `None` passes null.
    fn sha(size: u64, out: Option<&mut [u8]>, cap: usize) -> i32 {
        let out = out.map_or(ptr::null_mut(), |b| {
            assert!(cap <= b.len());
            b.as_mut_ptr()
        });
        // SAFETY: `out` is null or a live local buffer of at least `cap` bytes (asserted).
        unsafe { rq_bench_sha256(size, out, cap) }
    }

    fn read_all(size: u64, chunk: u32) -> (Vec<u8>, Vec<usize>) {
        let s = rq_bench_open(size, chunk);
        assert!(!s.is_null());
        let mut buf = vec![0_u8; chunk as usize];
        let mut doc = Vec::new();
        let mut lens = Vec::new();
        loop {
            let (status, n) = read(s, &mut buf);
            if status == END {
                assert_eq!(n, 0);
                break;
            }
            assert_eq!(status, OK);
            lens.push(n);
            doc.extend_from_slice(&buf[..n]);
        }
        let mut count = 0;
        assert_eq!(copied(s, Some(&mut count)), OK);
        assert_eq!(count, size);
        assert_eq!(rq_bench_close(s), OK);
        (doc, lens)
    }

    #[test]
    fn c_abi_reads_the_document() {
        let (doc, lens) = read_all(1 << 20, 16_384);
        assert_eq!(lens, vec![16_384; 64]);
        assert_eq!(doc.len(), 1 << 20);
        assert!(doc.iter().enumerate().all(|(i, b)| *b == byte_at(i as u64)));
        let (_, lens) = read_all(1 << 20, 65_536);
        assert_eq!(lens, vec![65_536; 16]);
        let (doc, lens) = read_all(40_000, 16_384);
        assert_eq!(lens, vec![16_384, 16_384, 7_232]);
        assert_eq!(doc, (0..40_000_u64).map(byte_at).collect::<Vec<_>>());
    }

    #[test]
    fn c_abi_null_handle() {
        let mut buf = [0_u8; 16];
        assert_eq!(read(ptr::null_mut(), &mut buf), (E_HANDLE, 0));
        // A forged handle is a table miss, not a dereference.
        let forged = ptr::without_provenance_mut::<RqBenchStream>(0xdead_beef);
        assert_eq!(read(forged, &mut buf), (E_HANDLE, 0));
        assert_eq!(rq_bench_close(ptr::null_mut()), E_HANDLE);
        assert_eq!(rq_bench_close(forged), E_HANDLE);
        let mut count = 7;
        assert_eq!(copied(ptr::null_mut(), Some(&mut count)), E_HANDLE);
        assert_eq!(count, 7, "not written on error");
    }

    #[test]
    fn c_abi_close_twice() {
        let s = rq_bench_open(100, 10);
        assert!(!s.is_null());
        assert_eq!(rq_bench_close(s), OK);
        assert_eq!(rq_bench_close(s), E_HANDLE);
        let mut buf = [0_u8; 10];
        assert_eq!(read(s, &mut buf), (E_HANDLE, 0), "read after close");
        assert_eq!(copied(s, Some(&mut 0)), E_HANDLE, "copied after close");
    }

    #[test]
    fn c_abi_read_after_end() {
        let s = rq_bench_open(5, 4);
        let mut buf = [0_u8; 4];
        assert_eq!(read(s, &mut buf), (OK, 4));
        assert_eq!(read(s, &mut buf), (OK, 1));
        assert_eq!(buf[0], byte_at(4));
        for _ in 0..3 {
            assert_eq!(read(s, &mut buf), (END, 0));
        }
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn c_abi_bad_arguments() {
        assert!(rq_bench_open(10, 0).is_null());
        assert!(rq_bench_open(10, 65_537).is_null());
        assert!(rq_bench_open(u64::MAX, 1).is_null());
        let s = rq_bench_open(10, 4);
        let mut buf = [0_u8; 4];
        // Null out_len: an error, and the stream does not move.
        assert_eq!(read_with(s, Some(&mut buf), 4, None), E_NULL);
        // Null buffer: out_len is 0.
        let mut n = 99;
        assert_eq!(read_with(s, None, 4, Some(&mut n)), E_NULL);
        assert_eq!(n, 0);
        // A buffer of 0 bytes cannot make progress.
        n = 99;
        assert_eq!(read_with(s, Some(&mut buf), 0, Some(&mut n)), E_ARG);
        assert_eq!(n, 0);
        // A smaller buffer gives a shorter slice; nothing is lost.
        let mut small = [0_u8; 3];
        assert_eq!(read(s, &mut small), (OK, 3));
        assert_eq!(small, [0, 1, 2].map(byte_at));
        assert_eq!(read(s, &mut buf), (OK, 4));
        assert_eq!(buf, [3, 4, 5, 6].map(byte_at));
        assert_eq!(read(s, &mut buf), (OK, 3));
        assert_eq!(read(s, &mut buf), (END, 0));
        assert_eq!(copied(s, None), E_NULL);
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn c_abi_writes_only_inside_cap() {
        let s = rq_bench_open(100, 64);
        let mut buf = [0xee_u8; 32];
        let mut n = 0;
        assert_eq!(read_with(s, Some(&mut buf), 8, Some(&mut n)), OK);
        assert_eq!(n, 8);
        assert!(buf[8..].iter().all(|&b| b == 0xee));
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn c_abi_sha() {
        let mut out = [0_u8; 32];
        assert_eq!(sha(40_000, Some(&mut out), 32), OK);
        assert_eq!(out, crate::doc_sha256(40_000).unwrap());
        assert_eq!(sha(1, Some(&mut out), 31), E_ARG);
        assert_eq!(sha(u64::MAX, Some(&mut out), 32), E_ARG);
        assert_eq!(sha(1, None, 32), E_NULL);
    }

    fn write_all(size: u64, chunk: u32) {
        let s = rq_bench_open_sink(size, chunk);
        assert!(!s.is_null());
        let document = doc(0, usize::try_from(size).unwrap());
        for c in document.chunks(chunk as usize) {
            assert_eq!(write(s, c), OK);
            assert_eq!(rq_bench_sink_check(s), OK);
        }
        assert_eq!(copied_of(s), size, "one copy per byte");
        let mut digest = [0_u8; 32];
        assert_eq!(finish(s, Some(&mut digest), 32), OK);
        assert_eq!(digest, crate::doc_sha256(size).unwrap());
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn abi_write_takes_the_document() {
        write_all(1 << 20, 16_384);
        write_all(1 << 20, 65_536);
        write_all(40_000, 16_384);
        write_all(0, 16);
    }

    #[test]
    fn abi_write_closed_handle() {
        let bytes = doc(0, 4);
        let forged = ptr::without_provenance_mut::<RqBenchStream>(0xdead_beef);
        let mut digest = [0_u8; 32];
        for bad in [ptr::null_mut(), forged] {
            assert_eq!(write(bad, &bytes), E_HANDLE);
            assert_eq!(rq_bench_sink_check(bad), E_HANDLE);
            assert_eq!(finish(bad, Some(&mut digest), 32), E_HANDLE);
        }
        let s = rq_bench_open_sink(4, 4);
        assert_eq!(rq_bench_close(s), OK);
        assert_eq!(rq_bench_close(s), E_HANDLE, "close twice");
        assert_eq!(write(s, &bytes), E_HANDLE, "write after close");
        assert_eq!(rq_bench_sink_check(s), E_HANDLE);
        assert_eq!(finish(s, Some(&mut digest), 32), E_HANDLE);
        assert_eq!(copied(s, Some(&mut 0)), E_HANDLE);
        assert_eq!(digest, [0; 32], "not written on error");
    }

    #[test]
    fn abi_write_and_read_handles_do_not_mix() {
        let stream = rq_bench_open(4, 4);
        let sink = rq_bench_open_sink(4, 4);
        assert_eq!(write(stream, &doc(0, 4)), E_HANDLE);
        assert_eq!(rq_bench_sink_check(stream), E_HANDLE);
        assert_eq!(finish(stream, Some(&mut [0; 32]), 32), E_HANDLE);
        let mut buf = [0_u8; 4];
        assert_eq!(read(sink, &mut buf), (E_HANDLE, 0));
        assert_eq!(rq_bench_close(stream), OK);
        assert_eq!(rq_bench_close(sink), OK);
    }

    #[test]
    fn abi_write_null_pointer() {
        let s = rq_bench_open_sink(10, 4);
        // A null buffer is refused with every length, also 0 (as the read refuses it).
        assert_eq!(write_raw_len(s, ptr::null(), 0), E_NULL);
        assert_eq!(write_raw_len(s, ptr::null(), 4), E_NULL);
        assert_eq!(finish(s, None, 32), E_NULL);
        assert_eq!(copied_of(s), 0, "nothing copied");
        assert_eq!(write(s, &doc(0, 4)), OK, "the sink still works");
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn abi_write_length_over_the_limit() {
        let s = rq_bench_open_sink(10, 4);
        let bytes = doc(0, 8);
        assert_eq!(write_raw_len(s, bytes.as_ptr(), 0), E_ARG, "0 bytes");
        assert_eq!(write(s, &bytes[..5]), E_ARG, "over the chunk");
        // The export refuses these lengths before it reads; the buffer is shorter on purpose.
        for len in [usize::MAX, isize::MAX.unsigned_abs() + 1, 1 << 40] {
            assert_eq!(write_raw_len(s, bytes.as_ptr(), len), E_ARG, "len {len}");
        }
        assert_eq!(copied_of(s), 0);
        assert_eq!(write(s, &bytes[..3]), OK);
        assert_eq!(
            write(s, &doc(3, 2)),
            E_ARG,
            "over the free part of the buffer"
        );
        assert_eq!(write(s, &doc(3, 1)), OK);
        assert_eq!(rq_bench_sink_check(s), OK);
        assert_eq!(write(s, &doc(4, 4)), OK);
        assert_eq!(rq_bench_sink_check(s), OK);
        assert_eq!(write(s, &doc(8, 3)), E_ARG, "over the end of the document");
        assert_eq!(write(s, &doc(8, 2)), OK);
        assert_eq!(rq_bench_sink_check(s), OK);
        assert_eq!(write(s, &doc(10, 1)), E_ARG, "after the end");
        assert_eq!(copied_of(s), 10);
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn abi_write_reads_only_len_bytes() {
        let s = rq_bench_open_sink(3, 8);
        // Bytes 3.. are wrong; the check passes because only `len` bytes are read.
        let mut bytes = doc(0, 8);
        bytes[3..].fill(0xee);
        assert_eq!(write_raw_len(s, bytes.as_ptr(), 3), OK);
        assert_eq!(rq_bench_sink_check(s), OK);
        let mut digest = [0_u8; 32];
        assert_eq!(finish(s, Some(&mut digest), 32), OK);
        assert_eq!(digest, crate::doc_sha256(3).unwrap());
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn abi_write_wrong_byte_fails_closed() {
        let s = rq_bench_open_sink(8, 4);
        let mut bytes = doc(0, 4);
        bytes[0] ^= 0x80;
        assert_eq!(write(s, &bytes), OK, "the write only copies");
        assert_eq!(rq_bench_sink_check(s), E_DATA);
        assert_eq!(rq_bench_sink_check(s), E_DATA, "check again");
        assert_eq!(write(s, &doc(4, 4)), E_DATA);
        assert_eq!(finish(s, Some(&mut [0; 32]), 32), E_DATA);
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn abi_write_finish_arguments() {
        let s = rq_bench_open_sink(4, 4);
        let mut digest = [0_u8; 32];
        assert_eq!(finish(s, Some(&mut digest), 32), E_ARG, "nothing written");
        assert_eq!(write(s, &doc(0, 4)), OK);
        assert_eq!(finish(s, Some(&mut digest), 32), E_ARG, "not checked");
        assert_eq!(rq_bench_sink_check(s), OK);
        assert_eq!(finish(s, Some(&mut digest), 31), E_ARG, "cap 31");
        assert_eq!(digest, [0; 32]);
        assert_eq!(finish(s, Some(&mut digest), 32), OK);
        assert_eq!(digest, crate::doc_sha256(4).unwrap());
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn abi_write_bad_open_arguments() {
        assert!(rq_bench_open_sink(10, 0).is_null());
        assert!(rq_bench_open_sink(10, 65_537).is_null());
        assert!(rq_bench_open_sink(u64::MAX, 1).is_null());
    }

    /// Review L-4: a panic inside each new export gives the error value, and the next call on
    /// the same handle answers normally. The panic in `rq_bench_write` happens while the table
    /// lock is held, so this also checks that a poisoned lock is taken over.
    #[test]
    fn abi_write_panic_guard() {
        inject_panic();
        assert!(rq_bench_open_sink(4, 4).is_null(), "open_sink");
        let s = rq_bench_open_sink(4, 4);
        assert!(!s.is_null(), "open_sink after the panic");

        inject_panic();
        assert_eq!(write(s, &doc(0, 4)), E_PANIC, "write");
        assert_eq!(copied_of(s), 0, "the panic copied nothing");
        assert_eq!(write(s, &doc(0, 4)), OK, "write after the panic");

        inject_panic();
        assert_eq!(rq_bench_sink_check(s), E_PANIC, "check");
        assert_eq!(rq_bench_sink_check(s), OK, "check after the panic");

        let mut digest = [0_u8; 32];
        inject_panic();
        assert_eq!(finish(s, Some(&mut digest), 32), E_PANIC, "finish");
        assert_eq!(
            finish(s, Some(&mut digest), 32),
            OK,
            "finish after the panic"
        );
        assert_eq!(digest, crate::doc_sha256(4).unwrap());
        assert_eq!(rq_bench_close(s), OK);
    }

    #[test]
    fn header_matches_the_rust_values() {
        let header = include_str!("../../include/rq_bench.h");
        for (name, value) in [
            ("RQ_BENCH_OK", OK),
            ("RQ_BENCH_END", END),
            ("RQ_BENCH_E_HANDLE", E_HANDLE),
            ("RQ_BENCH_E_NULL", E_NULL),
            ("RQ_BENCH_E_ARG", E_ARG),
            ("RQ_BENCH_E_PANIC", E_PANIC),
            ("RQ_BENCH_E_JNI", super::super::E_JNI),
            ("RQ_BENCH_E_DATA", E_DATA),
        ] {
            let line = format!("#define {name} ({value})");
            assert!(header.contains(&line), "header line: {line}");
        }
        for f in [
            "RqBenchStream *rq_bench_open(uint64_t size, uint32_t chunk);",
            "int32_t rq_bench_read(RqBenchStream *s, uint8_t *buf, size_t cap, size_t *out_len);",
            "int32_t rq_bench_close(RqBenchStream *s);",
            "int32_t rq_bench_copied(RqBenchStream *s, uint64_t *out);",
            "int32_t rq_bench_sha256(uint64_t size, uint8_t *out, size_t cap);",
            "RqBenchStream *rq_bench_open_sink(uint64_t size, uint32_t chunk);",
            "int32_t rq_bench_write(RqBenchStream *s, const uint8_t *buf, size_t len);",
            "int32_t rq_bench_sink_check(RqBenchStream *s);",
            "int32_t rq_bench_sink_finish(RqBenchStream *s, uint8_t *out, size_t cap);",
        ] {
            assert!(header.contains(f), "header declaration: {f}");
        }
    }

    /// Review L-5: each pointer contract of a `# Safety` section is in the C header, so a C or
    /// Swift caller sees the same rules as a Rust caller.
    #[test]
    fn header_has_the_pointer_contracts() {
        let header = include_str!("../../include/rq_bench.h");
        // Only the code above the tests, so the strings of this test do not match themselves.
        let source = include_str!("c.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        for (c_text, rust_text) in [
            (
                "Safety: buf is NULL or valid for writes of cap bytes.",
                "`buf` is null or valid for writes of `cap` bytes.",
            ),
            (
                "Safety: out_len is NULL or valid for one aligned size_t write.",
                "`out_len` is null or valid for one\n/// aligned `size_t` write.",
            ),
            (
                "Safety: buf and out_len do not overlap.",
                "`buf` and `out_len` do not overlap.",
            ),
            (
                "Safety: out is NULL or valid for one aligned uint64_t write.",
                "`out` is null or valid for one aligned `uint64_t` write.",
            ),
            (
                "Safety: out is NULL or valid for writes of cap bytes.",
                "`out` is null or valid for writes of `cap` bytes.",
            ),
            (
                "No other thread reads or writes that memory during the call.",
                "No other thread reads or writes",
            ),
            ("s: any value.", "`s` may be any value."),
        ] {
            assert!(header.contains(c_text), "header: {c_text}");
            assert!(code.contains(rust_text), "Rust # Safety: {rust_text}");
        }
        // Five unsafe exports with a `# Safety` section each (and the two raw helpers); the safe
        // exports take no pointer.
        assert_eq!(code.matches("pub unsafe extern \"C\" fn").count(), 5);
        assert_eq!(code.matches("# Safety").count(), 7);
        assert_eq!(code.matches("pub extern \"C\" fn").count(), 4);
    }

    /// The comment right above `decl` in the header (from the last `/*` before it), as one
    /// line: the line breaks and the ` * ` prefixes become single spaces.
    fn header_comment_of(header: &str, decl: &str) -> String {
        let at = header.find(decl).expect("declaration in the header");
        let before = &header[..at];
        let start = before.rfind("/*").unwrap();
        let end = before.rfind("*/").unwrap();
        assert!(end > start, "a comment right above {decl}");
        assert!(
            before[end + 2..].trim().is_empty(),
            "nothing between comment and {decl}"
        );
        before[start..end]
            .split_whitespace()
            .filter(|w| *w != "*")
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The write exports have their own pointer contracts right above their declarations in the
    /// header, with the same text as the Rust `# Safety` sections (review L-5).
    #[test]
    fn header_write_exports_have_their_contracts() {
        let header = include_str!("../../include/rq_bench.h");
        let source = include_str!("c.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        let write = header_comment_of(header, "int32_t rq_bench_write(");
        for line in [
            "Safety: buf is NULL or valid for reads of len bytes.",
            "Safety: buf does not point into memory that the library owns.",
            "The library keeps no pointer to buf after the call.",
            "len == 0 gives RQ_BENCH_E_ARG",
            "A NULL buf gives RQ_BENCH_E_NULL",
        ] {
            assert!(write.contains(line), "rq_bench_write comment: {line}");
        }
        for rust_text in [
            "`buf` is null or valid for reads of `len` bytes.",
            "`buf` does not point into memory that the\n/// library owns.",
            "and keeps no pointer.",
        ] {
            assert!(code.contains(rust_text), "Rust # Safety: {rust_text}");
        }
        let finish = header_comment_of(header, "int32_t rq_bench_sink_finish(");
        assert!(finish.contains("Safety: out is NULL or valid for writes of cap bytes."));
        for decl in [
            "RqBenchStream *rq_bench_open_sink(",
            "int32_t rq_bench_sink_check(",
        ] {
            let comment = header_comment_of(header, decl);
            assert!(!comment.contains("Safety:"), "{decl} takes no pointer");
        }
    }
}
