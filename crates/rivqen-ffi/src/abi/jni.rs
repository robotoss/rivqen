// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Static methods of dev.rivqen.NativeStream. The SDK keeps the channel live
//! and grants exclusive access to the buffer until the call returns.
//! The high word is the signed C status and the low word the out value.

use super::StreamRegistry;
use super::c::{guard, rq_stream_available, rq_stream_close, rq_stream_read, rq_stream_write};
use super::status::{FAILED, INVALID_ARGUMENT, OK, PANIC};
use crate::handle::Handle;
use jni::objects::{JByteArray, JByteBuffer, JClass};
use jni::sys::{jint, jlong};
use jni::{EnvUnowned, Outcome, jni_sig, jni_str};
use rivqen_model::error::ErrorCode;
use std::panic::{AssertUnwindSafe, catch_unwind};

fn registry(address: jlong) -> *const StreamRegistry {
    usize::try_from(address.cast_unsigned())
        .map_or(std::ptr::null(), std::ptr::with_exposed_provenance)
}

fn packed(status: i32, n: usize) -> jlong {
    let n = if matches!(status, OK | FAILED) { n } else { 0 };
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

// A read already consumed these bytes. A failed copy must never look like EOF.
fn copy_back(r: &StreamRegistry, handle: Handle, copy: impl FnOnce() -> bool) -> i32 {
    let failure = match catch_unwind(AssertUnwindSafe(copy)) {
        Ok(true) => return OK,
        failure => failure,
    };
    // Fail the stream first. Once broken, the registry rejects even fail().
    let result = r.fail(handle, ErrorCode::InternalError);
    if let Err(payload) = failure {
        // DL-244 takes precedence over any concurrent close or registry error.
        r.mark_broken();
        super::c::drop_payload(payload);
        return PANIC;
    }
    result.map_or_else(super::c::registry_status, |()| INVALID_ARGUMENT)
}

/// # Safety
/// The address is zero or a live registry. The JVM supplies a valid
/// environment. The Kotlin declarations match the Rust signatures.
/// The buffer is outside the registry and all stream buffers. No other
/// thread touches it during the call. Direct memory stays mapped throughout
/// the call and the bytes of a direct buffer for a write are initialized.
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
    // SAFETY: the SDK keeps the registry live for the call or passes zero.
    let live = unsafe { registry.as_ref() };
    let handle = handle.cast_unsigned();
    let status = guard(live, || {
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
                        let Some((start, size)) =
                            range(offset, len, env.get_direct_buffer_capacity(buf)?)
                        else {
                            return Ok(INVALID_ARGUMENT);
                        };
                        let ptr = env.get_direct_buffer_address(buf)?.wrapping_add(start);
                        Ok(if read {
                            // SAFETY: live or null registry, separate local count,
                            // checked writable range in exclusive mapped storage.
                            unsafe { rq_stream_read(registry, handle, ptr, size, &raw mut n) }
                        } else {
                            // SAFETY: same lifetime and bounds. The SDK supplies
                            // initialized bytes and exclusive access for this write.
                            unsafe { rq_stream_write(registry, handle, ptr, size, &raw mut n) }
                        })
                    }
                    Buffer::Array(array) => {
                        if array.is_null() {
                            return Ok(INVALID_ARGUMENT);
                        }
                        let Some((_, size)) = range(offset, len, array.len(env)?) else {
                            return Ok(INVALID_ARGUMENT);
                        };
                        let Some(r) = live else {
                            return Ok(INVALID_ARGUMENT);
                        };
                        // Release the lock before JNI. The export validates
                        // the generation again if another thread closed it.
                        let chunk = match r
                            .with_stream(Handle::from_raw(handle), |s| s.limits().max_chunk_bytes)
                        {
                            Ok(chunk) => chunk,
                            Err(e) => return Ok(super::c::registry_status(e)),
                        };
                        let mut bytes = vec![0i8; size.min(chunk)];
                        let size = bytes.len();
                        if !read {
                            array.get_region(env, offset, &mut bytes)?;
                            // SAFETY: live registry, initialized local vector of
                            // size bytes and a separate exclusive count.
                            return Ok(unsafe {
                                rq_stream_write(
                                    registry,
                                    handle,
                                    bytes.as_ptr().cast(),
                                    size,
                                    &raw mut n,
                                )
                            });
                        }
                        // SAFETY: live registry, exclusive writable local vector
                        // of size bytes and a separate exclusive count.
                        let status = unsafe {
                            rq_stream_read(
                                registry,
                                handle,
                                bytes.as_mut_ptr().cast(),
                                size,
                                &raw mut n,
                            )
                        };
                        if status != OK {
                            return Ok(status);
                        }
                        Ok(copy_back(r, Handle::from_raw(handle), || {
                            // Invariant: OK reports at most the vector capacity.
                            bytes
                                .get(..n)
                                .is_some_and(|out| array.set_region(env, offset, out).is_ok())
                        }))
                    }
                }
            })
            .into_outcome()
        {
            Outcome::Ok(s) => s,
            Outcome::Err(_) => INVALID_ARGUMENT,
            Outcome::Panic(_) => {
                if let Some(r) = live {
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
    let live = unsafe { r.as_ref() };
    // SAFETY: same live or null registry.
    guard(live, || unsafe {
        rq_stream_close(r, handle.cast_unsigned())
    })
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
    let live = unsafe { r.as_ref() };
    // SAFETY: same live or null registry and disjoint local count.
    let status = guard(live, || unsafe {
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

#[test]
#[allow(clippy::unwrap_used)]
fn failed_region_copy_invalidates_remaining_document() {
    let r = StreamRegistry::new(1);
    let h = r.open_document(vec![1, 2], 1).unwrap();
    let mut buf = [0];
    assert_eq!(super::tests::read(&r, h, &mut buf), (OK, 1));
    let status = copy_back(&r, h, || false);
    assert_eq!(packed(status, 1), i64::from(INVALID_ARGUMENT) << 32);
    assert_eq!(
        super::tests::read(&r, h, &mut buf),
        (
            FAILED,
            super::status::error_number(ErrorCode::InternalError)
        )
    );
}

#[test]
#[allow(clippy::unwrap_used, clippy::panic)]
fn region_copy_panic_breaks_registry_for_all_handles() {
    let r = StreamRegistry::new(2);
    let h = r.open_document(vec![1, 2], 1).unwrap();
    let other = r.open_document(vec![3], 1).unwrap();
    let (status, n) = super::tests::read(&r, h, &mut [0]);
    assert_eq!((status, n), (OK, 1));
    let status = copy_back(&r, h, || panic!("region failure"));
    assert_eq!(packed(status, n), i64::from(PANIC) << 32);
    for handle in [h, other] {
        assert_eq!(
            super::tests::every_export(&r, handle),
            [(PANIC, 0), (PANIC, 0), (PANIC, usize::MAX), (PANIC, 0)]
        );
    }
    assert_eq!(r.live_streams(), Err(super::RegistryError::Broken));
}
