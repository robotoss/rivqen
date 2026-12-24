// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Events from the adapter (data-model section 5). Owner: WP-05 S2 T-04;
//! payloads: WP-08 S4 T-03 (H-161, DL-234).
//!
//! The adapter gives each event with the [`crate::session::SessionHandle`]
//! of its session (the id and the generation, INV-12). An event that answers
//! a request ([`Event::HttpResponseHead`], [`Event::HttpBodyChunk`],
//! [`Event::HttpCompleted`], [`Event::HttpFailed`]) names the
//! [`RequestId`] of its [`crate::action::RequestSpec`] (core API section 2,
//! rule 3).
//!
//! `Debug` of every payload writes no URL, field value, cookie, key or page
//! byte: only ids, codes, counts and lengths (errors-logging section 4).

use core::fmt;

use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{Epoch, StoredEntry};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::RequestId;
#[cfg(feature = "legacy")]
use rivqen_model::safe::Secret;
use rivqen_model::time::Instant;

/// How much memory the OS asks to free (`MemoryPressure`; storage section 4).
/// Its `Debug` writes the level name only.
pub use rivqen_cache::memory::PressureLevel;

/// A stored snapshot that a cache lookup found: the entry as the driver
/// returned it, checked against its stored hashes.
///
/// [`fmt::Debug`] writes the version and the size in bytes only: the entry
/// holds the host, the validators and the page.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot(Box<StoredEntry>);

impl Snapshot {
    /// Wraps a stored entry.
    #[must_use]
    pub fn new(entry: StoredEntry) -> Self {
        Self(Box::new(entry))
    }

    /// The entry.
    #[must_use]
    pub fn entry(&self) -> &StoredEntry {
        &self.0
    }

    /// The entry, by value.
    #[must_use]
    pub fn into_entry(self) -> StoredEntry {
        *self.0
    }
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("version", &self.0.version)
            .field("size_bytes", &self.0.body.size_bytes())
            .finish_non_exhaustive()
    }
}

/// The answer of the storage driver to [`crate::action::Action::CacheLookup`]
/// (`CacheResult`): the entries that the lookup asked for and the epochs at
/// this read (DL-220). Every write of the session names the epochs of its
/// opening lookup; a store with other epochs refuses the write.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LookupResult {
    /// The entry under the key of the request partition, if one exists.
    pub request: Option<Snapshot>,
    /// The entry under the `public` key, if the lookup asked for it and one
    /// exists (RQP, DL-039).
    pub public: Option<Snapshot>,
    /// The key of the request partition is disabled at this time (legacy
    /// CL-08, CL-19).
    pub disabled: bool,
    /// The epoch of the request partition at this read.
    pub request_epoch: Epoch,
    /// The epoch of the `public` partition at this read (RQP only).
    pub public_epoch: Epoch,
    /// The epoch of the site clear at this read (cache identity rule 5).
    pub site_epoch: Epoch,
}

impl LookupResult {
    /// The result of a lookup of the request key: no `public` entry, the
    /// key is not disabled, and the `public` epoch is 0.
    #[must_use]
    pub const fn new(request: Option<Snapshot>, request_epoch: Epoch, site_epoch: Epoch) -> Self {
        Self {
            request,
            public: None,
            disabled: false,
            request_epoch,
            public_epoch: Epoch(0),
            site_epoch,
        }
    }
}

impl fmt::Debug for LookupResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LookupResult")
            .field("request", &self.request)
            .field("public", &self.public)
            .field("disabled", &self.disabled)
            .field("request_epoch", &self.request_epoch)
            .field("public_epoch", &self.public_epoch)
            .field("site_epoch", &self.site_epoch)
            .finish()
    }
}

/// Status and response field lines (`HttpResponseHead`).
///
/// The defaults of [`ResponseMeta::new`] fail closed: no redirect is
/// reported, the native SDK did not see every field (H-64: no `public`
/// partition), and the credentials are unknown (H-62: they count as
/// present).
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResponseMeta {
    /// The request of this response.
    pub request: RequestId,
    /// The status.
    pub status: u16,
    /// The response field lines in order (a decoded body: no content
    /// coding applies to the body chunks).
    pub fields: Vec<FieldLine>,
    /// The final URL after every redirect, from the URL object of the
    /// network stack (DL-040).
    pub final_url: String,
    /// The response came through one or more redirects (H-67).
    pub redirected: bool,
    /// The native SDK saw every response field (H-64).
    pub fields_visible: bool,
    /// What the client knows of the credentials of the final request
    /// (H-62).
    pub credentials: Credentials,
}

impl ResponseMeta {
    /// A response head with the fail-closed defaults.
    #[must_use]
    pub const fn new(
        request: RequestId,
        status: u16,
        fields: Vec<FieldLine>,
        final_url: String,
    ) -> Self {
        Self {
            request,
            status,
            fields,
            final_url,
            redirected: false,
            fields_visible: false,
            credentials: Credentials::Unknown,
        }
    }
}

impl fmt::Debug for ResponseMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseMeta")
            .field("request", &self.request)
            .field("status", &self.status)
            .field("fields", &self.fields.len())
            .field("final_url_len", &self.final_url.len())
            .field("redirected", &self.redirected)
            .field("fields_visible", &self.fields_visible)
            .field("credentials", &self.credentials)
            .finish()
    }
}

/// One body chunk of a response, in order (`HttpBodyChunk`). The session
/// buffers at most the document limit (`maxDocumentBytes`); a larger body
/// ends the navigation with a normal load.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BodyChunk {
    /// The request of this response.
    pub request: RequestId,
    /// The decoded body bytes.
    pub bytes: Vec<u8>,
}

impl BodyChunk {
    /// A chunk of the body of `request`.
    #[must_use]
    pub const fn new(request: RequestId, bytes: Vec<u8>) -> Self {
        Self { request, bytes }
    }
}

impl fmt::Debug for BodyChunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BodyChunk")
            .field("request", &self.request)
            .field("len", &self.bytes.len())
            .finish()
    }
}

/// The kind of a failed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HttpFailureKind {
    /// The connection was refused.
    Refused,
    /// A connection error other than TLS.
    Connection,
    /// A TLS error.
    Tls,
    /// A read error, before or after the head.
    Read,
}

/// Why a request failed (`HttpFailed`), before or after its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct HttpFailure {
    /// The request that failed.
    pub request: RequestId,
    /// The kind of failure.
    pub kind: HttpFailureKind,
}

impl HttpFailure {
    /// A failure of `request`.
    #[must_use]
    pub const fn new(request: RequestId, kind: HttpFailureKind) -> Self {
        Self { request, kind }
    }
}

/// The id of one intercepted main-frame request of the web view (legacy
/// CL-20 item 4). The adapter makes it; the answer names it.
#[cfg(feature = "legacy")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InterceptId(pub u64);

/// What the adapter reports (data-model section 5, table "Event").
///
/// The variants `Cookie`, `Intercept` and `PageMessageRequest` exist only
/// with the feature `legacy` (DL-234 (g)); an RQP session gives no action
/// for them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// The web view can accept a document (legacy: the client is bound and
    /// ready, CL-20 items 2, 3 and 7). RQP gives no action for it.
    WebViewReady,
    /// The storage driver finished a lookup.
    CacheResult(LookupResult),
    /// The storage driver could not read the lookup (H-179; the read gave
    /// an error, `LookupOutcome::Failed`). The session does not wait for
    /// the lookup deadline: RQP sends its request at once as a miss
    /// (DL-266); a legacy session at its opening does not open, as for a
    /// disabled key (CL-08), and at a refresh goes on as a miss (DL-267).
    /// Until the session ends, only removal and disable can pass (H-185).
    CacheFailed,
    /// Status and headers arrived.
    HttpResponseHead(ResponseMeta),
    /// A body chunk arrived.
    HttpBodyChunk(BodyChunk),
    /// The body of this request ended without an error.
    HttpCompleted(RequestId),
    /// The request failed.
    HttpFailed(HttpFailure),
    /// The web SDK in the page connected. No action in WP-08.
    BridgeReady,
    /// The page reported first useful render (legacy: the page finished,
    /// CL-36). No action in WP-08.
    PageRendered,
    /// The user or app left the page: the same as
    /// [`crate::config::Engine::cancel`].
    NavigationCancelled,
    /// The account of this session changed: the session stops as a
    /// partition change stops it (DL-238 L-1), not as
    /// [`crate::config::Engine::cancel`]: its result (RQP:
    /// `AUTH_PARTITION_CHANGED`), a normal load when the web view got
    /// nothing (FSM-06), and `SessionClosed`. This event does not do the
    /// account change: the revoke of the partition and the stop of the other
    /// sessions come only from
    /// [`crate::config::Engine::on_partition_changed`].
    PartitionChanged,
    /// The OS asked to reduce memory. No action for one session: the
    /// adapter calls [`crate::config::Engine::on_memory_pressure`], which
    /// stops the sessions that buffer a body (DL-238 L-3).
    MemoryPressure(PressureLevel),
    /// A deadline of an [`crate::action::Action::ScheduleTimer`] passed
    /// (FSM-05). The time of the call (H-162) decides; the payload is the
    /// deadline that the adapter scheduled.
    Tick(Instant),
    /// Legacy: the answer to [`crate::action::Action::ReadCookie`], the
    /// cookie of the session URL (`None` or empty: no `cookie` field,
    /// CL-11).
    #[cfg(feature = "legacy")]
    Cookie(Option<Secret<String>>),
    /// Legacy: the web view asks for the main document (CL-20 item 4).
    #[cfg(feature = "legacy")]
    Intercept(InterceptId),
    /// Legacy: the page asks for its message (CL-23 item 2).
    #[cfg(feature = "legacy")]
    PageMessageRequest,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_event_payloads_print_no_content() {
        let mut head = ResponseMeta::new(
            RequestId::new(4),
            200,
            vec![FieldLine::new("set-cookie", "PLANTED")],
            "https://PLANTED.example/".to_owned(),
        );
        head.redirected = true;
        let events = [
            (
                Event::HttpResponseHead(head),
                "HttpResponseHead(ResponseMeta { request: RequestId(4), status: 200, fields: 1, final_url_len: 24, redirected: true, fields_visible: false, credentials: Unknown })",
            ),
            (
                Event::HttpBodyChunk(BodyChunk::new(RequestId::new(4), b"PLANTED".to_vec())),
                "HttpBodyChunk(BodyChunk { request: RequestId(4), len: 7 })",
            ),
            (
                Event::HttpFailed(HttpFailure::new(RequestId::new(5), HttpFailureKind::Tls)),
                "HttpFailed(HttpFailure { request: RequestId(5), kind: Tls })",
            ),
            (
                Event::CacheResult(LookupResult::new(None, Epoch(2), Epoch(3))),
                "CacheResult(LookupResult { request: None, public: None, disabled: false, request_epoch: Epoch(2), public_epoch: Epoch(0), site_epoch: Epoch(3) })",
            ),
            (
                Event::MemoryPressure(PressureLevel::Critical),
                "MemoryPressure(Critical)",
            ),
            (Event::CacheFailed, "CacheFailed"),
        ];
        for (event, want) in &events {
            assert_eq!(format!("{event:?}"), *want);
        }
    }

    #[cfg(feature = "legacy")]
    #[test]
    fn core_event_cookie_prints_no_value() {
        let event = Event::Cookie(Some(Secret::new("sid=PLANTED".to_owned())));
        assert_eq!(format!("{event:?}"), "Cookie(Some(Secret(<redacted>)))");
    }
}
