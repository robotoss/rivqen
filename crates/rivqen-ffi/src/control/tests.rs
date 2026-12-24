// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Unit tests of the control plane: the maps (`control_map_*`), the
//! fail-closed end of an unknown core variant (`control_unknown_*`), the
//! panic guard of each method (`ffi_lifecycle_panic_*`) and the exact text
//! of every `Debug` and `Display` (H-181).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::too_many_lines
)]

use std::sync::Arc;

use rivqen_cache::key::Partition;
use rivqen_cache::txn::EntryVersion;
use rivqen_core::action::{Action, CacheKey, DocumentRef};
use rivqen_core::config::EngineConfig;
use rivqen_core::event::PressureLevel;
use rivqen_model::error::ErrorCode;
use rivqen_model::ids::CacheKey as Hash;

use super::engine::Hooks;
use super::limits;
use super::map;
use super::*;
use crate::abi::status::error_number;

const URL: &str = "https://shop.example.com/catalog?q=PLANTED#frag";
const ORIGIN: &str = "https://shop.example.com";

fn now(mono_ms: u64) -> FfiNow {
    FfiNow {
        mono_ms,
        wall_s: 1_800_000_000,
    }
}

fn config() -> FfiEngineConfig {
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec![ORIGIN.to_owned()];
    config
}

fn engine() -> Arc<FfiEngine> {
    FfiEngine::new(config(), RQ_ABI_VERSION, None).unwrap()
}

fn request(url: &str) -> FfiOpenRequest {
    FfiOpenRequest {
        url: url.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    }
}

fn open(engine: &FfiEngine) -> FfiSessionActions {
    engine
        .open(
            now(0),
            request(URL),
            vec![7; 32],
            vec![1; 32],
            Some(vec![9; 16]),
        )
        .unwrap()
}

fn hooks(engine: &FfiEngine, f: impl FnOnce(&mut Hooks)) {
    engine.with_hooks(f);
}

fn live_streams(engine: &FfiEngine) -> usize {
    engine.registry().live_streams().unwrap()
}

// ---------------------------------------------------------------- maps

#[test]
fn control_map_every_error_code_round_trips_with_its_number() {
    for code in ErrorCode::ALL {
        let ffi = map::code(code);
        assert_eq!(map::core_code(ffi), code, "{code:?}");
        assert_eq!(
            usize::try_from(map::number(code)).unwrap(),
            error_number(code)
        );
    }
    assert_eq!(map::number(ErrorCode::InternalError), 18);
    assert_eq!(map::number(ErrorCode::ConfigInvalid), 19);
}

#[test]
fn control_map_outcomes() {
    // `FallbackReason` and `NavigationResult` have no public constructor:
    // the integration suites check `Fallback` and `Result` through the core.
    use rivqen_core::action::Outcome;
    let cases = [
        (Outcome::FirstLoad, FfiOutcome::FirstLoad),
        (
            Outcome::CacheHitNotModified,
            FfiOutcome::CacheHitNotModified,
        ),
        (Outcome::DataUpdated, FfiOutcome::DataUpdated),
        (Outcome::TemplateChanged, FfiOutcome::TemplateChanged),
        (Outcome::ServedStale, FfiOutcome::ServedStale),
    ];
    for (core, ffi) in cases {
        assert_eq!(map::outcome(core), ffi);
    }
}

#[test]
fn control_map_simple_events_reach_the_core_event() {
    let head = FfiResponseHead {
        request: 4,
        status: 203,
        fields: vec![FfiField {
            name: "set-cookie".to_owned(),
            value: "PLANTED".to_owned(),
        }],
        final_url: URL.to_owned(),
        redirected: true,
        fields_visible: true,
        credentials: FfiCredentials::Absent,
    };
    let cases = [
        (FfiEvent::WebViewReady, Some("WebViewReady")),
        (
            FfiEvent::HttpResponseHead { head },
            Some(
                "HttpResponseHead(ResponseMeta { request: RequestId(4), status: 203, fields: 1, final_url_len: 47, redirected: true, fields_visible: true, credentials: Absent })",
            ),
        ),
        (FfiEvent::BridgeReady, Some("BridgeReady")),
        (FfiEvent::PageRendered, Some("PageRendered")),
        (FfiEvent::NavigationCancelled, Some("NavigationCancelled")),
        (FfiEvent::PartitionChanged, Some("PartitionChanged")),
        (
            FfiEvent::MemoryPressure {
                level: FfiPressureLevel::Critical,
            },
            Some("MemoryPressure(Critical)"),
        ),
        (
            FfiEvent::MemoryPressure {
                level: FfiPressureLevel::Moderate,
            },
            Some("MemoryPressure(Moderate)"),
        ),
        (FfiEvent::Tick { deadline_ms: 7 }, Some("Tick(Instant(7))")),
        (FfiEvent::CacheLookupDone { token: 1 }, None),
        (FfiEvent::HttpBodyAvailable { request: 1 }, None),
        (FfiEvent::HttpCompleted { request: 1 }, None),
        (
            FfiEvent::HttpFailed {
                request: 1,
                kind: FfiHttpFailureKind::Tls,
            },
            None,
        ),
        #[cfg(feature = "legacy")]
        (
            FfiEvent::Intercept { intercept: 9 },
            Some("Intercept(InterceptId(9))"),
        ),
        #[cfg(feature = "legacy")]
        (FfiEvent::PageMessageRequest, Some("PageMessageRequest")),
        #[cfg(not(feature = "legacy"))]
        (FfiEvent::Intercept { intercept: 9 }, None),
        #[cfg(not(feature = "legacy"))]
        (FfiEvent::PageMessageRequest, None),
    ];
    for (event, want) in cases {
        let what = format!("{event:?}");
        let got = map::simple_event(event).map(|e| format!("{e:?}"));
        assert_eq!(got.as_deref(), want, "{what}");
    }
    for (kind, text) in [
        (FfiHttpFailureKind::Refused, "Refused"),
        (FfiHttpFailureKind::Connection, "Connection"),
        (FfiHttpFailureKind::Tls, "Tls"),
        (FfiHttpFailureKind::Read, "Read"),
    ] {
        assert_eq!(
            format!("{:?}", map::failure(3, kind)),
            format!("HttpFailure {{ request: RequestId(3), kind: {text} }}")
        );
    }
    assert_eq!(
        map::pressure(FfiPressureLevel::Critical),
        PressureLevel::Critical
    );
    for (credentials, text) in [
        (FfiCredentials::Present, "Present"),
        (FfiCredentials::Unknown, "Unknown"),
    ] {
        let head = FfiResponseHead {
            request: 0,
            status: 200,
            fields: Vec::new(),
            final_url: String::new(),
            redirected: false,
            fields_visible: false,
            credentials,
        };
        assert_eq!(format!("{:?}", map::response_head(head).credentials), text);
    }
}

#[test]
fn control_map_config_round_trips_the_core_defaults() {
    let ffi = ffi_default_engine_config();
    let core = map::config(ffi.clone()).unwrap();
    let default = EngineConfig::default();
    assert_eq!(core.limits, default.limits);
    assert_eq!(map::limits(&core.limits), ffi.limits);
    assert_eq!(map::core_limits(&ffi.limits), default.limits);
    let mut want = default.protocols;
    want.build = Some(rivqen_core::session::Build::Release);
    assert_eq!(core.protocols, want);
    assert!(!ffi.debug_build);
    assert_eq!(ffi.legacy_origins.len(), 0);
}

#[test]
fn control_map_config_carries_every_protocol_setting() {
    let mut ffi = ffi_default_engine_config();
    ffi.rqp_allowlist = vec![ORIGIN.to_owned()];
    ffi.debug_build = true;
    ffi.allow_http = true;
    ffi.public_enabled = true;
    ffi.public_origins = vec!["https://a.example".to_owned()];
    ffi.authenticated_cache = true;
    ffi.limits.max_active_sessions = 3;
    let core = map::config(ffi).unwrap();
    let p = &core.protocols;
    assert_eq!(p.rqp_allowlist, [ORIGIN]);
    assert_eq!(p.build, Some(rivqen_core::session::Build::Debug));
    assert!(p.allow_http && p.public_enabled && p.authenticated_cache);
    assert_eq!(p.public_origins, ["https://a.example"]);
    assert_eq!(core.limits.max_active_sessions, 3);
}

#[cfg(feature = "legacy")]
#[test]
fn control_map_config_carries_the_legacy_settings() {
    use rivqen_core::session::Presentation;
    let mut ffi = ffi_default_engine_config();
    assert_eq!(ffi.legacy_presentation, FfiPresentation::Quick);
    assert!(ffi.legacy_accept_diff);
    assert!(!ffi.legacy_support_local_server);
    let defaults = rivqen_core::session::LegacyOptions::default();
    assert_eq!(ffi.legacy_unavailable_time_ms, defaults.unavailable_time_ms);
    ffi.legacy_origins = vec![ORIGIN.to_owned()];
    ffi.legacy_presentation = FfiPresentation::Standard;
    ffi.legacy_accept_diff = false;
    ffi.legacy_unavailable_time_ms = 5;
    ffi.legacy_support_local_server = true;
    let core = map::config(ffi).unwrap();
    let p = &core.protocols;
    assert_eq!(p.legacy_origins, [ORIGIN]);
    assert_eq!(p.legacy.presentation, Presentation::Standard);
    assert!(!p.legacy.accept_diff);
    assert_eq!(p.legacy.unavailable_time_ms, 5);
    assert!(p.legacy.support_local_server);
}

#[cfg(not(feature = "legacy"))]
#[test]
fn control_map_config_without_legacy_refuses_legacy_origins() {
    let mut ffi = ffi_default_engine_config();
    assert_eq!(ffi.legacy_presentation, FfiPresentation::Quick);
    assert!(ffi.legacy_accept_diff);
    assert_eq!(ffi.legacy_unavailable_time_ms, 6 * 60 * 60 * 1000);
    assert!(!ffi.legacy_support_local_server);
    ffi.legacy_origins = vec![ORIGIN.to_owned()];
    assert_eq!(
        map::config(ffi).unwrap_err(),
        "legacy_origins needs a build with the feature legacy"
    );
}

#[test]
fn control_map_fail_closed_actions() {
    assert_eq!(
        format!(
            "{:?}",
            map::fail_closed(URL.to_owned(), FfiErrorCode::InternalError)
        ),
        "[LoadNormally { url_len: 47 }, Result { outcome: Fallback { code: Some(InternalError) }, error: Some(InternalError), legacy: None }, SessionClosed]"
    );
}

#[test]
fn control_map_limits_and_abi_version() {
    assert_eq!(limits::registry_capacity(0), 4);
    assert_eq!(limits::registry_capacity(1), 4);
    assert_eq!(limits::registry_capacity(2), 8);
    assert_eq!(limits::registry_capacity(16), 64);
    assert_eq!(limits::registry_capacity(17), 64);
    assert_eq!(limits::registry_capacity(u32::MAX), 64);
    assert_eq!(RQ_ABI_VERSION_BASE, 1);
    assert_eq!(RQ_ABI_LEGACY_BIT, 0x8000_0000);
    assert_eq!(ffi_abi_version(), RQ_ABI_VERSION);
    assert_eq!(
        RQ_ABI_VERSION & RQ_ABI_LEGACY_BIT != 0,
        cfg!(feature = "legacy")
    );
    assert_eq!(RQ_ABI_VERSION & !RQ_ABI_LEGACY_BIT, RQ_ABI_VERSION_BASE);
    let sizes = limits::Sizes::of(&rivqen_model::limits::ResourceLimits::default()).unwrap();
    assert_eq!(sizes.input.prefix_buffer_bytes, 512 * 1024);
    assert_eq!(sizes.input.max_chunk_bytes, 64 * 1024);
    assert_eq!(sizes.intercept.prefix_buffer_bytes, 5 * 1024 * 1024);
    assert_eq!(sizes.intercept.max_chunk_bytes, 64 * 1024);
}

// ---------------------------------------------------- unknown variants

fn odd_action() -> Action {
    Action::ShowCachedDocument(DocumentRef::new(
        CacheKey::new(Partition::Public, Hash::from_bytes([3; 32])),
        EntryVersion(1),
    ))
}

#[test]
fn control_unknown_variant_at_open_ends_the_session_fail_closed() {
    let engine = engine();
    hooks(&engine, |h| h.inject = vec![odd_action()]);
    let out = open(&engine);
    assert_eq!(
        out.actions,
        map::fail_closed(URL.to_owned(), FfiErrorCode::InternalError)
    );
    // The input stream of the request that the same call made rolled back.
    assert_eq!(live_streams(&engine), 0);
    let log = engine.take_log(64).unwrap();
    assert_eq!(log.records.len(), 1);
    let record = &log.records[0];
    assert_eq!(record.kind, FfiLogKind::MapDefect);
    assert_eq!(record.code, Some(FfiErrorCode::InternalError));
    assert_eq!(record.op, "open");
    assert_eq!(record.session, out.session);
    assert_eq!(record.origin.as_deref(), Some(ORIGIN));
    // The core session ended: later events give nothing.
    for event in [
        FfiEvent::WebViewReady,
        FfiEvent::Tick {
            deadline_ms: 99_999,
        },
        FfiEvent::HttpCompleted { request: 0 },
    ] {
        assert_eq!(engine.handle(now(1), out.session, event).unwrap(), []);
    }
    assert_eq!(engine.cancel(now(2), out.session).unwrap(), []);
    assert_eq!(engine.session_count(), 0);
}

#[test]
fn control_unknown_variant_in_a_later_call_keeps_the_streams_of_earlier_calls_out() {
    let engine = engine();
    let out = open(&engine);
    assert_eq!(live_streams(&engine), 1, "{out:?}");
    hooks(&engine, |h| {
        h.inject = vec![Action::InvalidateCache(CacheKey::new(
            Partition::Public,
            Hash::from_bytes([3; 32]),
        ))];
    });
    let actions = engine
        .handle(now(1), out.session, FfiEvent::Tick { deadline_ms: 1 })
        .unwrap();
    assert_eq!(
        actions,
        map::fail_closed(URL.to_owned(), FfiErrorCode::InternalError)
    );
    // The fail-closed end also ends the input stream of the earlier call.
    assert_eq!(live_streams(&engine), 0);
    assert_eq!(engine.tokens().len(), 0);
}

#[test]
fn control_defect_in_a_later_call_frees_the_waiting_lookup_of_an_earlier_call() {
    let tokens = Arc::new(crate::store::TokenTable::default());
    let engine = FfiEngine::with_tokens_for_test(config(), Arc::clone(&tokens)).unwrap();
    let out = open(&engine);
    assert!(
        out.actions
            .iter()
            .any(|a| matches!(a, FfiAction::CacheLookup { .. })),
        "{out:?}"
    );
    assert_eq!(tokens.len(), 1);
    hooks(&engine, |h| h.inject = vec![odd_action()]);
    let actions = engine
        .handle(now(1), out.session, FfiEvent::WebViewReady)
        .unwrap();
    assert_eq!(
        actions,
        map::fail_closed(URL.to_owned(), FfiErrorCode::InternalError)
    );
    // The fail-closed end discards the token of the earlier call too.
    assert_eq!(tokens.len(), 0);
}

// ------------------------------------------------ one terminal event

/// The id and the input stream of the one request in `actions`.
fn request_of(actions: &[FfiAction]) -> (u64, crate::handle::Handle) {
    actions
        .iter()
        .find_map(|a| match a {
            FfiAction::SendHttpRequest {
                request,
                body_stream,
                ..
            } => Some((*request, crate::handle::Handle::from_raw(*body_stream))),
            _ => None,
        })
        .unwrap()
}

#[test]
fn control_dl274_the_terminal_event_after_a_failed_drain_does_not_reach_the_core() {
    for event in [
        FfiEvent::HttpCompleted { request: 0 },
        FfiEvent::HttpFailed {
            request: 0,
            kind: FfiHttpFailureKind::Read,
        },
    ] {
        let engine = engine();
        let out = open(&engine);
        let (request, stream) = request_of(&out.actions);
        assert_eq!(request, 0);
        // The input stream is gone before the drain: the drain cannot read
        // the advertised bytes and gives the core `HttpFailed`.
        engine
            .registry()
            .with_table(|table| table.remove(stream))
            .unwrap()
            .unwrap();
        let failed = engine
            .handle(now(1), out.session, FfiEvent::HttpBodyAvailable { request })
            .unwrap();
        assert!(
            failed.iter().any(|a| matches!(
                a,
                FfiAction::Result {
                    error: Some(FfiErrorCode::TransportDisconnected),
                    ..
                }
            )),
            "{failed:?}"
        );
        // The terminal event of the SDK for the same request stays in the
        // FFI: the core gets one terminal event for the request.
        assert_eq!(
            engine.handle(now(2), out.session, event.clone()).unwrap(),
            []
        );
        assert_eq!(engine.with_hooks(|h| h.terminals.clone()), [request]);
    }
}

#[test]
fn control_dl274_each_request_gives_the_core_its_own_terminal_event() {
    let engine = engine();
    let out = open(&engine);
    let (request, _) = request_of(&out.actions);
    drop(
        engine
            .handle(now(1), out.session, FfiEvent::HttpCompleted { request })
            .unwrap(),
    );
    // A second terminal event of the SDK reaches the core, which ignores
    // it (the FFI did not end this request itself).
    drop(
        engine
            .handle(now(2), out.session, FfiEvent::HttpCompleted { request })
            .unwrap(),
    );
    assert_eq!(
        engine.with_hooks(|h| h.terminals.clone()),
        [request, request]
    );
}

// ------------------------------------------- legacy intercept answers

#[cfg(feature = "legacy")]
fn head(intercept: u64) -> Action {
    Action::Intercept(rivqen_core::action::InterceptAnswer::Head {
        intercept: rivqen_core::event::InterceptId(intercept),
        status: 200,
        fields: Vec::new(),
    })
}

#[cfg(feature = "legacy")]
fn end(intercept: u64) -> Action {
    Action::Intercept(rivqen_core::action::InterceptAnswer::End {
        intercept: rivqen_core::event::InterceptId(intercept),
        complete: true,
    })
}

#[cfg(feature = "legacy")]
fn stream_of(actions: &[FfiAction]) -> crate::handle::Handle {
    actions
        .iter()
        .find_map(|a| match a {
            FfiAction::InterceptHead { stream, .. } => {
                Some(crate::handle::Handle::from_raw(*stream))
            }
            _ => None,
        })
        .unwrap()
}

#[test]
#[cfg(feature = "legacy")]
fn control_output_bound_counts_only_the_streams_that_the_reader_keeps() {
    let engine = engine();
    let out = open(&engine);
    // More answers than the bound, each closed by the reader before the
    // next one: the bound never refuses.
    for intercept in 0..u64::try_from(limits::OUTPUT_STREAMS).unwrap() + 2 {
        hooks(&engine, |h| {
            h.inject = vec![head(intercept), end(intercept)];
        });
        let actions = engine
            .handle(now(1), out.session, FfiEvent::WebViewReady)
            .unwrap();
        let stream = stream_of(&actions);
        engine
            .registry()
            .with_table(|table| table.remove(stream))
            .unwrap()
            .unwrap();
    }
    assert_eq!(engine.take_log(64).unwrap().records, []);
}

/// The URL that the manifest of `FX-RQ-C05-TYPE-UPPERCASE` binds.
const PAGE_URL: &str = "https://shop.example.com/catalog";

/// An RQP first visit of `PAGE_URL` with no store: the session and the
/// `LoadDocument` stream of the full page.
fn rqp_document(engine: &FfiEngine) -> (FfiSession, crate::handle::Handle) {
    const PAGE: &[u8] =
        include_bytes!("../../../../fixtures/rqp/protocol/FX-RQ-C05-TYPE-UPPERCASE/response.body");
    let field = |name: &str, value: &str| FfiField {
        name: name.to_owned(),
        value: value.to_owned(),
    };
    let out = engine
        .open(
            now(0),
            request(PAGE_URL),
            vec![7; 32],
            vec![1; 32],
            Some(vec![9; 16]),
        )
        .unwrap();
    let (request, input) = request_of(&out.actions);
    let head = FfiResponseHead {
        request,
        status: 200,
        fields: vec![
            field("content-type", "text/html; charset=utf-8"),
            field("rq-version", "1"),
            field("etag", "\"r1.RdZd06nCaPfKHlfMbqXINPA1sGSJ58jvWVRWF94FDz8\""),
            field("cache-control", "no-cache"),
        ],
        final_url: PAGE_URL.to_owned(),
        redirected: false,
        fields_visible: true,
        credentials: FfiCredentials::Absent,
    };
    drop(
        engine
            .handle(now(1), out.session, FfiEvent::HttpResponseHead { head })
            .unwrap(),
    );
    let written = engine
        .registry()
        .with_stream(input, |s| s.write(PAGE))
        .unwrap();
    assert_eq!(written, PAGE.len());
    let end = engine
        .handle(now(2), out.session, FfiEvent::HttpCompleted { request })
        .unwrap();
    let stream = end
        .iter()
        .find_map(|a| match a {
            FfiAction::LoadDocument { stream, .. } => {
                Some(crate::handle::Handle::from_raw(*stream))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{end:?}"));
    (out.session, stream)
}

/// The reader closes `stream`.
fn reader_closes(engine: &FfiEngine, stream: crate::handle::Handle) {
    engine
        .registry()
        .with_table(|table| table.remove(stream))
        .unwrap()
        .unwrap();
}

#[test]
fn control_dl277_cancel_keeps_only_the_outputs_that_the_reader_keeps() {
    let engine = engine();
    let (a, first) = rqp_document(&engine);
    let (b, second) = rqp_document(&engine);
    drop(engine.cancel(now(3), a).unwrap());
    drop(engine.cancel(now(3), b).unwrap());
    assert_eq!(engine.cancelled_for_test(), 2);
    // The reader closes the first page: the next cancel drops it from the
    // list.
    reader_closes(&engine, first);
    let (c, third) = rqp_document(&engine);
    drop(engine.cancel(now(3), c).unwrap());
    assert_eq!(engine.cancelled_for_test(), 2);
    // A page that the reader closed before the cancel never enters it.
    let (d, fourth) = rqp_document(&engine);
    reader_closes(&engine, fourth);
    drop(engine.cancel(now(3), d).unwrap());
    assert_eq!(engine.cancelled_for_test(), 2);
    assert_eq!(live_streams(&engine), 2);
    reader_closes(&engine, second);
    reader_closes(&engine, third);
    assert_eq!(live_streams(&engine), 0);
}

#[test]
#[cfg(feature = "legacy")]
fn control_defect_fails_the_open_answer_of_an_earlier_call_and_shutdown_ends_it() {
    let engine = engine();
    let out = open(&engine);
    hooks(&engine, |h| h.inject = vec![head(4)]);
    let answer = engine
        .handle(now(1), out.session, FfiEvent::WebViewReady)
        .unwrap();
    let stream = stream_of(&answer);
    hooks(&engine, |h| h.inject = vec![odd_action()]);
    let actions = engine
        .handle(now(2), out.session, FfiEvent::WebViewReady)
        .unwrap();
    assert_eq!(
        actions,
        map::fail_closed(URL.to_owned(), FfiErrorCode::InternalError)
    );
    // The open answer of the earlier call fails; the reader still owns it.
    assert_eq!(
        engine.registry().with_stream(stream, |s| s.state()),
        Ok(rivqen_stream::StreamState::Failed(
            ErrorCode::TransportDisconnected
        ))
    );
    assert_eq!(live_streams(&engine), 1);
    // The entry still knows the stream: `shutdown` ends it.
    engine.shutdown().unwrap();
    assert_eq!(live_streams(&engine), 0);
}

// ---------------------------------------------------------- panics

const METHODS: [&str; 10] = [
    "open",
    "handle",
    "handle_cookie",
    "cancel",
    "reload",
    "on_partition_changed",
    "on_memory_pressure",
    "shutdown",
    "stream_channel",
    "take_log",
];

/// Calls the method `op` with valid arguments; `Err` only from the method.
fn call(engine: &FfiEngine, op: &str, session: FfiSession) -> Result<(), FfiEngineError> {
    match op {
        "open" => engine
            .open(now(1), request(URL), vec![7; 32], vec![1; 32], None)
            .map(drop),
        "handle" => engine
            .handle(now(1), session, FfiEvent::WebViewReady)
            .map(drop),
        "handle_cookie" => engine.handle_cookie(now(1), session, None).map(drop),
        "cancel" => engine.cancel(now(1), session).map(drop),
        "reload" => engine.reload(now(1), session, None, true).map(drop),
        "on_partition_changed" => engine.on_partition_changed(now(1), vec![7; 32]).map(drop),
        "on_memory_pressure" => engine
            .on_memory_pressure(now(1), FfiPressureLevel::Critical)
            .map(drop),
        "shutdown" => engine.shutdown(),
        "stream_channel" => engine.stream_channel().map(drop),
        "take_log" => engine.take_log(1).map(drop),
        other => panic!("{other}"),
    }
}

fn failed(op: &str) -> FfiEngineError {
    FfiEngineError::EngineFailed {
        code: FfiErrorCode::InternalError,
        number: 18,
        op: op.to_owned(),
    }
}

#[test]
fn ffi_lifecycle_panic_in_each_method_closes_the_engine() {
    // `take_log` takes no `call` guard: it works after a panic (below).
    for op in METHODS.iter().filter(|op| **op != "take_log") {
        let engine = engine();
        let session = open(&engine).session;
        hooks(&engine, |h| h.panic_in = Some(op));
        assert_eq!(call(&engine, op, session), Err(failed(op)), "{op}");
        assert!(engine.registry().is_broken(), "{op}");
        assert_eq!(engine.session_count(), 0, "{op}");
        // Every later call fails, with its own name.
        for later in METHODS.iter().filter(|m| **m != "take_log") {
            assert_eq!(
                call(&engine, later, session),
                Err(failed(later)),
                "{op} then {later}"
            );
        }
        let log = engine.take_log(64).unwrap();
        assert_eq!(log.records.len(), 1, "{op}");
        let record = &log.records[0];
        assert_eq!(record.kind, FfiLogKind::Panic);
        assert_eq!(record.code, Some(FfiErrorCode::InternalError));
        assert_eq!(record.op, *op);
        assert_eq!(
            record.session,
            FfiSession {
                id: 0,
                generation: 0
            }
        );
        assert_eq!(record.origin, None);
    }
}

#[test]
fn ffi_lifecycle_panic_in_the_byte_channel_closes_the_engine() {
    let engine = engine();
    let session = open(&engine).session;
    // The guard of a C export sets the shared flag (`abi::c::guard`).
    engine.registry().mark_broken();
    assert_eq!(
        engine.handle(now(1), session, FfiEvent::WebViewReady),
        Err(failed("handle"))
    );
    assert_eq!(engine.session_count(), 0);
    assert_eq!(
        engine.stream_channel().err(),
        Some(failed("stream_channel"))
    );
    let log = engine.take_log(64).unwrap();
    assert_eq!(log.records.len(), 1);
    assert_eq!(log.records[0].kind, FfiLogKind::Panic);
    assert_eq!(log.records[0].op, "byte_channel");
}

#[test]
#[cfg_attr(miri, ignore = "leaks the second panic payload by design")]
fn ffi_lifecycle_panic_payload_with_a_panicking_drop_is_contained() {
    struct BadDrop;
    impl Drop for BadDrop {
        fn drop(&mut self) {
            panic!("payload drop");
        }
    }
    let engine = engine();
    let result = engine.panic_in_call("open", || std::panic::panic_any(BadDrop));
    assert_eq!(result, Err(failed("open")));
    assert!(engine.registry().is_broken());
}

#[test]
fn ffi_lifecycle_panic_of_a_poisoned_lock_closes_the_engine() {
    let engine = engine();
    let session = open(&engine).session;
    let clone = Arc::clone(&engine);
    let joined = std::thread::spawn(move || {
        clone.with_hooks(|_| panic!("poison the lock"));
    })
    .join();
    assert!(joined.is_err());
    assert_eq!(
        engine.cancel(now(1), session),
        Err(failed("cancel")),
        "a poisoned lock is a broken engine"
    );
    assert!(engine.take_log(64).is_ok());
}

// ------------------------------------------------------- text forms

#[test]
fn control_debug_and_display_texts_are_exact_and_redacted() {
    let field = FfiField {
        name: "cookie".to_owned(),
        value: "sid=PLANTED".to_owned(),
    };
    let cases: Vec<(String, String, &str)> = vec![
        (
            format!("{:?}", now(3)),
            String::new(),
            "FfiNow { mono_ms: 3, wall_s: 1800000000 }",
        ),
        (
            format!(
                "{:?}",
                FfiSession {
                    id: 2,
                    generation: 1
                }
            ),
            String::new(),
            "FfiSession { id: 2, generation: 1 }",
        ),
        (
            format!("{field:?}"),
            format!("{field}"),
            "FfiField { name_len: 6, value_len: 11 }",
        ),
        (
            format!("{:?}", request(URL)),
            format!("{}", request(URL)),
            "FfiOpenRequest { url_len: 47, anonymous: false, network_valid: true, platform_fields: 0 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::StoreCookies {
                    cookies: vec!["sid=PLANTED".to_owned()]
                }
            ),
            format!(
                "{}",
                FfiAction::StoreCookies {
                    cookies: vec!["sid=PLANTED".to_owned()]
                }
            ),
            "StoreCookies { count: 1 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::PageMessage {
                    text: "{\"PLANTED\":1}".to_owned()
                }
            ),
            String::new(),
            "PageMessage { len: 13 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::LoadNormally {
                    url: URL.to_owned()
                }
            ),
            String::new(),
            "LoadNormally { url_len: 47 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::SendHttpRequest {
                    request: 1,
                    fields: vec![field.clone()],
                    fallback: true,
                    body_stream: 5
                }
            ),
            String::new(),
            "SendHttpRequest { request: 1, fields: 1, fallback: true, body_stream: 5 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::LoadDocument {
                    status: 200,
                    fields: vec![field.clone()],
                    stream: 6,
                    len: 7
                }
            ),
            String::new(),
            "LoadDocument { status: 200, fields: 1, stream: 6, len: 7 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::InterceptHead {
                    intercept: 9,
                    status: 200,
                    fields: vec![field.clone()],
                    stream: 8
                }
            ),
            String::new(),
            "InterceptHead { intercept: 9, status: 200, fields: 1, stream: 8 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::InterceptEnd {
                    intercept: 9,
                    complete: false
                }
            ),
            String::new(),
            "InterceptEnd { intercept: 9, complete: false }",
        ),
        (
            format!("{:?}", FfiAction::InterceptNull { intercept: 9 }),
            String::new(),
            "InterceptNull { intercept: 9 }",
        ),
        (
            format!("{:?}", FfiAction::CacheLookup { token: 3 }),
            String::new(),
            "CacheLookup { token: 3 }",
        ),
        (
            format!("{:?}", FfiAction::CommitCache { token: 4 }),
            String::new(),
            "CommitCache { token: 4 }",
        ),
        (
            format!(
                "{:?}",
                FfiAction::EmitMetric {
                    code: FfiErrorCode::PatchInvalid
                }
            ),
            String::new(),
            "EmitMetric { code: PatchInvalid }",
        ),
        (
            format!("{:?}", FfiAction::ScheduleTimer { deadline_ms: 15 }),
            String::new(),
            "ScheduleTimer { deadline_ms: 15 }",
        ),
        (
            format!("{:?}", FfiAction::SessionClosed),
            String::new(),
            "SessionClosed",
        ),
        (
            format!("{:?}", FfiAction::ReadCookie),
            String::new(),
            "ReadCookie",
        ),
        (
            format!(
                "{:?}",
                FfiSessionActions {
                    session: FfiSession {
                        id: 1,
                        generation: 0
                    },
                    actions: vec![FfiAction::LoadNormally {
                        url: URL.to_owned()
                    }]
                }
            ),
            format!(
                "{}",
                FfiSessionActions {
                    session: FfiSession {
                        id: 1,
                        generation: 0
                    },
                    actions: vec![FfiAction::LoadNormally {
                        url: URL.to_owned()
                    }]
                }
            ),
            "FfiSessionActions { session: FfiSession { id: 1, generation: 0 }, actions: [LoadNormally { url_len: 47 }] }",
        ),
        (
            format!(
                "{:?}",
                FfiEvent::HttpResponseHead {
                    head: FfiResponseHead {
                        request: 1,
                        status: 200,
                        fields: vec![field.clone()],
                        final_url: URL.to_owned(),
                        redirected: false,
                        fields_visible: true,
                        credentials: FfiCredentials::Unknown
                    }
                }
            ),
            format!(
                "{}",
                FfiEvent::HttpFailed {
                    request: 2,
                    kind: FfiHttpFailureKind::Read
                }
            ),
            "HttpResponseHead { head: FfiResponseHead { request: 1, status: 200, fields: 1, final_url_len: 47, redirected: false, fields_visible: true, credentials: Unknown } }",
        ),
        (
            format!("{:?}", FfiEvent::CacheLookupDone { token: 2 }),
            String::new(),
            "CacheLookupDone { token: 2 }",
        ),
        (
            format!(
                "{:?}",
                FfiLogRecord {
                    kind: FfiLogKind::BadNonce,
                    code: None,
                    op: "open".to_owned(),
                    session: FfiSession {
                        id: 1,
                        generation: 0
                    },
                    request: Some(2),
                    origin: Some(ORIGIN.to_owned())
                }
            ),
            String::new(),
            "FfiLogRecord { kind: BadNonce, code: None, op: \"open\", session: FfiSession { id: 1, generation: 0 }, request: Some(2), origin: Some(\"https://shop.example.com\") }",
        ),
        (
            format!(
                "{:?}",
                FfiLogBatch {
                    records: Vec::new(),
                    dropped: 3
                }
            ),
            format!(
                "{}",
                FfiLogBatch {
                    records: Vec::new(),
                    dropped: 3
                }
            ),
            "FfiLogBatch { records: [], dropped: 3 }",
        ),
        (
            format!("{:?}", failed("open")),
            format!("{}", failed("open")),
            "EngineFailed { code: InternalError, number: 18, op: \"open\" }",
        ),
        (
            format!(
                "{:?}",
                FfiEngineError::InvalidArgument {
                    number: 19,
                    op: "x".to_owned()
                }
            ),
            format!(
                "{}",
                FfiEngineError::InvalidArgument {
                    number: 19,
                    op: "x".to_owned()
                }
            ),
            "InvalidArgument { number: 19, op: \"x\" }",
        ),
        (
            format!("{:?}", FfiPresentation::Standard),
            String::new(),
            "Standard",
        ),
        (
            format!("{:?}", FfiOutcome::Fallback { code: None }),
            String::new(),
            "Fallback { code: None }",
        ),
        (
            format!(
                "{:?}",
                FfiLegacyCodes {
                    src: -1,
                    final_code: 2000
                }
            ),
            String::new(),
            "FfiLegacyCodes { src: -1, final_code: 2000 }",
        ),
    ];
    for (debug, display, want) in cases {
        assert_eq!(debug, want);
        assert!(!debug.contains("PLANTED"), "{debug}");
        if !display.is_empty() {
            let want_display = match want {
                w if w.starts_with("EngineFailed") => "engine error 18 in open",
                w if w.starts_with("InvalidArgument") => "engine error 19 in x",
                w if w.starts_with("HttpResponseHead") => "HttpFailed { request: 2, kind: Read }",
                w => w,
            };
            assert_eq!(display, want_display, "{want}");
        }
    }
}

#[test]
fn control_debug_of_the_config_writes_counts_only() {
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec!["https://PLANTED.example".to_owned()];
    config.public_origins = vec!["https://PLANTED.example".to_owned(); 2];
    let limits = format!("{:?}", config.limits);
    assert_eq!(
        limits,
        "FfiLimits { max_document_bytes: 5242880, max_compressed_ratio: 50, prefix_buffer_bytes: 524288, max_chunk_bytes: 65536, max_blocks: 256, max_block_key_bytes_legacy: 128, max_block_key_bytes_rqp: 64, max_block_bytes: 1048576, max_manifest_bytes: 65536, max_open_elements: 256, max_patch_bytes: 262144, max_json_depth: 16, max_header_bytes: 16384, max_headers_total_bytes: 65536, max_active_sessions: 8, max_concurrent_prefetch: 2, timeout_connect_ms: 5000, timeout_first_byte_ms: 10000, timeout_total_ms: 30000, memory_l1_bytes: 8388608, disk_l2_bytes: 67108864 }"
    );
    let want = format!(
        "FfiEngineConfig {{ limits: {limits}, rqp_allowlist: 1, debug_build: false, allow_http: false, public_enabled: false, public_origins: 2, authenticated_cache: false, legacy_origins: 0, legacy_presentation: Quick, legacy_accept_diff: true, legacy_unavailable_time_ms: 21600000, legacy_support_local_server: false }}"
    );
    assert_eq!(format!("{config:?}"), want);
    assert_eq!(format!("{config}"), want);
}

#[test]
fn control_debug_of_the_engine_writes_flags_and_counts() {
    let engine = engine();
    drop(open(&engine));
    assert_eq!(
        format!("{engine:?}"),
        "FfiEngine { broken: false, has_store: false, sessions: Some(1), .. }"
    );
    engine.shutdown().unwrap();
    assert_eq!(
        format!("{engine:?}"),
        "FfiEngine { broken: false, has_store: false, sessions: None, .. }"
    );
    let lock = engine.state_for_test();
    assert_eq!(
        format!("{engine:?}"),
        "FfiEngine { broken: false, has_store: false, sessions: <busy>, .. }"
    );
    drop(lock);
}
