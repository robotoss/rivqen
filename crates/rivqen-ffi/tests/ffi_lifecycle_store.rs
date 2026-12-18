// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Lifecycle suite, Rust layer, with the store object (WP-09 S2 T-05;
//! H-172, H-179, H-180, DL-269): the lookup and commit tokens between the
//! engine and the store.

// The store runs bundled SQLite (C code): Miri cannot run it.
#![cfg(not(miri))]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use std::path::PathBuf;
use std::sync::Arc;

use rivqen_cache::key::Partition;
use rivqen_core::action::CacheKey;
use rivqen_ffi::abi::status::OK;
use rivqen_ffi::abi::{rq_stream_close, rq_stream_write};
use rivqen_ffi::control::{
    FfiAction, FfiCredentials, FfiEngine, FfiEngineConfig, FfiEngineError, FfiErrorCode, FfiEvent,
    FfiField, FfiLogKind, FfiNow, FfiOpenRequest, FfiOutcome, FfiResponseHead, FfiSession,
    FfiSessionActions, ffi_abi_version, ffi_default_engine_config,
};
use rivqen_ffi::store::{
    FfiCommitOutcome, FfiKeyError, FfiKeyProvider, FfiStore, FfiStoreError, TokenTable,
};
use rivqen_model::ids::CacheKey as Hash;

const ORIGIN: &str = "https://shop.example.com";
const URL: &str = "https://shop.example.com/catalog";
const WALL: u64 = 1_800_000_000;

struct Keys;

impl FfiKeyProvider for Keys {
    fn data_key(&self, _: String) -> Result<Vec<u8>, FfiKeyError> {
        Ok(vec![5; 32])
    }
    fn delete_key(&self, _: String) -> Result<bool, FfiKeyError> {
        Ok(true)
    }
    fn random(&self, len: u32) -> Result<Vec<u8>, FfiKeyError> {
        Ok((0..len)
            .map(|i| u8::try_from(i % 251).unwrap() ^ 0x5a)
            .collect())
    }
}

/// A store in a new directory of its own, removed at the end.
struct Fixture {
    dir: PathBuf,
    store: Arc<FfiStore>,
    engine: Arc<FfiEngine>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rivqen-ffi-lifecycle-{name}-{}",
            std::process::id()
        ));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        let store = FfiStore::open(dir.to_str().unwrap().into(), Box::new(Keys), WALL).unwrap();
        let engine = FfiEngine::new(config(), ffi_abi_version(), Some(Arc::clone(&store))).unwrap();
        Self { dir, store, engine }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.store.shutdown());
        drop(std::fs::remove_dir_all(&self.dir));
    }
}

fn config() -> FfiEngineConfig {
    let mut config = ffi_default_engine_config();
    config.rqp_allowlist = vec![ORIGIN.to_owned()];
    config
}

fn live(engine: &FfiEngine) -> usize {
    engine.registry().live_streams().unwrap()
}

fn now(mono_ms: u64) -> FfiNow {
    FfiNow {
        mono_ms,
        wall_s: WALL,
    }
}

fn open(engine: &FfiEngine) -> FfiSessionActions {
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    };
    engine
        .open(now(0), request, vec![7; 32], vec![1; 32], Some(vec![9; 16]))
        .unwrap()
}

fn lookup_token(actions: &[FfiAction]) -> u64 {
    let tokens: Vec<_> = actions
        .iter()
        .filter_map(|a| match a {
            FfiAction::CacheLookup { token } => Some(*token),
            _ => None,
        })
        .collect();
    assert_eq!(tokens.len(), 1, "{actions:?}");
    tokens[0]
}

fn sends(actions: &[FfiAction]) -> usize {
    actions
        .iter()
        .filter(|a| matches!(a, FfiAction::SendHttpRequest { .. }))
        .count()
}

fn done(f: &Fixture, session: FfiSession, token: u64) -> Vec<FfiAction> {
    f.engine
        .handle(now(1), session, FfiEvent::CacheLookupDone { token })
        .unwrap()
}

#[test]
fn ffi_lifecycle_store_lookup_token_round_trip() {
    let f = Fixture::new("round-trip");
    let out = open(&f.engine);
    assert_eq!(sends(&out.actions), 0, "the session waits for the store");
    let token = lookup_token(&out.actions);
    assert_eq!(f.store.tokens().len(), 1);
    // The engine and the store share one token table.
    assert!(Arc::ptr_eq(&f.engine.tokens(), &f.store.tokens()));
    f.store.lookup(token, WALL).unwrap();
    let next = done(&f, out.session, token);
    assert_eq!(sends(&next), 1, "{next:?}");
    assert_eq!(f.store.tokens().len(), 0);
    // A second answer with the same token gives nothing new.
    assert_eq!(sends(&done(&f, out.session, token)), 0);
    assert_eq!(f.engine.take_log(64).unwrap().records, []);
}

#[test]
fn ffi_lifecycle_store_token_of_another_session_is_never_its_result() {
    let f = Fixture::new("other-session");
    let a = open(&f.engine);
    let b = open(&f.engine);
    let token_a = lookup_token(&a.actions);
    let token_b = lookup_token(&b.actions);
    f.store.lookup(token_a, WALL).unwrap();
    // B gets the token of A: B goes to the network (CacheFailed), the
    // result of A stays for A.
    let b_actions = done(&f, b.session, token_a);
    assert_eq!(sends(&b_actions), 1, "{b_actions:?}");
    let a_actions = done(&f, a.session, token_a);
    assert_eq!(sends(&a_actions), 1, "{a_actions:?}");
    // The token of B was not used and still waits; cancel frees it.
    assert_eq!(f.store.tokens().len(), 1);
    drop(f.engine.cancel(now(2), b.session).unwrap());
    assert_eq!(f.store.tokens().len(), 0);
    assert!(matches!(
        f.store.lookup(token_b, WALL),
        Err(FfiStoreError::Failed { number: 19, .. })
    ));
}

#[test]
fn ffi_lifecycle_store_an_answer_before_the_read_fails_closed() {
    let f = Fixture::new("early-answer");
    let out = open(&f.engine);
    let token = lookup_token(&out.actions);
    let next = done(&f, out.session, token);
    assert_eq!(sends(&next), 1, "CacheFailed: the network at once");
    assert_eq!(f.store.tokens().len(), 0, "the token went");
    assert!(f.store.lookup(token, WALL).is_err());
}

#[test]
fn ffi_lifecycle_store_reload_and_shutdown_free_the_waiting_tokens() {
    let f = Fixture::new("reload");
    let out = open(&f.engine);
    let old = lookup_token(&out.actions);
    let reloaded = f.engine.reload(now(1), out.session, None, true).unwrap();
    let new = lookup_token(&reloaded.actions);
    assert_ne!(old, new);
    assert_eq!(
        f.store.tokens().len(),
        1,
        "only the token of the new generation"
    );
    f.engine.shutdown().unwrap();
    assert_eq!(f.store.tokens().len(), 0);
}

#[test]
fn ffi_lifecycle_store_revoke_commit_is_applied_by_the_store() {
    let f = Fixture::new("revoke");
    let groups = f.engine.on_partition_changed(now(1), vec![7; 32]).unwrap();
    assert_eq!(
        groups[0].session,
        FfiSession {
            id: 0,
            generation: 0
        }
    );
    let [FfiAction::CommitCache { token }] = groups[0].actions.as_slice() else {
        panic!("{groups:?}");
    };
    assert_eq!(f.store.commit(*token).unwrap(), FfiCommitOutcome::Applied);
    assert_eq!(f.store.tokens().len(), 0);
}

#[test]
fn ffi_lifecycle_store_dl269_a_full_table_still_takes_the_revoke() {
    let f = Fixture::new("dl269");
    let table = f.store.tokens();
    let key = CacheKey::new(Partition::Public, Hash::from_bytes([1; 32]));
    for _ in 0..TokenTable::MAX_ROUTINE_ENTRIES {
        assert!(table.insert_lookup(key, None).is_some());
    }
    // No routine entry left: the lookup goes to the network at once.
    let out = open(&f.engine);
    assert_eq!(sends(&out.actions), 1, "{out:?}");
    let log = f.engine.take_log(64).unwrap();
    assert_eq!(log.records.len(), 1);
    assert_eq!(log.records[0].kind, FfiLogKind::LookupDropped);
    assert_eq!(log.records[0].session, out.session);
    // The revoke uses a reserved entry.
    let groups = f.engine.on_partition_changed(now(1), vec![7; 32]).unwrap();
    let [FfiAction::CommitCache { token }] = groups[0].actions.as_slice() else {
        panic!("{groups:?}");
    };
    assert_eq!(f.store.commit(*token).unwrap(), FfiCommitOutcome::Applied);
}

#[test]
fn ffi_lifecycle_store_a_closed_store_sends_lookups_to_the_network() {
    let f = Fixture::new("closed");
    f.store.shutdown().unwrap();
    let out = open(&f.engine);
    assert_eq!(sends(&out.actions), 1, "{out:?}");
    let log = f.engine.take_log(64).unwrap();
    assert_eq!(log.records[0].kind, FfiLogKind::LookupDropped);
}

#[test]
fn ffi_lifecycle_store_h184_a_closed_store_gives_revoke_lost_after_the_sessions_stop() {
    let f = Fixture::new("revoke-lost");
    let out = open(&f.engine);
    f.store.shutdown().unwrap();
    assert_eq!(live(&f.engine), 0, "the lookup waits: no stream yet");
    // The lookup of the closed table fails: the request goes out.
    let token = lookup_token(&out.actions);
    let next = done(&f, out.session, token);
    assert_eq!(sends(&next), 1, "{next:?}");
    assert_eq!(live(&f.engine), 1);
    assert_eq!(
        f.engine.on_partition_changed(now(1), vec![7; 32]),
        Err(FfiEngineError::RevokeLost {
            number: 20,
            op: "on_partition_changed".to_owned()
        })
    );
    // The session of the partition stopped and its stream closed before
    // the error.
    assert_eq!(live(&f.engine), 0);
    assert_eq!(
        f.engine
            .handle(now(2), out.session, FfiEvent::WebViewReady)
            .unwrap(),
        []
    );
    let log = f.engine.take_log(64).unwrap();
    assert!(
        log.records
            .iter()
            .any(|r| r.kind == FfiLogKind::CommitDropped),
        "{log:?}"
    );
    // The SDK opens the store again and calls the method again: the
    // revoke now gets its token.
    let store = FfiStore::open(f.dir.to_str().unwrap().into(), Box::new(Keys), WALL).unwrap();
    let engine = FfiEngine::new(config(), ffi_abi_version(), Some(Arc::clone(&store))).unwrap();
    let groups = engine.on_partition_changed(now(3), vec![7; 32]).unwrap();
    let [FfiAction::CommitCache { token }] = groups[0].actions.as_slice() else {
        panic!("{groups:?}");
    };
    assert_eq!(store.commit(*token).unwrap(), FfiCommitOutcome::Applied);
    store.shutdown().unwrap();
}

#[test]
fn ffi_lifecycle_store_reload_keeps_one_waiting_lookup_per_session() {
    let f = Fixture::new("lookups");
    let out = open(&f.engine);
    let mut tokens = vec![lookup_token(&out.actions)];
    let mut session = out.session;
    // Each reload of an RQP session asks for a new lookup; the old token
    // goes, so a session holds one waiting lookup (the bound of 4 per
    // session is a defensive limit that no core flow reaches today).
    for _ in 0..5 {
        let next = f.engine.reload(now(1), session, None, true).unwrap();
        session = next.session;
        tokens.push(lookup_token(&next.actions));
        assert_eq!(f.store.tokens().len(), 1);
    }
    assert_eq!(tokens.len(), 6);
}

/// The nonce of the RQP client fixtures (`AAECAwQFBgcICQoLDA0ODw`).
const FIXTURE_NONCE: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

fn field(name: &str, value: &str) -> FfiField {
    FfiField {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

/// One RQP navigation of `URL` with the fixture nonce: the lookup through
/// the store, one response of `status`, `fields` and `body` written through
/// the byte channel, every commit applied by the store and every document
/// closed by its reader. The actions of the end of the response.
fn navigate(f: &Fixture, mono: u64, fields: Vec<FfiField>, body: &[u8]) -> Vec<FfiAction> {
    let request = FfiOpenRequest {
        url: URL.to_owned(),
        anonymous: false,
        network_valid: true,
        platform_fields: Vec::new(),
    };
    let out = f
        .engine
        .open(
            now(mono),
            request,
            vec![7; 32],
            vec![1; 32],
            Some(FIXTURE_NONCE.to_vec()),
        )
        .unwrap();
    let token = lookup_token(&out.actions);
    f.store.lookup(token, WALL).unwrap();
    let sent = f
        .engine
        .handle(
            now(mono + 1),
            out.session,
            FfiEvent::CacheLookupDone { token },
        )
        .unwrap();
    let Some(FfiAction::SendHttpRequest {
        request,
        body_stream,
        ..
    }) = sent.first().cloned()
    else {
        panic!("{sent:?}");
    };
    let head = FfiEvent::HttpResponseHead {
        head: FfiResponseHead {
            request,
            status: 200,
            fields,
            final_url: URL.to_owned(),
            redirected: false,
            fields_visible: true,
            credentials: FfiCredentials::Absent,
        },
    };
    drop(f.engine.handle(now(mono + 2), out.session, head).unwrap());
    let mut n = 0;
    // SAFETY: the registry lives as long as `f.engine`, which outlives the
    // call; `body` is valid for `len` reads; `n` is a live local.
    let status = unsafe {
        rq_stream_write(
            std::ptr::from_ref(f.engine.registry()),
            body_stream,
            body.as_ptr(),
            body.len(),
            &raw mut n,
        )
    };
    assert_eq!((status, n), (OK, body.len()));
    let end = f
        .engine
        .handle(
            now(mono + 3),
            out.session,
            FfiEvent::HttpCompleted { request },
        )
        .unwrap();
    for action in &end {
        match action {
            FfiAction::CommitCache { token } => {
                assert_eq!(f.store.commit(*token).unwrap(), FfiCommitOutcome::Applied);
            }
            FfiAction::LoadDocument { stream, .. } => {
                // SAFETY: as above; the reader closes the document once.
                let status =
                    unsafe { rq_stream_close(std::ptr::from_ref(f.engine.registry()), *stream) };
                assert_eq!(status, OK);
            }
            _ => {}
        }
    }
    drop(f.engine.cancel(now(mono + 4), out.session).unwrap());
    end
}

#[test]
fn ffi_lifecycle_store_rejected_delta_content_emits_the_metric() {
    // The first visit of `FX-RQ-C05-TYPE-UPPERCASE` stores page A; the
    // delta of `FX-RQ-C08-SCRIPT` (a script in a block, hashes and binding
    // correct) is rejected: `PATCH_CONTENT_REJECTED` counts for the kill
    // switch, so the engine gives `EmitMetric` (the arm of `Ctx::action`).
    const FULL: &[u8] =
        include_bytes!("../../../fixtures/rqp/protocol/FX-RQ-C05-TYPE-UPPERCASE/response.body");
    const DELTA: &[u8] =
        include_bytes!("../../../fixtures/rqp/protocol/FX-RQ-C08-SCRIPT/response.body");
    let f = Fixture::new("metric");
    let first = navigate(
        &f,
        0,
        vec![
            field("content-type", "text/html; charset=utf-8"),
            field("rq-version", "1"),
            field("etag", "\"r1.RdZd06nCaPfKHlfMbqXINPA1sGSJ58jvWVRWF94FDz8\""),
            field("cache-control", "no-cache"),
        ],
        FULL,
    );
    assert!(
        first
            .iter()
            .any(|a| matches!(a, FfiAction::CommitCache { .. })),
        "{first:?}"
    );
    let delta = navigate(
        &f,
        100,
        vec![
            field("content-type", "application/vnd.rivqen.delta+json"),
            field("rq-version", "1"),
            field("cache-control", "no-store"),
        ],
        DELTA,
    );
    let metrics: Vec<_> = delta
        .iter()
        .filter_map(|a| match a {
            FfiAction::EmitMetric { code } => Some(*code),
            _ => None,
        })
        .collect();
    assert_eq!(metrics, [FfiErrorCode::PatchContentRejected], "{delta:?}");
    // The rejected delta is no page: the session goes to the fallback load.
    assert!(
        delta.iter().any(|a| matches!(
            a,
            FfiAction::Result {
                outcome: FfiOutcome::Fallback {
                    code: Some(FfiErrorCode::PatchContentRejected)
                },
                ..
            }
        )),
        "{delta:?}"
    );
    assert_eq!(live(&f.engine), 0);
    assert_eq!(f.store.tokens().len(), 0);
}
