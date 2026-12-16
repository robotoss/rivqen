// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Static methods of dev.rivqen.NativeStream. The SDK keeps the engine live
//! and grants exclusive access to the buffer until the call returns.
//! The high word is the signed C status and the low word the out value.

use super::StreamRegistry;
use super::c::{guard, rq_stream_available, rq_stream_close, rq_stream_read, rq_stream_write};
use super::status::{INVALID_ARGUMENT, PANIC};
use jni::objects::{JByteArray, JByteBuffer, JClass, ReleaseMode};
use jni::sys::{jint, jlong};
use jni::{EnvUnowned, Outcome, jni_sig, jni_str};

fn registry(address: jlong) -> *const StreamRegistry {
    usize::try_from(address.cast_unsigned())
        .map_or(std::ptr::null(), std::ptr::with_exposed_provenance)
}

fn packed(status: i32, n: usize) -> jlong {
    // Invariant: lengths fit jint, available is at most 64 KiB, and
    // every error number fits the low word.
    (i64::from(status) << 32) | i64::from(u32::try_from(n).unwrap_or_default())
}

fn range(offset: jint, len: jint, cap: usize) -> Option<(usize, usize)> {
    let start = usize::try_from(offset).ok()?;
    let size = usize::try_from(len).ok()?;
    (size > 0 && start.checked_add(size)? <= cap).then_some((start, size))
}

enum Buffer<'a> {
    Direct(JByteBuffer<'a>),
    Array(JByteArray<'a>),
}

/// # Safety
/// The address is zero or a live registry. The JVM supplies a valid
/// environment and an exclusive buffer independent of library memory.
unsafe fn transfer<'a>(
    mut env: EnvUnowned<'a>,
    address: jlong,
    handle: jlong,
    buffer: &Buffer<'a>,
    offset: jint,
    len: jint,
    read: bool,
) -> jlong {
    let registry = registry(address);
    let mut n = 0;
    let status = guard(registry, || {
        let mut call = |ptr: *mut u8, cap| {
            let Some((start, size)) = range(offset, len, cap) else {
                return INVALID_ARGUMENT;
            };
            let ptr = ptr.wrapping_add(start);
            // SAFETY: range fits the exclusive JVM storage, which stays live
            // until the call returns. Direct destinations are writable.
            // The registry is live or null and n is a disjoint local.
            if read {
                // SAFETY: the checks above cover the writable range.
                unsafe { rq_stream_read(registry, handle.cast_unsigned(), ptr, size, &raw mut n) }
            } else {
                // SAFETY: JVM buffer bytes are readable in the checked range.
                unsafe { rq_stream_write(registry, handle.cast_unsigned(), ptr, size, &raw mut n) }
            }
        };
        match env
            .with_env(|env| -> jni::errors::Result<i32> {
                match buffer {
                    Buffer::Direct(buf) => {
                        if buf.is_null()
                            || (read
                                && env
                                    .call_method(buf, jni_str!("isReadOnly"), jni_sig!("()Z"), &[])?
                                    .z()?)
                        {
                            return Ok(INVALID_ARGUMENT);
                        }
                        Ok(call(
                            env.get_direct_buffer_address(buf)?,
                            env.get_direct_buffer_capacity(buf)?,
                        ))
                    }
                    Buffer::Array(array) => {
                        if array.is_null() {
                            return Ok(INVALID_ARGUMENT);
                        }
                        let cap = array.len(env)?;
                        let mode = if read {
                            ReleaseMode::CopyBack
                        } else {
                            ReleaseMode::NoCopyBack
                        };
                        // SAFETY: the caller grants exclusive access to this byte
                        // array. The elements guard spans the synchronous call.
                        let elements = unsafe { array.get_elements(env, mode) }?;
                        Ok(call(elements.as_ptr().cast(), cap))
                    }
                }
            })
            .into_outcome()
        {
            Outcome::Ok(s) => s,
            Outcome::Err(_) => INVALID_ARGUMENT,
            Outcome::Panic(_) => {
                // SAFETY: the SDK keeps the registry live for the whole call.
                if let Some(r) = unsafe { registry.as_ref() } {
                    r.mark_broken();
                }
                PANIC
            }
        }
    });
    packed(status, n)
}

macro_rules! transfer_export {
    ($name:ident,$ty:ident,$kind:ident,$read:literal) => {
        /// # Safety
        /// Same requirements as transfer. Called only by the SDK via JNI.
        #[unsafe(no_mangle)]
        unsafe extern "system" fn $name<'a>(
            env: EnvUnowned<'a>,
            _class: JClass<'a>,
            address: jlong,
            handle: jlong,
            buf: $ty<'a>,
            offset: jint,
            len: jint,
        ) -> jlong {
            // SAFETY: the JVM supplies the declared types and the SDK
            // satisfies the registry lifetime and buffer contract.
            unsafe {
                transfer(
                    env,
                    address,
                    handle,
                    &Buffer::$kind(buf),
                    offset,
                    len,
                    $read,
                )
            }
        }
    };
}
transfer_export!(
    Java_dev_rivqen_NativeStream_readDirect,
    JByteBuffer,
    Direct,
    true
);
transfer_export!(
    Java_dev_rivqen_NativeStream_readArray,
    JByteArray,
    Array,
    true
);
transfer_export!(
    Java_dev_rivqen_NativeStream_writeDirect,
    JByteBuffer,
    Direct,
    false
);
transfer_export!(
    Java_dev_rivqen_NativeStream_writeArray,
    JByteArray,
    Array,
    false
);

/// # Safety
/// Called from the JVM with a live registry or zero.
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_rivqen_NativeStream_close(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    address: jlong,
    handle: jlong,
) -> jint {
    let r = registry(address);
    // SAFETY: the SDK keeps the registry alive.
    guard(r, || unsafe { rq_stream_close(r, handle.cast_unsigned()) })
}

/// # Safety
/// Called from the JVM with a live registry or zero.
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_rivqen_NativeStream_available(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    address: jlong,
    handle: jlong,
) -> jlong {
    let r = registry(address);
    let mut n = 0;
    // SAFETY: the SDK keeps the registry alive and n is a disjoint local.
    let status = guard(r, || unsafe {
        rq_stream_available(r, handle.cast_unsigned(), &raw mut n)
    });
    packed(status, n)
}

#[test]
fn ffi_jni_ranges_and_status_words() {
    assert_eq!(range(1, 2, 3), Some((1, 2)));
    for (offset, len) in [(-1, 1), (0, -1), (0, 0), (2, 2), (1, jint::MAX)] {
        assert_eq!(range(offset, len, 3), None);
    }
    assert_eq!(packed(super::status::FAILED, 12), -8_589_934_580);
    assert_eq!(packed(super::status::OK, 65536), 65536);
}
