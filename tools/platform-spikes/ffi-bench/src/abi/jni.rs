// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! JNI glue of the C ABI path for the Kotlin class `dev.rivqen.spikes.ffi.NativeBench`.
//!
//! The JVM passes handles as `long`. Read results: `n > 0` bytes read, `0` end of the
//! document, a negative status code of [`super`] on error.
//!
//! - `readDirect` writes into the memory of a direct `ByteBuffer` (from address 0, up to its
//!   capacity); one copy, no JVM heap allocation. A read-only buffer gives `E_ARG` (review
//!   L-1): JNI `GetDirectBufferAddress` gives the address of a read-only buffer too, so the
//!   glue asks `ByteBuffer.isReadOnly()` before it writes.
//! - `readArray` copies into a `byte[]` with `SetByteArrayRegion`; one copy.
//!
//! Write direction (WP-09 S1): `openSink` gives a sink handle; results are `0` (taken) or a
//! negative status code.
//!
//! - `writeDirect` copies `len` bytes from address 0 of a direct `ByteBuffer` into the sink
//!   during the call (it ignores the position and the limit, as `readDirect` does); one copy.
//!   A read-only direct buffer is accepted: the call only reads it.
//! - `writeArray` copies `len` bytes from index 0 of a `byte[]` into the sink with
//!   `GetByteArrayRegion`; one copy, straight into the buffer of the sink.
//! - Both refuse what the read refuses: a negative handle (`E_HANDLE`), a null buffer
//!   (`E_NULL`), `len <= 0` or above the buffer or the free part of the sink (`E_ARG`), a heap
//!   `ByteBuffer` (`E_JNI`, no address). They keep no pointer and no reference after the call.
//!
//! Every function runs in [`guard`], and `EnvUnowned::with_env` catches panics as well.

use std::num::NonZeroUsize;
use std::sync::OnceLock;

use jni::objects::{JByteArray, JByteBuffer, JClass, JMethodID};
use jni::signature::{Primitive, ReturnType};
use jni::sys::{jint, jlong};
use jni::{Env, EnvUnowned, Outcome, jni_sig, jni_str};

use super::c::{read_raw, write_raw};
use super::{
    E_ARG, E_HANDLE, E_JNI, E_NULL, E_PANIC, END, OK, code, fault_point, guard, sink_code,
    write_code,
};
use crate::doc::sink::Sink;
use crate::registry;

/// Method id of `java.nio.ByteBuffer.isReadOnly()`. `ByteBuffer` is a class of the boot
/// class loader, which never unloads it, so the id stays valid for the life of the VM
/// (JNI specification, "Accessing Fields and Methods"). The process has one VM.
static IS_READ_ONLY: OnceLock<JMethodID> = OnceLock::new();

/// `buffer.isReadOnly()` through the cached method id (one JNI call; the lookup runs once).
fn is_read_only(env: &mut Env<'_>, buffer: &JByteBuffer<'_>) -> jni::errors::Result<bool> {
    let id = if let Some(id) = IS_READ_ONLY.get() {
        *id
    } else {
        let id = env.get_method_id(
            jni_str!("java/nio/ByteBuffer"),
            jni_str!("isReadOnly"),
            jni_sig!("()Z"),
        )?;
        // Another thread can win the race; its id names the same method.
        *IS_READ_ONLY.get_or_init(|| id)
    };
    // SAFETY: `id` is the method id of `ByteBuffer.isReadOnly()Z` (looked up above with that
    // name and signature, valid for the life of the VM); `buffer` is a non-null local
    // reference to a `java.nio.ByteBuffer` (the JVM checks the type of the native method
    // parameter, and the caller checked null); the method takes no argument and returns
    // `boolean`, which `ReturnType::Primitive(Boolean)` and the empty argument list match.
    let v = unsafe {
        env.call_method_unchecked(buffer, id, ReturnType::Primitive(Primitive::Boolean), &[])
    }?;
    v.z()
}

/// Handle as `usize`; a negative `long` names no stream.
fn handle(h: jlong) -> Option<usize> {
    usize::try_from(h).ok()
}

/// JNI result of a read status and byte count.
fn read_result(status: i32, n: usize) -> jint {
    match status {
        OK => jint::try_from(n).unwrap_or(E_ARG),
        END => 0,
        e => e,
    }
}

fn outcome<E>(o: &Outcome<jint, E>) -> jint {
    match o {
        Outcome::Ok(v) => *v,
        Outcome::Err(_) => E_JNI,
        Outcome::Panic(_) => E_PANIC,
    }
}

/// The bytes of `s` as JNI `jbyte` values.
fn as_jbytes(s: &[u8]) -> &[i8] {
    // SAFETY: `u8` and `i8` have the same size and alignment and every bit pattern is valid
    // for both; the new slice covers the same memory and has the lifetime of `s`.
    unsafe { std::slice::from_raw_parts(s.as_ptr().cast::<i8>(), s.len()) }
}

/// The bytes of `s` as mutable JNI `jbyte` values.
fn as_jbytes_mut(s: &mut [u8]) -> &mut [i8] {
    // SAFETY: `u8` and `i8` have the same size and alignment and every bit pattern is valid
    // for both; the new slice covers the same memory, has the lifetime of `s` and takes its
    // unique borrow, so no other reference to that memory exists while it lives.
    unsafe { std::slice::from_raw_parts_mut(s.as_mut_ptr().cast::<i8>(), s.len()) }
}

/// A write length from Java: `1 ..= i32::MAX`, else `None`.
fn write_len(len: jint) -> Option<usize> {
    usize::try_from(len).ok().filter(|&n| n > 0)
}

/// `long open(long size, int chunk)`: a handle, or 0 for a bad argument.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_open<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    size: jlong,
    chunk: jint,
) -> jlong {
    guard(0, || {
        let (Ok(size), Ok(chunk)) = (u64::try_from(size), u32::try_from(chunk)) else {
            return 0;
        };
        registry::global()
            .open(size, chunk)
            .ok()
            .and_then(|h| jlong::try_from(h.get()).ok())
            .unwrap_or(0)
    })
}

/// `int readDirectRaw(long handle, ByteBuffer buffer)` for a direct buffer that is not
/// read-only (Kotlin calls it through the checked wrapper `NativeBench.readDirect`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_readDirectRaw<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    stream: jlong,
    buffer: JByteBuffer<'l>,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(stream) else {
            return E_HANDLE;
        };
        outcome(
            &env.with_env(|env| -> jni::errors::Result<jint> {
                if buffer.is_null() {
                    return Ok(E_NULL);
                }
                // Review L-1: never write into a read-only buffer.
                if is_read_only(env, &buffer)? {
                    return Ok(E_ARG);
                }
                // A heap buffer has no address: GetDirectBufferAddress gives null, and the
                // crate returns an error (E_JNI).
                let address = env.get_direct_buffer_address(&buffer)?;
                let capacity = env.get_direct_buffer_capacity(&buffer)?;
                // SAFETY: `address` and `capacity` come from GetDirectBufferAddress and
                // GetDirectBufferCapacity of a direct buffer that is not read-only (checked
                // above); the local reference `buffer` keeps the buffer alive until this native
                // call returns, so its memory is valid for writes of `capacity` bytes during
                // `read_raw`. The harness does not touch the buffer from another thread during
                // the call (the Kotlin wrapper contract).
                let (status, n) = unsafe { read_raw(h, address, capacity) };
                Ok(read_result(status, n))
            })
            .into_outcome(),
        )
    })
}

/// `int readArray(long handle, byte[] array)`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_readArray<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    stream: jlong,
    array: JByteArray<'l>,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(stream) else {
            return E_HANDLE;
        };
        outcome(
            &env.with_env(|env| -> jni::errors::Result<jint> {
                let Some(cap) = NonZeroUsize::new(array.len(env)?) else {
                    return Ok(E_ARG);
                };
                let read = registry::global().with(h, |s| {
                    s.read_with(cap, |slice| array.set_region(env, 0, as_jbytes(slice)))
                });
                Ok(match read {
                    Err(e) => code(e),
                    Ok(Ok(Some(n))) => read_result(OK, n),
                    Ok(Ok(None)) => 0,
                    Ok(Err(_)) => E_JNI,
                })
            })
            .into_outcome(),
        )
    })
}

/// `long openSink(long size, int chunk)`: a sink handle, or 0 for a bad argument.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_openSink<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    size: jlong,
    chunk: jint,
) -> jlong {
    guard(0, || {
        fault_point();
        let (Ok(size), Ok(chunk)) = (u64::try_from(size), u32::try_from(chunk)) else {
            return 0;
        };
        registry::global()
            .open_sink(size, chunk)
            .ok()
            .and_then(|h| jlong::try_from(h.get()).ok())
            .unwrap_or(0)
    })
}

/// `int writeDirect(long handle, ByteBuffer buffer, int len)`: copies `len` bytes from address
/// 0 of the direct `buffer` into the sink. `0`, or a negative status code.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_writeDirect<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    sink: jlong,
    buffer: JByteBuffer<'l>,
    len: jint,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(sink) else {
            return E_HANDLE;
        };
        outcome(
            &env.with_env(|env| -> jni::errors::Result<jint> {
                if buffer.is_null() {
                    return Ok(E_NULL);
                }
                let Some(len) = write_len(len) else {
                    return Ok(E_ARG);
                };
                // A heap buffer has no address: GetDirectBufferAddress gives null, and the
                // crate returns an error (E_JNI).
                let address = env.get_direct_buffer_address(&buffer)?;
                let capacity = env.get_direct_buffer_capacity(&buffer)?;
                if len > capacity {
                    return Ok(E_ARG);
                }
                // SAFETY: `address` and `capacity` come from GetDirectBufferAddress and
                // GetDirectBufferCapacity of a direct buffer, and `len <= capacity`; the local
                // reference `buffer` keeps the buffer alive until this native call returns, so
                // its memory is valid for reads of `len` bytes during `write_raw`. Java code
                // cannot get the address of the sink buffer, so `address` is not library
                // memory. The harness does not write the buffer from another thread during the
                // call (the contract of `NativeBench.writeDirect`).
                Ok(unsafe { write_raw(h, address, len) })
            })
            .into_outcome(),
        )
    })
}

/// `int writeArray(long handle, byte[] array, int len)`: copies `len` bytes from index 0 of
/// `array` into the sink (`GetByteArrayRegion`). `0`, or a negative status code.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_writeArray<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    sink: jlong,
    array: JByteArray<'l>,
    len: jint,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(sink) else {
            return E_HANDLE;
        };
        outcome(
            &env.with_env(|env| -> jni::errors::Result<jint> {
                if array.is_null() {
                    return Ok(E_NULL);
                }
                let Some(len) = write_len(len) else {
                    return Ok(E_ARG);
                };
                if len > array.len(env)? {
                    return Ok(E_ARG);
                }
                // The JNI copy runs while the table lock is held, as in `readArray` (benchmark
                // only; ADR-002 note "no JNI call while a core lock is held" is for the SDK).
                let written = registry::global().with_sink(h, |s| {
                    s.write_with(len, |dst| {
                        fault_point();
                        array.get_region(env, 0, as_jbytes_mut(dst))
                    })
                });
                Ok(match written {
                    Err(e) => code(e),
                    Ok(Ok(())) => OK,
                    Ok(Err(e)) => write_code(e, |_| E_JNI),
                })
            })
            .into_outcome(),
        )
    })
}

/// `int sinkCheck(long handle)`: `0`, `E_DATA` for a wrong byte, or another negative code.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_sinkCheck<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    sink: jlong,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(sink) else {
            return E_HANDLE;
        };
        match registry::global().with_sink(h, Sink::check) {
            Ok(Ok(())) => OK,
            Ok(Err(e)) => sink_code(e),
            Err(e) => code(e),
        }
    })
}

/// `int sinkFinish(long handle, byte[] out)`: writes the 32-byte SHA-256 of the received
/// document to `out[0..32]`. `0`, or a negative status code (`E_ARG` for an array shorter than
/// 32 bytes or an incomplete document).
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_sinkFinish<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    sink: jlong,
    out: JByteArray<'l>,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(sink) else {
            return E_HANDLE;
        };
        outcome(
            &env.with_env(|env| -> jni::errors::Result<jint> {
                if out.is_null() {
                    return Ok(E_NULL);
                }
                if out.len(env)? < 32 {
                    return Ok(E_ARG);
                }
                // The digest is copied out of the table first, so no JNI call holds the lock.
                let finished = registry::global().with_sink(h, |s| s.finish());
                Ok(match finished {
                    Err(e) => code(e),
                    Ok(Err(e)) => sink_code(e),
                    Ok(Ok(digest)) => {
                        out.set_region(env, 0, as_jbytes(&digest))?;
                        OK
                    }
                })
            })
            .into_outcome(),
        )
    })
}

/// `int close(long handle)`: 0, or `E_HANDLE` when the stream is not open.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_close<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    stream: jlong,
) -> jint {
    guard(E_PANIC, || {
        let Some(h) = handle(stream) else {
            return E_HANDLE;
        };
        match registry::global().close(h) {
            Ok(()) => OK,
            Err(e) => code(e),
        }
    })
}

/// `long copied(long handle)`: bytes the Rust side copied (out of a stream or into a sink), or
/// a negative status code.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_copied<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    stream: jlong,
) -> jlong {
    guard(jlong::from(E_PANIC), || {
        let Some(h) = handle(stream) else {
            return jlong::from(E_HANDLE);
        };
        match registry::global().copied(h) {
            Ok(n) => jlong::try_from(n).unwrap_or(jlong::MAX),
            Err(e) => jlong::from(code(e)),
        }
    })
}

/// `byte[] sha256(long size)`: the 32-byte digest, or null for a bad size or a JNI error.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_sha256<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    size: jlong,
) -> JByteArray<'l> {
    guard(JByteArray::default(), || {
        let Some(digest) = u64::try_from(size).ok().and_then(crate::doc_sha256) else {
            return JByteArray::default();
        };
        match env
            .with_env(|env| -> jni::errors::Result<JByteArray<'l>> {
                env.byte_array_from_slice(&digest)
            })
            .into_outcome()
        {
            Outcome::Ok(a) => a,
            Outcome::Err(_) | Outcome::Panic(_) => JByteArray::default(),
        }
    })
}

/// `long peakRssBytes()`: peak resident memory of the process (`getrusage`), or -1.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_rivqen_spikes_ffi_NativeBench_peakRssBytes<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
) -> jlong {
    guard(-1, || {
        super::sys::peak_rss_bytes()
            .and_then(|b| jlong::try_from(b).ok())
            .unwrap_or(-1)
    })
}

#[cfg(test)]
mod tests {
    //! The exported functions need a JVM; the JVM harness self-check (`Main.kt`) calls them.
    //! These tests cover the pure helpers.

    use super::*;

    #[test]
    fn jni_helpers() {
        assert_eq!(handle(-1), None);
        assert_eq!(handle(0), Some(0));
        assert_eq!(handle(42), Some(42));
        assert_eq!(read_result(OK, 16_384), 16_384);
        assert_eq!(read_result(END, 0), 0);
        assert_eq!(read_result(E_HANDLE, 0), E_HANDLE);
        assert_eq!(read_result(OK, usize::MAX), E_ARG);
        assert_eq!(outcome::<()>(&Outcome::Ok(5)), 5);
        assert_eq!(outcome(&Outcome::Err(())), E_JNI);
        assert_eq!(outcome::<()>(&Outcome::Panic(Box::new(()))), E_PANIC);
        assert_eq!(as_jbytes(&[0, 1, 127, 128, 255]), &[0, 1, 127, -128, -1]);
        let mut bytes = [0_u8, 1, 127, 128, 255];
        let signed = as_jbytes_mut(&mut bytes);
        assert_eq!(signed, &[0, 1, 127, -128, -1]);
        if let Some(first) = signed.first_mut() {
            *first = -2;
        }
        assert_eq!(bytes[0], 254);
        assert_eq!(write_len(0), None);
        assert_eq!(write_len(-1), None);
        assert_eq!(write_len(jint::MIN), None);
        assert_eq!(write_len(1), Some(1));
        assert_eq!(write_len(jint::MAX), Some(2_147_483_647));
    }
}
