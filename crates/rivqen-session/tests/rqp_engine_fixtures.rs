// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The run of the RQP client fixtures of the ledger through the event loop
//! of `rqp::engine` (WP-08 S4 T-01): open, lookup (S as a stored entry that
//! `record::stored_snapshot` reads back), the request, the response, the
//! body and its end. The run compares the `Result` effect, the delivery
//! (`Show`, `LoadUrl` or the fallback `Send`), the `Metric` effect, the
//! request fields and the content of a cache write with `expected.json`.
//!
//! The delivery of the engine (DL-234 (a)): `Show` for a stored or patched
//! outcome with `next: show` and for `next: keep`; the fallback `Send` for
//! `next: fallback-load`; `LoadUrl` for every other `next` (`show` of a
//! normal page or of a rejected full document, `webview-load`).
//!
//! DL-238 M-1: the engine shows a full document only when the response did
//! not come through a redirect (`redirected` of the context is false) and
//! the final URL parses to U of the request. For a fixture with the outcome
//! `stored`, `next: show` and a redirect or another final U, the expected
//! delivery is therefore `LoadUrl` (the web view loads the URL itself and
//! follows the redirect); the outcome, the code, the metric and the write
//! are compared with `expected.json` as for every other fixture. The rule
//! applies to exactly the fixtures of [`M1_LOAD_URL`]; the run checks that
//! list, so a new fixture of this kind shows up in a review. No fixture
//! changes.
//!
//! A fixture with `navigation: fallback` describes the fallback load: the
//! run first answers the request with a delta that fails check 1 or the
//! validation (`PATCH_INVALID` or another code), so that the engine sends
//! the fallback load, and then gives the response of the fixture to it.
//!
//! The ledger lists the fixtures; the only ids in this file are the ones
//! whose URL `rivqen_url::parse` rejects (the facade opens no session for
//! them): the exception of H-159 (`FX-RQ-C25-IDN-HOST`) and the user
//! information of H-68 (`FX-RQ-C25-USERINFO-REQUEST`, a normal page).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{EntryVersion, Epoch, Expect, StoredEntry, TxnOp};
use rivqen_diff::rqp::PatchLimits;
use rivqen_integrity::sha256;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_proto::fields::DELTA_MEDIA_TYPE;
use rivqen_proto::types::MAX_PATCH_BYTES;
use rivqen_session::common::{Deadlines, ExchangeId, Now};
use rivqen_session::rqp::engine::{
    RqpEffect, RqpEngine, RqpEngineConfig, RqpInput, RqpLookup, RqpOpen, RqpResponseHead,
};
use rivqen_session::rqp::record::{self, Freshness, RequestValues, VaryKey, WriteBasis, entry_key};
use rivqen_session::rqp::types::{Build, NewSnapshot, RqpConfig, RqpOutcome};
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::split_rqp;
use rivqen_testkit::fixtures::Fixture;
use rivqen_testkit::rqp_client::{self, ClientInputs, NavigationStep};
use rivqen_url::ParsedUrl;
use serde_json::Value;

/// The URLs that the core does not parse: H-159 (expects RQP) and H-68
/// (expects a normal page).
const IDN_EXCEPTION: &str = "FX-RQ-C25-IDN-HOST";
const USERINFO: &str = "FX-RQ-C25-USERINFO-REQUEST";
const CLIENT_FIXTURES: usize = 153;
/// The fixtures whose stored full document came through a redirect or from
/// another final U: the engine gives `LoadUrl` where `expected.json` says
/// `next: show` (DL-238 M-1, module documentation).
const M1_LOAD_URL: [&str; 6] = [
    "FX-RQ-C23-HTTP-FINAL-DEBUG-FLAG",
    "FX-RQ-C24-PUBLIC-REDIRECT",
    "FX-RQ-C24-PUBLIC-REDIRECT-SAME-URL",
    "FX-RQ-C25-FINAL-BACKSLASH-ALLOWED-HOST",
    "FX-RQ-C25-FINAL-DEFAULT-PORT",
    "FX-RQ-C25-FINAL-HOST-CASE",
];
const PUBLIC_ORIGIN: &str = "https://shop.example.com";
/// The buffer limit of the run: larger than every fixture body, so that the
/// checks of `decide` (the template and patch limits) decide.
const MAX_DOCUMENT: usize = 64 << 20;

fn request_partition() -> PartitionId {
    PartitionId::from_bytes([7; 32])
}

fn vary_key() -> VaryKey {
    VaryKey(Secret::new([3; 32]))
}

fn now(ms: u64) -> Now {
    Now {
        mono: Instant(ms),
        wall: UnixTime(1_800_000_000 + ms / 1_000),
    }
}

fn config_of(inputs: &ClientInputs) -> RqpEngineConfig {
    RqpEngineConfig {
        navigation: RqpConfig {
            allowlist: inputs.allowlist.clone(),
            build: if inputs.debug_build {
                Build::Debug
            } else {
                Build::Release
            },
            allow_http: inputs.allow_http,
            public_enabled: inputs.public_enabled,
            public_origins: if inputs.public_origin {
                vec![PUBLIC_ORIGIN.to_owned()]
            } else {
                Vec::new()
            },
            authenticated_cache: false,
            limits: PatchLimits::new(MAX_PATCH_BYTES, TemplateLimits::default()),
        },
        max_document_bytes: MAX_DOCUMENT,
        max_sessions: 1,
        deadlines: Deadlines {
            head_ms: 1_000,
            total_ms: 5_000,
            progress_ms: 5_000,
        },
    }
}

fn credentials_of(value: Option<bool>) -> Credentials {
    match value {
        Some(true) => Credentials::Present,
        Some(false) => Credentials::Absent,
        None => Credentials::Unknown,
    }
}

/// S of the fixture as the stored entry that a commit of its full
/// document writes, or the reason why no such entry exists.
fn stored_s(inputs: &ClientInputs, url: &ParsedUrl) -> Result<Option<StoredEntry>, String> {
    let Some(s) = inputs.snapshot.as_ref() else {
        return Ok(None);
    };
    let partition = if s.public {
        Partition::Public
    } else {
        Partition::Scoped(request_partition())
    };
    let analysis = split_rqp(&s.page, &TemplateLimits::default())
        .map_err(|e| format!("split_rqp of the snapshot page: {e:?}"))?;
    let snapshot = NewSnapshot {
        partition,
        url: url.binding_url().to_owned(),
        original: s.page.clone(),
        analysis,
        meta: s.meta.clone(),
        from_delta: false,
    };
    let basis = WriteBasis {
        request_partition: request_partition(),
        target: partition,
        key: entry_key(partition, url),
        request_epoch: Epoch(1),
        target_epoch: Epoch(1),
        site_epoch: Epoch(1),
        expect: Expect::Absent,
    };
    let freshness = Freshness::Response {
        fields: &[],
        request_time: UnixTime(1_700_000_000),
        response_time: UnixTime(1_700_000_000),
    };
    let values = RequestValues {
        session_fields: &[],
        platform_fields: &[],
    };
    let txn = record::commit(
        &basis,
        &snapshot,
        url.host(),
        freshness,
        &values,
        &vary_key(),
    )
    .ok_or("no transaction for S")?;
    match txn.op {
        TxnOp::Replace { meta, body } => Ok(Some(StoredEntry {
            meta: *meta,
            version: EntryVersion(1),
            body: *body,
        })),
        other => Err(format!("the commit of S is not a replace: {other:?}")),
    }
}

/// What the engine did with the response of the fixture.
struct Run {
    /// The last `Result` of the call of the end of the body, or `None`.
    result: Option<(RqpOutcome, Option<&'static str>)>,
    /// `show`, `keep`, `fallback-load` or `load-url`.
    delivery: &'static str,
    /// The `Show` document.
    document: Option<Vec<u8>>,
    metric: bool,
    /// The request fields of the `Send` that the fixture response answers,
    /// or `None` when the engine sent nothing.
    request: Option<Vec<FieldLine>>,
    /// The replace of a cache write.
    replace: Option<StoredEntry>,
    /// `replaced` of the last `Result` (DL-238 CR-3).
    replaced: bool,
}

fn head_of(exchange: ExchangeId, inputs: &ClientInputs) -> RqpInput {
    RqpInput::ResponseHead(Box::new(RqpResponseHead {
        exchange,
        status: inputs.status,
        fields: inputs.response_fields.clone(),
        final_url: inputs.final_url.clone(),
        redirected: inputs.redirected,
        fields_visible: inputs.fields_visible,
        credentials: credentials_of(inputs.credentials),
    }))
}

/// The answer to the request before the fallback load: a delta that the
/// client rejects (no S: check 1; with S: an empty object fails the schema),
/// so the next step is the fallback load.
fn rejected_delta(exchange: ExchangeId, inputs: &ClientInputs) -> Vec<RqpInput> {
    vec![
        RqpInput::ResponseHead(Box::new(RqpResponseHead {
            exchange,
            status: 200,
            fields: vec![FieldLine::new("content-type", DELTA_MEDIA_TYPE)],
            final_url: inputs.url.clone(),
            redirected: false,
            fields_visible: true,
            credentials: Credentials::Absent,
        })),
        RqpInput::BodyChunk {
            exchange,
            bytes: b"{}".to_vec(),
        },
        RqpInput::BodyEnd { exchange },
    ]
}

fn first_send(effects: &[RqpEffect]) -> Option<(ExchangeId, Vec<FieldLine>, bool)> {
    effects.iter().find_map(|e| match e {
        RqpEffect::Send(r) => Some((r.exchange, r.fields.clone(), r.fallback)),
        _ => None,
    })
}

fn run(inputs: &ClientInputs, url: ParsedUrl) -> Result<Run, String> {
    let s = stored_s(inputs, &url)?;
    let s_page = inputs.snapshot.as_ref().map(|s| s.page.clone());
    let mut engine = RqpEngine::new(config_of(inputs));
    let open = RqpOpen {
        url,
        partition: request_partition(),
        nonce: Some(inputs.nonce),
        platform_fields: Vec::new(),
        vary_key: vary_key(),
    };
    let (id, effects) = engine.open(now(0), open);
    if effects == [RqpEffect::LoadUrl, RqpEffect::Closed] {
        return Ok(Run {
            result: None,
            delivery: "load-url",
            document: None,
            metric: false,
            request: None,
            replace: None,
            replaced: false,
        });
    }
    let public = s
        .as_ref()
        .is_some_and(|e| e.meta.partition == Partition::Public);
    let answer = RqpLookup {
        request: s.clone().filter(|_| !public),
        public: s.filter(|_| public),
        request_epoch: Epoch(1),
        public_epoch: Epoch(1),
        site_epoch: Epoch(1),
    };
    let effects = engine.handle(now(1), id, RqpInput::Lookup(Box::new(answer)));
    let Some(mut send) = first_send(&effects) else {
        return Err(format!("no request after the lookup: {effects:?}"));
    };
    if inputs.step == NavigationStep::Fallback {
        let mut effects = Vec::new();
        for input in rejected_delta(send.0, inputs) {
            effects.extend(engine.handle(now(2), id, input));
        }
        send = first_send(&effects)
            .filter(|(_, _, fallback)| *fallback)
            .ok_or_else(|| format!("no fallback load: {effects:?}"))?;
    }
    let exchange = send.0;
    let mut effects = engine.handle(now(3), id, head_of(exchange, inputs));
    if !inputs.body.is_empty() {
        effects.extend(engine.handle(
            now(3),
            id,
            RqpInput::BodyChunk {
                exchange,
                bytes: inputs.body.clone(),
            },
        ));
    }
    effects.extend(engine.handle(now(4), id, RqpInput::BodyEnd { exchange }));
    let last = effects.iter().rev().find_map(|e| match e {
        RqpEffect::Result {
            outcome,
            error,
            replaced,
        } => Some((
            (*outcome, error.map(rivqen_model::error::ErrorCode::as_str)),
            *replaced,
        )),
        _ => None,
    });
    let result = last.map(|(result, _)| result);
    let document = effects.iter().find_map(|e| match e {
        RqpEffect::Show { document, .. } => Some(document.clone()),
        _ => None,
    });
    let delivery = if effects
        .iter()
        .any(|e| matches!(e, RqpEffect::Send(r) if r.fallback))
    {
        "fallback-load"
    } else if document.is_some() {
        if result.is_some_and(|(o, _)| o == RqpOutcome::NotModified)
            && document.as_deref() == s_page.as_deref()
        {
            "keep"
        } else {
            "show"
        }
    } else if effects.contains(&RqpEffect::LoadUrl) {
        "load-url"
    } else {
        "none"
    };
    let replace = effects.iter().find_map(|e| match e {
        RqpEffect::Cache(txn) => match &txn.op {
            TxnOp::Replace { meta, body } => Some(StoredEntry {
                meta: (**meta).clone(),
                version: EntryVersion(2),
                body: (**body).clone(),
            }),
            _ => None,
        },
        _ => None,
    });
    Ok(Run {
        result,
        delivery,
        document,
        metric: effects.iter().any(|e| matches!(e, RqpEffect::Metric(_))),
        request: Some(send.1),
        replace,
        replaced: last.is_some_and(|(_, replaced)| replaced),
    })
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn outcome_text(outcome: RqpOutcome) -> &'static str {
    match outcome {
        RqpOutcome::Stored => "stored",
        RqpOutcome::Patched => "patched",
        RqpOutcome::Normal => "normal",
        RqpOutcome::NotModified => "not-modified",
        RqpOutcome::Rejected => "rejected",
        _ => "unknown-outcome",
    }
}

fn lines(fields: &[FieldLine]) -> Vec<String> {
    fields
        .iter()
        .map(|f| format!("{}: {}", f.name, f.value))
        .collect()
}

/// DL-238 M-1: the response came through a redirect, or its final URL is
/// not U of the request (it does not parse, or it parses to another U).
fn redirect_or_other_u(inputs: &ClientInputs) -> bool {
    let request = rivqen_url::parse(&inputs.url).ok();
    let last = rivqen_url::parse(&inputs.final_url).ok();
    inputs.redirected
        || match (request, last) {
            (Some(request), Some(last)) => request.binding_url() != last.binding_url(),
            _ => true,
        }
}

/// Every difference between the run and `expected.json` of `fixture`.
/// `m1` collects the ids of the fixtures that the rule of DL-238 M-1
/// changes.
fn compare(
    fixture: &Fixture,
    inputs: &ClientInputs,
    got: &Run,
    diffs: &mut Vec<String>,
    m1: &mut Vec<String>,
) {
    let id = &fixture.id;
    let want = fixture.client_result().unwrap();
    let mut diff = |member: &str, want: String, got: String| {
        if want != got {
            diffs.push(format!("{id}: {member}: expected {want}, got {got}"));
        }
    };
    // No session: the engine gives no `Result`, which is the outcome
    // `normal` with no code.
    let (outcome, error) = got
        .result
        .map_or(("normal", None), |(o, e)| (outcome_text(o), e));
    diff("outcome", want.outcome.clone(), outcome.to_owned());
    diff(
        "error",
        format!("{:?}", want.error.as_deref()),
        format!("{error:?}"),
    );
    // DL-238 CR-3: the S of a fixture is a stored entry that a commit
    // wrote, so it reads back; only `stored` over it replaces it.
    diff(
        "replaced",
        (outcome == "stored" && inputs.snapshot.is_some()).to_string(),
        got.replaced.to_string(),
    );
    let delivery = match (want.outcome.as_str(), want.next.as_deref()) {
        ("stored", Some("show")) if redirect_or_other_u(inputs) => {
            m1.push(id.clone());
            "load-url"
        }
        ("stored" | "patched", Some("show")) => "show",
        (_, Some("keep")) => "keep",
        (_, Some("fallback-load")) => "fallback-load",
        _ => "load-url",
    };
    diff("delivery", delivery.to_owned(), got.delivery.to_owned());
    diff(
        "metric",
        (want.metric == Value::Bool(true)).to_string(),
        got.metric.to_string(),
    );
    // The request of the exchange that the fixture response answers, byte
    // for byte when it carries RQP fields (rqp_fixtures_requests compares
    // the requests without RQP fields).
    if let Some(request) = &got.request {
        let rqp = inputs
            .request_fields
            .iter()
            .any(|f| f.name.to_ascii_lowercase().starts_with("rq-"));
        if rqp {
            diff(
                "request",
                format!("{:?}", lines(&inputs.request_fields)),
                format!("{:?}", lines(request)),
            );
        }
    }
    let snap_want = want.snapshot.as_ref();
    let text = |key: &str| {
        snap_want
            .and_then(|s| str_of(s, key))
            .unwrap_or("")
            .to_owned()
    };
    match (want.outcome.as_str(), got.document.as_ref()) {
        ("stored", Some(document)) => diff(
            "show",
            "the response body".to_owned(),
            if *document == inputs.body {
                "the response body"
            } else {
                "other bytes"
            }
            .to_owned(),
        ),
        ("patched", Some(document)) => diff(
            "show.document_sha256",
            text("document_sha256"),
            sha256(document).to_b64u(),
        ),
        _ => {}
    }
    if let Some(entry) = &got.replace {
        diff(
            "write.document_sha256",
            text("document_sha256"),
            sha256(entry.body.page.as_slice()).to_b64u(),
        );
        diff(
            "write.page_revision",
            text("page_revision"),
            entry
                .meta
                .validators
                .rqp
                .as_ref()
                .map(|m| m.page_revision.to_string())
                .unwrap_or_default(),
        );
        diff(
            "write.partition",
            text("partition"),
            match entry.meta.partition {
                Partition::Public => "public",
                Partition::Scoped(_) => "request",
            }
            .to_owned(),
        );
    }
}

#[test]
fn rqp_engine_fixtures_pass() {
    let ledger = rqp_client::ledger().unwrap_or_else(|e| panic!("{e}"));
    let mut diffs = Vec::new();
    let mut m1 = Vec::new();
    let (mut compared, mut not_parsed, mut writes) = (0, Vec::new(), 0);
    let mut deliveries = std::collections::BTreeMap::new();
    for entry in ledger.entries() {
        let fixture = rqp_client::client_fixture(&entry.id).unwrap_or_else(|e| panic!("{e}"));
        let inputs = rqp_client::client_inputs(fixture).unwrap_or_else(|e| panic!("{e}"));
        let Ok(url) = rivqen_url::parse(&inputs.url) else {
            not_parsed.push(fixture.id.clone());
            continue;
        };
        match run(&inputs, url) {
            Ok(got) => {
                writes += usize::from(got.replace.is_some());
                *deliveries.entry(got.delivery).or_insert(0) += 1;
                compare(fixture, &inputs, &got, &mut diffs, &mut m1);
            }
            Err(e) => diffs.push(format!("{}: {e}", fixture.id)),
        }
        compared += 1;
    }
    assert_eq!(not_parsed, [IDN_EXCEPTION, USERINFO]);
    assert_eq!(m1, M1_LOAD_URL, "the fixtures of DL-238 M-1");
    assert_eq!(compared, CLIENT_FIXTURES - 2, "every fixture with a URL");
    assert!(writes > 0, "the run checks cache writes");
    // Every kind of delivery is in the run.
    for kind in ["show", "keep", "fallback-load", "load-url"] {
        assert!(
            deliveries.get(kind).copied().unwrap_or(0) > 0,
            "{kind}: {deliveries:?}"
        );
    }
    assert!(
        diffs.is_empty(),
        "{} differences:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn rqp_engine_fixtures_without_a_parsed_url_expect_no_session() {
    // The facade opens no session for a URL that does not parse; the
    // fixture of H-68 expects a normal page, the one of H-159 is the
    // exception of rqp_fixtures.rs.
    let fixture = rqp_client::client_fixture(USERINFO).unwrap();
    let want = fixture.client_result().unwrap();
    assert_eq!(want.outcome, "normal");
    assert_eq!(want.error, None);
}
