// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The request and the response decision of one RQP navigation (WP-08 S3
//! contract; negotiation sections 6.1 to 6.3).
//!
//! Owner of the bodies and of the private items: lane L1 (T-01). The public
//! items are the contract. Until L1 is integrated, a request carries no RQP
//! field and every response is a normal page (fail closed).

use rivqen_model::ids::PartitionId;
use rivqen_proto::types::Nonce;
use rivqen_url::ParsedUrl;

use super::types::{Decision, Next, RequestPlan, ResponseView, RqpConfig, RqpOutcome, StoredRqp};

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
    let _ = (config, url, request_partition, snapshot, nonce);
    RequestPlan {
        fields: Vec::new(),
        rqp: false,
        offered_delta: false,
        nonce: None,
        if_none_match: None,
        fallback,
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
    let _ = (config, plan, request_partition, snapshot, response);
    Decision {
        outcome: RqpOutcome::Normal,
        error: None,
        next: Next::WebviewLoad,
        metric: false,
        snapshot: None,
        patch: None,
    }
}
