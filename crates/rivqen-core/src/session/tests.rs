// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Unit tests of the facade that need what the public API does not give:
//! the configuration of the inner RQP engine, a handle of another
//! generation, and the outcome maps of results that the RQP stub of the
//! contract never gives. The flows are integration tests
//! (`tests/core_session_*.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rivqen_model::limits::ResourceLimits;
use rivqen_session::common::Deadlines;
use rivqen_session::rqp::types::RqpOutcome;

use super::*;
use crate::action::{FallbackReason, Outcome};
use crate::config::EngineConfig;
use crate::event::LookupResult;

const PARTITION: PartitionId = PartitionId::from_bytes([3; 32]);

fn now() -> Now {
    Now {
        mono: rivqen_model::time::Instant(10),
        wall: rivqen_model::time::UnixTime(1_800_000_000),
    }
}

fn engine() -> Engine {
    Engine::new(EngineConfig::default()).unwrap()
}

#[test]
fn core_session_config_rqp_engine_gets_the_settings_and_the_limits() {
    let limits = ResourceLimits {
        max_document_bytes: 2 * 1024 * 1024,
        max_patch_bytes: 128 * 1024,
        max_active_sessions: 3,
        timeout_connect_ms: 2_000,
        timeout_first_byte_ms: 3_000,
        timeout_total_ms: 20_000,
        ..ResourceLimits::default()
    };
    let mut config = EngineConfig::new(limits);
    config.protocols.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
    config.protocols.build = Some(Build::Debug);
    config.protocols.allow_http = true;
    config.protocols.public_enabled = true;
    config.protocols.public_origins = vec!["https://cdn.example.com".to_owned()];
    config.protocols.authenticated_cache = true;
    let engine = Engine::new(config).unwrap();
    let rqp = engine.rqp.config();
    assert_eq!(rqp.navigation.allowlist, ["https://shop.example.com"]);
    assert_eq!(rqp.navigation.build, Build::Debug);
    assert!(rqp.navigation.allow_http);
    assert!(rqp.navigation.public_enabled);
    assert_eq!(rqp.navigation.public_origins, ["https://cdn.example.com"]);
    assert!(rqp.navigation.authenticated_cache);
    assert_eq!(rqp.navigation.limits.max_patch_bytes(), 128 * 1024);
    assert_eq!(
        rqp.navigation.limits.template().max_document_bytes(),
        2 * 1024 * 1024
    );
    assert_eq!(rqp.max_sessions, 3);
    assert_eq!(rqp.deadlines, Deadlines::from_limits(&limits));
    assert_eq!(
        rqp.deadlines,
        Deadlines {
            head_ms: 5_000,
            total_ms: 20_000,
            progress_ms: 3_000,
        }
    );
    // DL-253: the RQP engine buffers F up to the F limit of H-158, the
    // limit of O plus the largest manifest element.
    assert_eq!(
        rqp.navigation.limits.template().max_full_bytes(),
        2 * 1024 * 1024 + 65_593
    );
}

#[test]
fn core_session_config_no_build_is_a_release_build() {
    let engine = engine();
    assert_eq!(engine.rqp.config().navigation.build, Build::Release);
    assert!(!engine.rqp.config().navigation.allow_http);
}

/// A handle with a session in the table, without a session in the RQP
/// engine (the contract stub opens none).
fn engine_with_slot() -> (Engine, SessionHandle) {
    let mut engine = engine();
    let handle = SessionHandle::new(engine.sessions.allocate().unwrap(), FIRST_GENERATION);
    engine.sessions.keep(
        handle.id(),
        Slot::new(
            Kind::Rqp(SessionId(77)),
            "https://shop.example.com/".to_owned(),
        ),
    );
    (engine, handle)
}

#[test]
fn core_session_generation_other_generation_gives_no_action() {
    let (mut engine, handle) = engine_with_slot();
    let older = SessionHandle::new(handle.id(), handle.generation().wrapping_add(1));
    assert_eq!(engine.cancel(now(), older), Vec::<Action>::new());
    assert_eq!(
        engine.handle(now(), older, Event::NavigationCancelled),
        Vec::<Action>::new()
    );
    assert_eq!(engine.sessions.len(), 1, "the session stays");
    // The handle of the current generation reaches the session.
    assert_eq!(engine.cancel(now(), handle), vec![Action::SessionClosed]);
    assert_eq!(engine.sessions.len(), 0);
    assert_eq!(engine.cancel(now(), handle), Vec::<Action>::new());
}

#[test]
fn core_session_generation_engine_handle_names_no_session() {
    let (mut engine, _) = engine_with_slot();
    let none = SessionHandle::new(ENGINE_ID, FIRST_GENERATION);
    assert_eq!(engine.cancel(now(), none), Vec::<Action>::new());
    assert_eq!(engine.sessions.len(), 1);
}

#[test]
fn core_session_outcome_rqp_results_map_as_core_api_section_3() {
    let fallback = |code| Outcome::Fallback(FallbackReason { code });
    // DL-238 CR-3: `replaced` (a usable S at the opening lookup) decides
    // between `FirstLoad` and `TemplateChanged`; it counts only for
    // `Stored` with no error.
    let cases = [
        (RqpOutcome::Stored, None, false, Outcome::FirstLoad),
        (RqpOutcome::Stored, None, true, Outcome::TemplateChanged),
        (RqpOutcome::Patched, None, true, Outcome::DataUpdated),
        (RqpOutcome::Patched, None, false, Outcome::DataUpdated),
        (
            RqpOutcome::NotModified,
            None,
            true,
            Outcome::CacheHitNotModified,
        ),
        (
            RqpOutcome::NotModified,
            None,
            false,
            Outcome::CacheHitNotModified,
        ),
        (RqpOutcome::Normal, None, false, fallback(None)),
        (RqpOutcome::Normal, None, true, fallback(None)),
        (
            RqpOutcome::Rejected,
            Some(ErrorCode::ManifestInvalid),
            false,
            fallback(Some(ErrorCode::ManifestInvalid)),
        ),
        // A failure after a decision is a fallback with the code.
        (
            RqpOutcome::Stored,
            Some(ErrorCode::DocumentTooLarge),
            false,
            fallback(Some(ErrorCode::DocumentTooLarge)),
        ),
        (
            RqpOutcome::Stored,
            Some(ErrorCode::DocumentTooLarge),
            true,
            fallback(Some(ErrorCode::DocumentTooLarge)),
        ),
        (
            RqpOutcome::NotModified,
            Some(ErrorCode::AuthPartitionChanged),
            true,
            fallback(Some(ErrorCode::AuthPartitionChanged)),
        ),
    ];
    for (outcome, error, replaced, want) in cases {
        let got = rqp::result(outcome, error, replaced);
        assert_eq!(
            got.outcome, want,
            "{outcome:?} {error:?} replaced={replaced}"
        );
        assert_eq!(got.error, error);
        #[cfg(feature = "legacy")]
        assert_eq!(got.legacy, None);
    }
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_outcome_legacy_codes_map_by_the_source_code() {
    use crate::action::LegacyCodes;
    let fallback = Outcome::Fallback(FallbackReason { code: None });
    let cases = [
        (1000, 304, Outcome::FirstLoad),
        (1000, 1000, Outcome::FirstLoad),
        (2000, 2000, Outcome::TemplateChanged),
        (200, 304, Outcome::DataUpdated),
        (200, 200, Outcome::DataUpdated),
        (304, 304, Outcome::CacheHitNotModified),
        (-1, -1, fallback),
        (-1, 304, fallback),
    ];
    for (src, final_code, want) in cases {
        let got = legacy::result(src, final_code);
        assert_eq!(got.outcome, want, "{src} / {final_code}");
        assert_eq!(got.error, None);
        assert_eq!(got.legacy, Some(LegacyCodes { src, final_code }));
    }
}

#[test]
fn core_session_bounds_a_closed_rqp_session_keeps_no_handle() {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
    let mut engine = Engine::new(config).unwrap();
    let (handle, actions) = engine.open(
        now(),
        OpenRequest::new(
            "https://shop.example.com/".to_owned(),
            PARTITION,
            Secret::new([1; 32]),
        ),
    );
    assert!(matches!(actions.first(), Some(Action::CacheLookup(_))));
    assert_eq!(engine.sessions.len(), 1);
    let actions = engine.cancel(now(), handle);
    assert_eq!(actions.last(), Some(&Action::SessionClosed));
    assert_eq!(engine.sessions.len(), 0);
    assert_eq!(engine.cancel(now(), handle), Vec::new());
}

#[test]
fn core_session_handle_failure_kinds_keep_their_kind() {
    use crate::event::HttpFailureKind;
    use rivqen_session::common::TransportError;
    let cases = [
        (HttpFailureKind::Refused, TransportError::Refused),
        (HttpFailureKind::Connection, TransportError::Connection),
        (HttpFailureKind::Tls, TransportError::Tls),
        (HttpFailureKind::Read, TransportError::Read),
    ];
    for (kind, want) in cases {
        assert_eq!(rqp::transport(kind), want);
    }
}

#[test]
fn core_session_handle_request_ids_are_given_once_up_to_the_last() {
    let mut ids = RequestIds::new();
    assert_eq!(ids.allocate(), Some(RequestId::FIRST));
    assert_eq!(ids.allocate(), Some(RequestId::new(1)));
    ids.next = Some(RequestId::new(u64::MAX));
    assert_eq!(ids.allocate(), Some(RequestId::new(u64::MAX)));
    assert_eq!(ids.allocate(), None, "no id is given twice");
    assert_eq!(ids.allocate(), None);
}

fn rqp_engine() -> Engine {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
    Engine::new(config).unwrap()
}

fn open_request(url: &str) -> OpenRequest {
    OpenRequest::new(url.to_owned(), PARTITION, Secret::new([1; 32]))
}

/// The actions of a session that could get no request id: no request, one
/// normal load of `url`, a fallback result, the close (the timer of the
/// engine may stay; its tick gives no action).
fn assert_fails_closed(actions: &[Action], url: &str) {
    let kinds: Vec<_> = actions
        .iter()
        .filter(|a| !matches!(a, Action::ScheduleTimer(_)))
        .collect();
    let [
        Action::LoadNormally(load),
        Action::Result(result),
        Action::SessionClosed,
    ] = kinds.as_slice()
    else {
        panic!("{actions:?}");
    };
    assert_eq!(load.url, url);
    assert!(matches!(result.outcome, Outcome::Fallback(_)), "{result:?}");
}

#[test]
fn core_session_handle_request_ids_used_up_load_normally_and_close() {
    // DL-238 M-2: with no request id left, the session cannot get its
    // answers: a normal load, no request, the close.
    let mut engine = rqp_engine();
    let url = "https://shop.example.com/catalog";
    let (handle, _) = engine.open(now(), open_request(url));
    engine.sessions.requests.next = None;
    let actions = engine.handle(
        now(),
        handle,
        Event::CacheResult(LookupResult::new(None, Epoch(1), Epoch(1))),
    );
    assert_fails_closed(&actions, url);
    assert_eq!(engine.sessions.len(), 0, "the closed RQP session goes");
    assert_eq!(engine.cancel(now(), handle), Vec::new());
}

#[test]
fn core_session_handle_request_ids_full_map_of_a_handle_loads_normally() {
    let mut engine = rqp_engine();
    let url = "https://shop.example.com/catalog";
    let (handle, _) = engine.open(now(), open_request(url));
    let slot = engine.sessions.get_mut(handle).unwrap();
    for n in 0..MAX_REQUESTS_PER_SESSION {
        slot.requests.push((
            RequestId::new(u64::MAX - n as u64),
            ExchangeId(u64::MAX - n as u64),
        ));
    }
    let actions = engine.handle(
        now(),
        handle,
        Event::CacheResult(LookupResult::new(None, Epoch(1), Epoch(1))),
    );
    assert_fails_closed(&actions, url);
    // The id was not taken from the engine counter.
    assert_eq!(engine.sessions.requests.next, Some(RequestId::FIRST));
}

#[test]
fn core_session_bounds_ids_are_new_and_never_zero() {
    let mut sessions = Sessions::new();
    let first = sessions.allocate().unwrap();
    let second = sessions.allocate().unwrap();
    assert_ne!(first, ENGINE_ID);
    assert!(second > first);
    sessions.next_id = u64::MAX;
    assert_eq!(sessions.allocate(), None, "the last id is never given");
    assert_eq!(sessions.allocate(), None);
}

#[test]
fn core_session_bounds_open_over_the_handle_bound_loads_normally() {
    let mut config = EngineConfig::default();
    config.protocols.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
    let mut engine = Engine::new(config).unwrap();
    for _ in 0..MAX_HANDLES {
        let id = engine.sessions.allocate().unwrap();
        engine
            .sessions
            .keep(id, Slot::new(Kind::Rqp(SessionId(id)), String::new()));
    }
    let url = "https://shop.example.com/catalog".to_owned();
    let (_, actions) = engine.open(
        now(),
        OpenRequest::new(url.clone(), PARTITION, Secret::new([1; 32])),
    );
    assert_eq!(actions, vec![Action::LoadNormally(LoadUrl { url })]);
    assert_eq!(engine.sessions.len(), MAX_HANDLES);
}

/// An engine with an RQP origin and a legacy origin, and a table of
/// `max_handles` handles.
#[cfg(feature = "legacy")]
fn mixed_engine(max_handles: usize) -> Engine {
    let mut config = EngineConfig::default();
    config.protocols.legacy_origins = vec!["https://legacy.example.com".to_owned()];
    let mut engine = Engine::new(config).unwrap();
    engine.sessions.max_handles = max_handles;
    engine
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_bounds_closed_legacy_slots_are_freed_when_full() {
    // DL-238 CR-1: a full table first destroys the closed legacy sessions,
    // oldest first; the legacy engine frees their keys (CL-07).
    const OTHER: PartitionId = PartitionId::from_bytes([4; 32]);
    let first_url = "https://legacy.example.com/a";
    let mut engine = mixed_engine(2);
    let (stopped, actions) = engine.open(now(), open_request(first_url));
    assert!(matches!(actions.as_slice(), [Action::CacheLookup(_)]));
    let groups = engine.on_partition_changed(now(), PARTITION);
    assert_eq!(groups.len(), 2, "the revoke and the stopped session");
    assert!(engine.sessions.get_mut(stopped).unwrap().closed);
    let mut other = OpenRequest::new(
        "https://legacy.example.com/b".to_owned(),
        OTHER,
        Secret::new([1; 32]),
    );
    other.anonymous = true;
    let (open, actions) = engine.open(now(), other);
    assert!(matches!(actions.as_slice(), [Action::CacheLookup(_)]));
    assert_eq!(engine.sessions.len(), 2, "the table is full");

    // The key of the stopped session is taken until its destroy; the full
    // table destroys it, so the same key opens again.
    let (again, actions) = engine.open(now(), open_request(first_url));
    assert!(
        matches!(actions.as_slice(), [Action::CacheLookup(_)]),
        "{actions:?}"
    );
    assert_eq!(engine.sessions.len(), 2);
    assert!(engine.sessions.get_mut(stopped).is_none(), "the slot went");
    assert_eq!(engine.cancel(now(), stopped), Vec::new());
    assert!(engine.sessions.get_mut(open).is_some());
    assert!(engine.sessions.get_mut(again).is_some());

    // No closed slot remains: the open is refused.
    let url = "https://legacy.example.com/c";
    let (_, actions) = engine.open(now(), open_request(url));
    assert_eq!(
        actions,
        vec![Action::LoadNormally(LoadUrl {
            url: url.to_owned()
        })]
    );
    assert_eq!(engine.sessions.len(), 2);
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_bounds_closed_legacy_slots_are_freed_oldest_first() {
    let mut engine = mixed_engine(3);
    let [oldest, second, third] = ["a", "b", "c"].map(|path| {
        let url = format!("https://legacy.example.com/{path}");
        engine.open(now(), open_request(&url)).0
    });
    let stopped = engine.on_partition_changed(now(), PARTITION);
    assert_eq!(stopped.len(), 4, "the revoke and three stopped sessions");
    assert_eq!(engine.sessions.len(), 3);
    let (_, actions) = engine.open(now(), open_request("https://legacy.example.com/d"));
    assert!(matches!(actions.as_slice(), [Action::CacheLookup(_)]));
    assert!(engine.sessions.get_mut(oldest).is_none(), "the oldest goes");
    assert!(engine.sessions.get_mut(second).is_some());
    assert!(engine.sessions.get_mut(third).is_some());
    assert_eq!(engine.sessions.len(), 3, "only one slot is freed");
}

#[test]
fn core_session_handle_keeps_its_id_and_generation() {
    let handle = SessionHandle::new(5, 9);
    assert_eq!((handle.id(), handle.generation()), (5, 9));
    assert_eq!(
        format!("{handle:?}"),
        "SessionHandle { id: 5, generation: 9 }"
    );
}

#[test]
fn core_session_debug_slot_has_exact_text_without_the_url() {
    let url = "https://shop.example.com/catalog".to_owned();
    let mut slot = Slot::new(Kind::Rqp(SessionId(77)), url);
    assert_eq!(
        format!("{slot:?}"),
        "Slot { generation: 0, kind: Rqp(SessionId(77)), url_len: 32, delivered: false, \
         closed: false, requests: 0 }"
    );
    slot.generation = 4;
    slot.delivered = true;
    slot.closed = true;
    slot.requests = vec![
        (RequestId::new(1), ExchangeId(0)),
        (RequestId::new(2), ExchangeId(1)),
    ];
    assert_eq!(
        format!("{slot:?}"),
        "Slot { generation: 4, kind: Rqp(SessionId(77)), url_len: 32, delivered: true, \
         closed: true, requests: 2 }"
    );
}

#[cfg(feature = "legacy")]
#[test]
fn core_session_debug_slot_names_the_legacy_kind() {
    let slot = Slot::new(Kind::Legacy(SessionId(3)), String::new());
    assert_eq!(
        format!("{slot:?}"),
        "Slot { generation: 0, kind: Legacy(SessionId(3)), url_len: 0, delivered: false, \
         closed: false, requests: 0 }"
    );
}

#[test]
fn core_session_debug_protocol_config_has_exact_text_without_the_origins() {
    #[allow(unused_mut)]
    let mut config = ProtocolConfig {
        rqp_allowlist: vec!["https://shop.example.com".to_owned()],
        build: Some(Build::Debug),
        allow_http: true,
        public_enabled: true,
        public_origins: vec!["https://a.example.com".to_owned(); 2],
        authenticated_cache: true,
        ..ProtocolConfig::default()
    };
    let text = format!("{config:?}");
    assert!(!text.contains("example"), "{text}");
    #[cfg(not(feature = "legacy"))]
    {
        assert_eq!(
            text,
            "ProtocolConfig { rqp_allowlist: 1, build: Some(Debug), allow_http: true, \
             public_enabled: true, public_origins: 2, authenticated_cache: true }"
        );
        assert_eq!(
            format!("{:?}", ProtocolConfig::default()),
            "ProtocolConfig { rqp_allowlist: 0, build: None, allow_http: false, \
             public_enabled: false, public_origins: 0, authenticated_cache: false }"
        );
    }
    #[cfg(feature = "legacy")]
    {
        config.legacy_origins = vec!["https://legacy.example.com".to_owned(); 3];
        let period = rivqen_session::legacy::types::DEFAULT_UNAVAILABLE_TIME_MS;
        assert_eq!(
            format!("{config:?}"),
            format!(
                "ProtocolConfig {{ rqp_allowlist: 1, build: Some(Debug), allow_http: true, \
                 public_enabled: true, public_origins: 2, authenticated_cache: true, \
                 legacy_origins: 3, legacy: LegacyOptions {{ presentation: Quick, \
                 accept_diff: true, unavailable_time_ms: {period}, \
                 support_local_server: false }} }}"
            )
        );
    }
}

#[test]
fn core_session_debug_open_request_has_exact_text_without_url_or_nonce() {
    let mut open = OpenRequest::new(
        "https://shop.example.com/catalog".to_owned(),
        PARTITION,
        Secret::new([1; 32]),
    );
    open.platform_fields = vec![FieldLine::new("x-secret", "value-1234")];
    open.nonce = Some([9; 16]);
    open.anonymous = true;
    open.network_valid = false;
    assert_eq!(
        format!("{open:?}"),
        "OpenRequest { url_len: 32, partition: PartitionId(03030303), anonymous: true, \
         network_valid: false, platform_fields: 1, nonce: true, .. }"
    );
    let plain = OpenRequest::new(String::new(), PARTITION, Secret::new([1; 32]));
    assert_eq!(
        format!("{plain:?}"),
        "OpenRequest { url_len: 0, partition: PartitionId(03030303), anonymous: false, \
         network_valid: true, platform_fields: 0, nonce: false, .. }"
    );
}

// --- reload (FSM-01, H-177) and the request map ------------------------------

#[test]
fn core_reload_last_generation_fails_closed() {
    // FSM-01: no generation is given twice; at the last one the session
    // ends as a defect ends it, and the same handle comes back.
    let mut engine = rqp_engine();
    let url = "https://shop.example.com/catalog";
    let (handle, _) = engine.open(now(), open_request(url));
    engine
        .sessions
        .slots
        .get_mut(&handle.id())
        .unwrap()
        .generation = u32::MAX;
    let last = SessionHandle::new(handle.id(), u32::MAX);
    let (back, actions) = engine.reload(now(), last, Some([1; 16]), true);
    assert_eq!(back, last);
    let [
        Action::LoadNormally(load),
        Action::Result(_),
        Action::SessionClosed,
    ] = actions.as_slice()
    else {
        panic!("{actions:?}");
    };
    assert_eq!(load.url, url);
    assert_eq!(engine.sessions.len(), 0, "the slot goes");
    assert!(!engine.rqp.is_buffering(SessionId(0)));
    assert_eq!(engine.reload(now(), last, None, true), (last, Vec::new()));
}

#[test]
fn core_reload_rqp_slot_without_its_session_fails_closed() {
    // The invariant "an open RQP slot names an open RQP session" broken:
    // a normal load and the close, no new session.
    let (mut engine, handle) = engine_with_slot();
    let (back, actions) = engine.reload(now(), handle, None, true);
    assert_eq!(back, handle);
    assert_eq!(
        actions,
        vec![
            Action::LoadNormally(LoadUrl {
                url: "https://shop.example.com/".to_owned()
            }),
            Action::SessionClosed
        ]
    );
    assert_eq!(engine.sessions.len(), 0);
}

#[cfg(feature = "legacy")]
#[test]
fn core_reload_legacy_last_generation_frees_the_key() {
    let mut engine = mixed_engine(MAX_HANDLES);
    let url = "https://legacy.example.com/a";
    let (handle, _) = engine.open(now(), open_request(url));
    engine
        .sessions
        .slots
        .get_mut(&handle.id())
        .unwrap()
        .generation = u32::MAX;
    let last = SessionHandle::new(handle.id(), u32::MAX);
    let (back, actions) = engine.reload(now(), last, None, true);
    assert_eq!(back, last);
    let [
        Action::LoadNormally(_),
        Action::Result(_),
        Action::SessionClosed,
    ] = actions.as_slice()
    else {
        panic!("{actions:?}");
    };
    assert_eq!(engine.sessions.len(), 0, "the slot goes");
    // The destroy freed the key (CL-07): the same key opens again.
    let (_, actions) = engine.open(now(), open_request(url));
    assert!(
        matches!(actions.as_slice(), [Action::CacheLookup(_)]),
        "{actions:?}"
    );
}

#[cfg(feature = "legacy")]
#[test]
fn core_reload_legacy_full_request_map_drops_its_oldest_entry() {
    // A legacy session sends one request per generation (CL-35): a full
    // map makes room for the new request instead of failing the session.
    let mut slot = Slot::new(Kind::Legacy(SessionId(1)), String::new());
    for n in 0..MAX_REQUESTS_PER_SESSION as u64 {
        slot.requests.push((RequestId::new(100 + n), ExchangeId(n)));
    }
    let mut ids = RequestIds::new();
    let mut out = Out::new(&mut slot, &mut ids, false);
    let id = out.request(ExchangeId(50));
    assert_eq!(id, Some(RequestId::FIRST));
    assert_eq!(slot.requests.len(), MAX_REQUESTS_PER_SESSION);
    assert_eq!(
        slot.requests.first(),
        Some(&(RequestId::new(101), ExchangeId(1)))
    );
    assert_eq!(
        slot.requests.last(),
        Some(&(RequestId::FIRST, ExchangeId(50)))
    );
    assert_eq!(slot.exchange(RequestId::new(100)), None, "the oldest went");
}

#[test]
fn core_reload_rqp_full_request_map_takes_no_id() {
    let mut slot = Slot::new(Kind::Rqp(SessionId(1)), String::new());
    for n in 0..MAX_REQUESTS_PER_SESSION as u64 {
        slot.requests.push((RequestId::new(100 + n), ExchangeId(n)));
    }
    let mut ids = RequestIds::new();
    let mut out = Out::new(&mut slot, &mut ids, false);
    assert_eq!(out.request(ExchangeId(50)), None);
    assert_eq!(ids.next, Some(RequestId::FIRST), "no id was taken");
    assert_eq!(slot.requests.len(), MAX_REQUESTS_PER_SESSION);
}
