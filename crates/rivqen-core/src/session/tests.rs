// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Unit tests of the facade that need what the public API does not give:
//! the configuration of the inner RQP engine, a handle of another
//! generation, and the outcome maps of results that the RQP stub of the
//! contract never gives. The flows are integration tests
//! (`tests/core_session_*.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rivqen_model::error::ErrorCode;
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
    assert_eq!(rqp.max_document_bytes, 2 * 1024 * 1024);
    assert_eq!(rqp.max_sessions, 3);
    assert_eq!(rqp.deadlines, Deadlines::from_limits(&limits));
    assert_eq!(
        rqp.deadlines,
        Deadlines {
            head_ms: 5_000,
            total_ms: 20_000
        }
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
fn core_session_handle_rqp_lookup_answer_records_a_found_entry() {
    let (mut engine, handle) = engine_with_slot();
    let actions = engine.handle(
        now(),
        handle,
        Event::CacheResult(LookupResult::new(None, Epoch(1), Epoch(1))),
    );
    assert_eq!(actions, Vec::<Action>::new());
    assert!(!engine.sessions.get_mut(handle).unwrap().found);
    let entry = rivqen_testkit_free_entry();
    let mut result = LookupResult::new(None, Epoch(1), Epoch(1));
    result.public = Some(entry);
    let _ = engine.handle(now(), handle, Event::CacheResult(result));
    assert!(engine.sessions.get_mut(handle).unwrap().found);
}

/// A stored entry built here (a unit test does not use the test kit).
fn rivqen_testkit_free_entry() -> crate::event::Snapshot {
    use rivqen_cache::header::CacheControl;
    use rivqen_cache::key::Protocol;
    use rivqen_cache::policy::{EntryPolicy, Expires};
    use rivqen_cache::txn::{EntryMeta, EntryVersion, SnapshotBody, StoredEntry, Validators};
    use rivqen_model::ids::CacheKey;
    use rivqen_model::safe::PageBytes;
    use rivqen_model::time::UnixTime;
    let wall = UnixTime(1_800_000_000);
    crate::event::Snapshot::new(StoredEntry {
        meta: EntryMeta {
            key: CacheKey::from_bytes([2; 32]),
            partition: Partition::Public,
            host: "shop.example.com".to_owned(),
            protocol: Protocol::Rqp,
            vary: Vec::new(),
            validators: Validators::default(),
            policy: EntryPolicy {
                cache_control: CacheControl::default(),
                expires: Expires::Absent,
                date: None,
                age: None,
                request_time: wall,
                response_time: wall,
                ttl_seconds: None,
                offline: false,
            },
            stored_at: wall,
            last_used_at: wall,
        },
        version: EntryVersion(1),
        body: SnapshotBody {
            page: PageBytes::new(b"<p>page</p>".to_vec()),
            template: None,
            data: Vec::new(),
            fields: Vec::new(),
        },
    })
}

#[test]
fn core_session_outcome_rqp_results_map_as_core_api_section_3() {
    let fallback = |code| Outcome::Fallback(FallbackReason { code });
    let cases = [
        (RqpOutcome::Stored, None, false, Outcome::FirstLoad),
        (RqpOutcome::Stored, None, true, Outcome::TemplateChanged),
        (RqpOutcome::Patched, None, true, Outcome::DataUpdated),
        (
            RqpOutcome::NotModified,
            None,
            true,
            Outcome::CacheHitNotModified,
        ),
        (RqpOutcome::Normal, None, false, fallback(None)),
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
            RqpOutcome::NotModified,
            Some(ErrorCode::AuthPartitionChanged),
            true,
            fallback(Some(ErrorCode::AuthPartitionChanged)),
        ),
    ];
    for (outcome, error, found, want) in cases {
        let got = rqp::result(outcome, error, found);
        assert_eq!(got.outcome, want, "{outcome:?} {error:?} found={found}");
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
    let id = rivqen_model::ids::RequestId::new(41);
    assert_eq!(rqp::request_id(rqp::exchange(id)), id);
    assert_eq!(rqp::exchange(id).0, 41);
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
