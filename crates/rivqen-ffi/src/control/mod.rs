// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The control plane of the FFI library: the `UniFFI` object [`FfiEngine`]
//! (WP-09 S2 T-05; ADR-019, DL-243, H-171, H-173, H-176, H-177, H-181).
//!
//! The object drives the core engine (`rivqen_core::config::Engine`) with
//! one lock, keeps its own session table (R-9), maps the core events and
//! actions to closed FFI records and enums, carries document bytes only
//! through the byte channel ([`crate::abi`]) and cache entries only as
//! tokens of the shared [`crate::store::TokenTable`], and keeps a bounded
//! log queue ([`FfiEngine::take_log`]).
//!
//! R-10 interim paths (T-07 replaces them): a `LoadDocument` is copied
//! once into a stream of its own size; an intercept stream holds
//! `maxDocumentBytes` + `maxChunkBytes`; the input drain reads under the
//! registry lock; the registry holds `maxActiveSessions` × 4 streams (4 to
//! 64).

mod engine;
pub mod limits;
mod log;
pub mod map;
mod types;

#[cfg(test)]
mod tests;

pub use engine::FfiEngine;
pub use log::MAX_RECORDS as MAX_LOG_RECORDS;
pub use types::{
    FfiAction, FfiCredentials, FfiEngineConfig, FfiEngineError, FfiErrorCode, FfiEvent, FfiField,
    FfiHttpFailureKind, FfiLegacyCodes, FfiLimits, FfiLogBatch, FfiLogKind, FfiLogRecord, FfiNow,
    FfiOpenRequest, FfiOutcome, FfiPresentation, FfiPressureLevel, FfiResponseHead, FfiSession,
    FfiSessionActions,
};

/// The base ABI version of the library (FFI-08, ADR-019 §8). `T-07` writes
/// the same value into `rivqen_stream.h`.
pub const RQ_ABI_VERSION_BASE: u32 = 1;
/// The bit of the ABI version that a build with the feature `legacy` sets:
/// its bindings carry the legacy session.
pub const RQ_ABI_LEGACY_BIT: u32 = 0x8000_0000;
/// The ABI version of this build.
pub const RQ_ABI_VERSION: u32 = if cfg!(feature = "legacy") {
    RQ_ABI_VERSION_BASE | RQ_ABI_LEGACY_BIT
} else {
    RQ_ABI_VERSION_BASE
};

/// The ABI version of this library; the SDK passes the value of its own
/// bindings to `FfiEngine::new`.
#[uniffi::export]
#[must_use]
pub const fn ffi_abi_version() -> u32 {
    RQ_ABI_VERSION
}

/// The default engine configuration (the defaults of the core).
#[uniffi::export]
#[must_use]
pub fn ffi_default_engine_config() -> FfiEngineConfig {
    map::default_config()
}
