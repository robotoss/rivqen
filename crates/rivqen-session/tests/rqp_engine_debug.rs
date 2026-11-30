// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The `Debug` texts of the RQP engine types are exact and hold no URL,
//! host, path, field value, nonce or page byte (WP-08 S4, error and
//! logging rules).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_engine_support;
mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::time::Instant;
use rivqen_session::common::{ExchangeId, TransportError};
use rivqen_session::rqp::engine::{RqpEffect, RqpEngine, RqpInput, RqpRequest, RqpResponseHead};
use rivqen_session::rqp::record::entry_key;
use rivqen_session::rqp::types::RqpOutcome;
use rqp_engine_support::{
    PUBLIC_EPOCH, REQUEST_EPOCH, SITE_EPOCH, at, engine_config, entry_of, lookup, open_with,
    respond, sent,
};
use rqp_navigation_support::{P, URL, config, fields, nonce, public_config, snapshot, url};

/// The text of an engine with one session and the default configuration.
const ENGINE: &str = "RqpEngine { config: RqpEngineConfig { navigation: RqpConfig { allowlist: 1, \
    build: Release, allow_http: false, public_enabled: false, public_origins: 0, \
    authenticated_cache: false, .. }, max_document_bytes: 1048576, max_sessions: 4, \
    deadlines: Deadlines { head_ms: 1000, total_ms: 5000, progress_ms: 5000 } }, next_id: 1, \
    sessions: {SessionId(0): Session { state: \"STATE\", sends: SENDS, shown: false, \
    result_given: false, .. }} }";

/// Text that no log line of the engine may hold.
const SECRETS: [&str; 6] = [
    "shop.example",
    "catalog",
    "value-1234",
    "x-secret",
    "FX-RQ",
    "rq-",
];

fn assert_clean(text: &str) {
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[test]
fn rqp_engine_debug_open_has_exact_text() {
    let mut open = open_with(URL, Some(nonce()));
    open.platform_fields = vec![FieldLine::new("x-secret", "value-1234")];
    let text = format!("{open:?}");
    assert_eq!(
        text,
        "RqpOpen { url: ParsedUrl { scheme: Https, len: 32, .. }, partition: PartitionId(01010101), nonce: true, platform_fields: 1, .. }"
    );
    assert_clean(&text);
    let text = format!("{:?}", open_with(URL, None));
    assert_eq!(
        text,
        "RqpOpen { url: ParsedUrl { scheme: Https, len: 32, .. }, partition: PartitionId(01010101), nonce: false, platform_fields: 0, .. }"
    );
}

#[test]
fn rqp_engine_debug_lookup_has_exact_text() {
    let s = snapshot("FX-RQ-C32-NONCE-ACCEPTED", Partition::Scoped(P));
    let RqpInput::Lookup(full) = lookup(
        Some(entry_of(&s, &[])),
        Some(entry_of(
            &snapshot("FX-RQ-C27-PUBLIC-SNAPSHOT-304", Partition::Public),
            &[],
        )),
    ) else {
        panic!("a lookup");
    };
    let text = format!("{full:?}");
    assert_eq!(
        text,
        "RqpLookup { request: Some(EntryVersion(7)), public: Some(EntryVersion(7)), request_epoch: Epoch(11), public_epoch: Epoch(12), site_epoch: Epoch(13) }"
    );
    assert_clean(&text);
    let RqpInput::Lookup(empty) = lookup(None, None) else {
        panic!("a lookup");
    };
    assert_eq!(
        format!("{empty:?}"),
        "RqpLookup { request: None, public: None, request_epoch: Epoch(11), public_epoch: Epoch(12), site_epoch: Epoch(13) }"
    );
    assert_eq!(empty.request_epoch, REQUEST_EPOCH);
    assert_eq!(empty.public_epoch, PUBLIC_EPOCH);
    assert_eq!(empty.site_epoch, SITE_EPOCH);
}

#[test]
fn rqp_engine_debug_response_head_has_exact_text() {
    let head = RqpResponseHead {
        exchange: ExchangeId(3),
        status: 304,
        fields: vec![FieldLine::new("x-secret", "value-1234")],
        final_url: URL.to_owned(),
        redirected: true,
        fields_visible: false,
        credentials: Credentials::Unknown,
    };
    let text = format!("{head:?}");
    assert_eq!(
        text,
        "RqpResponseHead { exchange: ExchangeId(3), status: 304, fields: 1, redirected: true, fields_visible: false, credentials: Unknown, .. }"
    );
    assert_clean(&text);
}

#[test]
fn rqp_engine_debug_input_has_exact_text() {
    let exchange = ExchangeId(2);
    let secret = FieldLine::new("x-secret", "value-1234");
    let head = RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange,
        status: 200,
        fields: vec![secret],
        final_url: URL.to_owned(),
        redirected: false,
        fields_visible: true,
        credentials: Credentials::Absent,
    }));
    let inputs = [
        (
            lookup(None, None),
            "Lookup(RqpLookup { request: None, public: None, request_epoch: Epoch(11), public_epoch: Epoch(12), site_epoch: Epoch(13) })",
        ),
        (
            head,
            "ResponseHead(RqpResponseHead { exchange: ExchangeId(2), status: 200, fields: 1, redirected: false, fields_visible: true, credentials: Absent, .. })",
        ),
        (
            RqpInput::BodyChunk {
                exchange,
                bytes: b"catalog page".to_vec(),
            },
            "BodyChunk { exchange: ExchangeId(2), len: 12 }",
        ),
        (
            RqpInput::BodyEnd { exchange },
            "BodyEnd { exchange: ExchangeId(2) }",
        ),
        (
            RqpInput::TransportFailed {
                exchange,
                error: TransportError::Tls,
            },
            "TransportFailed { exchange: ExchangeId(2), error: Tls }",
        ),
        (RqpInput::Tick, "Tick"),
        (RqpInput::Destroy, "Destroy"),
    ];
    for (input, expected) in inputs {
        let text = format!("{input:?}");
        assert_eq!(text, expected);
        assert_clean(&text);
    }
}

#[test]
fn rqp_engine_debug_request_has_exact_text() {
    let request = RqpRequest {
        exchange: ExchangeId(1),
        fields: vec![FieldLine::new("x-secret", "value-1234")],
        fallback: true,
    };
    let text = format!("{request:?}");
    assert_eq!(
        text,
        "RqpRequest { exchange: ExchangeId(1), fields: 1, fallback: true }"
    );
    assert_clean(&text);
}

#[test]
fn rqp_engine_debug_effects_have_exact_text() {
    let mut engine = RqpEngine::new(engine_config(public_config()));
    let (_, open) = engine.open(at(0), open_with(URL, Some(nonce())));
    let effects = [
        open[0].clone(),
        RqpEffect::Send(RqpRequest {
            exchange: ExchangeId(0),
            fields: Vec::new(),
            fallback: false,
        }),
        RqpEffect::Show {
            document: b"catalog page".to_vec(),
            fields: vec![FieldLine::new("content-security-policy", "secret-nonce")],
        },
        RqpEffect::LoadUrl,
        RqpEffect::Metric(ErrorCode::PatchContentRejected),
        RqpEffect::ScheduleTimer(Instant(1_000)),
        RqpEffect::Result {
            outcome: RqpOutcome::Rejected,
            error: Some(ErrorCode::PatchInvalid),
            replaced: false,
        },
        RqpEffect::Result {
            outcome: RqpOutcome::Normal,
            error: None,
            replaced: false,
        },
        RqpEffect::Result {
            outcome: RqpOutcome::Stored,
            error: None,
            replaced: true,
        },
        RqpEffect::Closed,
    ];
    let texts: Vec<String> = effects.iter().map(|e| format!("{e:?}")).collect();
    let (request, public) = (
        entry_key(Partition::Scoped(P), &url(URL)),
        entry_key(Partition::Public, &url(URL)),
    );
    assert_eq!(
        texts,
        [
            format!(
                "Lookup {{ request: (Scoped(PartitionId(01010101)), {request:?}), \
                 public: Some((Public, {public:?})) }}"
            ),
            "Send(RqpRequest { exchange: ExchangeId(0), fields: 0, fallback: false })".to_owned(),
            "Show { len: 12, fields: 1 }".to_owned(),
            "LoadUrl".to_owned(),
            "Metric(PatchContentRejected)".to_owned(),
            "ScheduleTimer(Instant(1000))".to_owned(),
            "Result { outcome: Rejected, error: Some(PatchInvalid), replaced: false }".to_owned(),
            "Result { outcome: Normal, error: None, replaced: false }".to_owned(),
            "Result { outcome: Stored, error: None, replaced: true }".to_owned(),
            "Closed".to_owned(),
        ]
    );
    for text in &texts {
        assert_clean(text);
    }
}

#[test]
fn rqp_engine_debug_cache_effect_has_exact_text() {
    let (mut engine, id, _) = sent(config(), Some(nonce()), lookup(None, None));
    let effects = respond(
        &mut engine,
        id,
        1,
        0,
        200,
        &fields("FX-RQ-C05-TYPE-UPPERCASE"),
        &rqp_navigation_support::body("FX-RQ-C05-TYPE-UPPERCASE"),
    );
    let cache = effects
        .iter()
        .find(|e| matches!(e, RqpEffect::Cache(_)))
        .expect("a write");
    assert_eq!(format!("{cache:?}"), "Cache(..)");
}

#[test]
fn rqp_engine_debug_engine_shows_the_state_of_each_session() {
    let mut engine = RqpEngine::new(engine_config(config()));
    let (id, _) = engine.open(at(0), open_with(URL, Some(nonce())));
    let waiting = format!("{engine:?}");
    assert_eq!(
        waiting,
        ENGINE.replace("STATE", "Lookup").replace("SENDS", "0")
    );
    assert_clean(&waiting);
    engine.handle(at(0), id, lookup(None, None));
    let network = format!("{engine:?}");
    assert_eq!(
        network,
        ENGINE.replace("STATE", "Network").replace("SENDS", "1")
    );
    assert_clean(&network);
}
