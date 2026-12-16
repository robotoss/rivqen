// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Unit tests of the byte channel that need the test hook of the panic
//! guard or the private lock (review L-4, DL-244). The other tests call the
//! public exports from `tests/ffi_stream_*.rs`.
//!
//! The hook is a field of each registry and every test makes its own
//! registries, so the parallel tests of this binary never see each other's
//! hook or a broken registry of another test.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use rivqen_model::error::ErrorCode;
use rivqen_stream::StreamLimits;

use super::c::guard;
use super::registry::FaultPoint;
use super::status::{OK, PANIC, PENDING};
use super::{
    RegistryError, StreamRegistry, rq_stream_available, rq_stream_close, rq_stream_read,
    rq_stream_write,
};
use crate::handle::Handle;

const LIMITS: StreamLimits = StreamLimits {
    prefix_buffer_bytes: 8,
    max_chunk_bytes: 4,
};

/// `rq_stream_read` into all of `buf`.
fn read(registry: &StreamRegistry, handle: Handle, buf: &mut [u8]) -> (i32, usize) {
    let mut n = usize::MAX;
    // SAFETY: the registry is live for the call; `buf` is a live local slice
    // of `buf.len()` initialized bytes; `n` is a live, aligned local.
    let status = unsafe {
        rq_stream_read(
            ptr::from_ref(registry),
            handle.raw(),
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut n,
        )
    };
    (status, n)
}

/// `rq_stream_write` of all of `bytes`.
fn write(registry: &StreamRegistry, handle: Handle, bytes: &[u8]) -> (i32, usize) {
    let mut n = usize::MAX;
    // SAFETY: the registry is live for the call; `bytes` is a live local
    // slice that the library does not own; `n` is a live, aligned local.
    let status = unsafe {
        rq_stream_write(
            ptr::from_ref(registry),
            handle.raw(),
            bytes.as_ptr(),
            bytes.len(),
            &raw mut n,
        )
    };
    (status, n)
}

fn close(registry: &StreamRegistry, handle: Handle) -> i32 {
    // SAFETY: the registry is live for the call.
    unsafe { rq_stream_close(ptr::from_ref(registry), handle.raw()) }
}

fn available(registry: &StreamRegistry, handle: Handle) -> (i32, usize) {
    let mut n = usize::MAX;
    // SAFETY: the registry is live for the call; `n` is a live, aligned
    // local.
    let status = unsafe { rq_stream_available(ptr::from_ref(registry), handle.raw(), &raw mut n) };
    (status, n)
}

/// The four exports, as one call each on `handle`. Each gives the status
/// and the out value (`usize::MAX` for `close`, which has none).
fn every_export(registry: &StreamRegistry, handle: Handle) -> [(i32, usize); 4] {
    let mut buf = [0u8; 4];
    [
        read(registry, handle, &mut buf),
        write(registry, handle, b"ab"),
        (close(registry, handle), usize::MAX),
        available(registry, handle),
    ]
}

/// Which export a panic test calls first.
#[derive(Clone, Copy)]
enum Export {
    Read,
    Write,
    Close,
    Available,
}

/// Calls `export` once on `handle`.
fn call(registry: &StreamRegistry, handle: Handle, export: Export) -> (i32, usize) {
    match export {
        Export::Read => read(registry, handle, &mut [0u8; 4]),
        Export::Write => write(registry, handle, b"xy"),
        Export::Close => (close(registry, handle), 0),
        Export::Available => available(registry, handle),
    }
}

/// A panic in `export` at `at`: the export gives PANIC (out value 0), the
/// registry is closed for ever (every export and every Rust call), and
/// another registry is not touched.
fn panic_guard_case(export: Export, at: FaultPoint) {
    let registry = StreamRegistry::new(4);
    let other = StreamRegistry::new(4);
    let handle = registry.open(LIMITS).unwrap();
    let other_handle = other.open(LIMITS).unwrap();
    assert_eq!(write(&registry, handle, b"abc"), (OK, 3));
    assert_eq!(write(&other, other_handle, b"abc"), (OK, 3));

    registry.inject_panic(at);
    assert_eq!(call(&registry, handle, export), (PANIC, 0), "the panic");
    assert!(registry.is_broken());
    // Every later call answers, with PANIC: fail closed (DL-243, DL-244).
    for (status, value) in every_export(&registry, handle) {
        assert_eq!(status, PANIC);
        assert!(value == 0 || value == usize::MAX);
    }
    for _ in 0..3 {
        assert_eq!(call(&registry, handle, export).0, PANIC, "again");
    }
    assert_eq!(registry.open(LIMITS), Err(RegistryError::Broken));
    assert_eq!(registry.finish(handle), Err(RegistryError::Broken));
    assert_eq!(
        registry.fail(handle, ErrorCode::TransportDisconnected),
        Err(RegistryError::Broken)
    );
    assert_eq!(registry.copied_bytes(handle), Err(RegistryError::Broken));
    assert_eq!(registry.live_streams(), Err(RegistryError::Broken));

    // The other registry still works.
    let mut buf = [0u8; 4];
    assert_eq!(read(&other, other_handle, &mut buf), (OK, 3));
    assert_eq!(&buf[..3], b"abc");
    assert_eq!(available(&other, other_handle), (OK, 0));
    assert!(!other.is_broken());
}

#[test]
fn ffi_stream_panic_guard_read() {
    panic_guard_case(Export::Read, FaultPoint::BeforeLock);
    panic_guard_case(Export::Read, FaultPoint::InLock);
}

#[test]
fn ffi_stream_panic_guard_write() {
    panic_guard_case(Export::Write, FaultPoint::BeforeLock);
    panic_guard_case(Export::Write, FaultPoint::InLock);
}

#[test]
fn ffi_stream_panic_guard_close() {
    panic_guard_case(Export::Close, FaultPoint::BeforeLock);
    panic_guard_case(Export::Close, FaultPoint::InLock);
}

#[test]
fn ffi_stream_panic_guard_available() {
    panic_guard_case(Export::Available, FaultPoint::BeforeLock);
    panic_guard_case(Export::Available, FaultPoint::InLock);
}

/// A panic before the lock leaves the lock clean: the flag of the guard
/// alone closes the registry.
#[test]
fn ffi_stream_panic_guard_before_lock_sets_the_flag() {
    let registry = StreamRegistry::new(2);
    let handle = registry.open(LIMITS).unwrap();
    registry.inject_panic(FaultPoint::BeforeLock);
    assert_eq!(available(&registry, handle), (PANIC, 0));
    assert!(!registry.table().is_poisoned(), "no panic under the lock");
    assert!(registry.is_broken());
    assert_eq!(close(&registry, handle), PANIC);
}

/// A panic under the lock in a Rust call (not an export) poisons the lock.
/// The exports then give PANIC from the poisoned lock alone: the lock is
/// never taken over.
#[test]
fn ffi_stream_panic_guard_poisoned_lock() {
    let registry = StreamRegistry::new(2);
    let handle = registry.open(LIMITS).unwrap();
    registry.inject_panic(FaultPoint::InLock);
    let panicked = catch_unwind(AssertUnwindSafe(|| registry.finish(handle)));
    assert!(panicked.is_err(), "the Rust call panics to its Rust caller");
    assert!(registry.table().is_poisoned());
    assert!(registry.is_broken());
    for (status, _) in every_export(&registry, handle) {
        assert_eq!(status, PANIC);
    }
    assert_eq!(registry.live_streams(), Err(RegistryError::Broken));
    assert_eq!(
        format!("{registry:?}"),
        "StreamRegistry { broken: true, table: <poisoned> }"
    );
}

/// The hook of one registry does not fire in another, and it fires once.
#[test]
fn ffi_stream_panic_guard_hook_is_per_registry() {
    let a = StreamRegistry::new(2);
    let b = StreamRegistry::new(2);
    let hb = b.open(LIMITS).unwrap();
    a.inject_panic(FaultPoint::InLock);
    assert_eq!(available(&b, hb), (OK, 0));
    assert_eq!(write(&b, hb, b"z"), (OK, 1));
    assert!(!b.is_broken());
    // The export passes the point `BeforeLock` first; the hook waits for
    // its own point (under the lock), also with an unknown handle.
    assert_eq!(close(&a, Handle::from_raw(0)), PANIC);
    assert!(a.is_broken());
    assert_eq!(available(&b, hb), (OK, 1));
}

/// With no hook set, no fault point fires: the full channel works.
#[test]
fn ffi_stream_fault_points_are_quiet_by_default() {
    let registry = StreamRegistry::new(1);
    let handle = registry.open(LIMITS).unwrap();
    assert_eq!(write(&registry, handle, b"abcdefghijklmn"), (OK, 12));
    assert_eq!(write(&registry, handle, b"x"), (PENDING, 0));
    assert_eq!(available(&registry, handle), (OK, 4));
    assert_eq!(close(&registry, handle), OK);
    assert!(!registry.is_broken());
}

#[test]
fn ffi_stream_registry_debug_exact_text() {
    let registry = StreamRegistry::new(3);
    assert_eq!(
        format!("{registry:?}"),
        "StreamRegistry { broken: false, table: HandleTable { capacity: 3, len: 0, slots: 0, free: 0, retired: 0 } }"
    );
    let handle = registry.open(LIMITS).unwrap();
    assert_eq!(write(&registry, handle, b"<secret>"), (OK, 8));
    let text = format!("{registry:?}");
    assert_eq!(
        text,
        "StreamRegistry { broken: false, table: HandleTable { capacity: 3, len: 1, slots: 1, free: 0, retired: 0 } }"
    );
    assert!(!text.contains("secret"), "no document byte");
    {
        let _held = registry.table().lock().unwrap();
        assert_eq!(
            format!("{registry:?}"),
            "StreamRegistry { broken: false, table: <busy> }"
        );
    }
    registry.mark_broken();
    assert_eq!(
        format!("{registry:?}"),
        "StreamRegistry { broken: true, table: HandleTable { capacity: 3, len: 1, slots: 1, free: 0, retired: 0 } }"
    );
}

/// A guard with a null registry still gives PANIC (nothing to close).
#[test]
fn ffi_stream_panic_guard_null_registry() {
    assert_eq!(guard(ptr::null(), || panic!("boom")), PANIC);
    assert_eq!(guard(ptr::null(), || OK), OK);
}

/// A payload whose `Drop` panics again: the guard still returns PANIC and
/// nothing unwinds out of it (an unwind out of `extern "C"` would abort).
/// Not under Miri: the payload of the second panic is leaked on purpose,
/// and Miri reports every leak.
#[test]
#[cfg_attr(miri, ignore = "leaks the second panic payload by design")]
fn ffi_stream_panic_guard_payload_drop_panics() {
    struct Bomb;
    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("drop of the payload");
        }
    }
    let registry = StreamRegistry::new(1);
    let status = guard(ptr::from_ref(&registry), || {
        std::panic::panic_any(Bomb);
    });
    assert_eq!(status, PANIC);
    assert!(registry.is_broken());
}

#[test]
fn stream_read_uninit_document_counts_only_output() {
    let registry = StreamRegistry::new(1);
    let handle = registry.open_document(b"abcde".to_vec(), 3).unwrap();
    assert_eq!(registry.copied_bytes(handle), Ok(0));
    assert_eq!(write(&registry, handle, b"x"), (super::status::END, 0));
    for expected in [b"abc".as_slice(), b"de"] {
        let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 8];
        let mut n = 0;
        // SAFETY: the registry is live and both outputs are disjoint local allocations.
        let status = unsafe {
            rq_stream_read(
                &raw const registry,
                handle.raw(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                &raw mut n,
            )
        };
        assert_eq!((status, n), (OK, expected.len()));
        // SAFETY: OK guarantees that the first n bytes were written.
        assert_eq!(unsafe { buf.get(..n).unwrap().assume_init_ref() }, expected);
    }
    assert_eq!(read(&registry, handle, &mut [0]), (super::status::END, 0));
    assert_eq!(registry.copied_bytes(handle), Ok(5));
}
