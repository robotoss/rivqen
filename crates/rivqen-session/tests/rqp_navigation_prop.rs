// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Properties of the RQP navigation (WP-08 S3 T-01): `rqp_navigation_prop_*`.
//!
//! - No input panics.
//! - A decision has an error exactly when it is rejected, a patch exactly
//!   when it is patched, and the metric only for `PATCH_CONTENT_REJECTED`.
//! - A snapshot of a decision is in a partition that the request may write:
//!   its own partition, or `public` with the setting on and every condition
//!   of RQP-25 (H-61 to H-65, H-67; a final U that is not U of the
//!   request is a redirect, DL-233 L-4).
//! - A credentialed exchange is stored only with the consent of H-150.
//! - A request without RQP fields never leads to a stored, patched or kept
//!   outcome; a partition change never does either.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_navigation_support;

use proptest::prelude::*;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_session::rqp::navigation::{decide, plan_request};
use rivqen_session::rqp::types::{
    Decision, Next, RequestPlan, ResponseView, RqpConfig, RqpOutcome, StoredRqp,
};
use rqp_navigation_support::{
    ORIGIN, P, Q, URL, config, fields, nonce, nonce_of, snapshot, status, url,
};

/// Fixtures whose response the properties start from: full documents,
/// deltas (patched and rejected), `304` and public cases.
const FIXTURES: [&str; 10] = [
    "FX-RQ-C05-TYPE-UPPERCASE",
    "FX-RQ-C24-PUBLIC-NO-CREDENTIALS",
    "FX-RQ-C24-PUBLIC-EXPLICIT",
    "FX-RQ-C26-BOM-NO-CHARSET",
    "FX-RQ-C13-TWO-MANIFESTS",
    "FX-RQ-C32-NONCE-ACCEPTED",
    "FX-RQ-C27-PUBLIC-SNAPSHOT-DELTA-STAYS-PUBLIC",
    "FX-RQ-C08-SCRIPT",
    "FX-RQ-C22-304-WEAK-ETAG",
    "FX-RQ-C27-PUBLIC-SNAPSHOT-304",
];

/// Lines that change the partition, the store decision or the kind of
/// the response. "private" appears only as a directive.
const EXTRA: [(&str, &str); 12] = [
    ("set-cookie", "a=1"),
    ("Set-Cookie2", ""),
    ("cache-control", "private"),
    ("cache-control", "public"),
    ("cache-control", "public, max-age=60"),
    ("cache-control", "no-store"),
    ("vary", "*"),
    ("content-type", "text/html; charset=utf-8"),
    ("content-type", "application/vnd.rivqen.delta+json"),
    ("rq-version", "2"),
    (
        "etag",
        "W/\"r1.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"",
    ),
    ("cache-control", "max-age=\"x"),
];

const FINAL_URLS: [&str; 7] = [
    URL,
    "https://SHOP.example.com:443/catalog#f",
    "https://shop.example.com/catalog?page=2",
    "http://shop.example.com/catalog",
    "https://pay.example.net/catalog",
    "https://u:p@shop.example.com/catalog",
    "%%%",
];

#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
struct Input {
    fixture: usize,
    request_outside: bool,
    snapshot: u8,
    nonce: u8,
    fallback: bool,
    public_enabled: bool,
    origin_public: bool,
    authenticated_cache: bool,
    status: u8,
    extra: Vec<usize>,
    body: u8,
    cut: usize,
    final_url: usize,
    redirected: bool,
    fields_visible: bool,
    credentials: u8,
    partition_changed: bool,
}

fn input() -> impl Strategy<Value = Input> {
    // Weighted so that most cases reach the RQP paths: one fact against
    // RQP at a time is the common case.
    let rare = || prop::bool::weighted(0.125);
    let mostly = |n: u8| prop_oneof![6 => Just(0_u8), 1 => 0..n];
    (
        (
            0..FIXTURES.len(),
            rare(),
            prop_oneof![6 => Just(1_u8), 1 => 0_u8..4],
            mostly(3),
            rare(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
        ),
        (
            mostly(5),
            proptest::collection::vec(0..EXTRA.len(), 0..3),
            mostly(4),
            any::<usize>(),
            prop_oneof![4 => Just(0_usize), 1 => 0..FINAL_URLS.len()],
            prop::bool::weighted(0.25),
            prop::bool::weighted(0.875),
            0_u8..3,
            rare(),
        ),
    )
        .prop_map(|(a, b)| Input {
            fixture: a.0,
            request_outside: a.1,
            snapshot: a.2,
            nonce: a.3,
            fallback: a.4,
            public_enabled: a.5,
            origin_public: a.6,
            authenticated_cache: a.7,
            status: b.0,
            extra: b.1,
            body: b.2,
            cut: b.3,
            final_url: b.4,
            redirected: b.5,
            fields_visible: b.6,
            credentials: b.7,
            partition_changed: b.8,
        })
}

fn credentials(code: u8) -> Credentials {
    match code {
        0 => Credentials::Absent,
        1 => Credentials::Present,
        _ => Credentials::Unknown,
    }
}

fn has_line(fields: &[FieldLine], name: &str, word: &str) -> bool {
    fields
        .iter()
        .any(|f| f.is(name) && f.value.to_ascii_lowercase().contains(word))
}

/// The invariants of every decision.
fn check_shape(plan: &RequestPlan, config: &RqpConfig, d: &Decision) {
    assert_eq!(
        d.error.is_some(),
        d.outcome == RqpOutcome::Rejected,
        "{d:?}"
    );
    assert_eq!(d.patch.is_some(), d.outcome == RqpOutcome::Patched, "{d:?}");
    if d.metric {
        assert_eq!(d.error, Some(ErrorCode::PatchContentRejected));
    }
    // DL-231 (a): the snapshot is the protocol result of a full document or
    // a delta; the store decision never stands without it.
    assert_eq!(
        d.snapshot.is_some(),
        matches!(d.outcome, RqpOutcome::Stored | RqpOutcome::Patched),
        "{d:?}"
    );
    assert!(!d.stored || d.snapshot.is_some(), "{d:?}");
    if let Some(new) = &d.snapshot {
        match new.partition {
            Partition::Scoped(owner) => assert_eq!(owner, P, "only the request partition"),
            Partition::Public => assert!(config.public_enabled, "public only with the setting"),
        }
    }
    if !plan.rqp {
        assert_eq!(d.outcome, RqpOutcome::Normal);
        assert_eq!(d.next, Next::Show);
    }
    if d.outcome == RqpOutcome::NotModified {
        assert!(plan.if_none_match.is_some() && !plan.fallback);
        assert_eq!(d.next, Next::Keep);
    }
    if d.outcome == RqpOutcome::Patched {
        assert!(plan.offered_delta && plan.nonce.is_some() && !plan.fallback);
    }
    if plan.fallback && d.outcome == RqpOutcome::Rejected {
        assert_ne!(d.next, Next::FallbackLoad, "at most one fallback load");
    }
}

fn run(input: &Input) -> (RequestPlan, RqpConfig, Vec<FieldLine>, Decision) {
    let id = FIXTURES.get(input.fixture).copied().unwrap();
    let config = RqpConfig {
        public_enabled: input.public_enabled,
        public_origins: if input.origin_public {
            vec![ORIGIN.to_owned()]
        } else {
            Vec::new()
        },
        authenticated_cache: input.authenticated_cache,
        ..config()
    };
    let has_context = rqp_navigation_support::fixture(id)
        .client_context_data()
        .unwrap()
        .snapshot
        .is_some();
    let s: Option<StoredRqp> = match input.snapshot {
        _ if !has_context => None,
        0 => None,
        1 => Some(snapshot(id, Partition::Scoped(P))),
        2 => Some(snapshot(id, Partition::Scoped(Q))),
        _ => Some(snapshot(id, Partition::Public)),
    };
    let request = if input.request_outside {
        url("https://pay.example.net/catalog")
    } else {
        url(URL)
    };
    let n = match input.nonce {
        0 => Some(nonce_of(id)),
        1 => Some(nonce()),
        _ => None,
    };
    let plan = plan_request(&config, &request, P, s.as_ref(), n, input.fallback);
    let mut fields = fields(id);
    fields.extend(
        input
            .extra
            .iter()
            .filter_map(|&i| EXTRA.get(i))
            .map(|(n, v)| FieldLine::new(*n, *v)),
    );
    let mut bytes = rqp_navigation_support::fixture(id)
        .response_body
        .clone()
        .unwrap_or_default();
    match input.body {
        1 => bytes.truncate(input.cut % (bytes.len() + 1)),
        2 => {
            if !bytes.is_empty() {
                let at = input.cut % bytes.len();
                bytes[at] ^= 0x20;
            }
        }
        3 => bytes = input.cut.to_le_bytes().to_vec(),
        _ => {}
    }
    let status = match input.status {
        0 => status(id),
        1 => 200,
        2 => 304,
        3 => 206,
        _ => 404,
    };
    let response = ResponseView {
        final_url: FINAL_URLS.get(input.final_url).copied().unwrap(),
        redirected: input.redirected,
        status,
        fields: &fields,
        body: &bytes,
        fields_visible: input.fields_visible,
        credentials: credentials(input.credentials),
        partition_changed: input.partition_changed,
    };
    let d = decide(&config, &plan, P, s.as_ref(), &response);
    (plan, config, fields, d)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 1024, ..ProptestConfig::default() })]

    #[test]
    fn rqp_navigation_prop_decisions_keep_their_invariants(input in input()) {
        let (plan, config, fields, d) = run(&input);
        check_shape(&plan, &config, &d);
        let credentials = credentials(input.credentials);
        let set_cookie = fields.iter().any(|f| f.is("set-cookie") || f.is("set-cookie2"));
        if d.stored {
            // H-150, DL-199: a credentialed exchange needs the consent of the
            // app; a credentialed delta on an S without stored directives
            // (the snapshots of this test) has no consent of the server.
            let credentialed =
                credentials != Credentials::Absent || set_cookie || !input.fields_visible;
            if credentialed {
                prop_assert!(input.authenticated_cache);
                prop_assert_eq!(d.outcome, RqpOutcome::Stored);
            }
            prop_assert!(!has_line(&fields, "cache-control", "no-store") || d.outcome == RqpOutcome::Patched);
        }
        if let Some(new) = &d.snapshot {
            // RQP-25 (H-61 to H-65, H-67).
            if new.partition == Partition::Public {
                prop_assert!(config.public_enabled && input.origin_public);
                prop_assert!(!input.redirected && input.fields_visible && !set_cookie);
                // DL-233 L-4: no redirect also means the final U is U of the
                // request.
                let final_url = FINAL_URLS.get(input.final_url).copied().unwrap();
                let final_u = rivqen_url::parse(final_url).map(|u| u.binding_url().to_owned());
                prop_assert_eq!(final_u.as_deref(), Ok(plan.url.as_str()));
                prop_assert!(!has_line(&fields, "cache-control", "private"));
                if d.outcome == RqpOutcome::Patched {
                    prop_assert_eq!(credentials, Credentials::Absent);
                }
            }
        }
        // DL-036 and cache identity rule 4.
        if input.partition_changed {
            prop_assert!(!matches!(
                d.outcome,
                RqpOutcome::Stored | RqpOutcome::Patched | RqpOutcome::NotModified
            ));
        }
    }

    #[test]
    fn rqp_navigation_prop_request_without_rqp_fields_never_stores(input in input()) {
        let input = Input { request_outside: true, ..input };
        let (plan, config, _, d) = run(&input);
        prop_assert!(!plan.rqp);
        prop_assert!(plan.fields.is_empty() && !plan.offered_delta);
        prop_assert!(plan.nonce.is_none() && plan.if_none_match.is_none());
        prop_assert_eq!(d.outcome, RqpOutcome::Normal);
        prop_assert!(d.snapshot.is_none() && !d.stored && d.patch.is_none());
        check_shape(&plan, &config, &d);
    }

    /// Any status, field lines, body and final URL text: no panic, and the
    /// decision keeps its shape.
    #[test]
    fn rqp_navigation_prop_any_response(
        status in any::<u16>(),
        names in proptest::collection::vec(
            prop_oneof![
                Just("content-type".to_owned()),
                Just("rq-version".to_owned()),
                Just("etag".to_owned()),
                Just("cache-control".to_owned()),
                Just("vary".to_owned()),
                Just("set-cookie".to_owned()),
                "[A-Za-z-]{0,12}",
            ],
            0..6,
        ),
        values in proptest::collection::vec(".{0,64}", 6),
        body in proptest::collection::vec(any::<u8>(), 0..512),
        final_url in prop_oneof![Just(URL.to_owned()), ".{0,64}"],
        with_snapshot in any::<bool>(),
        fallback in any::<bool>(),
        partition_changed in any::<bool>(),
    ) {
        let id = "FX-RQ-C32-NONCE-ACCEPTED";
        let s = with_snapshot.then(|| snapshot(id, Partition::Scoped(P)));
        let plan = plan_request(&config(), &url(URL), P, s.as_ref(), Some(nonce_of(id)), fallback);
        let fields: Vec<FieldLine> = names
            .iter()
            .zip(values.iter())
            .map(|(n, v)| FieldLine::new(n.clone(), v.clone()))
            .collect();
        let response = ResponseView {
            final_url: &final_url,
            redirected: false,
            status,
            fields: &fields,
            body: &body,
            fields_visible: true,
            credentials: Credentials::Absent,
            partition_changed,
        };
        let d = decide(&config(), &plan, P, s.as_ref(), &response);
        check_shape(&plan, &config(), &d);
    }
}
