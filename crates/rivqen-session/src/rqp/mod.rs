// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The RQP navigation (WP-08 S3 contract; negotiation section 6, diff
//! engine section 3, manifest and patch sections 1.7, 1.8 and 2.4).
//!
//! - [`types`]: the configuration, the stored snapshot S, the request plan,
//!   the response view and the decision (architect contract; the lanes do
//!   not change it).
//! - [`navigation`]: the request fields of a navigation (negotiation section
//!   6.1, 6.2) and the decision for its response (section 6.3), with checks
//!   1 to 3 of the diff engine around `rivqen_diff::rqp::validate`. Lane L1.
//! - [`record`]: the cache record of an RQP snapshot: one entry per URL
//!   (H-160), the freshness of a patched snapshot (H-157), the store
//!   decision with `Protocol::Rqp` (H-150, DL-199, DL-207) and the request
//!   precondition (DL-220). Lane L2.
//!
//! - [`fields`]: the page fields of a shown or stored RQP document: the
//!   filter of legacy CL-21 without `Content-Type`, the update by name of a
//!   `304` and the bound of the head gate (WP-09 S1, H-169).
//!
//! - [`engine`]: the event loop of an RQP session around these functions:
//!   the lookup, the request, the response, the fallback load, the delivery
//!   to the web view, the cache write and the deadlines (WP-08 S4). Lane L1.

pub mod engine;
pub mod fields;
pub mod navigation;
pub mod record;
pub mod types;
