// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! A delta of an RQP navigation (negotiation section 6.3 item 2; diff
//! engine sections 3 and 4; H-58, H-65, H-67, DL-199; WP-08 S3 T-01):
//! `rqp_navigation_delta_*`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod rqp_navigation_support;

use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_model::error::ErrorCode;
use rivqen_session::rqp::navigation::{decide, plan_request};
use rivqen_session::rqp::types::{
    Decision, Next, RequestPlan, ResponseView, RqpConfig, RqpOutcome, StoredRqp,
};
use rqp_navigation_support::{
    P, Q, URL, body, config, expected_snapshot_member, fields, lines, nonce, nonce_of, plan,
    public_config, sha256_b64u, snapshot, url, view,
};

const ACCEPTED: &str = "FX-RQ-C32-NONCE-ACCEPTED";
const STAYS_PUBLIC: &str = "FX-RQ-C27-PUBLIC-SNAPSHOT-DELTA-STAYS-PUBLIC";

/// S, the plan of its delta request and the body of `id`.
struct Case {
    s: StoredRqp,
    plan: RequestPlan,
    body: Vec<u8>,
    fields: Vec<rivqen_model::http::FieldLine>,
}

fn case(id: &str) -> Case {
    let s = snapshot(id, Partition::Scoped(P));
    let plan = plan(Some(&s), Some(nonce_of(id)), false);
    assert!(plan.offered_delta, "{id}");
    Case {
        s,
        plan,
        body: body(id),
        fields: fields(id),
    }
}

fn run<'a>(
    config: &RqpConfig,
    c: &'a Case,
    edit: impl FnOnce(ResponseView<'a>) -> ResponseView<'a>,
) -> Decision {
    decide(
        config,
        &c.plan,
        P,
        Some(&c.s),
        &edit(view(200, &c.fields, &c.body)),
    )
}

fn assert_rejected(d: &Decision, code: ErrorCode, next: Next) {
    assert_eq!(d.outcome, RqpOutcome::Rejected);
    assert_eq!(d.error, Some(code));
    assert_eq!(d.next, next);
    assert!(d.snapshot.is_none() && !d.stored && d.patch.is_none());
}

#[test]
fn rqp_navigation_delta_patched() {
    let c = case(ACCEPTED);
    let d = run(&config(), &c, |v| v);
    assert_eq!(d.outcome, RqpOutcome::Patched);
    assert_eq!(d.error, None);
    assert_eq!(d.next, Next::Show);
    assert!(!d.metric);
    let patch = d.patch.as_ref().expect("the patch for the web SDK");
    assert!(d.stored, "no credentials: stored");
    let new = d.snapshot.as_ref().expect("the protocol result");
    assert_eq!(new.partition, Partition::Scoped(P));
    assert_eq!(new.url, URL);
    assert_eq!(new.url, expected_snapshot_member(ACCEPTED, "url"));
    assert_eq!(
        new.meta.page_revision.to_string(),
        expected_snapshot_member(ACCEPTED, "page_revision")
    );
    assert_eq!(new.meta.template_revision, c.s.meta.template_revision);
    assert_eq!(
        sha256_b64u(&new.original),
        expected_snapshot_member(ACCEPTED, "document_sha256")
    );
    assert_eq!(new.original, patch.document());
    assert_eq!(&new.analysis, patch.analysis());
    assert_eq!(&new.meta, patch.snapshot_meta());
    assert_eq!(patch.base_revision(), &c.s.meta.page_revision);
}

/// DL-199, H-150: a credentialed delta exchange on an S without stored
/// consent of the server is not stored; the patch and the protocol result
/// are still given (DL-231 (a)).
#[test]
fn rqp_navigation_delta_credentialed_result_is_not_stored() {
    let c = case(ACCEPTED);
    let consent = RqpConfig {
        authenticated_cache: true,
        ..config()
    };
    for config in [config(), consent] {
        for credentials in [Credentials::Present, Credentials::Unknown] {
            let d = run(&config, &c, |v| ResponseView { credentials, ..v });
            assert_eq!(d.outcome, RqpOutcome::Patched);
            assert!(d.patch.is_some());
            assert!(d.snapshot.is_some() && !d.stored, "{credentials:?}");
        }
        // A `Set-Cookie` and hidden fields count as credentials (H-63, H-64).
        let cookie = lines(&[
            ("content-type", "application/vnd.rivqen.delta+json"),
            ("Set-Cookie2", ""),
        ]);
        let d = run(&config, &c, |v| ResponseView {
            fields: &cookie,
            ..v
        });
        assert_eq!(d.outcome, RqpOutcome::Patched);
        assert!(d.snapshot.is_some() && !d.stored);
        let d = run(&config, &c, |v| ResponseView {
            fields_visible: false,
            ..v
        });
        assert_eq!(d.outcome, RqpOutcome::Patched);
        assert!(d.snapshot.is_some() && !d.stored);
    }
}

/// DL-199, DL-231 (b): the store decision of a patched snapshot reads the
/// response directives stored with S. A credentialed delta is stored when
/// the app allows authenticated caching and S has the consent of the
/// server (a valid `private`, or `public`); never with a `no-store` of S,
/// and never without the consent of the app.
#[test]
fn rqp_navigation_delta_store_decision_uses_the_directives_of_s() {
    let c = case(ACCEPTED);
    let consent = RqpConfig {
        authenticated_cache: true,
        ..config()
    };
    let directives = |value: &str| {
        rivqen_cache::header::parse_cache_control(&lines(&[("cache-control", value)]))
    };
    let cases = [
        // (app consent, directives of S, credentials, stored)
        (true, "private", Credentials::Present, true),
        (true, "public, max-age=60", Credentials::Unknown, true),
        (true, "private, max-age=\"x", Credentials::Present, false),
        (true, "no-cache", Credentials::Present, false),
        (false, "private", Credentials::Present, false),
        (true, "private, no-store", Credentials::Present, false),
        (false, "no-store", Credentials::Absent, false),
        (false, "max-age=60", Credentials::Absent, true),
    ];
    for (app, value, credentials, stored) in cases {
        let config = if app { consent.clone() } else { config() };
        let s = StoredRqp {
            stored_cache_control: directives(value),
            ..c.s.clone()
        };
        let d = decide(
            &config,
            &c.plan,
            P,
            Some(&s),
            &ResponseView {
                credentials,
                ..view(200, &c.fields, &c.body)
            },
        );
        assert_eq!(d.outcome, RqpOutcome::Patched, "{value}");
        assert!(d.snapshot.is_some(), "{value}");
        assert_eq!(d.stored, stored, "{app} {value} {credentials:?}");
    }
}

/// DL-199: the `no-store` of D does not forbid the patched snapshot.
#[test]
fn rqp_navigation_delta_no_store_of_d_is_not_a_store_input() {
    let c = case(ACCEPTED);
    assert!(
        c.fields
            .iter()
            .any(|f| f.is("cache-control") && f.value == "no-store")
    );
    let d = run(&config(), &c, |v| v);
    assert!(d.snapshot.is_some() && d.stored);
}

/// DL-233 L-1: a `Vary: *` of D gives no store (the commit gives the
/// removal for it); `Vary: Rq-Nonce` of D still stores.
#[test]
fn rqp_navigation_delta_vary_any_of_d_is_not_stored() {
    let c = case(ACCEPTED);
    for (value, stored) in [("*", false), ("rq-nonce, *", false), ("Rq-Nonce", true)] {
        let fields = lines(&[
            ("content-type", "application/vnd.rivqen.delta+json"),
            ("cache-control", "no-store"),
            ("vary", value),
        ]);
        let d = run(&config(), &c, |v| ResponseView {
            fields: &fields,
            ..v
        });
        assert_eq!(d.outcome, RqpOutcome::Patched, "{value}");
        assert!(d.snapshot.is_some(), "{value}");
        assert_eq!(d.stored, stored, "{value}");
    }
}

/// Check 1 (H-58): the final URL has the cache key of S.
#[test]
fn rqp_navigation_delta_check_1_final_url_of_another_key() {
    let c = case(ACCEPTED);
    for final_url in [
        "https://shop.example.com/catalog?page=2",
        "https://shop.example.com/other",
        "https://user:secret@shop.example.com/catalog",
        "http://shop.example.com/catalog",
        "https://pay.example.net/catalog",
        "",
    ] {
        let d = run(&config(), &c, |v| ResponseView {
            final_url,
            redirected: true,
            ..v
        });
        assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
        assert!(!d.metric);
    }
    // Check 1 comes before check 3.
    let d = run(&config(), &c, |v| ResponseView {
        final_url: "https://shop.example.com/catalog?page=2",
        partition_changed: true,
        ..v
    });
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
}

/// Check 1: no S (an unsolicited delta, FX-RQ-C03).
#[test]
fn rqp_navigation_delta_check_1_without_a_snapshot() {
    let id = "FX-RQ-C03-UNSOLICITED";
    let (body, fields) = (body(id), fields(id));
    let plan = plan(None, Some(nonce()), false);
    let d = decide(&config(), &plan, P, None, &view(200, &fields, &body));
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
}

/// Check 2: the request offered a delta from this S with a nonce.
#[test]
fn rqp_navigation_delta_check_2_request_without_an_offer() {
    let c = case(ACCEPTED);
    // No nonce: no offer.
    let no_nonce = plan(Some(&c.s), None, false);
    let d = decide(
        &config(),
        &no_nonce,
        P,
        Some(&c.s),
        &view(200, &c.fields, &c.body),
    );
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
    // A plan whose flags disagree, or the validator of another S.
    let mut tampered = c.plan.clone();
    tampered.offered_delta = false;
    let mut no_nonce = c.plan.clone();
    no_nonce.nonce = None;
    let mut other_base = c.plan.clone();
    other_base.if_none_match = Some(
        snapshot("FX-RQ-C19-POLICY-CHANGED", Partition::Scoped(P))
            .meta
            .page_revision,
    );
    for plan in [tampered, no_nonce, other_base] {
        let d = decide(
            &config(),
            &plan,
            P,
            Some(&c.s),
            &view(200, &c.fields, &c.body),
        );
        assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
    }
    // S of another partition, or in `public` with the setting off.
    for partition in [Partition::Scoped(Q), Partition::Public] {
        let other = StoredRqp {
            partition,
            ..c.s.clone()
        };
        let d = decide(
            &config(),
            &c.plan,
            P,
            Some(&other),
            &view(200, &c.fields, &c.body),
        );
        assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
    }
}

/// Section 6.3 item 5: a delta on the fallback load is `PATCH_INVALID` and
/// the web view loads the URL.
#[test]
fn rqp_navigation_delta_on_the_fallback_load() {
    let c = case(ACCEPTED);
    let fallback = plan(Some(&c.s), Some(nonce_of(ACCEPTED)), true);
    let d = decide(
        &config(),
        &fallback,
        P,
        Some(&c.s),
        &view(200, &c.fields, &c.body),
    );
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::WebviewLoad);
    // A plan that claims both the offer and the fallback load.
    let mut both = c.plan.clone();
    both.fallback = true;
    let d = decide(
        &config(),
        &both,
        P,
        Some(&c.s),
        &view(200, &c.fields, &c.body),
    );
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::WebviewLoad);
    // Every failure on the fallback load ends with a web view load.
    let d = decide(
        &config(),
        &fallback,
        P,
        None,
        &view(200, &c.fields, &c.body),
    );
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::WebviewLoad);
}

/// Check 3 (DL-036).
#[test]
fn rqp_navigation_delta_check_3_partition_changed() {
    let c = case(ACCEPTED);
    let d = run(&config(), &c, |v| ResponseView {
        partition_changed: true,
        ..v
    });
    assert_rejected(&d, ErrorCode::AuthPartitionChanged, Next::FallbackLoad);
    assert!(!d.metric);
    // Check 2 comes before check 3.
    let no_offer = plan(Some(&c.s), None, false);
    let d = decide(
        &config(),
        &no_offer,
        P,
        Some(&c.s),
        &ResponseView {
            partition_changed: true,
            ..view(200, &c.fields, &c.body)
        },
    );
    assert_rejected(&d, ErrorCode::PatchInvalid, Next::FallbackLoad);
}

/// Checks 4 to 13 give their code; only `PATCH_CONTENT_REJECTED` counts
/// for the metric.
#[test]
fn rqp_navigation_delta_validate_codes_and_metric() {
    for (id, code, metric) in [
        ("FX-RQ-C01-OTHER-BASE", ErrorCode::IntegrityError, false),
        ("FX-RQ-C08-SCRIPT", ErrorCode::PatchContentRejected, true),
        ("FX-RQ-C16-TOO-LARGE", ErrorCode::PatchTooLarge, false),
        ("FX-RQ-C30-DELTA-ORDER", ErrorCode::PatchInvalid, false),
    ] {
        let c = case(id);
        let d = run(&config(), &c, |v| v);
        assert_rejected(&d, code, Next::FallbackLoad);
        assert_eq!(d.metric, metric, "{id}");
    }
    // The nonce of another request fails the binding (check 11).
    let c = case(ACCEPTED);
    let plan = plan(Some(&c.s), Some(nonce()), false);
    let d = decide(
        &config(),
        &plan,
        P,
        Some(&c.s),
        &view(200, &c.fields, &c.body),
    );
    assert_rejected(&d, ErrorCode::IntegrityError, Next::FallbackLoad);
}

/// The delta media type matches ASCII case-insensitively; a delta needs
/// the status `200`.
#[test]
fn rqp_navigation_delta_media_type_and_status() {
    let c = case(ACCEPTED);
    let upper = lines(&[("Content-Type", "Application/Vnd.Rivqen.Delta+JSON; x=1")]);
    let d = run(&config(), &c, |v| ResponseView {
        fields: &upper,
        ..v
    });
    assert_eq!(d.outcome, RqpOutcome::Patched);
    for status in [201, 206, 203] {
        let d = run(&config(), &c, |v| ResponseView { status, ..v });
        assert_eq!(d.outcome, RqpOutcome::Normal, "{status}");
        assert_eq!(d.next, Next::Show);
    }
}

fn public_case() -> (Case, RqpConfig) {
    let config = public_config();
    let s = snapshot(STAYS_PUBLIC, Partition::Public);
    let plan = plan_request(
        &config,
        &url(URL),
        P,
        Some(&s),
        Some(nonce_of(STAYS_PUBLIC)),
        false,
    );
    assert!(plan.offered_delta);
    let c = Case {
        s,
        plan,
        body: body(STAYS_PUBLIC),
        fields: fields(STAYS_PUBLIC),
    };
    (c, config)
}

/// H-65: the result stays in `public` only under every condition of
/// RQP-25 with credentials known to be absent.
#[test]
fn rqp_navigation_delta_public_snapshot_stays_public() {
    let (c, config) = public_case();
    let d = run(&config, &c, |v| v);
    assert_eq!(d.outcome, RqpOutcome::Patched);
    assert!(d.stored);
    let new = d.snapshot.expect("the protocol result");
    assert_eq!(new.partition, Partition::Public);
    assert_eq!(
        expected_snapshot_member(STAYS_PUBLIC, "partition"),
        "public"
    );
}

/// H-65, H-67, H-64, H-63: any other case gives the partition of the
/// request.
#[test]
fn rqp_navigation_delta_public_snapshot_result_goes_to_the_request_partition() {
    let (c, config) = public_case();
    let private = lines(&[
        ("content-type", "application/vnd.rivqen.delta+json"),
        ("cache-control", "no-store, private"),
    ]);
    let public = lines(&[
        ("content-type", "application/vnd.rivqen.delta+json"),
        ("cache-control", "public, max-age=60"),
    ]);
    let cookie = lines(&[
        ("content-type", "application/vnd.rivqen.delta+json"),
        ("set-cookie", "session=1"),
    ]);
    let base = view(200, &c.fields, &c.body);
    let cases = [
        (
            "redirect",
            ResponseView {
                redirected: true,
                ..base
            },
        ),
        (
            "hidden",
            ResponseView {
                fields_visible: false,
                ..base
            },
        ),
        (
            "unknown",
            ResponseView {
                credentials: Credentials::Unknown,
                ..base
            },
        ),
        (
            "present",
            ResponseView {
                credentials: Credentials::Present,
                ..base
            },
        ),
        (
            "private",
            ResponseView {
                fields: &private,
                ..base
            },
        ),
        (
            "public and credentials",
            ResponseView {
                fields: &public,
                credentials: Credentials::Present,
                ..base
            },
        ),
        (
            "cookie",
            ResponseView {
                fields: &cookie,
                ..base
            },
        ),
    ];
    for (name, response) in &cases {
        let d = decide(&config, &c.plan, P, Some(&c.s), response);
        assert_eq!(d.outcome, RqpOutcome::Patched, "{name}");
        let new = d.snapshot.unwrap();
        assert_eq!(new.partition, Partition::Scoped(P), "{name}");
    }
    // A redirect without credentials is stored, in the request partition.
    let d = decide(&config, &c.plan, P, Some(&c.s), &cases[0].1);
    assert!(d.stored);
    assert_eq!(d.snapshot.unwrap().partition, Partition::Scoped(P));
    // The origin is not declared public.
    let not_public = RqpConfig {
        public_origins: Vec::new(),
        ..config.clone()
    };
    let d = run(&not_public, &c, |v| v);
    assert_eq!(d.snapshot.unwrap().partition, Partition::Scoped(P));
    // The manifest of S is not public.
    let mut private_s = c.s.clone();
    private_s.meta.policy = None;
    let d = decide(
        &config,
        &c.plan,
        P,
        Some(&private_s),
        &view(200, &c.fields, &c.body),
    );
    // The policy line is part of R′: S without its policy is another base.
    assert_eq!(d.error, Some(ErrorCode::IntegrityError));
}

/// A scoped S never moves to `public` through a delta.
#[test]
fn rqp_navigation_delta_scoped_snapshot_never_moves_to_public() {
    let c = case(ACCEPTED);
    let d = run(&public_config(), &c, |v| v);
    assert_eq!(d.snapshot.unwrap().partition, Partition::Scoped(P));
}

/// DL-233 L-4 (H-67) and L-5: the result of a delta says that it is one;
/// a final U that is not U of the plan is a redirect, so the result goes to
/// the request partition.
#[test]
fn rqp_navigation_delta_final_u_other_than_the_plan_u_is_a_redirect() {
    let (c, config) = public_case();
    let new = run(&config, &c, |v| v).snapshot.unwrap();
    assert!(new.from_delta);
    assert_eq!(new.partition, Partition::Public);
    let mut plan = c.plan.clone();
    plan.url = "https://shop.example.com/catalog?b=2".to_owned();
    let d = decide(
        &config,
        &plan,
        P,
        Some(&c.s),
        &view(200, &c.fields, &c.body),
    );
    assert_eq!(d.outcome, RqpOutcome::Patched);
    let new = d.snapshot.unwrap();
    assert!(new.from_delta);
    assert_eq!(new.partition, Partition::Scoped(P));
}
