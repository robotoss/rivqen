// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The pure maps between the core types and the FFI types (ADR-019 §1).
//!
//! Every map from a `#[non_exhaustive]` core enum has a wildcard arm that
//! fails closed: an unknown code reads as `INTERNAL_ERROR`, an unknown
//! outcome as a fallback with `INTERNAL_ERROR`. The maps of the actions
//! that need the byte channel or the token table are in `super::engine`.

use rivqen_cache::partition::Credentials;
use rivqen_core::action::{NavigationResult, Outcome};
use rivqen_core::config::EngineConfig;
use rivqen_core::event::{Event, HttpFailure, HttpFailureKind, PressureLevel, ResponseMeta};
use rivqen_core::session::{Build, Now};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::RequestId;
use rivqen_model::limits::ResourceLimits;
use rivqen_model::time::{Instant, UnixTime};

use super::types::{
    FfiAction, FfiCredentials, FfiEngineConfig, FfiErrorCode, FfiEvent, FfiField,
    FfiHttpFailureKind, FfiLimits, FfiOutcome, FfiPresentation, FfiPressureLevel, FfiResponseHead,
};
use crate::abi::status::error_number;

/// The FFI code of a catalog code. A code that this map does not know yet
/// (`ErrorCode` is `non_exhaustive`) reads as `INTERNAL_ERROR`; the test
/// `control_map_every_error_code_round_trips` fails first for a new code.
#[must_use]
pub const fn code(code: ErrorCode) -> FfiErrorCode {
    match code {
        ErrorCode::ProtocolUnsupported => FfiErrorCode::ProtocolUnsupported,
        ErrorCode::ManifestInvalid => FfiErrorCode::ManifestInvalid,
        ErrorCode::PatchInvalid => FfiErrorCode::PatchInvalid,
        ErrorCode::IntegrityError => FfiErrorCode::IntegrityError,
        ErrorCode::PatchContentRejected => FfiErrorCode::PatchContentRejected,
        ErrorCode::RqpMarkupLimit => FfiErrorCode::RqpMarkupLimit,
        ErrorCode::CacheCorrupted => FfiErrorCode::CacheCorrupted,
        ErrorCode::AuthPartitionChanged => FfiErrorCode::AuthPartitionChanged,
        ErrorCode::TlsError => FfiErrorCode::TlsError,
        ErrorCode::OriginNotAllowed => FfiErrorCode::OriginNotAllowed,
        ErrorCode::WebviewCapabilityMissing => FfiErrorCode::WebviewCapabilityMissing,
        ErrorCode::TransportDisconnected => FfiErrorCode::TransportDisconnected,
        ErrorCode::MemoryBudgetExceeded => FfiErrorCode::MemoryBudgetExceeded,
        ErrorCode::PatchTooLarge => FfiErrorCode::PatchTooLarge,
        ErrorCode::DocumentTooLarge => FfiErrorCode::DocumentTooLarge,
        ErrorCode::TimeoutFirstByte => FfiErrorCode::TimeoutFirstByte,
        ErrorCode::TimeoutTotal => FfiErrorCode::TimeoutTotal,
        ErrorCode::ConfigInvalid => FfiErrorCode::ConfigInvalid,
        ErrorCode::StorageUnavailable => FfiErrorCode::StorageUnavailable,
        _ => FfiErrorCode::InternalError,
    }
}

/// The catalog code of an FFI code.
#[must_use]
pub const fn core_code(code: FfiErrorCode) -> ErrorCode {
    match code {
        FfiErrorCode::ProtocolUnsupported => ErrorCode::ProtocolUnsupported,
        FfiErrorCode::ManifestInvalid => ErrorCode::ManifestInvalid,
        FfiErrorCode::PatchInvalid => ErrorCode::PatchInvalid,
        FfiErrorCode::IntegrityError => ErrorCode::IntegrityError,
        FfiErrorCode::PatchContentRejected => ErrorCode::PatchContentRejected,
        FfiErrorCode::RqpMarkupLimit => ErrorCode::RqpMarkupLimit,
        FfiErrorCode::CacheCorrupted => ErrorCode::CacheCorrupted,
        FfiErrorCode::AuthPartitionChanged => ErrorCode::AuthPartitionChanged,
        FfiErrorCode::TlsError => ErrorCode::TlsError,
        FfiErrorCode::OriginNotAllowed => ErrorCode::OriginNotAllowed,
        FfiErrorCode::WebviewCapabilityMissing => ErrorCode::WebviewCapabilityMissing,
        FfiErrorCode::TransportDisconnected => ErrorCode::TransportDisconnected,
        FfiErrorCode::MemoryBudgetExceeded => ErrorCode::MemoryBudgetExceeded,
        FfiErrorCode::PatchTooLarge => ErrorCode::PatchTooLarge,
        FfiErrorCode::DocumentTooLarge => ErrorCode::DocumentTooLarge,
        FfiErrorCode::TimeoutFirstByte => ErrorCode::TimeoutFirstByte,
        FfiErrorCode::TimeoutTotal => ErrorCode::TimeoutTotal,
        FfiErrorCode::InternalError => ErrorCode::InternalError,
        FfiErrorCode::ConfigInvalid => ErrorCode::ConfigInvalid,
        FfiErrorCode::StorageUnavailable => ErrorCode::StorageUnavailable,
    }
}

/// The catalog number of a code (1 to 20, `error_number`).
#[must_use]
pub fn number(code: ErrorCode) -> u32 {
    // Invariant: `error_number` gives 1 to 20, so the conversion never
    // fails; 18 (`INTERNAL_ERROR`) is the fail-closed value.
    u32::try_from(error_number(code)).unwrap_or(18)
}

/// The time of a call.
#[must_use]
pub const fn now(now: super::types::FfiNow) -> Now {
    Now {
        mono: Instant(now.mono_ms),
        wall: UnixTime(now.wall_s),
    }
}

/// The FFI form of the limits.
#[must_use]
pub const fn limits(l: &ResourceLimits) -> FfiLimits {
    FfiLimits {
        max_document_bytes: l.max_document_bytes,
        max_compressed_ratio: l.max_compressed_ratio,
        prefix_buffer_bytes: l.prefix_buffer_bytes,
        max_chunk_bytes: l.max_chunk_bytes,
        max_blocks: l.max_blocks,
        max_block_key_bytes_legacy: l.max_block_key_bytes_legacy,
        max_block_key_bytes_rqp: l.max_block_key_bytes_rqp,
        max_block_bytes: l.max_block_bytes,
        max_manifest_bytes: l.max_manifest_bytes,
        max_open_elements: l.max_open_elements,
        max_patch_bytes: l.max_patch_bytes,
        max_json_depth: l.max_json_depth,
        max_header_bytes: l.max_header_bytes,
        max_headers_total_bytes: l.max_headers_total_bytes,
        max_active_sessions: l.max_active_sessions,
        max_concurrent_prefetch: l.max_concurrent_prefetch,
        timeout_connect_ms: l.timeout_connect_ms,
        timeout_first_byte_ms: l.timeout_first_byte_ms,
        timeout_total_ms: l.timeout_total_ms,
        memory_l1_bytes: l.memory_l1_bytes,
        disk_l2_bytes: l.disk_l2_bytes,
    }
}

/// The core form of the limits.
#[must_use]
pub const fn core_limits(l: &FfiLimits) -> ResourceLimits {
    ResourceLimits {
        max_document_bytes: l.max_document_bytes,
        max_compressed_ratio: l.max_compressed_ratio,
        prefix_buffer_bytes: l.prefix_buffer_bytes,
        max_chunk_bytes: l.max_chunk_bytes,
        max_blocks: l.max_blocks,
        max_block_key_bytes_legacy: l.max_block_key_bytes_legacy,
        max_block_key_bytes_rqp: l.max_block_key_bytes_rqp,
        max_block_bytes: l.max_block_bytes,
        max_manifest_bytes: l.max_manifest_bytes,
        max_open_elements: l.max_open_elements,
        max_patch_bytes: l.max_patch_bytes,
        max_json_depth: l.max_json_depth,
        max_header_bytes: l.max_header_bytes,
        max_headers_total_bytes: l.max_headers_total_bytes,
        max_active_sessions: l.max_active_sessions,
        max_concurrent_prefetch: l.max_concurrent_prefetch,
        timeout_connect_ms: l.timeout_connect_ms,
        timeout_first_byte_ms: l.timeout_first_byte_ms,
        timeout_total_ms: l.timeout_total_ms,
        memory_l1_bytes: l.memory_l1_bytes,
        disk_l2_bytes: l.disk_l2_bytes,
    }
}

/// The default configuration of the core in its FFI form.
#[must_use]
pub fn default_config() -> FfiEngineConfig {
    let core = EngineConfig::default();
    let p = &core.protocols;
    #[cfg(feature = "legacy")]
    let legacy = rivqen_core::session::LegacyOptions::default();
    FfiEngineConfig {
        limits: limits(&core.limits),
        rqp_allowlist: p.rqp_allowlist.clone(),
        debug_build: matches!(p.build, Some(Build::Debug)),
        allow_http: p.allow_http,
        public_enabled: p.public_enabled,
        public_origins: p.public_origins.clone(),
        authenticated_cache: p.authenticated_cache,
        legacy_origins: Vec::new(),
        #[cfg(feature = "legacy")]
        legacy_presentation: presentation(legacy.presentation),
        #[cfg(not(feature = "legacy"))]
        legacy_presentation: FfiPresentation::Quick,
        #[cfg(feature = "legacy")]
        legacy_accept_diff: legacy.accept_diff,
        #[cfg(not(feature = "legacy"))]
        legacy_accept_diff: true,
        #[cfg(feature = "legacy")]
        legacy_unavailable_time_ms: legacy.unavailable_time_ms,
        #[cfg(not(feature = "legacy"))]
        legacy_unavailable_time_ms: 6 * 60 * 60 * 1000,
        #[cfg(feature = "legacy")]
        legacy_support_local_server: legacy.support_local_server,
        #[cfg(not(feature = "legacy"))]
        legacy_support_local_server: false,
    }
}

#[cfg(feature = "legacy")]
const fn presentation(p: rivqen_core::session::Presentation) -> FfiPresentation {
    match p {
        rivqen_core::session::Presentation::Standard => FfiPresentation::Standard,
        // `Presentation` is closed today; Quick is the default (CL-03).
        rivqen_core::session::Presentation::Quick => FfiPresentation::Quick,
    }
}

/// The core configuration of an FFI configuration. `Err` holds a safe
/// text for `CONFIG_INVALID`: a build without the feature `legacy` refuses
/// legacy origins. The limit and origin checks are those of `Engine::new`.
///
/// # Errors
///
/// The detail text of the refusal.
pub fn config(c: FfiEngineConfig) -> Result<EngineConfig, &'static str> {
    let mut out = EngineConfig::new(core_limits(&c.limits));
    let p = &mut out.protocols;
    p.rqp_allowlist = c.rqp_allowlist;
    p.build = Some(if c.debug_build {
        Build::Debug
    } else {
        Build::Release
    });
    p.allow_http = c.allow_http;
    p.public_enabled = c.public_enabled;
    p.public_origins = c.public_origins;
    p.authenticated_cache = c.authenticated_cache;
    #[cfg(feature = "legacy")]
    {
        p.legacy_origins = c.legacy_origins;
        let mut legacy = rivqen_core::session::LegacyOptions::default();
        legacy.presentation = match c.legacy_presentation {
            FfiPresentation::Quick => rivqen_core::session::Presentation::Quick,
            FfiPresentation::Standard => rivqen_core::session::Presentation::Standard,
        };
        legacy.accept_diff = c.legacy_accept_diff;
        legacy.unavailable_time_ms = c.legacy_unavailable_time_ms;
        legacy.support_local_server = c.legacy_support_local_server;
        p.legacy = legacy;
    }
    #[cfg(not(feature = "legacy"))]
    if !c.legacy_origins.is_empty() {
        return Err("legacy_origins needs a build with the feature legacy");
    }
    Ok(out)
}

/// Field lines into the core.
#[must_use]
pub fn core_fields(fields: Vec<FfiField>) -> Vec<FieldLine> {
    fields
        .into_iter()
        .map(|f| FieldLine::new(f.name, f.value))
        .collect()
}

/// Field lines out of the core.
#[must_use]
pub fn fields(fields: Vec<FieldLine>) -> Vec<FfiField> {
    fields
        .into_iter()
        .map(|f| FfiField {
            name: f.name,
            value: f.value,
        })
        .collect()
}

/// The core event of an FFI event that needs no stream and no token.
/// `None` for the events that the engine maps itself
/// (`CacheLookupDone`, `HttpBodyAvailable`, `HttpCompleted`,
/// `HttpFailed`) and for the legacy events in a build without `legacy`
/// (an RQP session gives no action for them).
#[must_use]
pub fn simple_event(event: FfiEvent) -> Option<Event> {
    Some(match event {
        FfiEvent::WebViewReady => Event::WebViewReady,
        FfiEvent::HttpResponseHead { head } => Event::HttpResponseHead(response_head(head)),
        FfiEvent::BridgeReady => Event::BridgeReady,
        FfiEvent::PageRendered => Event::PageRendered,
        FfiEvent::NavigationCancelled => Event::NavigationCancelled,
        FfiEvent::PartitionChanged => Event::PartitionChanged,
        FfiEvent::MemoryPressure { level } => Event::MemoryPressure(pressure(level)),
        FfiEvent::Tick { deadline_ms } => Event::Tick(Instant(deadline_ms)),
        #[cfg(feature = "legacy")]
        FfiEvent::Intercept { intercept } => {
            Event::Intercept(rivqen_core::event::InterceptId(intercept))
        }
        #[cfg(feature = "legacy")]
        FfiEvent::PageMessageRequest => Event::PageMessageRequest,
        #[cfg(not(feature = "legacy"))]
        FfiEvent::Intercept { .. } | FfiEvent::PageMessageRequest => return None,
        FfiEvent::CacheLookupDone { .. }
        | FfiEvent::HttpBodyAvailable { .. }
        | FfiEvent::HttpCompleted { .. }
        | FfiEvent::HttpFailed { .. } => return None,
    })
}

/// The core head of an FFI head.
#[must_use]
pub fn response_head(head: FfiResponseHead) -> ResponseMeta {
    let mut meta = ResponseMeta::new(
        RequestId::new(head.request),
        head.status,
        core_fields(head.fields),
        head.final_url,
    );
    meta.redirected = head.redirected;
    meta.fields_visible = head.fields_visible;
    meta.credentials = match head.credentials {
        FfiCredentials::Absent => Credentials::Absent,
        FfiCredentials::Present => Credentials::Present,
        FfiCredentials::Unknown => Credentials::Unknown,
    };
    meta
}

/// The core failure of an FFI failure.
#[must_use]
pub const fn failure(request: u64, kind: FfiHttpFailureKind) -> HttpFailure {
    HttpFailure::new(
        RequestId::new(request),
        match kind {
            FfiHttpFailureKind::Refused => HttpFailureKind::Refused,
            FfiHttpFailureKind::Connection => HttpFailureKind::Connection,
            FfiHttpFailureKind::Tls => HttpFailureKind::Tls,
            FfiHttpFailureKind::Read => HttpFailureKind::Read,
        },
    )
}

/// The core level of an FFI level.
#[must_use]
pub const fn pressure(level: FfiPressureLevel) -> PressureLevel {
    match level {
        FfiPressureLevel::Moderate => PressureLevel::Moderate,
        FfiPressureLevel::Critical => PressureLevel::Critical,
    }
}

/// The FFI outcome of a core outcome. An outcome that this map does not
/// know reads as a fallback with `INTERNAL_ERROR` (fail closed).
#[must_use]
pub const fn outcome(o: Outcome) -> FfiOutcome {
    match o {
        Outcome::FirstLoad => FfiOutcome::FirstLoad,
        Outcome::CacheHitNotModified => FfiOutcome::CacheHitNotModified,
        Outcome::DataUpdated => FfiOutcome::DataUpdated,
        Outcome::TemplateChanged => FfiOutcome::TemplateChanged,
        Outcome::ServedStale => FfiOutcome::ServedStale,
        Outcome::Fallback(reason) => FfiOutcome::Fallback {
            code: match reason.code {
                Some(c) => Some(code(c)),
                None => None,
            },
        },
        _ => FfiOutcome::Fallback {
            code: Some(FfiErrorCode::InternalError),
        },
    }
}

/// The `Result` action of a core result.
#[must_use]
pub fn result(r: NavigationResult) -> FfiAction {
    FfiAction::Result {
        outcome: outcome(r.outcome),
        error: r.error.map(code),
        #[cfg(feature = "legacy")]
        legacy: r.legacy.map(|l| super::types::FfiLegacyCodes {
            src: l.src,
            final_code: l.final_code,
        }),
        #[cfg(not(feature = "legacy"))]
        legacy: None,
    }
}

/// The three actions of a session that ends fail-closed (ADR-019 §1 rule
/// 3, H-173): a normal load, a fallback result with `code`, the close.
#[must_use]
pub fn fail_closed(url: String, code: FfiErrorCode) -> Vec<FfiAction> {
    vec![
        FfiAction::LoadNormally { url },
        FfiAction::Result {
            outcome: FfiOutcome::Fallback { code: Some(code) },
            error: Some(code),
            legacy: None,
        },
        FfiAction::SessionClosed,
    ]
}
