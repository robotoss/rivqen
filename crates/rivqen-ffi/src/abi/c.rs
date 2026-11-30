// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The four C exports of `include/rivqen_stream.h` (WP-09 S1 T-06).
//!
//! Every export runs its body in [`guard`]. A handle is a key of the
//! [`HandleTable`](crate::handle::HandleTable) of the registry, never a
//! pointer. The library writes a foreign buffer only inside `cap` bytes,
//! reads it only inside `len` bytes, and keeps no pointer after the call.
//! The `# Safety` section of each export is also in the header (review
//! L-5; the test `ffi_header` checks that the two texts are equal).
//!
//! Order of the checks in every export: (1) a non-null out pointer gets 0;
//! (2) a null registry gives `INVALID_ARGUMENT`; (3) a broken registry
//! gives `PANIC`; (4) the other arguments; (5) the lock and the handle;
//! (6) the stream.

use std::any::Any;
use std::mem;
use std::panic::{self, AssertUnwindSafe};
use std::slice;

use rivqen_model::error::ErrorCode;
use rivqen_stream::{ReadOutcome, StreamState};

use super::registry::{FaultPoint, RegistryError, StreamRegistry};
use super::status::{CLOSED, END, FAILED, INVALID_ARGUMENT, OK, PANIC, PENDING, error_number};
use crate::handle::Handle;

/// The largest `cap` or `len` that an export takes: no object of the
/// process can be larger (`slice::from_raw_parts`).
const MAX_LEN: usize = isize::MAX.unsigned_abs();

/// Runs `body`; a panic gives [`PANIC`] and closes the registry for ever
/// (fail closed, DL-244).
pub(super) fn guard(registry: *const StreamRegistry, body: impl FnOnce() -> i32) -> i32 {
    match panic::catch_unwind(AssertUnwindSafe(body)) {
        Ok(status) => status,
        Err(payload) => {
            // SAFETY: every export passes its own `registry` argument, and
            // its caller guarantees that it is null or points to a live
            // `StreamRegistry` for the whole call. The registry is only
            // read through a shared reference (an atomic store).
            if let Some(registry) = unsafe { registry.as_ref() } {
                registry.mark_broken();
            }
            drop_payload(payload);
            PANIC
        }
    }
}

/// Drops a panic payload. The drop of a payload can itself panic (a payload
/// type with such a `Drop`), and a panic out of an `extern "C"` function
/// aborts the app. So the drop runs in `catch_unwind` too, and the payload
/// of that second panic is leaked: one small allocation, only for such a
/// payload type (this crate has none).
fn drop_payload(payload: Box<dyn Any + Send>) {
    if let Err(second) = panic::catch_unwind(AssertUnwindSafe(move || drop(payload))) {
        mem::forget(second);
    }
}

/// Writes `value` to `*out` when `out` is not null.
///
/// # Safety
///
/// `out` is null or valid for one aligned `size_t` write.
unsafe fn put(out: *mut usize, value: usize) {
    if !out.is_null() {
        // SAFETY: `out` is not null, and the caller guarantees one aligned
        // write.
        unsafe { out.write(value) };
    }
}

/// The status of a registry error.
fn registry_status(error: RegistryError) -> i32 {
    match error {
        RegistryError::UnknownHandle => CLOSED,
        RegistryError::Broken => PANIC,
        // Only `open` gives `Full`, and no export opens a stream. Not
        // reached.
        RegistryError::Full => INVALID_ARGUMENT,
    }
}

/// The status and out value of one `DocumentStream::read`.
fn read_status(outcome: ReadOutcome) -> (i32, usize) {
    match outcome {
        ReadOutcome::Bytes(n) => (OK, n),
        ReadOutcome::Pending => (PENDING, 0),
        ReadOutcome::End => (END, 0),
        ReadOutcome::Failed(code) => (FAILED, error_number(code)),
        ReadOutcome::Closed => (CLOSED, 0),
        // `ReadOutcome` is `non_exhaustive`: an outcome that this channel
        // does not know is a failure, never an end. Not reached with
        // `rivqen-stream` of today (five variants).
        _ => (FAILED, error_number(ErrorCode::InternalError)),
    }
}

/// The status and out value of a call that moved no byte, by the state of
/// the stream: an open stream waits, a finished stream is at its end.
fn state_status(state: StreamState) -> (i32, usize) {
    match state {
        StreamState::Open => (PENDING, 0),
        StreamState::Finished => (END, 0),
        StreamState::Failed(code) => (FAILED, error_number(code)),
        StreamState::Closed => (CLOSED, 0),
        // As in `read_status`: an unknown state is a failure. Not reached.
        _ => (FAILED, error_number(ErrorCode::InternalError)),
    }
}

/// Reads bytes of the stream `handle` into `buf`.
///
/// Copies at most `min(cap, max_chunk_bytes)` bytes to the start of `buf`
/// (one copy, from the stream into `buf`) and keeps no pointer. Returns:
///
/// - `OK` with `*out_len` = the count (1 or more);
/// - `PENDING` (no byte now and no end), `END` (the document is complete
///   and read; also on every later call), `CLOSED` (a closed or unknown
///   handle), with `*out_len` = 0;
/// - `FAILED` with `*out_len` = the number of the catalog code; never
///   `END` after it;
/// - `INVALID_ARGUMENT` for a null `registry`, `buf` or `out_len`, a `cap`
///   of 0 (never a wait, DL-249) or above `isize::MAX`; `PANIC` after a
///   caught panic. With these, `*out_len` = 0 when `out_len` is not null,
///   and the stream does not change.
///
/// # Safety
///
/// - `registry` is NULL or points to a live registry that Rust code made, for the whole call.
/// - `buf` is NULL or valid for writes of `cap` bytes, and these bytes are initialized.
/// - `buf` does not point into memory that the library owns.
/// - `out_len` is NULL or valid for one aligned `size_t` write.
/// - `buf` and `out_len` do not overlap.
/// - No other thread reads or writes `buf` or `out_len` during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_stream_read(
    registry: *const StreamRegistry,
    handle: u64,
    buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    guard(registry, || {
        // SAFETY: the caller guarantees that `out_len` is null or valid for
        // one aligned write.
        unsafe { put(out_len, 0) };
        // SAFETY: the caller guarantees that `registry` is null or points to
        // a live registry for the whole call.
        let Some(registry) = (unsafe { registry.as_ref() }) else {
            return INVALID_ARGUMENT;
        };
        if registry.is_broken() {
            return PANIC;
        }
        registry.fault_point(FaultPoint::BeforeLock);
        if out_len.is_null() || buf.is_null() || cap == 0 || cap > MAX_LEN {
            return INVALID_ARGUMENT;
        }
        // The copy into `buf` runs under the lock of the registry. It is a
        // plain memory copy in this process, not a call out of the crate,
        // so DL-243 allows it.
        let (status, value) = registry
            .with_stream(Handle::from_raw(handle), |stream| {
                let n = cap.min(stream.available());
                // SAFETY: `buf` is not null (checked), and the caller
                // guarantees that it is valid for writes of `cap`
                // initialized bytes; `n <= cap <= isize::MAX`. No other
                // reference to this memory exists during the call: no other
                // thread uses it, it is not memory of the library (so not the
                // buffer of the stream), and it does not overlap `out_len`.
                // The slice ends with this closure.
                let dst = unsafe { slice::from_raw_parts_mut(buf, n) };
                read_status(stream.read(dst))
            })
            .unwrap_or_else(|error| (registry_status(error), 0));
        // SAFETY: as above for `out_len`; the slice over `buf` has ended.
        unsafe { put(out_len, value) };
        status
    })
}

/// Writes bytes from `buf` into the stream `handle`.
///
/// Copies the first bytes of `buf` that fit (at most `len`; one copy, from
/// `buf` into the stream) and keeps no pointer. Returns:
///
/// - `OK` with `*out_taken` = the count (1 or more; less than `len` when
///   the buffer of the stream is nearly full);
/// - `PENDING` (the buffer of the stream is full: write again after the
///   next read), `END` (the stream is complete and takes no byte), `CLOSED`
///   (a closed or unknown handle), with `*out_taken` = 0;
/// - `FAILED` with `*out_taken` = the number of the catalog code;
/// - `INVALID_ARGUMENT` for a null `registry`, `buf` or `out_taken`, a
///   `len` of 0 or above `isize::MAX`; `PANIC` after a caught panic. With
///   these, `*out_taken` = 0 when `out_taken` is not null, and the stream
///   does not change.
///
/// # Safety
///
/// - `registry` is NULL or points to a live registry that Rust code made, for the whole call.
/// - `buf` is NULL or valid for reads of `len` bytes, and these bytes are initialized.
/// - `buf` does not point into memory that the library owns.
/// - `out_taken` is NULL or valid for one aligned `size_t` write.
/// - `buf` and `out_taken` do not overlap.
/// - No other thread writes `buf`, or reads or writes `out_taken`, during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_stream_write(
    registry: *const StreamRegistry,
    handle: u64,
    buf: *const u8,
    len: usize,
    out_taken: *mut usize,
) -> i32 {
    guard(registry, || {
        // SAFETY: the caller guarantees that `out_taken` is null or valid
        // for one aligned write.
        unsafe { put(out_taken, 0) };
        // SAFETY: the caller guarantees that `registry` is null or points to
        // a live registry for the whole call.
        let Some(registry) = (unsafe { registry.as_ref() }) else {
            return INVALID_ARGUMENT;
        };
        if registry.is_broken() {
            return PANIC;
        }
        registry.fault_point(FaultPoint::BeforeLock);
        if out_taken.is_null() || buf.is_null() || len == 0 || len > MAX_LEN {
            return INVALID_ARGUMENT;
        }
        // The copy from `buf` runs under the lock of the registry: a plain
        // memory copy, not a call out of the crate (DL-243).
        let (status, value) = registry
            .with_stream(Handle::from_raw(handle), |stream| {
                let n = len.min(stream.free());
                // SAFETY: `buf` is not null (checked), and the caller
                // guarantees that it is valid for reads of `len` initialized
                // bytes; `n <= len <= isize::MAX`. No thread writes it during
                // the call, and it is not memory of the library, so it does
                // not overlap the buffer of the stream that `write` changes.
                // The slice ends with this closure.
                let src = unsafe { slice::from_raw_parts(buf, n) };
                match stream.write(src) {
                    0 => state_status(stream.state()),
                    taken => (OK, taken),
                }
            })
            .unwrap_or_else(|error| (registry_status(error), 0));
        // SAFETY: as above for `out_taken`; the slice over `buf` has ended.
        unsafe { put(out_taken, value) };
        status
    })
}

/// Closes the stream `handle`: the registry drops the stream and its
/// buffer, and the handle is never valid again (FFI-01, FFI-02). Returns
/// `OK`; `CLOSED` for a closed or unknown handle (so a second close is a
/// defined answer); `INVALID_ARGUMENT` for a null `registry`; `PANIC`
/// after a caught panic.
///
/// # Safety
///
/// - `registry` is NULL or points to a live registry that Rust code made, for the whole call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_stream_close(registry: *const StreamRegistry, handle: u64) -> i32 {
    guard(registry, || {
        // SAFETY: the caller guarantees that `registry` is null or points to
        // a live registry for the whole call.
        let Some(registry) = (unsafe { registry.as_ref() }) else {
            return INVALID_ARGUMENT;
        };
        if registry.is_broken() {
            return PANIC;
        }
        registry.fault_point(FaultPoint::BeforeLock);
        match registry.with_table(|table| table.remove(Handle::from_raw(handle))) {
            // The stream and its buffer are dropped here, after the lock.
            Ok(Some(_stream)) => OK,
            Ok(None) => CLOSED,
            Err(error) => registry_status(error),
        }
    })
}

/// Gives the bytes that the next read of the stream `handle` can give now:
/// the pending bytes, at most `max_chunk_bytes` (DL-249). Returns `OK` with
/// `*out_len` = the count (0 while the stream waits, and at the end: this
/// call never gives `END`, so a later failure can still reach the reader
/// before its read sees the end); `FAILED` with `*out_len` = the number of
/// the catalog code; `CLOSED`; `INVALID_ARGUMENT` for a null `registry` or
/// `out_len`; `PANIC` after a caught panic. `*out_len` is 0 when the
/// status is not `OK` or `FAILED`.
///
/// # Safety
///
/// - `registry` is NULL or points to a live registry that Rust code made, for the whole call.
/// - `out_len` is NULL or valid for one aligned `size_t` write.
/// - No other thread reads or writes `out_len` during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rq_stream_available(
    registry: *const StreamRegistry,
    handle: u64,
    out_len: *mut usize,
) -> i32 {
    guard(registry, || {
        // SAFETY: the caller guarantees that `out_len` is null or valid for
        // one aligned write.
        unsafe { put(out_len, 0) };
        // SAFETY: the caller guarantees that `registry` is null or points to
        // a live registry for the whole call.
        let Some(registry) = (unsafe { registry.as_ref() }) else {
            return INVALID_ARGUMENT;
        };
        if registry.is_broken() {
            return PANIC;
        }
        registry.fault_point(FaultPoint::BeforeLock);
        if out_len.is_null() {
            return INVALID_ARGUMENT;
        }
        let (status, value) = registry
            .with_stream(Handle::from_raw(handle), |stream| match stream.state() {
                StreamState::Open | StreamState::Finished => (OK, stream.available()),
                state => state_status(state),
            })
            .unwrap_or_else(|error| (registry_status(error), 0));
        // SAFETY: as above for `out_len`.
        unsafe { put(out_len, value) };
        status
    })
}
