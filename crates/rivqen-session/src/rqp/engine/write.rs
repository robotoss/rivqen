// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The cache write of a decision (WP-08 S4; FSM-07; DL-220, DL-231 (a),
//! DL-233 CR-1, DL-040 I-3).
//!
//! - A full document (`stored`) or a patched snapshot (`patched`): a commit
//!   only when `Decision::stored` is true, with `Freshness::Response` or
//!   `Freshness::Patched` (the base is the stored entry of S).
//! - A `304` that confirmed S: the refresh of S (`Freshness::NotModified`)
//!   when the store rules allow the `304`. A `304` with `no-store` (its own
//!   `Cache-Control`, or the stored one of S when it has none) or `Vary: *`
//!   gives the removal of S (fail closed: the server no longer allows the
//!   store). A credentialed `304` without the consent of H-150 writes
//!   nothing: S keeps the metadata of the exchange that stored it, and a
//!   `304` has no content that could need a consent. For S in `public`,
//!   only a `304` that meets the conditions of RQP-25 writes (DL-040 I-3):
//!   another `304` writes nothing, and S stays as it is.
//! - Every other decision writes nothing.
//!
//! The page fields of a write come from its freshness inputs
//! (`record::entry_fields`, H-169); [`shown_fields`] gives the web view the
//! same lines with the shown document.
//!
//! Every write names the request partition and the epochs of the opening
//! lookup (`WriteBasis::preconditions`, DL-220), and the version of the
//! entry that the lookup saw under the key of the target (`Expect`). The
//! target is the partition of the result; a key that the lookup did not
//! read (a final U other than U of the request) gets no write.

use rivqen_cache::header::{CacheControl, Vary, parse_cache_control, parse_vary};
use rivqen_cache::key::{Partition, Protocol};
use rivqen_cache::partition::{StoreFacts, store_partition};
use rivqen_cache::policy::{SkipReason, StoreDecision, StoreInput, store_decision};
use rivqen_cache::txn::{CacheTransaction, Expect};
use rivqen_model::http::FieldLine;
use rivqen_model::time::UnixTime;
use rivqen_proto::types::Mode;

use super::super::record::{self, Freshness, WriteBasis, entry_key};
use super::super::types::{Decision, NewSnapshot, RequestPlan, RqpOutcome, StoredRqp};
use super::session::{Opening, Session};
use super::{RqpEngineConfig, RqpResponseHead};

/// The status that the store decision of a refreshed S reads: the stored
/// response of S is a `200` (a `304` has no content of its own).
const STORED_STATUS: u16 = 200;

/// The response of the exchange that decided.
pub(super) struct Response<'a> {
    /// The head.
    pub(super) head: &'a RqpResponseHead,
    /// The wall time of the head (the response time).
    pub(super) at: UnixTime,
    /// The wall time of the send (the request time).
    pub(super) sent: UnixTime,
    /// The plan of the request.
    pub(super) plan: &'a RequestPlan,
}

/// The cache transaction of `decision`, or `None` (module documentation).
pub(super) fn transaction(
    config: &RqpEngineConfig,
    session: &Session,
    opening: &Opening,
    response: &Response<'_>,
    decision: &Decision,
) -> Option<CacheTransaction> {
    // CR-4 (DL-238): the host of the record is `ParsedUrl::host`.
    let host = session.url.host();
    let values = session.values();
    let key = &session.vary_key;
    match decision.outcome {
        RqpOutcome::Stored if decision.stored => {
            let snapshot = decision.snapshot.as_ref()?;
            let basis = basis(
                session,
                opening,
                snapshot.partition,
                response.plan,
                snapshot,
            )?;
            let freshness = Freshness::Response {
                fields: &response.head.fields,
                request_time: response.sent,
                response_time: response.at,
            };
            record::commit(&basis, snapshot, host, freshness, &values, key)
        }
        RqpOutcome::Patched if decision.stored => {
            let snapshot = decision.snapshot.as_ref()?;
            let (_, base) = opening.snapshot.as_ref()?;
            let basis = basis(
                session,
                opening,
                snapshot.partition,
                response.plan,
                snapshot,
            )?;
            let freshness = Freshness::Patched {
                base,
                fields: &response.head.fields,
                request_time: response.sent,
                response_time: response.at,
            };
            record::commit(&basis, snapshot, host, freshness, &values, key)
        }
        RqpOutcome::NotModified => refresh(config, session, opening, response, host),
        _ => None,
    }
}

/// The write basis for a result in `target` (DL-220): the epochs of the
/// opening lookup, the version of the entry that it saw under the key of
/// `target`. `None` when the lookup did not read that key: a `public`
/// target without the `public` lookup, another scoped partition, or a
/// result whose U is not U of the request.
fn basis(
    session: &Session,
    opening: &Opening,
    target: Partition,
    plan: &RequestPlan,
    snapshot: &NewSnapshot,
) -> Option<WriteBasis> {
    if snapshot.url != plan.url || snapshot.url != session.url.binding_url() {
        return None;
    }
    let (target_epoch, version) = match target {
        Partition::Scoped(owner) if owner == session.partition => {
            (opening.request_epoch, opening.request_version)
        }
        Partition::Public if session.public_asked => (opening.public_epoch, opening.public_version),
        Partition::Scoped(_) | Partition::Public => return None,
    };
    Some(WriteBasis {
        request_partition: session.partition,
        target,
        key: entry_key(target, &session.url),
        request_epoch: opening.request_epoch,
        target_epoch,
        site_epoch: opening.site_epoch,
        expect: version.map_or(Expect::Absent, Expect::Version),
    })
}

/// The refresh of S after a `304` that confirmed it (DL-233 CR-1; module
/// documentation).
fn refresh(
    config: &RqpEngineConfig,
    session: &Session,
    opening: &Opening,
    response: &Response<'_>,
    host: &str,
) -> Option<CacheTransaction> {
    let (s, base) = opening.snapshot.as_ref()?;
    let head = response.head;
    let fields = head.fields.as_slice();
    if s.partition == Partition::Public && !public_refresh_allowed(config, session, response, s) {
        return None;
    }
    let target_epoch = match s.partition {
        Partition::Public => opening.public_epoch,
        Partition::Scoped(_) => opening.request_epoch,
    };
    let basis = WriteBasis {
        request_partition: session.partition,
        target: s.partition,
        key: entry_key(s.partition, &session.url),
        request_epoch: opening.request_epoch,
        target_epoch,
        site_epoch: opening.site_epoch,
        expect: Expect::Version(base.version),
    };
    match refresh_decision(config, head, &s.stored_cache_control) {
        StoreDecision::Store => {}
        StoreDecision::Skip(SkipReason::NoStore | SkipReason::VaryAny) => {
            return record::remove(&basis);
        }
        StoreDecision::Skip(_) => return None,
    }
    // The page of S is the page of its entry (`Opening::page_to_base`,
    // DL-238 L-3).
    let snapshot = NewSnapshot {
        partition: s.partition,
        url: s.url.clone(),
        original: base.body.page.as_slice().to_vec(),
        analysis: s.analysis.clone(),
        meta: s.meta.clone(),
        from_delta: false,
    };
    let freshness = Freshness::NotModified {
        base,
        fields,
        request_time: response.sent,
        response_time: response.at,
    };
    let values = session.values();
    record::commit(
        &basis,
        &snapshot,
        host,
        freshness,
        &values,
        &session.vary_key,
    )
}

/// The page fields that go with the shown document of `outcome` (H-169):
/// [`record::entry_fields`] of the freshness inputs that the write of the
/// decision uses, so the web view gets the fields that the entry stores,
/// also when the decision writes nothing. F: the page fields of its
/// response; P: the stored page fields of S updated by name with the fields
/// of the delta (DL-256); S after a `304`: the stored page fields of S
/// updated by name with the fields of the `304`. `None` when the outcome
/// shows nothing, when S is missing (not reached: a patched snapshot and a
/// `304` need S), when a response or stored line is not a valid field line
/// (DL-257), or when the fields are over the head gate: the engine then
/// gives `LoadUrl` (fail closed), and a write of the same inputs gives the
/// removal of the entry.
pub(super) fn shown_fields(
    opening: &Opening,
    response: &Response<'_>,
    outcome: RqpOutcome,
) -> Option<Vec<FieldLine>> {
    let fields = response.head.fields.as_slice();
    let (request_time, response_time) = (response.sent, response.at);
    let base = opening.snapshot.as_ref().map(|(_, base)| base);
    let freshness = match outcome {
        RqpOutcome::Stored => Freshness::Response {
            fields,
            request_time,
            response_time,
        },
        RqpOutcome::Patched => Freshness::Patched {
            base: base?,
            fields,
            request_time,
            response_time,
        },
        RqpOutcome::NotModified => Freshness::NotModified {
            base: base?,
            fields,
            request_time,
            response_time,
        },
        _ => return None,
    };
    record::entry_fields(freshness)
}

/// A `Set-Cookie` or `Set-Cookie2` line (H-63; also an empty value).
fn has_set_cookie(fields: &[FieldLine]) -> bool {
    fields
        .iter()
        .any(|line| line.is("set-cookie") || line.is("set-cookie2"))
}

/// DL-040 I-3: a `304` updates the metadata of S in `public` only when it
/// meets the conditions of RQP-25 (cache identity rule 3), the conditions
/// under which a full document would go to `public`: the setting on, a
/// declared public origin, no redirect (H-67, also a final U that is not U
/// of the request), every field seen, no `private`, no `Set-Cookie`, the
/// manifest mode of S `public`, and an explicit `public` or known absent
/// credentials.
fn public_refresh_allowed(
    config: &RqpEngineConfig,
    session: &Session,
    response: &Response<'_>,
    s: &StoredRqp,
) -> bool {
    let head = response.head;
    let navigation = &config.navigation;
    let cache_control = parse_cache_control(&head.fields);
    let other_u = rivqen_url::parse(&head.final_url)
        .map_or(true, |url| url.binding_url() != response.plan.url);
    let facts = StoreFacts {
        public_enabled: navigation.public_enabled,
        origin_public: navigation
            .public_origins
            .iter()
            .any(|origin| origin == session.url.origin()),
        redirected: head.redirected || other_u,
        fields_visible: head.fields_visible,
        private: cache_control.private,
        explicit_public: cache_control.public,
        set_cookie: has_set_cookie(&head.fields),
        credentials: head.credentials,
        manifest_public: s.meta.policy.and_then(|policy| policy.mode) == Some(Mode::Public),
    };
    store_partition(session.partition, &facts) == Partition::Public
}

/// The store decision of S with the fields of the `304` (RFC 9111 section
/// 4.3.4, freshness rule 1, H-150): the `Cache-Control` of the `304` when
/// it has the field, else the directives stored with S; `Vary: *` of the
/// `304` does not store (the other `Vary` names are checked by
/// `record::commit` against the entries of S); the credentials and the
/// `Set-Cookie` of the `304` exchange (a hidden field set counts as a
/// `Set-Cookie`, H-64).
fn refresh_decision(
    config: &RqpEngineConfig,
    head: &RqpResponseHead,
    stored: &CacheControl,
) -> StoreDecision {
    let fields = head.fields.as_slice();
    let response = if fields.iter().any(|line| line.is("cache-control")) {
        parse_cache_control(fields)
    } else {
        *stored
    };
    let vary = match parse_vary(fields) {
        Vary::Any => Vary::Any,
        Vary::None | Vary::Names(_) => Vary::None,
    };
    let input = StoreInput {
        status: STORED_STATUS,
        request: &CacheControl::default(),
        response: &response,
        vary: &vary,
        credentials: head.credentials,
        set_cookie: has_set_cookie(fields) || !head.fields_visible,
        authenticated_cache: config.navigation.authenticated_cache,
        protocol: Protocol::Rqp,
    };
    store_decision(&input)
}
