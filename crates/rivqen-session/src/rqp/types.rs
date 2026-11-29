// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The contract of the RQP navigation (WP-08 S3): what the adapter gives,
//! what the navigation decides.
//!
//! One navigation is one request and its response, with at most one
//! fallback load (negotiation section 6.3, item 5). The functions of
//! [`super::navigation`] are pure: the adapter reads the snapshot S, makes
//! the nonce, sends the request, reads the response, and executes the
//! decision (the delivery to the web view and the cache write of
//! [`super::record`]).
//!
//! `Debug` of every type writes no URL, field value, nonce, page byte or
//! digest: only kinds, codes, counts and lengths.

use core::fmt;

use rivqen_cache::header::CacheControl;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::EntryVersion;
use rivqen_diff::rqp::{PatchLimits, ValidatedPatch};
use rivqen_integrity::PageRevision;
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_proto::types::{Nonce, SnapshotMeta};
use rivqen_template::rqp::RqpDocument;

/// The kind of build (negotiation section 6.1, rule 5; H-49).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    /// A release build: RQP fields only to `https`.
    Release,
    /// A debug build: also to `http` when [`RqpConfig::allow_http`] is set.
    Debug,
}

/// The configuration of the RQP navigation of one app.
#[derive(Clone, PartialEq, Eq)]
pub struct RqpConfig {
    /// The allowlist: serialized origins, each equal to its own serialized
    /// origin (negotiation section 6.1, rule 1; H-69, H-70). The adapter
    /// checks the entries when the app configures them.
    pub allowlist: Vec<String>,
    /// The kind of build.
    pub build: Build,
    /// The app flag of a debug build for `http` origins (H-49).
    pub allow_http: bool,
    /// The app setting of the `public` partition (H-81; default off).
    pub public_enabled: bool,
    /// The origins that the app declares public (H-61), serialized.
    pub public_origins: Vec<String>,
    /// The app allows authenticated caching (H-150).
    pub authenticated_cache: bool,
    /// The limits of a delta and of the documents (DL-163).
    pub limits: PatchLimits,
}

impl fmt::Debug for RqpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RqpConfig")
            .field("allowlist", &self.allowlist.len())
            .field("build", &self.build)
            .field("allow_http", &self.allow_http)
            .field("public_enabled", &self.public_enabled)
            .field("public_origins", &self.public_origins.len())
            .field("authenticated_cache", &self.authenticated_cache)
            .finish_non_exhaustive()
    }
}

/// A stored snapshot S that the adapter read for the request (negotiation
/// section 6.1, rule 3): its partition (the request partition or `public`),
/// the canonical URL U of its final URL, the original document and the
/// values that the client computed (H-103).
#[derive(Clone, PartialEq, Eq)]
pub struct StoredRqp {
    /// The partition of S.
    pub partition: Partition,
    /// U of S: the WHATWG serialization of its final URL without the
    /// fragment (manifest and patch section 2.2).
    pub url: String,
    /// The original document O of S (without the manifest element).
    pub original: Vec<u8>,
    /// The markup analysis of O.
    pub analysis: RqpDocument,
    /// The snapshot values: template revision, page revision, blocks,
    /// policy and limits of the manifest.
    pub meta: SnapshotMeta,
    /// The version of the stored entry (the precondition of a replace).
    pub version: EntryVersion,
    /// The `Cache-Control` directives stored with S (`EntryMeta.policy`):
    /// the response directives of the store decision of a patched snapshot
    /// (DL-199, DL-231 (b)).
    pub stored_cache_control: CacheControl,
}

impl fmt::Debug for StoredRqp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredRqp")
            .field("partition", &self.partition)
            .field("original_len", &self.original.len())
            .field("blocks", &self.meta.blocks.len())
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// What the navigation sends (negotiation section 6.2).
#[derive(Clone, PartialEq, Eq)]
pub struct RequestPlan {
    /// The request field lines; empty when the request carries no RQP field
    /// (an origin outside the allowlist, a scheme that the build does not
    /// allow, user information: section 6.1).
    pub fields: Vec<FieldLine>,
    /// The request carries RQP fields.
    pub rqp: bool,
    /// The request offers a delta: S, `block-patch`, the delta media type
    /// and the nonce (diff engine check 2).
    pub offered_delta: bool,
    /// The nonce N that the request sent (with `Rq-Have`), for the binding.
    pub nonce: Option<Nonce>,
    /// The page revision R of `If-None-Match: "R"` (the `304` check).
    pub if_none_match: Option<PageRevision>,
    /// This is the fallback load (section 6.3, item 5).
    pub fallback: bool,
    /// U of the request URL (`ParsedUrl::binding_url`), also for a request
    /// without RQP fields. `decide` counts a response whose final U is not
    /// this U as redirected (H-67, DL-233 L-4). `Debug` does not write it.
    pub url: String,
}

impl fmt::Debug for RequestPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestPlan")
            .field("fields", &self.fields.len())
            .field("rqp", &self.rqp)
            .field("offered_delta", &self.offered_delta)
            .field("nonce", &self.nonce.is_some())
            .field("if_none_match", &self.if_none_match.is_some())
            .field("fallback", &self.fallback)
            .finish_non_exhaustive()
    }
}

/// The response as the network stack gave it (negotiation section 6.3).
#[derive(Clone, Copy)]
pub struct ResponseView<'a> {
    /// The final URL after every redirect, from the URL object of the
    /// network stack (DL-040); parsed with `rivqen_url::parse`.
    pub final_url: &'a str,
    /// The response came through one or more redirects (H-67).
    pub redirected: bool,
    /// The status.
    pub status: u16,
    /// The response field lines, checked by the head size limit of the
    /// adapter (`ResponseHead::check`).
    pub fields: &'a [FieldLine],
    /// The decoded body bytes (no content coding).
    pub body: &'a [u8],
    /// The native SDK saw every response field (H-64).
    pub fields_visible: bool,
    /// What the client knows of the credentials of the final request
    /// (H-62).
    pub credentials: Credentials,
    /// The partition of the request changed between the request and the
    /// response (diff engine check 3, DL-036).
    pub partition_changed: bool,
}

impl fmt::Debug for ResponseView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseView")
            .field("redirected", &self.redirected)
            .field("status", &self.status)
            .field("fields", &self.fields.len())
            .field("body_len", &self.body.len())
            .field("fields_visible", &self.fields_visible)
            .field("credentials", &self.credentials)
            .field("partition_changed", &self.partition_changed)
            .finish_non_exhaustive()
    }
}

/// The outcome of a navigation (the member `outcome` of a client fixture).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RqpOutcome {
    /// A full document with a valid manifest: the new snapshot is stored.
    Stored,
    /// A delta passed every check: the patched snapshot replaces S.
    Patched,
    /// No RQP for this response: a normal page, no error.
    Normal,
    /// A `304` confirmed S.
    NotModified,
    /// The response failed a check; [`Decision::error`] names it.
    Rejected,
}

/// What the client does next (the member `next` of a client fixture).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Next {
    /// Show the document of the response (a full document, a normal page).
    Show,
    /// Do the one fallback load (section 6.3, item 5).
    FallbackLoad,
    /// Let the web view load the URL itself.
    WebviewLoad,
    /// Keep S as the current page (a `304`).
    Keep,
}

/// A snapshot to store: the result of a full document or of a delta.
#[derive(Clone, PartialEq, Eq)]
pub struct NewSnapshot {
    /// The partition of the new snapshot (H-65, RQP-25).
    pub partition: Partition,
    /// U of its final URL.
    pub url: String,
    /// The original document O (a full document without its manifest
    /// element; the patched document of a delta).
    pub original: Vec<u8>,
    /// The markup analysis of O.
    pub analysis: RqpDocument,
    /// The snapshot values.
    pub meta: SnapshotMeta,
    /// The snapshot is the result of a delta (a patched snapshot); false
    /// for a full document. `record::commit` accepts `Freshness::Patched`
    /// only for a patched snapshot and `Freshness::Response` only for a
    /// full document (DL-233 L-5).
    pub from_delta: bool,
}

impl fmt::Debug for NewSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewSnapshot")
            .field("partition", &self.partition)
            .field("from_delta", &self.from_delta)
            .field("original_len", &self.original.len())
            .field("blocks", &self.meta.blocks.len())
            .finish_non_exhaustive()
    }
}

/// The decision for one response (negotiation section 6.3).
#[derive(Clone, PartialEq, Eq)]
pub struct Decision {
    /// The outcome.
    pub outcome: RqpOutcome,
    /// The catalog code of a rejected response (`None` for the other
    /// outcomes).
    pub error: Option<ErrorCode>,
    /// What the client does next.
    pub next: Next,
    /// The response counts for the metric of the per-origin kill switch
    /// (the member `metric` of a client fixture).
    pub metric: bool,
    /// The checked protocol result (outcomes `Stored` and `Patched`): the
    /// new snapshot, also when the store rules do not allow its write.
    /// `None` for the other outcomes.
    pub snapshot: Option<NewSnapshot>,
    /// The store decision for [`Self::snapshot`] (DL-231 (a)): the store
    /// rules allow the write (`no-store`, `Vary: *`, the consent of H-150,
    /// DL-199, DL-207). The adapter writes the snapshot only when this is
    /// true. Never true without a snapshot.
    pub stored: bool,
    /// The validated patch for the web SDK (outcome `Patched`).
    pub patch: Option<Box<ValidatedPatch>>,
}

impl fmt::Debug for Decision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decision")
            .field("outcome", &self.outcome)
            .field("error", &self.error)
            .field("next", &self.next)
            .field("metric", &self.metric)
            .field("snapshot", &self.snapshot)
            .field("stored", &self.stored)
            .field("patch", &self.patch.is_some())
            .finish()
    }
}
