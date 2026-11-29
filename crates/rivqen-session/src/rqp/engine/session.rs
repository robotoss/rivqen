// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! One RQP session: the opening lookup, at most two network exchanges (the
//! request and the one fallback load), the decision, the delivery and the
//! cache write (WP-08 S4; session FSM section 6).
//!
//! A session is in one of two states:
//!
//! - [`State::Lookup`]: it waits for the answer to its `Lookup` effect.
//!   There is no deadline: the store answers, or the app destroys the
//!   session.
//! - [`State::Network`]: it waits for the head, the body or the end of its
//!   current exchange, with the deadline of FSM-05.
//!
//! Every other state of section 1 is one call: a decision ends the session
//! in the same call (`Show` or `LoadUrl`, then the cache write, `Result`
//! and `Closed`), or it starts the fallback load.

use core::fmt;

use rivqen_cache::key::Partition;
use rivqen_cache::txn::{EntryVersion, Epoch, StoredEntry};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_proto::types::Nonce;
use rivqen_url::ParsedUrl;

use super::super::navigation::{decide, plan_request};
use super::super::record::{self, RequestValues, VaryKey};
use super::super::types::{Decision, Next, RequestPlan, ResponseView, RqpOutcome, StoredRqp};
use super::write;
use super::{RqpEffect, RqpEngineConfig, RqpInput, RqpLookup, RqpRequest, RqpResponseHead};
use crate::common::{ExchangeId, Now, TransportError};

/// The most network exchanges of one session: the request and the one
/// fallback load (negotiation section 6.3, item 5).
const MAX_SENDS: u64 = 2;

/// What the session does after an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    /// The session waits for more input.
    Stays,
    /// The effects end with `Closed`; the engine drops the session.
    Ends,
}

/// The opening lookup (DL-220, DL-229 (a)): the epochs of every write, the
/// versions of the entries that the session saw, and S.
pub(super) struct Opening {
    /// The epoch of the request partition.
    pub(super) request_epoch: Epoch,
    /// The epoch of `public` (read only when the session asked for it).
    pub(super) public_epoch: Epoch,
    /// The epoch of the site clear.
    pub(super) site_epoch: Epoch,
    /// The version of the entry under the request key, if one existed.
    pub(super) request_version: Option<EntryVersion>,
    /// The version of the entry under the `public` key, if the session
    /// asked for it and one existed.
    pub(super) public_version: Option<EntryVersion>,
    /// S and the stored entry that it came from (DL-039: the request
    /// partition first).
    pub(super) snapshot: Option<(StoredRqp, StoredEntry)>,
}

/// The current network exchange.
pub(super) struct Exchange {
    /// The id that the answers name.
    pub(super) id: ExchangeId,
    /// The plan of its request.
    pub(super) plan: RequestPlan,
    /// The time of the call that gave its `Send`.
    pub(super) sent: Now,
    /// The head and the wall time of its arrival.
    pub(super) head: Option<(Box<RqpResponseHead>, UnixTime)>,
    /// The buffered body, at most `max_document_bytes`.
    pub(super) body: Vec<u8>,
}

/// The state of a session.
enum State {
    /// Waiting for the answer to `Lookup`.
    Lookup,
    /// Waiting for the network.
    Network {
        /// The opening lookup.
        opening: Box<Opening>,
        /// The current exchange.
        exchange: Box<Exchange>,
    },
}

/// One RQP session.
pub(super) struct Session {
    /// The URL of the navigation.
    pub(super) url: ParsedUrl,
    /// The partition of the account.
    pub(super) partition: PartitionId,
    /// The nonce of the first network attempt (DL-063).
    nonce: Option<Nonce>,
    /// The request fields that the platform adds (H-160).
    pub(super) platform_fields: Vec<FieldLine>,
    /// The key of the `Vary` digests.
    pub(super) vary_key: VaryKey,
    /// The session asked for the `public` entry.
    pub(super) public_asked: bool,
    state: State,
    /// The number of `Send` effects (at most [`MAX_SENDS`]).
    sends: u64,
    /// A `Show` effect was given.
    shown: bool,
    /// A `Result` effect was given.
    result_given: bool,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match self.state {
            State::Lookup => "Lookup",
            State::Network { .. } => "Network",
        };
        f.debug_struct("Session")
            .field("state", &state)
            .field("sends", &self.sends)
            .field("shown", &self.shown)
            .field("result_given", &self.result_given)
            .finish_non_exhaustive()
    }
}

/// The parts of an open that a session keeps.
pub(super) struct NewSession {
    pub(super) url: ParsedUrl,
    pub(super) partition: PartitionId,
    pub(super) nonce: Option<Nonce>,
    pub(super) platform_fields: Vec<FieldLine>,
    pub(super) vary_key: VaryKey,
    pub(super) public_asked: bool,
}

/// The deadline `ms` milliseconds after `at` (saturating: a deadline past
/// the end of the clock never passes).
const fn after(at: Instant, ms: u64) -> Instant {
    Instant(at.0.saturating_add(ms))
}

/// The catalog code of a transport failure.
const fn transport_code(error: TransportError) -> ErrorCode {
    match error {
        TransportError::Tls => ErrorCode::TlsError,
        TransportError::Refused | TransportError::Connection | TransportError::Read => {
            ErrorCode::TransportDisconnected
        }
    }
}

impl Session {
    /// A session that waits for its lookup.
    pub(super) fn new(parts: NewSession) -> Self {
        Self {
            url: parts.url,
            partition: parts.partition,
            nonce: parts.nonce,
            platform_fields: parts.platform_fields,
            vary_key: parts.vary_key,
            public_asked: parts.public_asked,
            state: State::Lookup,
            sends: 0,
            shown: false,
            result_given: false,
        }
    }

    /// The request values of the `Vary` digests (DL-232 (a)): the engine
    /// has no request field of its own, so only the platform fields count.
    pub(super) fn values(&self) -> RequestValues<'_> {
        RequestValues {
            session_fields: &[],
            platform_fields: &self.platform_fields,
        }
    }

    /// One input (module documentation).
    pub(super) fn handle(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        input: RqpInput,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        match input {
            RqpInput::Lookup(lookup) => self.on_lookup(config, now, &lookup, out),
            RqpInput::ResponseHead(head) => self.on_head(config, now, head, out),
            RqpInput::BodyChunk { exchange, bytes } => self.on_chunk(config, exchange, &bytes, out),
            RqpInput::BodyEnd { exchange } => self.on_end(config, now, exchange, out),
            RqpInput::TransportFailed { exchange, error } => {
                if self.current(exchange).is_some() {
                    self.fail(transport_code(error), out)
                } else {
                    Fate::Stays
                }
            }
            RqpInput::Tick => self.on_tick(config, now, out),
            RqpInput::Destroy => self.destroy(out),
        }
    }

    /// The current exchange when `id` names it.
    fn current(&self, id: ExchangeId) -> Option<&Exchange> {
        match &self.state {
            State::Network { exchange, .. } if exchange.id == id => Some(exchange),
            State::Lookup | State::Network { .. } => None,
        }
    }

    /// The answer to `Lookup`. In the network state it is a later lookup:
    /// other epochs than the ones of the opening lookup stop the session
    /// with no write (DL-229 (a)); the same epochs change nothing.
    fn on_lookup(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        lookup: &RqpLookup,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        if let State::Network { opening, .. } = &self.state {
            let same = opening.request_epoch == lookup.request_epoch
                && opening.site_epoch == lookup.site_epoch
                && (!self.public_asked || opening.public_epoch == lookup.public_epoch);
            return if same {
                Fate::Stays
            } else {
                self.stop(ErrorCode::AuthPartitionChanged, out)
            };
        }
        let opening = self.opening(config, lookup);
        let plan = plan_request(
            &config.navigation,
            &self.url,
            self.partition,
            opening.snapshot.as_ref().map(|(s, _)| s),
            self.nonce,
            false,
        );
        self.send(config, now, Box::new(opening), plan, out)
    }

    /// The epochs, the versions and S of `lookup` (DL-039: S of the entry
    /// of the request partition, else of the `public` entry; an entry that
    /// does not read back is not S).
    fn opening(&self, config: &RqpEngineConfig, lookup: &RqpLookup) -> Opening {
        let public = lookup.public.as_ref().filter(|_| self.public_asked);
        let limits = config.navigation.limits.template();
        let values = self.values();
        let read = |entry: &StoredEntry, partition: Partition| {
            record::stored_snapshot(entry, partition, &self.url, &values, &self.vary_key, limits)
                .map(|s| (s, entry.clone()))
        };
        let snapshot = lookup
            .request
            .as_ref()
            .and_then(|entry| read(entry, Partition::Scoped(self.partition)))
            .or_else(|| public.and_then(|entry| read(entry, Partition::Public)));
        Opening {
            request_epoch: lookup.request_epoch,
            public_epoch: lookup.public_epoch,
            site_epoch: lookup.site_epoch,
            request_version: lookup.request.as_ref().map(|entry| entry.version),
            public_version: public.map(|entry| entry.version),
            snapshot,
        }
    }

    /// Send the request of `plan`: `Send` and the head deadline. A plan
    /// without RQP fields (the fields of a snapshot that break their
    /// invariant) or a third send ends the session with a normal load.
    fn send(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        opening: Box<Opening>,
        plan: RequestPlan,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        if !plan.rqp || self.sends >= MAX_SENDS {
            out.push(RqpEffect::LoadUrl);
            return self.end(RqpOutcome::Normal, None, out);
        }
        let id = ExchangeId(self.sends);
        self.sends = self.sends.saturating_add(1);
        out.push(RqpEffect::Send(RqpRequest {
            exchange: id,
            fields: plan.fields.clone(),
            fallback: plan.fallback,
        }));
        out.push(RqpEffect::ScheduleTimer(after(
            now.mono,
            config.deadlines.head_ms,
        )));
        self.state = State::Network {
            opening,
            exchange: Box::new(Exchange {
                id,
                plan,
                sent: now,
                head: None,
                body: Vec::new(),
            }),
        };
        Fate::Stays
    }

    /// The first head of the current exchange: kept, and the deadline
    /// moves to the end of the body. Another head gives no effect.
    fn on_head(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        head: Box<RqpResponseHead>,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        if let State::Network { exchange, .. } = &mut self.state
            && exchange.id == head.exchange
            && exchange.head.is_none()
        {
            out.push(RqpEffect::ScheduleTimer(after(
                exchange.sent.mono,
                config.deadlines.total_ms,
            )));
            exchange.head = Some((head, now.wall));
        }
        Fate::Stays
    }

    /// Body bytes of the current exchange after its head, buffered up to
    /// `max_document_bytes`; over it the session ends with a normal load
    /// and `DOCUMENT_TOO_LARGE`. Bytes before the head give no effect.
    fn on_chunk(
        &mut self,
        config: &RqpEngineConfig,
        id: ExchangeId,
        bytes: &[u8],
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        let State::Network { exchange, .. } = &mut self.state else {
            return Fate::Stays;
        };
        if exchange.id != id || exchange.head.is_none() {
            return Fate::Stays;
        }
        let fits = exchange
            .body
            .len()
            .checked_add(bytes.len())
            .is_some_and(|total| total <= config.max_document_bytes);
        if !fits {
            return self.fail(ErrorCode::DocumentTooLarge, out);
        }
        exchange.body.extend_from_slice(bytes);
        Fate::Stays
    }

    /// A `Tick` at or after the deadline of the current wait is a transport
    /// failure of the current exchange (FSM-05): `TIMEOUT_FIRST_BYTE` before
    /// the head, `TIMEOUT_TOTAL` after it.
    fn on_tick(&mut self, config: &RqpEngineConfig, now: Now, out: &mut Vec<RqpEffect>) -> Fate {
        let State::Network { exchange, .. } = &self.state else {
            return Fate::Stays;
        };
        let (deadline, code) = if exchange.head.is_none() {
            (
                after(exchange.sent.mono, config.deadlines.head_ms),
                ErrorCode::TimeoutFirstByte,
            )
        } else {
            (
                after(exchange.sent.mono, config.deadlines.total_ms),
                ErrorCode::TimeoutTotal,
            )
        };
        if now.mono >= deadline {
            self.fail(code, out)
        } else {
            Fate::Stays
        }
    }

    /// The end of the body of the current exchange after its head: the
    /// decision and its effects.
    fn on_end(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        id: ExchangeId,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        let state = core::mem::replace(&mut self.state, State::Lookup);
        let State::Network { opening, exchange } = state else {
            return Fate::Stays;
        };
        let Some((head, at)) = exchange.head.as_ref().filter(|_| exchange.id == id) else {
            self.state = State::Network { opening, exchange };
            return Fate::Stays;
        };
        let snapshot = opening.snapshot.as_ref().map(|(s, _)| s);
        let view = ResponseView {
            final_url: &head.final_url,
            redirected: head.redirected,
            status: head.status,
            fields: &head.fields,
            body: &exchange.body,
            fields_visible: head.fields_visible,
            credentials: head.credentials,
            // A change of the account stops the session first
            // (`RqpEngine::partition_changed`), so a session that decides
            // has the partition of its request.
            partition_changed: false,
        };
        let decision = decide(
            &config.navigation,
            &exchange.plan,
            self.partition,
            snapshot,
            &view,
        );
        if decision.next == Next::FallbackLoad && !exchange.plan.fallback {
            push_metric(&decision, out);
            self.push_result(decision.outcome, decision.error, out);
            let plan = plan_request(
                &config.navigation,
                &self.url,
                self.partition,
                None,
                None,
                true,
            );
            return self.send(config, now, opening, plan, out);
        }
        let response = write::Response {
            head,
            at: *at,
            sent: exchange.sent.wall,
            plan: &exchange.plan,
        };
        let txn = write::transaction(config, self, &opening, &response, &decision);
        self.deliver(&decision, &opening, &exchange.body, out);
        if let Some(txn) = txn {
            out.push(RqpEffect::Cache(Box::new(txn)));
        }
        push_metric(&decision, out);
        self.end(decision.outcome, decision.error, out)
    }

    /// The delivery of a decision (H-66, DL-234 (a)): F (the response
    /// body), P (the patched document) or S after a `304`; every other
    /// decision is a normal load by the web view.
    fn deliver(
        &mut self,
        decision: &Decision,
        opening: &Opening,
        body: &[u8],
        out: &mut Vec<RqpEffect>,
    ) {
        let document = match (decision.outcome, decision.next) {
            (RqpOutcome::Stored, Next::Show) => Some(body.to_vec()),
            (RqpOutcome::Patched, Next::Show) => decision
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.original.clone()),
            (RqpOutcome::NotModified, Next::Keep) => {
                opening.snapshot.as_ref().map(|(s, _)| s.original.clone())
            }
            _ => None,
        };
        match document {
            Some(document) => {
                self.shown = true;
                out.push(RqpEffect::Show { document });
            }
            None => out.push(RqpEffect::LoadUrl),
        }
    }

    /// A failure of the current wait (FSM-06): a normal load, the result
    /// with `code`, `Closed`.
    fn fail(&mut self, code: ErrorCode, out: &mut Vec<RqpEffect>) -> Fate {
        out.push(RqpEffect::LoadUrl);
        self.end(RqpOutcome::Rejected, Some(code), out)
    }

    /// The session stops (a partition change, DL-229 (a)): a normal load
    /// when nothing was shown, the result with `code`, `Closed`. No write.
    pub(super) fn stop(&mut self, code: ErrorCode, out: &mut Vec<RqpEffect>) -> Fate {
        if !self.shown {
            out.push(RqpEffect::LoadUrl);
        }
        self.end(RqpOutcome::Rejected, Some(code), out)
    }

    /// `Destroy` (FSM-04): a result when none was given (a normal outcome
    /// with no code: the navigation ended before a decision), `Closed`.
    fn destroy(&mut self, out: &mut Vec<RqpEffect>) -> Fate {
        if !self.result_given {
            self.push_result(RqpOutcome::Normal, None, out);
        }
        out.push(RqpEffect::Closed);
        Fate::Ends
    }

    /// The result, then `Closed`.
    fn end(
        &mut self,
        outcome: RqpOutcome,
        error: Option<ErrorCode>,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        self.push_result(outcome, error, out);
        out.push(RqpEffect::Closed);
        Fate::Ends
    }

    fn push_result(
        &mut self,
        outcome: RqpOutcome,
        error: Option<ErrorCode>,
        out: &mut Vec<RqpEffect>,
    ) {
        self.result_given = true;
        out.push(RqpEffect::Result { outcome, error });
    }
}

/// `Metric` when the decision counts for the kill switch.
fn push_metric(decision: &Decision, out: &mut Vec<RqpEffect>) {
    if decision.metric
        && let Some(code) = decision.error
    {
        out.push(RqpEffect::Metric(code));
    }
}
