// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The records and closed enums of the control plane (ADR-019 §1, H-171).
//!
//! The enums are closed: the map from a core enum has a wildcard arm that
//! fails closed (`super::map`). A record that can hold a URL, a field value,
//! a cookie or page text has a redacted `Debug` and `Display`, exported to
//! Kotlin `toString` and Swift `description` (H-181): they write lengths
//! and counts, never the text. Secrets of a request (`vary_key`, nonce, the
//! cookie of a legacy request) are never record fields: they are method
//! arguments of [`super::FfiEngine`].

use std::fmt;

/// The time of the adapter for one call (H-162): the monotonic clock in
/// milliseconds and the wall clock in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiNow {
    /// Milliseconds on the monotonic clock of the adapter.
    pub mono_ms: u64,
    /// Seconds since the Unix epoch.
    pub wall_s: u64,
}

/// The handle of one navigation: the id and the generation (FSM-01). The id
/// 0 names no session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiSession {
    /// The id of the session; never used again in one engine.
    pub id: u64,
    /// The generation; only `reload` increments it.
    pub generation: u32,
}

/// One HTTP field line. `Debug` writes the lengths only: a value can hold a
/// cookie or a token.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
pub struct FfiField {
    /// The field name.
    pub name: String,
    /// The field value.
    pub value: String,
}

impl fmt::Debug for FfiField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiField")
            .field("name_len", &self.name.len())
            .field("value_len", &self.value.len())
            .finish()
    }
}

/// The resource limits of the engine (resource limits §1; the fields of
/// `rivqen_model::limits::ResourceLimits`). Sizes in bytes, times in
/// milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
#[allow(missing_docs)]
pub struct FfiLimits {
    pub max_document_bytes: u64,
    pub max_compressed_ratio: u32,
    pub prefix_buffer_bytes: u64,
    pub max_chunk_bytes: u64,
    pub max_blocks: u32,
    pub max_block_key_bytes_legacy: u32,
    pub max_block_key_bytes_rqp: u32,
    pub max_block_bytes: u64,
    pub max_manifest_bytes: u64,
    pub max_open_elements: u32,
    pub max_patch_bytes: u64,
    pub max_json_depth: u32,
    pub max_header_bytes: u64,
    pub max_headers_total_bytes: u64,
    pub max_active_sessions: u32,
    pub max_concurrent_prefetch: u32,
    pub timeout_connect_ms: u64,
    pub timeout_first_byte_ms: u64,
    pub timeout_total_ms: u64,
    pub memory_l1_bytes: u64,
    pub disk_l2_bytes: u64,
}

/// How a legacy session shows its page (CL-03).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPresentation {
    /// A complete document at `ClientReady`, else a normal load.
    Quick,
    /// Always a normal load; the session answers the intercepted request.
    Standard,
}

/// The configuration of an engine (`rivqen_core::config::EngineConfig`).
///
/// The `legacy_*` fields exist in every build, so the generated bindings
/// have one form; a build without the feature `legacy` refuses a
/// non-empty `legacy_origins` with `CONFIG_INVALID`. `Debug` writes the
/// counts of the origin lists, not the origins.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
#[allow(clippy::struct_excessive_bools)] // one flag per setting of the core
pub struct FfiEngineConfig {
    /// The resource limits.
    pub limits: FfiLimits,
    /// The RQP allowlist: serialized origins (H-69, H-70).
    pub rqp_allowlist: Vec<String>,
    /// A debug build (H-49); false is a release build.
    pub debug_build: bool,
    /// The app flag of a debug build for `http` origins (H-49).
    pub allow_http: bool,
    /// The setting of the `public` partition (H-81).
    pub public_enabled: bool,
    /// The origins that the app declares public (H-61).
    pub public_origins: Vec<String>,
    /// The app allows authenticated caching (H-150).
    pub authenticated_cache: bool,
    /// The origins in legacy mode (feature `legacy`).
    pub legacy_origins: Vec<String>,
    /// CL-03.
    pub legacy_presentation: FfiPresentation,
    /// The legacy request sends `accept-diff: true`.
    pub legacy_accept_diff: bool,
    /// The `http` period of CL-19 in milliseconds.
    pub legacy_unavailable_time_ms: u64,
    /// The CL-37 switch.
    pub legacy_support_local_server: bool,
}

impl fmt::Debug for FfiEngineConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiEngineConfig")
            .field("limits", &self.limits)
            .field("rqp_allowlist", &self.rqp_allowlist.len())
            .field("debug_build", &self.debug_build)
            .field("allow_http", &self.allow_http)
            .field("public_enabled", &self.public_enabled)
            .field("public_origins", &self.public_origins.len())
            .field("authenticated_cache", &self.authenticated_cache)
            .field("legacy_origins", &self.legacy_origins.len())
            .field("legacy_presentation", &self.legacy_presentation)
            .field("legacy_accept_diff", &self.legacy_accept_diff)
            .field(
                "legacy_unavailable_time_ms",
                &self.legacy_unavailable_time_ms,
            )
            .field(
                "legacy_support_local_server",
                &self.legacy_support_local_server,
            )
            .finish()
    }
}

/// What the adapter knows when the web view starts a navigation. The
/// partition, the `Vary` key and the nonce are arguments of `open`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
pub struct FfiOpenRequest {
    /// The URL of the navigation as the web view gives it.
    pub url: String,
    /// The account is the anonymous account (legacy CL-05).
    pub anonymous: bool,
    /// The platform reports a network (legacy CL-10).
    pub network_valid: bool,
    /// The request field lines that the platform adds (H-160).
    pub platform_fields: Vec<FfiField>,
}

impl fmt::Debug for FfiOpenRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiOpenRequest")
            .field("url_len", &self.url.len())
            .field("anonymous", &self.anonymous)
            .field("network_valid", &self.network_valid)
            .field("platform_fields", &self.platform_fields.len())
            .finish()
    }
}

/// What the client knows of the credentials of the final request (H-62).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCredentials {
    /// No credential was used.
    Absent,
    /// A credential was used.
    Present,
    /// The client cannot tell; counts as present.
    Unknown,
}

/// Status and response fields of one request (`HttpResponseHead`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
pub struct FfiResponseHead {
    /// The request id of the `SendHttpRequest` action.
    pub request: u64,
    /// The status.
    pub status: u16,
    /// The response field lines in order (a decoded body).
    pub fields: Vec<FfiField>,
    /// The final URL after every redirect (DL-040).
    pub final_url: String,
    /// The response came through one or more redirects (H-67).
    pub redirected: bool,
    /// The native SDK saw every response field (H-64).
    pub fields_visible: bool,
    /// The credentials of the final request (H-62).
    pub credentials: FfiCredentials,
}

impl fmt::Debug for FfiResponseHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiResponseHead")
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

/// The kind of a failed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHttpFailureKind {
    /// The connection was refused.
    Refused,
    /// A connection error other than TLS.
    Connection,
    /// A TLS error.
    Tls,
    /// A read error, before or after the head.
    Read,
}

/// How much memory the OS asks to free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPressureLevel {
    /// Stops no session.
    Moderate,
    /// Stops each session that buffers a body.
    Critical,
}

/// What the adapter reports for one session (`rivqen_core::event::Event`).
/// The cookie of a legacy session goes through `handle_cookie`; the body
/// bytes go through the input stream of the request (C ABI).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
#[uniffi::export(Display, Debug)]
pub enum FfiEvent {
    /// The web view can accept a document.
    WebViewReady,
    /// The store completed the lookup of this token (`FfiStore::lookup`,
    /// also after a failed read).
    CacheLookupDone {
        /// The token of the `CacheLookup` action.
        token: u64,
    },
    /// Status and headers arrived.
    HttpResponseHead {
        /// The head.
        head: FfiResponseHead,
    },
    /// The adapter wrote body bytes into the input stream of the request.
    HttpBodyAvailable {
        /// The request id.
        request: u64,
    },
    /// The body ended without an error (after the last write).
    HttpCompleted {
        /// The request id.
        request: u64,
    },
    /// The request failed.
    HttpFailed {
        /// The request id.
        request: u64,
        /// The kind of failure.
        kind: FfiHttpFailureKind,
    },
    /// The web SDK in the page connected.
    BridgeReady,
    /// The page reported its first useful render.
    PageRendered,
    /// The user or the app left the page (the same as `cancel`).
    NavigationCancelled,
    /// The account of this session changed.
    PartitionChanged,
    /// The OS asked to reduce memory (no action for one session).
    MemoryPressure {
        /// The level.
        level: FfiPressureLevel,
    },
    /// A deadline of a `ScheduleTimer` passed.
    Tick {
        /// The deadline that the adapter scheduled, in monotonic ms.
        deadline_ms: u64,
    },
    /// Legacy: the web view asks for the main document (CL-20 item 4).
    Intercept {
        /// The id of the intercepted request (made by the adapter).
        intercept: u64,
    },
    /// Legacy: the page asks for its message (CL-23 item 2).
    PageMessageRequest,
}

/// The catalog codes (errors §2). The number of each code is
/// `rivqen_ffi::abi::status::error_number`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
#[allow(missing_docs)]
pub enum FfiErrorCode {
    ProtocolUnsupported,
    ManifestInvalid,
    PatchInvalid,
    IntegrityError,
    PatchContentRejected,
    RqpMarkupLimit,
    CacheCorrupted,
    AuthPartitionChanged,
    TlsError,
    OriginNotAllowed,
    WebviewCapabilityMissing,
    TransportDisconnected,
    MemoryBudgetExceeded,
    PatchTooLarge,
    DocumentTooLarge,
    TimeoutFirstByte,
    TimeoutTotal,
    InternalError,
    ConfigInvalid,
    StorageUnavailable,
}

/// What happened to a navigation (core API §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutcome {
    /// No cache. Full document from network.
    FirstLoad,
    /// The cached document is current.
    CacheHitNotModified,
    /// Same template, data blocks updated.
    DataUpdated,
    /// New template, full reload.
    TemplateChanged,
    /// Cached document shown under a stale policy.
    ServedStale,
    /// Normal HTTPS load.
    Fallback {
        /// The code of the failure; `None` for a normal page.
        code: Option<FfiErrorCode>,
    },
}

/// The result codes of a legacy session (CL-22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiLegacyCodes {
    /// The source code.
    pub src: i32,
    /// The final code.
    pub final_code: i32,
}

/// What the adapter must do (`rivqen_core::action::Action`). Document bytes
/// never cross here: a document is a read handle of the byte channel.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
#[uniffi::export(Display, Debug)]
pub enum FfiAction {
    /// Send this request with the platform stack. Write the body into
    /// `body_stream` (`rq_stream_write`), then send `HttpBodyAvailable`.
    SendHttpRequest {
        /// The request id that the answers name.
        request: u64,
        /// The protocol field lines in order.
        fields: Vec<FfiField>,
        /// This is the one fallback load of an RQP navigation.
        fallback: bool,
        /// The input stream of the response body (byte channel handle).
        body_stream: u64,
    },
    /// Give the store this lookup token (`FfiStore::lookup`), then send
    /// `CacheLookupDone` with it.
    CacheLookup {
        /// The token.
        token: u64,
    },
    /// Give the store this commit token (`FfiStore::commit`). The session
    /// does not wait for the outcome.
    CommitCache {
        /// The token.
        token: u64,
    },
    /// Give this complete document to the web view (`text/html`, `utf-8`,
    /// the URL of the session as the base URL). Read its bytes from
    /// `stream` until `END`.
    LoadDocument {
        /// The status (200).
        status: u16,
        /// The page fields.
        fields: Vec<FfiField>,
        /// The read handle of the document (byte channel).
        stream: u64,
        /// The length of the document in bytes.
        len: u64,
    },
    /// Fall back to a normal web view load of this URL.
    LoadNormally {
        /// The URL.
        url: String,
    },
    /// Record this metric locally.
    EmitMetric {
        /// The catalog code of the response.
        code: FfiErrorCode,
    },
    /// Send a `Tick` at this monotonic time unless a later `ScheduleTimer`
    /// of the session replaces it.
    ScheduleTimer {
        /// The deadline in monotonic ms.
        deadline_ms: u64,
    },
    /// Report this result of the navigation to the app.
    Result {
        /// The outcome.
        outcome: FfiOutcome,
        /// The code of a rejected response or of a failure.
        error: Option<FfiErrorCode>,
        /// The codes of a legacy session.
        legacy: Option<FfiLegacyCodes>,
    },
    /// The session is closed. Call `cancel` when the page is left.
    SessionClosed,
    /// Legacy: read the cookie of the session URL; answer with
    /// `handle_cookie`.
    ReadCookie,
    /// Legacy: give these cookie values to the platform cookie store.
    StoreCookies {
        /// `Set-Cookie` and `Set-Cookie2` values, in order.
        cookies: Vec<String>,
    },
    /// Legacy: answer the intercepted request with no document (the web
    /// view loads it from the network).
    InterceptNull {
        /// The intercepted request.
        intercept: u64,
    },
    /// Legacy: answer the intercepted request with a document; read its
    /// bytes from `stream` until `END` or `FAILED`.
    InterceptHead {
        /// The intercepted request.
        intercept: u64,
        /// The status.
        status: u16,
        /// The page fields of CL-21.
        fields: Vec<FfiField>,
        /// The read handle of the answer (byte channel).
        stream: u64,
    },
    /// Legacy: the answer of the intercepted request ended; the stream
    /// gives `END` when `complete`, else `FAILED`.
    InterceptEnd {
        /// The intercepted request.
        intercept: u64,
        /// The document is complete.
        complete: bool,
    },
    /// Legacy: give this message to the page callback.
    PageMessage {
        /// The JSON text.
        text: String,
    },
}

impl fmt::Debug for FfiAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SendHttpRequest {
                request,
                fields,
                fallback,
                body_stream,
            } => f
                .debug_struct("SendHttpRequest")
                .field("request", request)
                .field("fields", &fields.len())
                .field("fallback", fallback)
                .field("body_stream", body_stream)
                .finish(),
            Self::CacheLookup { token } => {
                f.debug_struct("CacheLookup").field("token", token).finish()
            }
            Self::CommitCache { token } => {
                f.debug_struct("CommitCache").field("token", token).finish()
            }
            Self::LoadDocument {
                status,
                fields,
                stream,
                len,
            } => f
                .debug_struct("LoadDocument")
                .field("status", status)
                .field("fields", &fields.len())
                .field("stream", stream)
                .field("len", len)
                .finish(),
            Self::LoadNormally { url } => f
                .debug_struct("LoadNormally")
                .field("url_len", &url.len())
                .finish(),
            Self::EmitMetric { code } => f.debug_struct("EmitMetric").field("code", code).finish(),
            Self::ScheduleTimer { deadline_ms } => f
                .debug_struct("ScheduleTimer")
                .field("deadline_ms", deadline_ms)
                .finish(),
            Self::Result {
                outcome,
                error,
                legacy,
            } => f
                .debug_struct("Result")
                .field("outcome", outcome)
                .field("error", error)
                .field("legacy", legacy)
                .finish(),
            Self::SessionClosed => f.write_str("SessionClosed"),
            Self::ReadCookie => f.write_str("ReadCookie"),
            Self::StoreCookies { cookies } => f
                .debug_struct("StoreCookies")
                .field("count", &cookies.len())
                .finish(),
            Self::InterceptNull { intercept } => f
                .debug_struct("InterceptNull")
                .field("intercept", intercept)
                .finish(),
            Self::InterceptHead {
                intercept,
                status,
                fields,
                stream,
            } => f
                .debug_struct("InterceptHead")
                .field("intercept", intercept)
                .field("status", status)
                .field("fields", &fields.len())
                .field("stream", stream)
                .finish(),
            Self::InterceptEnd {
                intercept,
                complete,
            } => f
                .debug_struct("InterceptEnd")
                .field("intercept", intercept)
                .field("complete", complete)
                .finish(),
            Self::PageMessage { text } => f
                .debug_struct("PageMessage")
                .field("len", &text.len())
                .finish(),
        }
    }
}

/// The actions of one session: the result of `open` and `reload`, and one
/// group of `on_partition_changed` and `on_memory_pressure`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
pub struct FfiSessionActions {
    /// The session (id 0: no session; the revoke group of a partition
    /// change).
    pub session: FfiSession,
    /// The actions, in order.
    pub actions: Vec<FfiAction>,
}

/// The kind of a log record of the engine (ADR-019 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLogKind {
    /// A panic was caught in a method or in the byte channel; the engine is
    /// closed.
    Panic,
    /// The map met a core variant that it does not carry; the session
    /// ended fail-closed.
    MapDefect,
    /// The nonce of the host was not 16 bytes or was all zeros: no delta,
    /// full load (DL-265).
    BadNonce,
    /// The partition or the `Vary` key was not 32 bytes: a normal load.
    BadKey,
    /// No commit token could be made: the transaction was dropped.
    CommitDropped,
    /// No lookup token could be made: the session goes to the network
    /// (`CacheFailed`).
    LookupDropped,
    /// The registry or a limit of the session refused a stream; the
    /// session ended fail-closed.
    StreamRefused,
    /// The session table is full (2048): a normal load and no session.
    SessionLimit,
}

/// One log record. It holds a URL only as its origin (INV-18, DL-152 S-4).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
pub struct FfiLogRecord {
    /// What happened.
    pub kind: FfiLogKind,
    /// The catalog code, when one applies.
    pub code: Option<FfiErrorCode>,
    /// The method or step name.
    pub op: String,
    /// The session (id 0: none).
    pub session: FfiSession,
    /// The request id, when one applies.
    pub request: Option<u64>,
    /// The origin of the session URL; `None` when it does not parse.
    pub origin: Option<String>,
}

/// The records that `take_log` gives and the count of the records that the
/// full queue dropped since the last call.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
#[uniffi::export(Display, Debug)]
pub struct FfiLogBatch {
    /// The records, oldest first.
    pub records: Vec<FfiLogRecord>,
    /// The records dropped because the queue was full.
    pub dropped: u64,
}

/// The error of an engine method. No field is named `message` (H-176).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum FfiEngineError {
    /// `new` refused the configuration or the ABI version (`CONFIG_INVALID`):
    /// no engine; load pages normally.
    ConfigInvalid {
        /// The catalog number (19).
        number: u32,
        /// The operation.
        op: String,
        /// A safe text: the limit, the origin list and index, or the ABI
        /// numbers; never a configuration value.
        detail: String,
        /// The ABI version of this library.
        library_abi: u32,
        /// The ABI version that the SDK gave.
        sdk_abi: u32,
    },
    /// An argument has the wrong size (a partition that is not 32 bytes).
    InvalidArgument {
        /// The catalog number (19).
        number: u32,
        /// The operation.
        op: String,
    },
    /// A panic was caught now or before (or the byte channel caught one):
    /// the engine is closed. Load each open navigation normally and drop
    /// the engine.
    EngineFailed {
        /// The code (`INTERNAL_ERROR`).
        code: FfiErrorCode,
        /// Its catalog number (18).
        number: u32,
        /// The method that failed.
        op: String,
    },
    /// `on_partition_changed` could not keep the revoke of the old account
    /// (H-184): the store table is closed, or the engine is shut down, so
    /// no token carries the revoke (`STORAGE_UNAVAILABLE`). An engine
    /// without a store has no cache data and does not give it. The sessions of
    /// the partition stopped and their streams closed before this error.
    /// Load the navigations of the partition normally, open the store
    /// again, and call `on_partition_changed` again.
    RevokeLost {
        /// The catalog number of `STORAGE_UNAVAILABLE` (20).
        number: u32,
        /// The operation.
        op: String,
    },
}

impl fmt::Display for FfiEngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConfigInvalid {
                number, op, detail, ..
            } => write!(f, "engine error {number} in {op}: {detail}"),
            Self::InvalidArgument { number, op }
            | Self::RevokeLost { number, op }
            | Self::EngineFailed { number, op, .. } => {
                write!(f, "engine error {number} in {op}")
            }
        }
    }
}

impl std::error::Error for FfiEngineError {}

/// `Display` of the redacted records: the same text as `Debug` (H-181).
macro_rules! display_as_debug {
    ($($name:ident),*) => {$(
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(self, f)
            }
        }
    )*};
}

display_as_debug!(
    FfiField,
    FfiEngineConfig,
    FfiOpenRequest,
    FfiResponseHead,
    FfiEvent,
    FfiAction,
    FfiSessionActions,
    FfiLogRecord,
    FfiLogBatch
);
