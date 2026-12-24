// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The C ABI byte channel (WP-09 S1 T-06; ADR-002 option 3, ADR-009
//! option 1; DL-242 to DL-245, DL-249, DL-250).
//!
//! Four exports move document bytes between a buffer of the foreign caller
//! and a [`DocumentStream`](rivqen_stream::DocumentStream) that a handle of
//! a [`StreamRegistry`] names: [`rq_stream_read`], [`rq_stream_write`],
//! [`rq_stream_close`] and [`rq_stream_available`]. The C declarations are
//! in `include/rivqen_stream.h`.
//!
//! This module and its children are the only code of the crate with
//! `unsafe` (DL-242); the private C and JNI modules have `unsafe` blocks. The
//! rules:
//!
//! - every export runs in `catch_unwind`; a panic gives
//!   [`status::PANIC`] and closes the registry for ever (FFI-05, DL-244);
//! - a handle is a key of the table, never a pointer (FFI-01, FFI-02);
//! - each byte crosses with one copy: the stream copies it from or into the
//!   foreign buffer during the call (ADR-002 copy budget); the library
//!   keeps no pointer after the call (FFI-03);
//! - the lock of the registry is never held across a call out of the crate
//!   (DL-243).
//!
//! The producer calls `finish` and `fail` from Rust
//! ([`StreamRegistry::finish`], [`StreamRegistry::fail`]): the core decides
//! when a document is complete (DL-249).

mod c;
mod channel;
#[cfg(feature = "jni")]
mod jni;
mod registry;
pub mod status;

pub use c::{rq_stream_available, rq_stream_close, rq_stream_read, rq_stream_write};
pub use channel::FfiStreamChannel;
pub use registry::{RegistryError, StreamRegistry};

#[cfg(test)]
mod tests;
