// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The partition facts and the store decision of one RQP exchange (cache
//! identity rule 3; manifest and patch section 1.4; H-61 to H-65, H-67,
//! H-81, H-150, DL-199, DL-207).

use rivqen_cache::header::{CacheControl, Vary, parse_cache_control, parse_vary};
use rivqen_cache::key::Protocol;
use rivqen_cache::partition::{Credentials, StoreFacts};
use rivqen_cache::policy::{StoreDecision, StoreInput, store_decision};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_proto::types::{Mode, SnapshotMeta};
use rivqen_url::ParsedUrl;

use super::super::types::{ResponseView, RqpConfig};

/// The status of a delta (the store input of a patched snapshot).
const DELTA_STATUS: u16 = 200;

/// What the partition rules and the store decision read of one exchange.
pub(super) struct Exchange<'a> {
    config: &'a RqpConfig,
    request_partition: PartitionId,
    fields: &'a [FieldLine],
    redirected: bool,
    fields_visible: bool,
    credentials: Credentials,
    /// A `Set-Cookie` or `Set-Cookie2` line (H-63, DL-038; also an empty
    /// value).
    set_cookie: bool,
    /// The `Cache-Control` of the response: `private` in its restrictive
    /// reading (DL-088), `public` only without an argument and without a
    /// syntax error.
    cache_control: CacheControl,
}

impl<'a> Exchange<'a> {
    /// The facts of `response`. The caller has checked the head
    /// (`ResponseHead::check`), so every read below is bounded.
    /// `redirected` is the redirect fact of H-67 that `decide` derives
    /// (DL-233 L-4): the flag of the adapter or a final U that is not the U
    /// of the request.
    pub(super) fn new(
        config: &'a RqpConfig,
        request_partition: PartitionId,
        response: &ResponseView<'a>,
        redirected: bool,
    ) -> Self {
        let fields = response.fields;
        Self {
            config,
            request_partition,
            fields,
            redirected,
            fields_visible: response.fields_visible,
            credentials: response.credentials,
            set_cookie: fields
                .iter()
                .any(|line| line.is("set-cookie") || line.is("set-cookie2")),
            cache_control: parse_cache_control(fields),
        }
    }

    /// The partition of the request.
    pub(super) const fn request_partition(&self) -> PartitionId {
        self.request_partition
    }

    /// The facts of cache identity rule 3 for a result at `url`.
    /// `manifest_public`: the manifest of F (a full document) or of S (a
    /// delta, DL-196) has `"mode": "public"`.
    pub(super) fn facts(&self, url: &ParsedUrl, manifest_public: bool) -> StoreFacts {
        StoreFacts {
            public_enabled: self.config.public_enabled,
            origin_public: self
                .config
                .public_origins
                .iter()
                .any(|origin| origin == url.origin()),
            redirected: self.redirected,
            fields_visible: self.fields_visible,
            private: self.cache_control.private,
            explicit_public: self.cache_control.public,
            set_cookie: self.set_cookie,
            credentials: self.credentials,
            manifest_public,
        }
    }

    /// The store decision of a full document (freshness rule 1, R-CACHE-03,
    /// H-150): `no-store`, `Vary: *`, a credentialed exchange without the
    /// consent of the app and of the server, a status other than `200`.
    /// The request of a navigation has no `Cache-Control` of its own.
    pub(super) fn store_full(&self, status: u16) -> bool {
        self.store(status, &self.cache_control, &parse_vary(self.fields))
    }

    /// The store decision of a patched snapshot (DL-199, DL-231 (b)): the
    /// `Cache-Control` and the `Vary` of D are not inputs (D is `no-store` as
    /// a message). The response directives are `stored`, the directives
    /// stored with S (`StoredRqp::stored_cache_control`), so a credentialed
    /// delta has the consent of the server (H-150) only when S had it. The
    /// `Vary` of S is not `*` (an entry with `Vary: *` is never stored). A
    /// `Vary: *` of D gives no store, as `record::commit` gives the removal
    /// for it (DL-233 L-1); the other names of D are checked by the commit
    /// against the entries of S.
    pub(super) fn store_delta(&self, stored: &CacheControl) -> bool {
        let vary = match parse_vary(self.fields) {
            Vary::Any => Vary::Any,
            Vary::None | Vary::Names(_) => Vary::None,
        };
        self.store(DELTA_STATUS, stored, &vary)
    }

    fn store(&self, status: u16, response: &CacheControl, vary: &Vary) -> bool {
        let input = StoreInput {
            status,
            request: &CacheControl::default(),
            response,
            vary,
            credentials: self.credentials,
            // H-64: a response whose fields the SDK did not see counts as a
            // response with a `Set-Cookie` field.
            set_cookie: self.set_cookie || !self.fields_visible,
            authenticated_cache: self.config.authenticated_cache,
            protocol: Protocol::Rqp,
        };
        store_decision(&input) == StoreDecision::Store
    }
}

/// The manifest policy has `"mode": "public"` (manifest and patch section
/// 1.4). An absent `policy` or `mode` is `"private"`.
pub(super) fn is_public(meta: &SnapshotMeta) -> bool {
    meta.policy.and_then(|policy| policy.mode) == Some(Mode::Public)
}
