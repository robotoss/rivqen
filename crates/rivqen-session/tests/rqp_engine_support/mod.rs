// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Inputs of the tests of the RQP engine (WP-08 S4 T-01): the engine
//! configuration, the open of a navigation, stored entries that
//! `record::stored_snapshot` reads back, the lookup answer, the response
//! inputs and readers of the effects.
//!
//! Each test binary uses a part of these helpers.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{
    CacheTransaction, EntryVersion, Epoch, Expect, StoredEntry, TxnOp, Writer,
};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_proto::types::Nonce;
use rivqen_session::common::{Deadlines, ExchangeId, Now, SessionId};
use rivqen_session::rqp::engine::{
    RqpEffect, RqpEngine, RqpEngineConfig, RqpInput, RqpLookup, RqpOpen, RqpResponseHead,
};
use rivqen_session::rqp::record::{self, Freshness, RequestValues, VaryKey, WriteBasis, entry_key};
use rivqen_session::rqp::types::{NewSnapshot, RqpConfig, RqpOutcome, StoredRqp};

use crate::rqp_navigation_support::{P, URL, url};

/// The head deadline of the tests (milliseconds after the send).
pub const HEAD_MS: u64 = 1_000;
/// The total deadline of the tests.
pub const TOTAL_MS: u64 = 5_000;
/// The document limit of the tests.
pub const MAX_DOCUMENT: usize = 1 << 20;
/// The epochs of the opening lookup.
pub const REQUEST_EPOCH: Epoch = Epoch(11);
pub const PUBLIC_EPOCH: Epoch = Epoch(12);
pub const SITE_EPOCH: Epoch = Epoch(13);
/// The wall time of the first call.
pub const WALL: UnixTime = UnixTime(1_800_000_000);
/// The version of every stored entry of the tests.
pub const VERSION: EntryVersion = EntryVersion(7);

/// The engine configuration around `navigation`.
pub fn engine_config(navigation: RqpConfig) -> RqpEngineConfig {
    RqpEngineConfig {
        navigation,
        max_document_bytes: MAX_DOCUMENT,
        max_sessions: 4,
        deadlines: Deadlines {
            head_ms: HEAD_MS,
            total_ms: TOTAL_MS,
            progress_ms: TOTAL_MS,
        },
    }
}

/// The time `ms` milliseconds and `ms / 1000` seconds after the start.
pub fn at(ms: u64) -> Now {
    Now {
        mono: Instant(ms),
        wall: UnixTime(WALL.0 + ms / 1_000),
    }
}

/// The key of the `Vary` digests of the tests.
pub fn vary_key() -> VaryKey {
    VaryKey(Secret::new([9; 32]))
}

/// The open of a navigation to `text` in [`P`] with `nonce`.
pub fn open_with(text: &str, nonce: Option<Nonce>) -> RqpOpen {
    RqpOpen {
        url: url(text),
        partition: P,
        nonce,
        platform_fields: Vec::new(),
        vary_key: vary_key(),
    }
}

/// The open of a navigation to [`URL`] in `partition`.
pub fn open_in(partition: PartitionId, nonce: Option<Nonce>) -> RqpOpen {
    RqpOpen {
        partition,
        ..open_with(URL, nonce)
    }
}

/// The stored entry of `s` under its partition and the key of [`URL`] (a
/// scoped S is written by a request of its own partition), as
/// a commit of a full document with the response fields `fields` writes it
/// (so `record::stored_snapshot` reads it back).
pub fn entry_of(s: &StoredRqp, fields: &[FieldLine]) -> StoredEntry {
    let request_partition = match s.partition {
        Partition::Scoped(owner) => owner,
        Partition::Public => P,
    };
    let basis = WriteBasis {
        request_partition,
        target: s.partition,
        key: entry_key(s.partition, &url(URL)),
        request_epoch: REQUEST_EPOCH,
        target_epoch: REQUEST_EPOCH,
        site_epoch: SITE_EPOCH,
        expect: Expect::Absent,
    };
    let snapshot = NewSnapshot {
        partition: s.partition,
        url: s.url.clone(),
        original: s.original.clone(),
        analysis: s.analysis.clone(),
        meta: s.meta.clone(),
        from_delta: false,
    };
    let freshness = Freshness::Response {
        fields,
        request_time: UnixTime(WALL.0 - 100),
        response_time: UnixTime(WALL.0 - 99),
    };
    let values = RequestValues {
        session_fields: &[],
        platform_fields: &[],
    };
    let txn = record::commit(
        &basis,
        &snapshot,
        "shop.example.com",
        freshness,
        &values,
        &vary_key(),
    )
    .expect("a target that the navigation may write");
    apply(&txn, VERSION).expect("a replace")
}

/// The entry that the replace `txn` stores with `version`, or `None` for
/// another kind of transaction.
pub fn apply(txn: &CacheTransaction, version: EntryVersion) -> Option<StoredEntry> {
    match &txn.op {
        TxnOp::Replace { meta, body } => Some(StoredEntry {
            meta: (**meta).clone(),
            version,
            body: (**body).clone(),
        }),
        _ => None,
    }
}

/// The lookup answer with the epochs of the tests.
pub fn lookup(request: Option<StoredEntry>, public: Option<StoredEntry>) -> RqpInput {
    RqpInput::Lookup(Box::new(RqpLookup {
        request,
        public,
        request_epoch: REQUEST_EPOCH,
        public_epoch: PUBLIC_EPOCH,
        site_epoch: SITE_EPOCH,
    }))
}

/// A head of `exchange` from [`URL`] with neutral facts: no redirect,
/// every field seen, no credentials.
pub fn head(exchange: u64, status: u16, fields: &[FieldLine]) -> RqpInput {
    RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange: ExchangeId(exchange),
        status,
        fields: fields.to_vec(),
        final_url: URL.to_owned(),
        redirected: false,
        fields_visible: true,
        credentials: Credentials::Absent,
    }))
}

/// A body chunk of `exchange`.
pub fn chunk(exchange: u64, bytes: &[u8]) -> RqpInput {
    RqpInput::BodyChunk {
        exchange: ExchangeId(exchange),
        bytes: bytes.to_vec(),
    }
}

/// The end of the body of `exchange`.
pub const fn end(exchange: u64) -> RqpInput {
    RqpInput::BodyEnd {
        exchange: ExchangeId(exchange),
    }
}

/// The effects of an open that opened a session at `now`: the lookup, then
/// the timer of the lookup deadline (DL-238 L-2).
pub fn assert_lookup_opened(effects: &[RqpEffect], now: Now) {
    assert!(
        matches!(
            effects,
            [RqpEffect::Lookup { .. }, RqpEffect::ScheduleTimer(deadline)]
                if *deadline == Instant(now.mono.0 + HEAD_MS)
        ),
        "{effects:?}"
    );
}

/// An engine with `navigation`, one session to [`URL`] in [`P`] with
/// `nonce`, and the effects of its lookup answer `answer` at time 0.
pub fn sent(
    navigation: RqpConfig,
    nonce: Option<Nonce>,
    answer: RqpInput,
) -> (RqpEngine, SessionId, Vec<RqpEffect>) {
    let mut engine = RqpEngine::new(engine_config(navigation));
    let (id, effects) = engine.open(at(0), open_with(URL, nonce));
    assert_lookup_opened(&effects, at(0));
    let effects = engine.handle(at(0), id, answer);
    (engine, id, effects)
}

/// The whole response of `exchange` at time `ms`: head, one chunk (when
/// `body` is not empty) and the end; the effects of every input in order.
pub fn respond(
    engine: &mut RqpEngine,
    id: SessionId,
    ms: u64,
    exchange: u64,
    status: u16,
    fields: &[FieldLine],
    body: &[u8],
) -> Vec<RqpEffect> {
    let mut out = engine.handle(at(ms), id, head(exchange, status, fields));
    if !body.is_empty() {
        out.extend(engine.handle(at(ms), id, chunk(exchange, body)));
    }
    out.extend(engine.handle(at(ms), id, end(exchange)));
    out
}

/// The `Send` effects.
pub fn sends(effects: &[RqpEffect]) -> Vec<&rivqen_session::rqp::engine::RqpRequest> {
    effects
        .iter()
        .filter_map(|e| match e {
            RqpEffect::Send(request) => Some(request),
            _ => None,
        })
        .collect()
}

/// The `Cache` transactions.
pub fn writes(effects: &[RqpEffect]) -> Vec<&CacheTransaction> {
    effects
        .iter()
        .filter_map(|e| match e {
            RqpEffect::Cache(txn) => Some(&**txn),
            _ => None,
        })
        .collect()
}

/// The document of the one `Show` effect, if any.
pub fn shown(effects: &[RqpEffect]) -> Option<&[u8]> {
    effects.iter().find_map(|e| match e {
        RqpEffect::Show { document, .. } => Some(document.as_slice()),
        _ => None,
    })
}

/// The `Result` effects.
pub fn results(effects: &[RqpEffect]) -> Vec<(RqpOutcome, Option<rivqen_model::error::ErrorCode>)> {
    effects
        .iter()
        .filter_map(|e| match e {
            RqpEffect::Result { outcome, error, .. } => Some((*outcome, *error)),
            _ => None,
        })
        .collect()
}

/// The write of a session of [`P`] names the request writer with the
/// epochs of the opening lookup, and the epoch of `target`.
pub fn assert_request_writer(txn: &CacheTransaction, target: Partition) {
    assert_eq!(txn.pre.writer, Writer::request(P, REQUEST_EPOCH));
    assert_eq!(txn.pre.site_epoch, SITE_EPOCH);
    let target_epoch = match target {
        Partition::Public => PUBLIC_EPOCH,
        Partition::Scoped(_) => REQUEST_EPOCH,
    };
    assert_eq!(txn.pre.partition_epoch, target_epoch);
}
