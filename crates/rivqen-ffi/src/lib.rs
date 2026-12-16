// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Rivqen FFI layer (WP-09 S1 contract; ADR-002, ADR-009, FFI boundary).
//!
//! The one crate of the core workspace with `unsafe` code (DL-143). The
//! rules of DL-242:
//!
//! - the crate root denies `unsafe_code`; only the modules under `abi`
//!   (the C ABI exports; WP-09 S1 T-06) allow it;
//! - every `unsafe` block has a `SAFETY:` comment, and every export has a
//!   `# Safety` section with its pointer contract;
//! - no export lets a panic cross the boundary (FFI-05, DL-244).
//!
//! S1 has the handle table ([`handle`]) and the byte channel (`abi`). S2
//! adds the control plane `control::FfiEngine` and the store object
//! `store::FfiStore` with the key port of the platform (ADR-019, H-172,
//! H-180). Both cross the boundary through `UniFFI` 0.32.2 (H-164); document
//! bytes never do (ADR-002).

#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod abi;
pub mod control;
pub mod handle;
pub mod store;

uniffi::setup_scaffolding!();
