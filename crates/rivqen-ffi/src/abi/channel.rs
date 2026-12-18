// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

use super::StreamRegistry;
use crate::control::{FfiEngine, FfiEngineError};
use std::sync::Arc;

/// Owns the registry while the SDK uses its address, even after engine drop.
#[derive(uniffi::Object)]
pub struct FfiStreamChannel(pub(crate) Arc<StreamRegistry>);

#[uniffi::export]
impl FfiStreamChannel {
    /// Keep this channel alive across every C or JNI call with this address.
    ///
    /// # Errors
    /// None on supported targets. `UniFFI` exports use Result for panic transport.
    pub fn address(&self) -> Result<u64, FfiEngineError> {
        // Supported targets have 32- or 64-bit pointers.
        Ok(Arc::as_ptr(&self.0).expose_provenance() as u64)
    }
}

/// H-183: a channel can outlive its engine. Retire even detached outputs
/// here so a surviving reader observes CLOSED after the last engine release.
impl Drop for FfiEngine {
    fn drop(&mut self) {
        self.registry().close_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::abi::{
        rq_stream_available, rq_stream_close, rq_stream_read, rq_stream_write, status::CLOSED,
    };
    use crate::control::{RQ_ABI_VERSION, ffi_default_engine_config};

    #[test]
    fn channel_survives_engine_release_with_every_handle_closed() {
        for shutdown in [false, true] {
            let engine = FfiEngine::new(ffi_default_engine_config(), RQ_ABI_VERSION, None).unwrap();
            let channel = engine.stream_channel().unwrap();
            let handle = engine
                .registry()
                .open_document(vec![1, 2], 1)
                .unwrap()
                .raw();
            // Keep pointer provenance under Miri instead of crossing the integer ABI.
            let registry = Arc::as_ptr(&channel.0);
            let mut byte = 0;
            let mut n = 0;
            // SAFETY: channel owns the registry and both locals are exclusive.
            unsafe {
                assert_eq!(
                    rq_stream_read(registry, handle, &raw mut byte, 1, &raw mut n),
                    0
                );
            }
            assert_eq!((byte, n), (1, 1));
            if shutdown {
                engine.shutdown().unwrap();
                assert_eq!(channel.0.live_streams().unwrap(), 0);
            }
            drop(engine);
            // SAFETY: the channel still owns the registry. The initialized
            // byte and count are disjoint and exclusive throughout each call.
            unsafe {
                assert_eq!(
                    rq_stream_read(registry, handle, &raw mut byte, 1, &raw mut n),
                    CLOSED
                );
            }
            // SAFETY: same live channel and disjoint locals as above.
            unsafe {
                assert_eq!(
                    rq_stream_write(registry, handle, &raw const byte, 1, &raw mut n),
                    CLOSED
                );
            }
            // SAFETY: same live channel and disjoint locals as above.
            unsafe {
                assert_eq!(rq_stream_available(registry, handle, &raw mut n), CLOSED);
            }
            // SAFETY: same live channel and disjoint locals as above.
            unsafe {
                assert_eq!(rq_stream_close(registry, handle), CLOSED);
            }
            assert_eq!(channel.0.live_streams().unwrap(), 0);
        }
    }

    #[test]
    fn channel_reader_races_engine_drop_or_handle_close() {
        use super::super::status::{END, OK};
        for close_handle in [false, true] {
            let engine = FfiEngine::new(ffi_default_engine_config(), RQ_ABI_VERSION, None).unwrap();
            let channel = engine.stream_channel().unwrap();
            let handle = channel.0.open_document(vec![7; 8], 1).unwrap().raw();
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let reader = scope.spawn(|| {
                    let ptr = Arc::as_ptr(&channel.0);
                    let mut byte = 0;
                    let mut n = 0;
                    for i in 0..=8 {
                        // SAFETY: channel survives the join and the reader
                        // exclusively owns both disjoint output locals.
                        let status =
                            unsafe { rq_stream_read(ptr, handle, &raw mut byte, 1, &raw mut n) };
                        if i == 0 {
                            barrier.wait();
                            assert_eq!(status, OK);
                        }
                        if status != OK {
                            assert_eq!(n, 0);
                            return status;
                        }
                        assert_eq!((byte, n), (7, 1));
                    }
                    OK
                });
                barrier.wait();
                if close_handle {
                    // SAFETY: channel owns the registry through both calls.
                    let status = unsafe { rq_stream_close(Arc::as_ptr(&channel.0), handle) };
                    assert_eq!(status, OK);
                } else {
                    drop(engine);
                    assert!(matches!(
                        channel.0.open_document(vec![1], 1),
                        Err(crate::abi::RegistryError::Full)
                    ));
                }
                assert!(matches!(reader.join().unwrap(), CLOSED | END));
            });
        }
    }
}
