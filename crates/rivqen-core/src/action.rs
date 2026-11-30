// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Actions and outcomes of the core (data-model section 5; core API section
//! 3). Owner: WP-05 S2 T-04; payloads and the new variants: WP-08 S4 T-03
//! (H-161, DL-234).
//!
//! The payloads that a later work package defines ([`StreamToken`]: WP-09;
//! [`ValidatedPatch`]: the bridge patch, not in WP-08, DL-234 (a)) are
//! opaque placeholders: a placeholder has one private field and no public
//! constructor, so no code outside this crate can make one, and its `Debug`
//! prints only the type name.
//!
//! The core makes every payload; the adapter reads it. A payload struct is
//! `#[non_exhaustive]` with public fields. `Debug` of every payload writes
//! no URL, field value, nonce, cookie, key or page byte: only ids, codes,
//! counts and lengths (errors-logging section 4).

use core::fmt;

use rivqen_cache::key::Partition;
use rivqen_cache::txn::{CacheTransaction, EntryVersion, TxnOp};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::{CacheKey as ModelCacheKey, RequestId};
use rivqen_model::safe::PageBytes;
#[cfg(feature = "legacy")]
use rivqen_model::safe::Secret;
use rivqen_model::time::Instant;

#[cfg(feature = "legacy")]
use crate::event::InterceptId;

/// Defines an opaque placeholder payload: a private unit field, `Debug` as
/// `Name(..)`. The work package that defines the fields replaces it and writes
/// a `Debug` that passes the marker scan (errors-logging section 4).
macro_rules! placeholder {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(());

        impl $name {
            /// A value for the tests of this crate.
            #[cfg(test)]
            pub(crate) const fn placeholder() -> Self {
                Self(())
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    };
}

/// The request to send (`SendHttpRequest`): to the URL of the session, with
/// the method `GET`. The adapter adds its platform fields and its transport
/// fields, and reports the answers with [`Self::request`].
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestSpec {
    /// The id that the answers of this request name.
    pub request: RequestId,
    /// The protocol field lines in order (RQP: the fields of negotiation
    /// section 6.2; legacy: the fields of CL-09).
    pub fields: Vec<FieldLine>,
    /// This is the one fallback load of an RQP navigation (negotiation
    /// section 6.3 item 5). The adapter does not follow a redirect of a
    /// legacy request (CL-44).
    pub fallback: bool,
}

impl fmt::Debug for RequestSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestSpec")
            .field("request", &self.request)
            .field("fields", &self.fields.len())
            .field("fallback", &self.fallback)
            .finish()
    }
}

/// A cached document to show (`ShowCachedDocument`): the stored entry that is
/// named by partition, key and version. The adapter reads the entry from the
/// storage driver; the version lets it detect a replaced entry.
///
/// [`fmt::Debug`] writes the short forms of the ids and the version, no URL.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DocumentRef {
    /// The key of the entry (partition and hash).
    pub key: CacheKey,
    /// The version that the lookup found.
    pub version: EntryVersion,
}

impl DocumentRef {
    /// A reference to the entry of `key` at `version`.
    #[must_use]
    pub const fn new(key: CacheKey, version: EntryVersion) -> Self {
        Self { key, version }
    }
}

impl fmt::Debug for DocumentRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentRef")
            .field("key", &self.key)
            .field("version", &self.version)
            .finish()
    }
}

/// A cache transaction (`CommitCache`): one atomic change of the store with
/// its preconditions.
///
/// [`fmt::Debug`] writes the kind of the change only: the change can hold a
/// host, a field value or a domain.
#[derive(Clone, PartialEq, Eq)]
pub struct CacheTxn(Box<CacheTransaction>);

impl CacheTxn {
    /// Wraps a transaction.
    #[must_use]
    pub fn new(txn: CacheTransaction) -> Self {
        Self(Box::new(txn))
    }

    /// Wraps a boxed transaction.
    pub(crate) const fn from_box(txn: Box<CacheTransaction>) -> Self {
        Self(txn)
    }

    /// The transaction.
    #[must_use]
    pub fn transaction(&self) -> &CacheTransaction {
        &self.0
    }

    /// The transaction, by value.
    #[must_use]
    pub fn into_transaction(self) -> CacheTransaction {
        *self.0
    }

    const fn kind(&self) -> &'static str {
        match &self.0.op {
            TxnOp::Replace { .. } => "Replace",
            TxnOp::UpdateFields { .. } => "UpdateFields",
            TxnOp::Remove { .. } => "Remove",
            TxnOp::DisableKey { .. } => "DisableKey",
            TxnOp::RevokePartition { .. } => "RevokePartition",
            TxnOp::ClearSite { .. } => "ClearSite",
            // A kind added later: no name, no content.
            _ => "Other",
        }
    }
}

impl fmt::Debug for CacheTxn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CacheTxn")
            .field("op", &format_args!("{}", self.kind()))
            .finish_non_exhaustive()
    }
}

/// The key of a cache entry (`InvalidateCache`; data-model section 1): the
/// partition and the hash of the cache identity.
///
/// [`fmt::Debug`] writes the first 8 hex characters of each id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey {
    /// The partition that holds the entry.
    pub partition: Partition,
    /// The key hash.
    pub key: ModelCacheKey,
}

impl CacheKey {
    /// The key of the entry of `key` in `partition`.
    #[must_use]
    pub const fn new(partition: Partition, key: ModelCacheKey) -> Self {
        Self { partition, key }
    }
}

/// The keys of one cache lookup (`CacheLookup`). The adapter reads the
/// entries and the epochs and answers with
/// [`crate::event::Event::CacheResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LookupSpec {
    /// The key of the request partition. A legacy lookup also asks whether
    /// this key is disabled (CL-08).
    pub request: CacheKey,
    /// The key of the `public` partition (RQP with the setting on, DL-039).
    pub public: Option<CacheKey>,
}

/// A complete document for the web view (`LoadDocument`): the adapter gives
/// it as `text/html` with the encoding `utf-8` and the URL of the session as
/// its base URL (H-66, DL-040, legacy section 9.12).
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Document {
    /// The status (`200`).
    pub status: u16,
    /// The page fields: legacy CL-21; for RQP the filtered page fields of
    /// the document (`rivqen_session::rqp::fields`: CL-21 without
    /// `Content-Type`, H-169), the same lines that its cache entry stores.
    pub fields: Vec<FieldLine>,
    /// The document bytes (a leading UTF-8 byte order mark stays).
    pub body: PageBytes,
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("status", &self.status)
            .field("fields", &self.fields.len())
            .field("len", &self.body.len())
            .finish()
    }
}

/// The URL of a normal load (`LoadNormally`): the web view loads it itself
/// (FSM-06). It is the URL of the navigation as the adapter gave it.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadUrl {
    /// The URL.
    pub url: String,
}

impl fmt::Debug for LoadUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadUrl")
            .field("url_len", &self.url.len())
            .finish()
    }
}

/// A local metric (`EmitMetric`): the response counts for the metric of the
/// per-origin kill switch of the session origin (RQP `Decision::metric`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Metric {
    /// The catalog code of the response.
    pub code: ErrorCode,
}

/// Why a navigation fell back to a normal load (`Outcome::Fallback`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FallbackReason {
    /// The catalog code of the failure; `None` for a normal page with no
    /// error (no RQP for this response, a legacy session with no result).
    pub code: Option<ErrorCode>,
}

/// The result codes of a legacy session (CL-22): `-1`, `200`, `304`, `1000`
/// or `2000`.
#[cfg(feature = "legacy")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LegacyCodes {
    /// The source code.
    pub src: i32,
    /// The final code.
    pub final_code: i32,
}

/// The result of a navigation (`Result`): the adapter reports it to the app.
/// A session can give more than one; the last one before
/// [`Action::SessionClosed`] is the result of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct NavigationResult {
    /// The outcome (core API section 3).
    pub outcome: Outcome,
    /// The catalog code of a rejected response or of a failure.
    pub error: Option<ErrorCode>,
    /// The codes of a legacy session.
    #[cfg(feature = "legacy")]
    pub legacy: Option<LegacyCodes>,
}

/// The message for the page callback of a legacy session (CL-23, CL-24):
/// the JSON text of the data update.
///
/// [`fmt::Debug`] writes the length only: the text holds page data.
#[cfg(feature = "legacy")]
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageMessage {
    /// The message text.
    pub text: String,
}

#[cfg(feature = "legacy")]
impl fmt::Debug for PageMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageMessage")
            .field("len", &self.text.len())
            .finish()
    }
}

/// The answer to an intercepted main-frame request of a legacy session
/// (CL-20 items 4 and 5). A complete document is one `Head`, its `Chunk`s
/// and an `End` with `complete: true`.
#[cfg(feature = "legacy")]
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InterceptAnswer {
    /// No document: the web view loads the request from the network.
    Null(InterceptId),
    /// A document; its bytes follow in `Chunk`s.
    Head {
        /// The intercepted request.
        intercept: InterceptId,
        /// The status (`200`).
        status: u16,
        /// The page fields of CL-21.
        fields: Vec<FieldLine>,
    },
    /// Bytes of an answered document.
    Chunk {
        /// The intercepted request.
        intercept: InterceptId,
        /// The bytes.
        bytes: PageBytes,
    },
    /// The end of an answered document; `complete: false` when the response
    /// body failed or the session stopped (CL-33, CL-34, CL-06).
    End {
        /// The intercepted request.
        intercept: InterceptId,
        /// The document is complete.
        complete: bool,
    },
}

#[cfg(feature = "legacy")]
impl fmt::Debug for InterceptAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null(id) => f.debug_tuple("Null").field(id).finish(),
            Self::Head {
                intercept,
                status,
                fields,
            } => f
                .debug_struct("Head")
                .field("intercept", intercept)
                .field("status", status)
                .field("fields", &fields.len())
                .finish(),
            Self::Chunk { intercept, bytes } => f
                .debug_struct("Chunk")
                .field("intercept", intercept)
                .field("len", &bytes.len())
                .finish(),
            Self::End {
                intercept,
                complete,
            } => f
                .debug_struct("End")
                .field("intercept", intercept)
                .field("complete", complete)
                .finish(),
        }
    }
}

placeholder! {
    /// A document stream for the `WebView` (`StreamDocument`). Fields: WP-09.
    StreamToken
}
placeholder! {
    /// A patch that passed every check (`ApplyDataPatch`). Fields: the bridge
    /// patch to a page that shows S (not in WP-08, DL-234 (a)).
    ValidatedPatch
}

/// What the adapter must do (data-model section 5, table "Action").
///
/// The variants `ReadCookie`, `StoreCookies`, `Intercept` and `PageMessage`
/// exist only with the feature `legacy` (DL-234 (g)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Action {
    /// Send this request with the platform stack.
    SendHttpRequest(RequestSpec),
    /// Load this cached document into the `WebView`.
    ShowCachedDocument(DocumentRef),
    /// Feed the document stream to the `WebView`.
    StreamDocument(StreamToken),
    /// Deliver this validated patch to the web SDK.
    ApplyDataPatch(ValidatedPatch),
    /// Execute this cache transaction atomically. A transaction that the
    /// store refuses changes nothing; the session does not wait for the
    /// outcome.
    CommitCache(CacheTxn),
    /// Remove this entry.
    InvalidateCache(CacheKey),
    /// Fall back to a normal `WebView` load.
    LoadNormally(LoadUrl),
    /// Record this metric locally.
    EmitMetric(Metric),
    /// Send a `Tick` at this time (adapter clock) unless a later
    /// `ScheduleTimer` of the session replaces it (FSM-05).
    ScheduleTimer(Instant),
    /// Read the entries and the epochs of this lookup; answer with
    /// `CacheResult`.
    CacheLookup(LookupSpec),
    /// Give this complete document to the `WebView` (DL-234 (a)).
    LoadDocument(Document),
    /// Report this result of the navigation to the app.
    Result(NavigationResult),
    /// The session is closed: every later event of its handle gives no
    /// action. The adapter can drop its state of the session; it calls
    /// `cancel` when it leaves the page.
    SessionClosed,
    /// Legacy: read the cookie of the session URL now (CL-11 item 1);
    /// answer with `Event::Cookie`.
    #[cfg(feature = "legacy")]
    ReadCookie,
    /// Legacy: give these `Set-Cookie` and `Set-Cookie2` values, in order,
    /// to the cookie store of the platform for the session URL (CL-11 item
    /// 2).
    #[cfg(feature = "legacy")]
    StoreCookies(Vec<Secret<String>>),
    /// Legacy: answer an intercepted main-frame request (CL-20).
    #[cfg(feature = "legacy")]
    Intercept(InterceptAnswer),
    /// Legacy: give this message to the page callback (CL-23, CL-24).
    #[cfg(feature = "legacy")]
    PageMessage(PageMessage),
}

/// What happened to a navigation (core API section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// No cache. Full document from network.
    FirstLoad,
    /// The cached document is current.
    CacheHitNotModified,
    /// Same template, data blocks updated.
    DataUpdated,
    /// New template, full reload.
    TemplateChanged,
    /// Cached document shown under `stale-while-revalidate` or offline policy.
    ServedStale,
    /// Normal HTTPS load.
    Fallback(FallbackReason),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rivqen_cache::txn::{Epoch, Expect, Preconditions, Writer};

    fn key() -> CacheKey {
        CacheKey::new(Partition::Public, ModelCacheKey::from_bytes([7; 32]))
    }

    fn txn() -> CacheTransaction {
        CacheTransaction {
            op: TxnOp::ClearSite { domain: None },
            pre: Preconditions {
                entry: Expect::Any,
                writer: Writer::Maintenance,
                partition_epoch: Epoch(0),
                site_epoch: Epoch(0),
            },
        }
    }

    const KEY: &str = "CacheKey { partition: Public, key: CacheKey(07070707) }";

    #[test]
    fn core_action_debug_prints_no_content() {
        let planted = || vec![FieldLine::new("x-planted", "PLANTED")];
        let actions = [
            (
                Action::SendHttpRequest(RequestSpec {
                    request: RequestId::new(2),
                    fields: planted(),
                    fallback: true,
                }),
                "SendHttpRequest(RequestSpec { request: RequestId(2), fields: 1, fallback: true })"
                    .to_owned(),
            ),
            (
                Action::ShowCachedDocument(DocumentRef::new(key(), EntryVersion(3))),
                format!(
                    "ShowCachedDocument(DocumentRef {{ key: {KEY}, version: EntryVersion(3) }})"
                ),
            ),
            (
                Action::StreamDocument(StreamToken::placeholder()),
                "StreamDocument(StreamToken(..))".to_owned(),
            ),
            (
                Action::ApplyDataPatch(ValidatedPatch::placeholder()),
                "ApplyDataPatch(ValidatedPatch(..))".to_owned(),
            ),
            (
                Action::CommitCache(CacheTxn::new(txn())),
                "CommitCache(CacheTxn { op: ClearSite, .. })".to_owned(),
            ),
            (
                Action::InvalidateCache(key()),
                format!("InvalidateCache({KEY})"),
            ),
            (
                Action::LoadNormally(LoadUrl {
                    url: "https://PLANTED.example/".to_owned(),
                }),
                "LoadNormally(LoadUrl { url_len: 24 })".to_owned(),
            ),
            (
                Action::EmitMetric(Metric {
                    code: ErrorCode::ManifestInvalid,
                }),
                "EmitMetric(Metric { code: ManifestInvalid })".to_owned(),
            ),
            (
                Action::ScheduleTimer(Instant(7)),
                "ScheduleTimer(Instant(7))".to_owned(),
            ),
            (
                Action::CacheLookup(LookupSpec {
                    request: key(),
                    public: None,
                }),
                format!("CacheLookup(LookupSpec {{ request: {KEY}, public: None }})"),
            ),
            (
                Action::LoadDocument(Document {
                    status: 200,
                    fields: planted(),
                    body: PageBytes::new(b"PLANTED".to_vec()),
                }),
                "LoadDocument(Document { status: 200, fields: 1, len: 7 })".to_owned(),
            ),
            (Action::SessionClosed, "SessionClosed".to_owned()),
        ];
        for (action, want) in &actions {
            assert_eq!(format!("{action:?}"), *want);
        }
        assert_eq!(
            format!(
                "{:?}",
                Outcome::Fallback(FallbackReason {
                    code: Some(ErrorCode::ManifestInvalid)
                })
            ),
            "Fallback(FallbackReason { code: Some(ManifestInvalid) })"
        );
    }

    #[cfg(feature = "legacy")]
    #[test]
    fn core_action_legacy_debug_prints_no_content() {
        let id = InterceptId(4);
        let actions = [
            (
                Action::StoreCookies(vec![Secret::new("sid=PLANTED".to_owned())]),
                "StoreCookies([Secret(<redacted>)])",
            ),
            (
                Action::Intercept(InterceptAnswer::Null(id)),
                "Intercept(Null(InterceptId(4)))",
            ),
            (
                Action::Intercept(InterceptAnswer::Head {
                    intercept: id,
                    status: 200,
                    fields: vec![FieldLine::new("x-planted", "PLANTED")],
                }),
                "Intercept(Head { intercept: InterceptId(4), status: 200, fields: 1 })",
            ),
            (
                Action::Intercept(InterceptAnswer::Chunk {
                    intercept: id,
                    bytes: PageBytes::new(b"PLANTED".to_vec()),
                }),
                "Intercept(Chunk { intercept: InterceptId(4), len: 7 })",
            ),
            (
                Action::Intercept(InterceptAnswer::End {
                    intercept: id,
                    complete: false,
                }),
                "Intercept(End { intercept: InterceptId(4), complete: false })",
            ),
            (
                Action::PageMessage(PageMessage {
                    text: "{\"PLANTED\":1}".to_owned(),
                }),
                "PageMessage(PageMessage { len: 13 })",
            ),
            (
                Action::Result(NavigationResult {
                    outcome: Outcome::DataUpdated,
                    error: None,
                    legacy: Some(LegacyCodes {
                        src: 200,
                        final_code: 200,
                    }),
                }),
                "Result(NavigationResult { outcome: DataUpdated, error: None, legacy: Some(LegacyCodes { src: 200, final_code: 200 }) })",
            ),
        ];
        for (action, want) in &actions {
            assert_eq!(format!("{action:?}"), *want);
        }
    }
}
