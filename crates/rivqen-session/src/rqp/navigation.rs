// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The request and the response decision of one RQP navigation (WP-08 S3
//! contract; negotiation sections 6.1 to 6.3).
//!
//! Owner of the bodies and of the private items: lane L1 (T-01). The public
//! items are the contract.
//!
//! # Request ([`plan_request`])
//!
//! 1. RQP fields only when [`checks::rqp_allowed`] accepts the URL: the
//!    serialized origin is an allowlist entry (exact match, DL-038), the
//!    scheme is `https`, or `http` in a debug build with `allow_http`
//!    (H-49). A [`ParsedUrl`] has no user information and an ASCII host
//!    (H-68, H-156, DL-225), so rule 6 holds by its type.
//! 2. Validators only from a usable snapshot ([`checks::usable`]): its
//!    partition is readable for the request (cache identity rule 3, H-81)
//!    and its U is the U of the request (the same cache key, rule 3).
//! 3. A delta offer only with a usable snapshot and a nonce. The fallback
//!    load (section 6.3, item 5) never has validators.
//! 4. The field lines come from `rivqen_proto::fields::request_fields`; an
//!    error of it (a snapshot that breaks its invariant) gives a request
//!    without RQP fields (fail closed: a normal load).
//!
//! # Response ([`decide`])
//!
//! In this order (the order of `handleResponse` of the reference client):
//!
//! 1. A request without RQP fields: a normal page. No response field is
//!    read.
//! 2. The head gate (DL-153): a head over the top of the safe range of
//!    `maxHeaderBytes` is `DOCUMENT_TOO_LARGE` and a web view load.
//! 3. The final URL is parsed once with `rivqen_url::parse` (DL-040); it
//!    counts only when [`checks::rqp_allowed`] accepts it (H-62). The
//!    response counts as redirected (H-67) when `ResponseView::redirected`
//!    is true or when the final U is not [`RequestPlan::url`] (DL-233 L-4).
//! 4. `304`: sub-items 1 to 3 of section 6.3 item 1, then sub-item 4 (the
//!    partition).
//! 5. `200` with the delta media type: checks 1 to 3 of the diff engine,
//!    then `rivqen_diff::rqp::validate`; the partition by `delta_partition`.
//! 6. `200` with `text/html`, an allowed final URL and `Rq-Version: 1`: the
//!    partition check, the UTF-8 check (section 1.7 item 6, DL-177), then
//!    `read_full_document`; the partition by `store_partition`.
//! 7. Any other response: a normal page.
//!
//! [`Decision::snapshot`] is the checked protocol result of a full document
//! or a delta. The store decision (`store_decision` with `Protocol::Rqp`,
//! H-150, DL-199, DL-207) gives [`Decision::stored`] (DL-231 (a)); the
//! outcome and the snapshot do not depend on it.
//!
//! # Bounds
//!
//! No function panics. The work is linear in the field values (the parsers
//! of `rivqen-proto` and `rivqen-cache`), one URL parse of at most
//! `MAX_URL_BYTES`, and the bounded work of `validate` (diff engine
//! section 3, "Bounds") or `read_full_document` (H-158). The copies are the
//! new snapshot: at most the document limit of the template limits.

mod checks;
mod store;

use rivqen_cache::partition::{delta_partition, store_partition};
use rivqen_diff::rqp::{DeltaRequest, StoredSnapshot, validate};
use rivqen_model::error::{ErrorCode, HasErrorCode};
use rivqen_model::ids::PartitionId;
use rivqen_proto::fields::{
    DELTA_MEDIA_TYPE, HTML_MEDIA_TYPE, RequestBasis, ResponseHead, request_fields,
};
use rivqen_proto::types::{Nonce, SnapshotMeta};
use rivqen_template::rqp::full::read_full_document;
use rivqen_url::ParsedUrl;

use super::types::{
    Decision, NewSnapshot, Next, RequestPlan, ResponseView, RqpConfig, RqpOutcome, StoredRqp,
};
use checks::{head_limits, rqp_allowed, same_key, usable};
use store::Exchange;

/// The status of a full document and of a delta.
const STATUS_OK: u16 = 200;
/// The status of a revalidation that confirms S.
const STATUS_NOT_MODIFIED: u16 = 304;

/// The request of a navigation to `url` (negotiation sections 6.1 and 6.2):
/// no RQP field outside the allowlist, for a scheme that the build does not
/// allow, or with user information; a delta offer only from a usable
/// snapshot (same cache key, a partition that the request may read) and with
/// a nonce. `fallback` gives the one fallback load (section 6.3, item 5).
#[must_use]
pub fn plan_request(
    config: &RqpConfig,
    url: &ParsedUrl,
    request_partition: PartitionId,
    snapshot: Option<&StoredRqp>,
    nonce: Option<Nonce>,
    fallback: bool,
) -> RequestPlan {
    if !rqp_allowed(config, url) {
        return no_rqp(url, fallback);
    }
    // Section 6.3 item 5: the fallback load has no validators and no offer.
    let snapshot = if fallback {
        None
    } else {
        snapshot.filter(|s| usable(config, request_partition, s) && same_key(url, s))
    };
    let (basis, offered) = match snapshot {
        None if fallback => (RequestBasis::FallbackLoad, None),
        None => (RequestBasis::FirstVisit, None),
        Some(s) => (
            RequestBasis::Snapshot {
                snapshot: &s.meta,
                nonce: nonce.as_ref(),
            },
            nonce,
        ),
    };
    // An error is a snapshot that breaks its invariant (INTERNAL_ERROR):
    // the request is sent without RQP fields, as a normal load.
    let Ok(fields) = request_fields(basis) else {
        return no_rqp(url, fallback);
    };
    RequestPlan {
        fields,
        rqp: true,
        offered_delta: offered.is_some(),
        nonce: offered,
        if_none_match: snapshot.map(|s| s.meta.page_revision),
        fallback,
        url: url.binding_url().to_owned(),
    }
}

/// A request to `url` without RQP fields: a normal load (section 6.1).
fn no_rqp(url: &ParsedUrl, fallback: bool) -> RequestPlan {
    RequestPlan {
        fields: Vec::new(),
        rqp: false,
        offered_delta: false,
        nonce: None,
        if_none_match: None,
        fallback,
        url: url.binding_url().to_owned(),
    }
}

/// The decision for `response` to the request of `plan` (negotiation section
/// 6.3): a `304`, a delta (checks 1 to 3 here, then
/// `rivqen_diff::rqp::validate`), a full document (the UTF-8 check, then
/// `rivqen_template::rqp::full::read_full_document`), or a normal response;
/// the partition of a result (H-65, H-67, RQP-25) and the store decision
/// (H-150).
#[must_use]
pub fn decide(
    config: &RqpConfig,
    plan: &RequestPlan,
    request_partition: PartitionId,
    snapshot: Option<&StoredRqp>,
    response: &ResponseView<'_>,
) -> Decision {
    // H-62: the final request carried no RQP field, so nothing of the
    // response is RQP.
    if !plan.rqp {
        return normal(Next::Show);
    }
    let (max_line, max_total) = head_limits();
    let Ok(head) = ResponseHead::check(response.fields, max_line, max_total) else {
        return rejected(ErrorCode::DocumentTooLarge, Next::WebviewLoad);
    };
    // DL-040: one parse of the final URL.
    let parsed = rivqen_url::parse(response.final_url).ok();
    // H-67 (DL-233 L-4): a redirect when the adapter says so, or when the
    // final U is not the U of the request (byte for byte). The core does not
    // depend on the adapter alone for this fact.
    let redirected = response.redirected
        || parsed
            .as_ref()
            .is_some_and(|url| url.binding_url() != plan.url);
    // H-62, H-68: the final URL counts only when the final request could
    // carry RQP fields.
    let final_url = parsed.filter(|url| rqp_allowed(config, url));
    let exchange = Exchange::new(config, request_partition, response, redirected);
    let usable = snapshot.filter(|s| usable(config, request_partition, s));
    if response.status == STATUS_NOT_MODIFIED {
        return not_modified(plan, usable, final_url.as_ref(), &head, response);
    }
    let media_type = head.media_type();
    if response.status == STATUS_OK && media_type.as_deref() == Some(DELTA_MEDIA_TYPE) {
        return delta(
            config,
            plan,
            usable,
            final_url.as_ref(),
            response,
            &exchange,
        );
    }
    if response.status == STATUS_OK
        && media_type.as_deref() == Some(HTML_MEDIA_TYPE)
        && let Some(url) = final_url.as_ref().filter(|_| head.rq_version_is_1())
    {
        return full(config, url, response, &head, &exchange);
    }
    // Section 6.3 item 4, and a page without `Rq-Version: 1` or from a final
    // URL that the allowlist or the build does not allow.
    normal(Next::Show)
}

/// Section 6.3 item 1 (H-58, DL-036, H-65).
fn not_modified(
    plan: &RequestPlan,
    snapshot: Option<&StoredRqp>,
    final_url: Option<&ParsedUrl>,
    head: &ResponseHead<'_>,
    response: &ResponseView<'_>,
) -> Decision {
    // Sub-item 1: the request sent `If-None-Match: "R"` of S (never on the
    // fallback load). Sub-item 2: the final URL has the cache key of S.
    // Sub-item 3: no `ETag`, or one that matches R by weak comparison.
    let belongs = snapshot.is_some_and(|s| {
        !plan.fallback
            && plan.if_none_match == Some(s.meta.page_revision)
            && final_url.is_some_and(|url| same_key(url, s))
            && head.etag_matches_snapshot(&s.meta.page_revision)
    });
    if !belongs {
        // The `304` does not belong to S: S stays, no error.
        return normal(Next::WebviewLoad);
    }
    // Sub-item 4 (check 3 of the diff engine).
    if response.partition_changed {
        return rejected(ErrorCode::AuthPartitionChanged, Next::WebviewLoad);
    }
    Decision {
        outcome: RqpOutcome::NotModified,
        error: None,
        next: Next::Keep,
        metric: false,
        snapshot: None,
        stored: false,
        patch: None,
    }
}

/// Section 6.3 item 2: checks 1 to 3 of the diff engine, then checks 4 to
/// 13 (`validate`), then the partition of the result (H-65, H-67).
fn delta(
    config: &RqpConfig,
    plan: &RequestPlan,
    snapshot: Option<&StoredRqp>,
    final_url: Option<&ParsedUrl>,
    response: &ResponseView<'_>,
    exchange: &Exchange,
) -> Decision {
    // Item 5: a failure on the fallback load ends with a web view load.
    let on_failure = if plan.fallback {
        Next::WebviewLoad
    } else {
        Next::FallbackLoad
    };
    // Check 1: the final URL has the cache key of S (H-58).
    let Some((s, url)) = snapshot.zip(final_url).filter(|(s, url)| same_key(url, s)) else {
        return rejected(ErrorCode::PatchInvalid, on_failure);
    };
    // Check 2: this request offered a delta from this S, with a nonce.
    let offered =
        plan.offered_delta && !plan.fallback && plan.if_none_match == Some(s.meta.page_revision);
    let Some(nonce) = plan.nonce.as_ref().filter(|_| offered) else {
        return rejected(ErrorCode::PatchInvalid, on_failure);
    };
    // Check 3 (DL-036).
    if response.partition_changed {
        return rejected(ErrorCode::AuthPartitionChanged, on_failure);
    }
    let stored = StoredSnapshot {
        original: &s.original,
        analysis: &s.analysis,
        meta: &s.meta,
    };
    let request = DeltaRequest {
        final_url: Some(url.binding_url()),
        nonce: Some(nonce),
    };
    let patch = match validate(response.body, &stored, &request, &config.limits) {
        Ok(patch) => patch,
        Err(error) => {
            let code = error.code();
            return Decision {
                metric: code == ErrorCode::PatchContentRejected,
                ..rejected(code, on_failure)
            };
        }
    };
    // Item 2.6 (H-65): the manifest condition is the policy of S (DL-196).
    let facts = exchange.facts(url, store::is_public(&s.meta));
    let partition = delta_partition(s.partition, exchange.request_partition(), &facts);
    // DL-199: the `Cache-Control` of D is not a store input; the stored
    // directives of S are (DL-231 (b)).
    let stored = exchange.store_delta(&s.stored_cache_control);
    let snapshot = NewSnapshot {
        partition,
        url: s.url.clone(),
        original: patch.document().to_vec(),
        analysis: patch.analysis().clone(),
        meta: patch.snapshot_meta().clone(),
        from_delta: true,
    };
    Decision {
        outcome: RqpOutcome::Patched,
        error: None,
        next: Next::Show,
        metric: false,
        snapshot: Some(snapshot),
        stored,
        patch: Some(Box::new(patch)),
    }
}

/// Section 6.3 item 3: a `200` `text/html` with `Rq-Version: 1` from an
/// allowed final URL.
fn full(
    config: &RqpConfig,
    url: &ParsedUrl,
    response: &ResponseView<'_>,
    head: &ResponseHead<'_>,
    exchange: &Exchange,
) -> Decision {
    // Cache identity rule 4: a partition change cancels the session; the
    // page is not shown from the old partition.
    if response.partition_changed {
        return rejected(ErrorCode::AuthPartitionChanged, Next::WebviewLoad);
    }
    // Manifest and patch section 1.7, client item 6 (H-62, DL-177): first.
    if !head.decoded_as_utf8(response.body) {
        return rejected(ErrorCode::ManifestInvalid, Next::Show);
    }
    let document = match read_full_document(
        response.body,
        url.origin(),
        url.path(),
        config.limits.template(),
    ) {
        Ok(document) => document,
        Err(error) => return rejected(error.code(), Next::Show),
    };
    let (original, analysis, manifest) = document.into_parts();
    let meta = SnapshotMeta {
        template_revision: analysis.template_revision,
        page_revision: manifest.page_revision,
        blocks: analysis
            .blocks
            .iter()
            .map(|block| block.descriptor.clone())
            .collect(),
        policy: manifest.policy,
        limits: manifest.limits,
    };
    let facts = exchange.facts(url, store::is_public(&meta));
    let partition = store_partition(exchange.request_partition(), &facts);
    let stored = exchange.store_full(response.status);
    let snapshot = NewSnapshot {
        partition,
        url: url.binding_url().to_owned(),
        original,
        analysis,
        meta,
        from_delta: false,
    };
    Decision {
        outcome: RqpOutcome::Stored,
        error: None,
        next: Next::Show,
        metric: false,
        snapshot: Some(snapshot),
        stored,
        patch: None,
    }
}

/// A normal response: no RQP for this navigation, no error.
const fn normal(next: Next) -> Decision {
    Decision {
        outcome: RqpOutcome::Normal,
        error: None,
        next,
        metric: false,
        snapshot: None,
        stored: false,
        patch: None,
    }
}

/// A rejected response with its catalog code.
const fn rejected(code: ErrorCode, next: Next) -> Decision {
    Decision {
        outcome: RqpOutcome::Rejected,
        error: Some(code),
        next,
        metric: false,
        snapshot: None,
        stored: false,
        patch: None,
    }
}
