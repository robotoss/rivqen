// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The run of the RQP client fixtures of the ledger through the navigation
//! of the session (WP-08 S3, T-03 and T-04): `plan_request` against
//! `request` and `decide` against `result` of every `expected.json`.
//!
//! The ledger lists the fixtures; no list of fixture ids is in this file but
//! the one named exception of H-159 (`FX-RQ-C25-IDN-HOST`): the core rejects
//! an IDN host, so it opens no RQP (`rivqen_url::parse` fails; the page is a
//! normal page).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::match_wildcard_for_single_variants,
    clippy::too_many_lines
)]

use rivqen_cache::header::CacheControl;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::EntryVersion;
use rivqen_diff::rqp::PatchLimits;
use rivqen_integrity::sha256;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_proto::fields::DELTA_MEDIA_TYPE;
use rivqen_proto::types::{BlockFormat, MAX_BLOCK_BYTES, MAX_PATCH_BYTES};
use rivqen_session::rqp::navigation::{decide, plan_request};
use rivqen_session::rqp::types::{
    Build, Decision, Next, RequestPlan, ResponseView, RqpConfig, RqpOutcome, StoredRqp,
};
use rivqen_template::limits::TemplateLimits;
use rivqen_template::rqp::split_rqp;
use rivqen_testkit::fixtures::Fixture;
use rivqen_testkit::rqp_client::{self, ClientInputs, NavigationStep, canonical_url};
use serde_json::Value;

/// H-159: the core rejects an IDN host, so this fixture opens no RQP.
const IDN_EXCEPTION: &str = "FX-RQ-C25-IDN-HOST";
const CLIENT_FIXTURES: usize = 153;
const PUBLIC_ORIGIN: &str = "https://shop.example.com";

fn request_partition() -> PartitionId {
    PartitionId::from_bytes([7; 32])
}

/// Everything that the navigation takes for one fixture.
struct Case {
    fixture: &'static Fixture,
    inputs: ClientInputs,
    config: RqpConfig,
    snapshot: Option<StoredRqp>,
}

fn config_of(inputs: &ClientInputs) -> RqpConfig {
    RqpConfig {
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
    }
}

fn load(fixture: &'static Fixture) -> Result<Case, String> {
    let id = &fixture.id;
    let inputs = rqp_client::client_inputs(fixture).map_err(|e| format!("{id}: {e}"))?;
    let config = config_of(&inputs);
    let snapshot = inputs
        .snapshot
        .as_ref()
        .map(|s| -> Result<StoredRqp, String> {
            let analysis = split_rqp(&s.page, &TemplateLimits::default())
                .map_err(|e| format!("{id}: split_rqp of the snapshot page: {e:?}"))?;
            Ok(StoredRqp {
                partition: if s.public {
                    Partition::Public
                } else {
                    Partition::Scoped(request_partition())
                },
                url: canonical_url(&inputs.url).map_err(|e| format!("{id}: {e}"))?,
                original: s.page.clone(),
                analysis,
                meta: s.meta.clone(),
                version: EntryVersion(1),
                stored_cache_control: CacheControl::default(),
            })
        })
        .transpose()?;
    Ok(Case {
        fixture,
        inputs,
        config,
        snapshot,
    })
}

fn all_cases() -> Vec<Case> {
    let ledger = rqp_client::ledger().unwrap_or_else(|e| panic!("{e}"));
    ledger
        .entries()
        .map(|entry| {
            let fixture = rqp_client::client_fixture(&entry.id).unwrap_or_else(|e| panic!("{e}"));
            load(fixture).unwrap_or_else(|e| panic!("{e}"))
        })
        .collect()
}

/// The plan of a request that carries no RQP field: the adapter makes it
/// when the core cannot parse the URL (IDN host, user information). Such a
/// URL has no U, so `url` is empty: `decide` reads no response of a plan
/// without RQP fields.
fn plain_plan() -> RequestPlan {
    RequestPlan {
        fields: Vec::new(),
        rqp: false,
        offered_delta: false,
        nonce: None,
        if_none_match: None,
        fallback: false,
        url: String::new(),
    }
}

/// The request of the fixture; `None` when the core cannot parse its URL
/// (`plan_request` takes a parsed URL).
fn plan_of(case: &Case) -> Option<RequestPlan> {
    let url = rivqen_url::parse(&case.inputs.url).ok()?;
    Some(plan_request(
        &case.config,
        &url,
        request_partition(),
        case.snapshot.as_ref(),
        Some(case.inputs.nonce),
        case.inputs.step == NavigationStep::Fallback,
    ))
}

fn credentials_of(value: Option<bool>) -> Credentials {
    match value {
        Some(true) => Credentials::Present,
        Some(false) => Credentials::Absent,
        None => Credentials::Unknown,
    }
}

/// The response of the fixture as the adapter gives it. `redirected` is
/// only the flag of the context: `decide` itself counts a final U that is
/// not U of the request as a redirect (H-67, DL-233 L-4), so the run checks
/// that rule of the core (the reference model compares the two URL
/// strings, `redirected` of `tools/rqp-protocol/src/client.mjs`).
fn decision_of(case: &Case, plan: &RequestPlan) -> Decision {
    let view = ResponseView {
        final_url: &case.inputs.final_url,
        redirected: case.inputs.redirected,
        status: case.inputs.status,
        fields: &case.inputs.response_fields,
        body: &case.inputs.body,
        fields_visible: case.inputs.fields_visible,
        credentials: credentials_of(case.inputs.credentials),
        partition_changed: false,
    };
    decide(
        &case.config,
        plan,
        request_partition(),
        case.snapshot.as_ref(),
        &view,
    )
}

fn lines(fields: &[FieldLine]) -> Vec<String> {
    fields
        .iter()
        .map(|f| format!("{}: {}", f.name, f.value))
        .collect()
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

fn next_text(next: Next) -> &'static str {
    match next {
        Next::Show => "show",
        Next::FallbackLoad => "fallback-load",
        Next::WebviewLoad => "webview-load",
        Next::Keep => "keep",
        _ => "unknown-next",
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// Every difference between the decision and `expected.result`.
fn compare(case: &Case, got: &Decision, diffs: &mut Vec<String>) {
    let id = &case.fixture.id;
    let want = case.fixture.client_result().unwrap();
    let mut diff = |member: &str, want: String, got: String| {
        if want != got {
            diffs.push(format!("{id}: {member}: expected {want}, got {got}"));
        }
    };
    diff(
        "outcome",
        want.outcome.clone(),
        outcome_text(got.outcome).to_owned(),
    );
    diff(
        "error",
        format!("{:?}", want.error),
        format!(
            "{:?}",
            got.error.map(rivqen_model::error::ErrorCode::as_str)
        ),
    );
    diff(
        "next",
        format!("{:?}", want.next),
        format!("{:?}", Some(next_text(got.next))),
    );
    diff("metric", want.metric.to_string(), got.metric.to_string());
    let Some(snap_want) = want.snapshot.as_ref() else {
        diff(
            "snapshot",
            "none".to_owned(),
            if got.snapshot.is_some() {
                "some"
            } else {
                "none"
            }
            .to_owned(),
        );
        return;
    };
    let Some(snap) = got.snapshot.as_ref() else {
        diff("snapshot", "some".to_owned(), "none".to_owned());
        return;
    };
    let text = |key: &str| str_of(snap_want, key).unwrap_or("").to_owned();
    diff("snapshot.url", text("url"), snap.url.clone());
    diff(
        "snapshot.partition",
        text("partition"),
        match snap.partition {
            Partition::Public => "public".to_owned(),
            _ => "request".to_owned(),
        },
    );
    diff(
        "snapshot.template_revision",
        text("template_revision"),
        snap.meta.template_revision.to_string(),
    );
    diff(
        "snapshot.page_revision",
        text("page_revision"),
        snap.meta.page_revision.to_string(),
    );
    diff(
        "snapshot.document_sha256",
        text("document_sha256"),
        sha256(&snap.original).to_b64u(),
    );
    let blocks: Vec<Value> = snap_want
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    diff(
        "snapshot.blocks.len",
        blocks.len().to_string(),
        snap.meta.blocks.len().to_string(),
    );
    for (i, (b, g)) in blocks.iter().zip(&snap.meta.blocks).enumerate() {
        let format = match g.format {
            BlockFormat::Html => "html",
            _ => "json",
        };
        diff(
            &format!("snapshot.blocks[{i}].id"),
            str_of(b, "id").unwrap_or("").to_owned(),
            g.id.to_string(),
        );
        diff(
            &format!("snapshot.blocks[{i}].format"),
            str_of(b, "format").unwrap_or("").to_owned(),
            format.to_owned(),
        );
        diff(
            &format!("snapshot.blocks[{i}].sha256"),
            str_of(b, "sha256").unwrap_or("").to_owned(),
            g.sha256.to_b64u(),
        );
    }
}

#[test]
fn rqp_fixtures_load_all() {
    let cases = all_cases();
    assert_eq!(
        cases.len(),
        CLIENT_FIXTURES,
        "the ledger lists 153 fixtures"
    );
    // The default template limits are the client limits of the README.
    assert_eq!(TemplateLimits::default().max_block_bytes(), MAX_BLOCK_BYTES);
    let unparsable: Vec<&str> = cases
        .iter()
        .filter(|c| rivqen_url::parse(&c.inputs.url).is_err())
        .map(|c| c.fixture.id.as_str())
        .collect();
    // The core rejects an IDN host (H-159) and user information (H-68):
    // no RQP request. Only the IDN fixture expects RQP (the exception).
    assert_eq!(unparsable, [IDN_EXCEPTION, "FX-RQ-C25-USERINFO-REQUEST"]);
    for case in cases
        .iter()
        .filter(|c| rivqen_url::parse(&c.inputs.url).is_err())
    {
        let rqp_fields = case
            .inputs
            .request_fields
            .iter()
            .any(|f| f.name.starts_with("rq-"));
        assert_eq!(
            rqp_fields,
            case.fixture.id == IDN_EXCEPTION,
            "{}: only the IDN fixture expects RQP fields",
            case.fixture.id
        );
    }
}

#[test]
fn rqp_fixtures_idn_host_opens_no_rqp() {
    let case = all_cases()
        .into_iter()
        .find(|c| c.fixture.id == IDN_EXCEPTION)
        .unwrap();
    assert!(rivqen_url::parse(&case.inputs.url).is_err());
    // The adapter cannot make a plan: the request carries no RQP field.
    let got = decide_core(&case, &plain_plan());
    assert_eq!(got.outcome, RqpOutcome::Normal);
    assert_eq!(got.error, None);
    assert!(got.snapshot.is_none());
    assert!(got.patch.is_none());
    assert!(!got.metric);
    assert!(
        matches!(got.next, Next::Show | Next::WebviewLoad),
        "a normal page: {:?}",
        got.next
    );
}

fn decide_core(case: &Case, plan: &RequestPlan) -> Decision {
    decision_of(case, plan)
}

/// The RQP request fields that the harness compares exactly
/// (`RQP_REQUEST_FIELDS` of `tools/rqp-protocol/check.mjs`).
const RQP_REQUEST_FIELDS: [&str; 5] = [
    "rq-version",
    "rq-capabilities",
    "if-none-match",
    "rq-have",
    "rq-nonce",
];

/// The combined value of the lines of `name` (ASCII case-insensitive),
/// joined with `", "`; `None` without a line.
fn combined(fields: &[FieldLine], name: &str) -> Option<String> {
    let values: Vec<&str> = fields
        .iter()
        .filter(|f| f.is(name))
        .map(|f| f.value.as_str())
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

/// The `Accept` lines list the delta media type (the harness question
/// "does `Accept` list the delta media type"). The test reads the media
/// ranges of the combined value: a range of the delta media type counts
/// unless a parameter `q` has the weight 0 (`q=0`, `q=0.0`, `q=0.00`,
/// `q=0.000`, ASCII case-insensitive name; RFC 9110 section 12.4.2: "not
/// acceptable"). It is used only for the requests without RQP fields,
/// whose expected `Accept` is `text/html`.
fn accepts_delta(fields: &[FieldLine]) -> bool {
    combined(fields, "accept").is_some_and(|value| {
        value.split(',').any(|range| {
            let mut parts = range.split(';');
            parts
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(DELTA_MEDIA_TYPE))
                && !parts.any(is_zero_weight)
        })
    })
}

/// A media range parameter `q` with the weight 0 (RFC 9110 section
/// 12.4.2: `"0" [ "." 0*3("0") ]`).
fn is_zero_weight(parameter: &str) -> bool {
    let Some((name, value)) = parameter.split_once('=') else {
        return false;
    };
    let value = value.trim();
    name.trim().eq_ignore_ascii_case("q")
        && value.strip_prefix('0').is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix('.')
                    .is_some_and(|zeros| zeros.len() <= 3 && zeros.bytes().all(|b| b == b'0'))
        })
}

#[test]
fn rqp_fixtures_accept_with_weight_0_is_not_acceptable() {
    let accept = |value: &str| [FieldLine::new("Accept", value)];
    for value in [
        "application/vnd.rivqen.delta+json",
        "text/html, application/vnd.rivqen.delta+json",
        "Application/Vnd.Rivqen.Delta+Json;q=0.5",
        "application/vnd.rivqen.delta+json;q=0.001",
        "application/vnd.rivqen.delta+json; q=1",
        "application/vnd.rivqen.delta+json;q=0.0000",
        "application/vnd.rivqen.delta+json;x=0",
    ] {
        assert!(accepts_delta(&accept(value)), "{value}");
    }
    for value in [
        "text/html",
        "application/vnd.rivqen.delta+json;q=0",
        "application/vnd.rivqen.delta+json;q=0.",
        "application/vnd.rivqen.delta+json;q=0.0",
        "application/vnd.rivqen.delta+json;q=0.00",
        "application/vnd.rivqen.delta+json; Q=0.000",
        "text/html, application/vnd.rivqen.delta+json;level=1;q=0",
    ] {
        assert!(!accepts_delta(&accept(value)), "{value}");
    }
    assert!(!accepts_delta(&[]));
}

/// Every difference between the request of `plan` and the expected
/// request of the fixture.
///
/// - A request with RQP fields: the field lines of `plan_request`
///   (`rivqen_proto::fields::request_fields`, with `accept`) byte for byte
///   and in order. This is stricter than the harness.
/// - A request without RQP fields: the core gives no field line, and the
///   adapter sends the request of the web view. The reference model writes
///   the line `accept: text/html` for it: an adapter line, not an RQP
///   field (fixtures README, "Header lines that are not RQP fields are not
///   shown" in `requestHeaders`). So the comparison is the one of the
///   harness (`compareClient`): each RQP request field equal (here: absent
///   on both sides), no other `rq-*` field, and the same answer to "does
///   `Accept` list the delta media type" (no on both sides).
fn request_diffs(id: &str, plan: &RequestPlan, want: &[FieldLine], diffs: &mut Vec<String>) {
    if plan.rqp {
        let (want, got) = (lines(want), lines(&plan.fields));
        if want != got {
            diffs.push(format!(
                "{id}: request fields: expected {want:?}, got {got:?}"
            ));
        }
        return;
    }
    for name in RQP_REQUEST_FIELDS {
        let (w, g) = (combined(want, name), combined(&plan.fields, name));
        if w != g {
            diffs.push(format!("{id}: request {name}: expected {w:?}, got {g:?}"));
        }
    }
    for line in &plan.fields {
        let name = line.name.to_ascii_lowercase();
        if name.starts_with("rq-") && !RQP_REQUEST_FIELDS.contains(&name.as_str()) {
            diffs.push(format!("{id}: request {name}: not an rqp/1 field"));
        }
    }
    if accepts_delta(want) != accepts_delta(&plan.fields) {
        diffs.push(format!(
            "{id}: request accept: the delta media type differs"
        ));
    }
}

#[test]
fn rqp_fixtures_requests() {
    let mut diffs = Vec::new();
    let mut exact = 0;
    let mut without_rqp = 0;
    for case in all_cases() {
        let Some(plan) = plan_of(&case) else {
            // No parsed URL: the adapter sends no RQP field (checked in
            // rqp_fixtures_load_all).
            continue;
        };
        if plan.rqp {
            exact += 1;
        } else {
            without_rqp += 1;
        }
        request_diffs(
            &case.fixture.id,
            &plan,
            &case.inputs.request_fields,
            &mut diffs,
        );
    }
    assert_eq!(
        (exact, without_rqp),
        (149, 2),
        "the requests with and without RQP fields"
    );
    assert!(
        diffs.is_empty(),
        "{} differences:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn rqp_fixtures_pass() {
    let mut diffs = Vec::new();
    let mut compared = 0;
    for case in all_cases() {
        if case.fixture.id == IDN_EXCEPTION {
            continue;
        }
        let plan = plan_of(&case).unwrap_or_else(plain_plan);
        let got = decision_of(&case, &plan);
        compare(&case, &got, &mut diffs);
        compared += 1;
    }
    assert_eq!(compared, CLIENT_FIXTURES - 1, "every fixture but H-159");
    assert!(
        diffs.is_empty(),
        "{} differences:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}
