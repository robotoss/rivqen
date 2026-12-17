// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The engine object as the SDK sees it (WP-09 S2 T-05): construction and
//! the ABI version, argument checks, the log queue, the bounds, shutdown,
//! two threads and two engines in one process.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use std::ptr;
use std::sync::Arc;
use std::thread;

use rivqen_ffi::control::{
    FfiAction, FfiEngine, FfiEngineConfig, FfiEngineError, FfiErrorCode, FfiEvent, FfiLogKind,
    FfiNow, FfiOpenRequest, FfiPressureLevel, FfiSession, FfiSessionActions, MAX_LOG_RECORDS,
    RQ_ABI_LEGACY_BIT, RQ_ABI_VERSION, RQ_ABI_VERSION_BASE, ffi_abi_version,
    ffi_default_engine_config, limits,
};

const ORIGIN: &str = "https://shop.example.com";
const URL: &str = "https://shop.example.com/account/PLANTED-USER?token=PLANTED#PLANTED";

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
    FfiEngine::new(config(), ffi_abi_version(), None).unwrap()
}

fn request(url: &str) -> FfiOpenRequest {
    FfiOpenRequest {
        url: url.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    }
}

fn open_with(engine: &FfiEngine, url: &str, nonce: Option<Vec<u8>>) -> FfiSessionActions {
    engine
        .open(now(0), request(url), vec![7; 32], vec![1; 32], nonce)
        .unwrap()
}

fn open(engine: &FfiEngine) -> FfiSessionActions {
    open_with(engine, URL, Some(vec![9; 16]))
}

fn load_only(url: &str) -> FfiSessionActions {
    FfiSessionActions {
        session: FfiSession {
            id: 0,
            generation: 0,
        },
        actions: vec![FfiAction::LoadNormally {
            url: url.to_owned(),
        }],
    }
}

/// `RevokeLost` with the number of `STORAGE_UNAVAILABLE` (H-184).
fn revoke_lost() -> FfiEngineError {
    FfiEngineError::RevokeLost {
        number: 20,
        op: "on_partition_changed".to_owned(),
    }
}

fn config_invalid(err: &FfiEngineError) -> (&str, u32, u32) {
    match err {
        FfiEngineError::ConfigInvalid {
            number,
            op,
            detail,
            library_abi,
            sdk_abi,
        } => {
            assert_eq!(*number, 19);
            assert_eq!(op, "engine_new");
            (detail.as_str(), *library_abi, *sdk_abi)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ffi_control_abi_version_has_the_legacy_bit_of_the_build() {
    assert_eq!(ffi_abi_version(), RQ_ABI_VERSION);
    let want = if cfg!(feature = "legacy") {
        0x8000_0001
    } else {
        1
    };
    assert_eq!(RQ_ABI_VERSION, want);
    assert_eq!(RQ_ABI_VERSION_BASE | RQ_ABI_LEGACY_BIT, 0x8000_0001);
}

#[test]
fn ffi_control_new_refuses_another_abi_version_with_both_numbers() {
    for sdk in [0, RQ_ABI_VERSION ^ RQ_ABI_LEGACY_BIT, RQ_ABI_VERSION + 1] {
        let err = FfiEngine::new(config(), sdk, None).unwrap_err();
        let (detail, library, got) = config_invalid(&err);
        assert_eq!((library, got), (RQ_ABI_VERSION, sdk));
        assert_eq!(
            detail,
            format!(
                "ABI version {sdk:#010x} of the SDK is not {RQ_ABI_VERSION:#010x} of the library"
            )
        );
        assert_eq!(
            err.to_string(),
            format!("engine error 19 in engine_new: {detail}")
        );
    }
}

#[test]
fn ffi_control_new_refuses_a_limit_and_an_origin_without_their_values() {
    let mut bad = config();
    bad.limits.max_document_bytes = 0;
    let err = FfiEngine::new(bad, ffi_abi_version(), None).unwrap_err();
    assert_eq!(
        config_invalid(&err).0,
        "maxDocumentBytes is below its safe range"
    );
    let mut bad = config();
    bad.rqp_allowlist = vec!["https://user:PLANTED@shop.example.com".to_owned()];
    let err = FfiEngine::new(bad, ffi_abi_version(), None).unwrap_err();
    let detail = config_invalid(&err).0;
    assert_eq!(
        detail,
        "entry 0 of rqp_allowlist is refused: it has user information"
    );
    assert!(!format!("{err:?}").contains("PLANTED"));
}

#[cfg(not(feature = "legacy"))]
#[test]
fn ffi_control_new_without_legacy_refuses_legacy_origins() {
    let mut bad = config();
    bad.legacy_origins = vec![ORIGIN.to_owned()];
    let err = FfiEngine::new(bad, ffi_abi_version(), None).unwrap_err();
    assert_eq!(
        config_invalid(&err).0,
        "legacy_origins needs a build with the feature legacy"
    );
}

#[test]
fn ffi_control_open_with_a_bad_partition_or_key_is_a_normal_load() {
    let engine = engine();
    for (partition, key) in [(vec![7; 31], vec![1; 32]), (vec![7; 32], vec![1; 33])] {
        let out = engine
            .open(now(0), request(URL), partition, key, None)
            .unwrap();
        assert_eq!(out, load_only(URL));
    }
    assert_eq!(engine.session_count(), 0);
    let log = engine.take_log(64).unwrap();
    assert_eq!(log.records.len(), 2);
    for record in &log.records {
        assert_eq!(record.kind, FfiLogKind::BadKey);
        assert_eq!(record.op, "open");
        assert_eq!(
            record.session,
            FfiSession {
                id: 0,
                generation: 0
            }
        );
        assert_eq!(record.origin.as_deref(), Some(ORIGIN));
    }
}

#[test]
fn ffi_control_bad_nonce_is_no_nonce_and_a_record() {
    let engine = engine();
    for nonce in [Some(vec![0; 16]), Some(vec![9; 15]), Some(vec![9; 17])] {
        let bad = open_with(&engine, URL, nonce);
        let good = open_with(&engine, URL, None);
        // No nonce: the request offers no delta, as with `None`.
        assert_eq!(bad.actions.len(), good.actions.len());
        assert_ne!(bad.session, good.session);
    }
    let with_nonce = open_with(&engine, URL, Some(vec![9; 16]));
    let log = engine.take_log(64).unwrap();
    let bad: Vec<_> = log
        .records
        .iter()
        .filter(|r| r.kind == FfiLogKind::BadNonce)
        .collect();
    assert_eq!(bad.len(), 3, "{log:?}");
    assert!(bad.iter().all(|r| r.session != with_nonce.session));
    assert!(bad.iter().all(|r| r.op == "open"));
    // A reload with a bad nonce gives a record of its session.
    let reloaded = engine
        .reload(now(1), with_nonce.session, Some(vec![0; 16]), true)
        .unwrap();
    assert_eq!(reloaded.session.generation, 1);
    let log = engine.take_log(64).unwrap();
    assert_eq!(log.records.len(), 1);
    assert_eq!(log.records[0].kind, FfiLogKind::BadNonce);
    assert_eq!(log.records[0].op, "reload");
    assert_eq!(log.records[0].session, with_nonce.session);
}

#[test]
fn ffi_control_log_holds_the_origin_only_and_drops_past_its_bound() {
    let engine = engine();
    for _ in 0..MAX_LOG_RECORDS + 5 {
        let out = engine
            .open(now(0), request(URL), vec![7; 1], vec![1; 32], None)
            .unwrap();
        assert_eq!(out, load_only(URL));
    }
    let first = engine.take_log(10).unwrap();
    assert_eq!(first.records.len(), 10);
    assert_eq!(first.dropped, 5);
    let text = format!("{first:?}");
    assert!(!text.contains("PLANTED"), "{text}");
    assert!(!text.contains("/account"), "{text}");
    let rest = engine.take_log(u32::MAX).unwrap();
    assert_eq!(rest.records.len(), MAX_LOG_RECORDS - 10);
    assert_eq!(rest.dropped, 0);
    assert_eq!(engine.take_log(64).unwrap().records.len(), 0);
    // A URL that does not parse has no origin.
    drop(engine.open(now(0), request("not a url"), vec![], vec![], None));
    let log = engine.take_log(64).unwrap();
    assert_eq!(log.records[0].origin, None);
}

#[test]
#[cfg_attr(miri, ignore = "2048 sessions: slow under Miri")]
fn ffi_control_session_table_is_bounded_and_cancel_frees_it() {
    let engine = engine();
    // An origin with no protocol: the core opens no session, the FFI keeps
    // the entry until `cancel` (R-9).
    let other = "https://other.example.com/";
    let mut sessions = Vec::new();
    for _ in 0..limits::SESSIONS {
        let out = open_with(&engine, other, None);
        assert_ne!(out.session.id, 0);
        sessions.push(out.session);
    }
    assert_eq!(engine.session_count(), limits::SESSIONS);
    assert_eq!(open_with(&engine, other, None), load_only(other));
    let log = engine.take_log(64).unwrap();
    assert_eq!(log.records.len(), 1);
    assert_eq!(log.records[0].kind, FfiLogKind::SessionLimit);
    assert_eq!(engine.cancel(now(1), sessions[0]).unwrap(), []);
    assert_eq!(engine.session_count(), limits::SESSIONS - 1);
    assert_ne!(open_with(&engine, other, None).session.id, 0);
}

#[test]
fn ffi_control_stale_unknown_and_id_zero_sessions_give_empty_lists() {
    let engine = engine();
    let out = open(&engine);
    let stale = [
        FfiSession {
            id: 0,
            generation: 0,
        },
        FfiSession {
            id: out.session.id,
            generation: 1,
        },
        FfiSession {
            id: out.session.id + 100,
            generation: 0,
        },
    ];
    for session in stale {
        assert_eq!(
            engine
                .handle(
                    now(1),
                    session,
                    FfiEvent::Tick {
                        deadline_ms: 1 << 40
                    }
                )
                .unwrap(),
            []
        );
        assert_eq!(engine.handle_cookie(now(1), session, None).unwrap(), []);
        assert_eq!(engine.cancel(now(1), session).unwrap(), []);
        assert_eq!(
            engine.reload(now(1), session, None, true).unwrap(),
            FfiSessionActions {
                session,
                actions: Vec::new()
            }
        );
    }
    assert_eq!(engine.session_count(), 1);
    assert_eq!(engine.registry().live_streams().unwrap(), 1);
}

#[test]
fn ffi_control_without_a_store_every_lookup_goes_to_the_network_and_commits_drop() {
    let engine = engine();
    let out = open(&engine);
    assert!(
        matches!(
            out.actions.as_slice(),
            [
                FfiAction::ScheduleTimer { .. },
                FfiAction::SendHttpRequest {
                    fallback: false,
                    ..
                },
                FfiAction::ScheduleTimer { .. }
            ]
        ),
        "{out:?}"
    );
    assert_eq!(engine.tokens().len(), 0);
    // No log record for the lookup: without a store it is the rule.
    assert_eq!(engine.take_log(64).unwrap().records, []);
}

#[test]
fn ffi_control_without_a_store_partition_change_gives_the_groups_and_no_revoke() {
    // DL-274, H-184: an engine without a store has no cache data, so there
    // is nothing to revoke: no `RevokeLost`, no `CommitDropped` record.
    let engine = engine();
    let groups = engine.on_partition_changed(now(1), vec![7; 32]).unwrap();
    assert_eq!(
        groups,
        [FfiSessionActions {
            session: FfiSession {
                id: 0,
                generation: 0
            },
            actions: Vec::new()
        }]
    );
    assert_eq!(engine.take_log(64).unwrap().records, []);
}

#[test]
fn ffi_control_partition_change_needs_32_bytes() {
    let engine = engine();
    for partition in [vec![], vec![7; 31], vec![7; 33]] {
        assert_eq!(
            engine.on_partition_changed(now(1), partition),
            Err(FfiEngineError::InvalidArgument {
                number: 19,
                op: "on_partition_changed".to_owned()
            })
        );
    }
    assert!(!engine.registry().is_broken());
}

#[test]
fn ffi_control_partition_change_stops_the_sessions_of_the_partition() {
    let engine = engine();
    let out = open(&engine);
    // Another partition stops nothing.
    let groups = engine.on_partition_changed(now(1), vec![8; 32]).unwrap();
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(engine.registry().live_streams().unwrap(), 1);
    let groups = engine.on_partition_changed(now(2), vec![7; 32]).unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    assert_eq!(groups[1].session, out.session);
    assert_eq!(groups[1].actions.last(), Some(&FfiAction::SessionClosed));
    assert!(groups[1].actions.iter().any(|a| matches!(
        a,
        FfiAction::Result {
            error: Some(FfiErrorCode::AuthPartitionChanged),
            ..
        }
    )));
    // The session closed: its input stream went, and it takes no more
    // events.
    assert_eq!(engine.registry().live_streams().unwrap(), 0);
    assert_eq!(
        engine
            .handle(now(3), out.session, FfiEvent::WebViewReady)
            .unwrap(),
        []
    );
    assert_eq!(engine.take_log(64).unwrap().records, []);
}

#[test]
fn ffi_control_memory_pressure_moderate_stops_nothing() {
    let engine = engine();
    drop(open(&engine));
    assert_eq!(
        engine
            .on_memory_pressure(now(1), FfiPressureLevel::Moderate)
            .unwrap(),
        []
    );
}

#[test]
fn ffi_control_shutdown_closes_every_stream_and_later_calls_load_normally() {
    let engine = engine();
    let out = open(&engine);
    assert_eq!(engine.registry().live_streams().unwrap(), 1);
    engine.shutdown().unwrap();
    engine.shutdown().unwrap();
    assert_eq!(engine.registry().live_streams().unwrap(), 0);
    assert_eq!(engine.session_count(), 0);
    assert_eq!(open(&engine), load_only(URL));
    assert_eq!(
        engine
            .handle(now(1), out.session, FfiEvent::WebViewReady)
            .unwrap(),
        []
    );
    assert_eq!(engine.cancel(now(1), out.session).unwrap(), []);
    assert_eq!(
        engine
            .reload(now(1), out.session, None, true)
            .unwrap()
            .actions,
        []
    );
    // No core engine, so no revoke (H-184).
    assert_eq!(
        engine.on_partition_changed(now(1), vec![7; 32]),
        Err(revoke_lost())
    );
    assert_eq!(
        engine
            .on_memory_pressure(now(1), FfiPressureLevel::Critical)
            .unwrap(),
        []
    );
    assert!(engine.stream_channel().is_ok());
    assert!(!engine.registry().is_broken());
}

#[test]
fn ffi_control_stream_channel_is_the_address_of_the_registry() {
    let engine = engine();
    let address = engine.stream_channel().unwrap().address().unwrap();
    assert_eq!(
        address,
        u64::try_from(ptr::from_ref(engine.registry()).addr()).unwrap()
    );
    assert_ne!(address, 0);
}

#[test]
fn ffi_control_two_engines_keep_their_own_sessions() {
    let a = engine();
    let b = engine();
    let in_a = open(&a);
    // The same id names another session in `b`: an SDK defect that is not
    // detected (ADR-019 §2 (a)); each engine still keeps its own state.
    let in_b = open(&b);
    assert_eq!(in_a.session, in_b.session);
    assert_ne!(
        a.stream_channel().unwrap().address().unwrap(),
        b.stream_channel().unwrap().address().unwrap()
    );
    let cancelled = a.cancel(now(1), in_a.session).unwrap();
    assert_eq!(cancelled.last(), Some(&FfiAction::SessionClosed));
    assert_eq!(a.session_count(), 0);
    assert_eq!(b.session_count(), 1);
    assert_eq!(b.registry().live_streams().unwrap(), 1);
}

#[test]
fn ffi_control_two_threads_share_one_engine() {
    let engine = engine();
    let threads: Vec<_> = (0..2)
        .map(|n| {
            let engine = Arc::clone(&engine);
            thread::spawn(move || {
                for i in 0..50 {
                    let out = open(&engine);
                    assert_ne!(out.session.id, 0);
                    let _ = engine.take_log(1).unwrap();
                    if (i + n) % 2 == 0 {
                        // Past `maxActiveSessions` the core opens no
                        // session: its cancel gives nothing.
                        let cancelled = engine.cancel(now(1), out.session).unwrap();
                        assert!(
                            cancelled.is_empty()
                                || cancelled.last() == Some(&FfiAction::SessionClosed),
                            "{cancelled:?}"
                        );
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(engine.session_count(), 50);
    assert!(!engine.registry().is_broken());
}
