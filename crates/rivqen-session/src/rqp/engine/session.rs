// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! One RQP session: the opening lookup, at most two network exchanges (the
//! request and the one fallback load), the decision, the delivery and the
//! cache write (WP-08 S4; session FSM section 6).
//!
//! A session is in one of two states:
//!
//! - [`State::Lookup`]: it waits for the answer to its `Lookup` effect,
//!   with the lookup deadline (DL-238 L-2): the time of the open plus
//!   `Deadlines::head_ms`. A `Tick` at or after it ends the session with a
//!   normal load and `STORAGE_UNAVAILABLE`, so a store that never answers
//!   does not hold the navigation.
//! - [`State::Network`]: it waits for the head, the body or the end of its
//!   current exchange, with the deadline of FSM-05.
//!
//! Every other state of section 1 is one call: a decision ends the session
//! in the same call (`Show` or `LoadUrl`, then the cache write, `Result`
//! and `Closed`), or it starts the fallback load.

use core::fmt;

use rivqen_cache::key::Partition;
use rivqen_cache::txn::{EntryVersion, Epoch, SnapshotBody, StoredEntry, TxnOp};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::PageBytes;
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
    /// partition first). The page of S is kept once (DL-238 L-3): in
    /// `StoredRqp::original` while the session waits; the page of the
    /// stored entry is empty until [`Opening::page_to_base`] moves it there
    /// for the refresh after a `304`.
    pub(super) snapshot: Option<(StoredRqp, StoredEntry)>,
}

impl Opening {
    /// Move the page of S from `StoredRqp::original` into the stored entry
    /// (no copy): the base of `Freshness::NotModified`, whose checks compare
    /// the page. After it, `StoredRqp::original` is empty: the refresh and
    /// the delivery of S read the page of the entry. Called once, for a
    /// final `304` decision; no other write reads the page of the base
    /// (`Freshness::Patched` reads its metadata only).
    fn page_to_base(&mut self) {
        if let Some((s, entry)) = self.snapshot.as_mut() {
            entry.body.page = PageBytes::new(core::mem::take(&mut s.original));
        }
    }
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
    /// The buffered body, at most the F limit of H-158
    /// (`TemplateLimits::max_full_bytes` of the navigation, DL-253).
    pub(super) body: Vec<u8>,
}

/// The state of a session.
enum State {
    /// Waiting for the answer to `Lookup` until `deadline` (DL-238 L-2).
    Lookup {
        /// The lookup deadline.
        deadline: Instant,
    },
    /// Waiting for the network.
    Network {
        /// The opening lookup.
        opening: Box<Opening>,
        /// The current exchange.
        exchange: Box<Exchange>,
    },
}

/// The cache write of a session (H-179).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Write {
    /// The session writes its decisions.
    On,
    /// A cache read failed: the session stores no data until it ends.
    Off,
}

/// One RQP session.
pub(super) struct Session {
    /// The URL of the navigation.
    pub(super) url: ParsedUrl,
    /// The partition of the account.
    pub(super) partition: PartitionId,
    /// The nonce of the first network attempt (DL-063).
    pub(super) nonce: Option<Nonce>,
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
    /// `Off` after a failed opening read (H-179, DL-266): the session
    /// stores no data, and a later lookup answer gives no effect.
    /// [`Session::handle`] keeps removal and disable (H-185).
    write: Write,
    /// What the opening lookup gave (DL-238 CR-3): a `Stored` result
    /// replaces a usable S.
    opening_s: OpeningS,
}

/// What the opening lookup of a session gave (DL-238 CR-3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpeningS {
    /// No lookup answer yet, no entry, or no entry that reads back.
    NotUsable,
    /// An S that `record::stored_snapshot` read back.
    Usable,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match self.state {
            State::Lookup { .. } => "Lookup",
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
    /// The time of the open.
    pub(super) opened: Now,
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
    /// A session that waits for its lookup, and the `ScheduleTimer` effect
    /// of the lookup deadline (DL-238 L-2).
    pub(super) fn new(config: &RqpEngineConfig, parts: NewSession) -> (Self, RqpEffect) {
        let deadline = after(parts.opened.mono, config.deadlines.head_ms);
        let session = Self {
            url: parts.url,
            partition: parts.partition,
            nonce: parts.nonce,
            platform_fields: parts.platform_fields,
            vary_key: parts.vary_key,
            public_asked: parts.public_asked,
            state: State::Lookup { deadline },
            sends: 0,
            shown: false,
            result_given: false,
            write: Write::On,
            opening_s: OpeningS::NotUsable,
        };
        (session, RqpEffect::ScheduleTimer(deadline))
    }

    /// The session waits for the network: it holds the buffer of its
    /// exchange and the S of its opening (`RqpEngine::is_buffering`).
    pub(super) const fn buffers(&self) -> bool {
        matches!(self.state, State::Network { .. })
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
    ///
    /// The one point of the write switch (H-179): after a failed opening
    /// read, keep only `Remove` and `DisableKey` (H-185).
    pub(super) fn handle(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        input: RqpInput,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        let start = out.len();
        let fate = self.route(config, now, input, out);
        if self.write == Write::Off {
            let mut tail = out.split_off(start);
            // Invariant (H-185): only removal and disable pass; any other
            // operation, also one added later, is cut (fail-closed).
            tail.retain(|effect| match effect {
                RqpEffect::Cache(txn) => {
                    matches!(txn.op, TxnOp::Remove { .. } | TxnOp::DisableKey { .. })
                }
                _ => true,
            });
            out.append(&mut tail);
        }
        fate
    }

    /// The input to its step (see [`Self::handle`]).
    fn route(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        input: RqpInput,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        match input {
            RqpInput::Lookup(lookup) => self.on_lookup(config, now, &lookup, out),
            RqpInput::LookupFailed => self.on_lookup_failed(config, now, out),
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
            State::Lookup { .. } | State::Network { .. } => None,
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
            if self.write == Write::Off {
                // DL-266: after a failed opening read the opening has no
                // epochs to compare.
                return Fate::Stays;
            }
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
        self.opening_s = if opening.snapshot.is_some() {
            OpeningS::Usable
        } else {
            OpeningS::NotUsable
        };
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

    /// The failed opening read (H-179, DL-266): the request goes at once as
    /// a miss (no S, so no validators and no delta offer), and the session
    /// stores no data. A removal uses zero epochs and `Expect::Absent`
    /// because the lookup gave no entry. Out of the lookup wait it changes
    /// nothing.
    fn on_lookup_failed(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        if !matches!(self.state, State::Lookup { .. }) {
            return Fate::Stays;
        }
        self.write = Write::Off;
        self.opening_s = OpeningS::NotUsable;
        let opening = Opening {
            request_epoch: Epoch(0),
            public_epoch: Epoch(0),
            site_epoch: Epoch(0),
            request_version: None,
            public_version: None,
            snapshot: None,
        };
        let plan = plan_request(
            &config.navigation,
            &self.url,
            self.partition,
            None,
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
        // DL-238 L-3: the page of S stays once, in `StoredRqp::original`;
        // the kept entry has no page (`Opening::page_to_base`).
        let read = |entry: &StoredEntry, partition: Partition| {
            record::stored_snapshot(entry, partition, &self.url, &values, &self.vary_key, limits)
                .map(|s| (s, without_page(entry)))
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
    /// the F limit of H-158 (DL-253): `TemplateLimits::max_full_bytes` of
    /// the navigation limits, the limit of O plus the largest manifest
    /// element (65 593 bytes), the limit that `decide` applies to F. Over it
    /// the session ends with a normal load and `DOCUMENT_TOO_LARGE`. Bytes
    /// before the head give no effect.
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
            .is_some_and(|total| total <= max_body_bytes(config));
        if !fits {
            return self.fail(ErrorCode::DocumentTooLarge, out);
        }
        exchange.body.extend_from_slice(bytes);
        Fate::Stays
    }

    /// A `Tick` at or after the deadline of the current wait ends it: a
    /// lookup that the store did not answer is `STORAGE_UNAVAILABLE`
    /// (DL-238 L-2); in the network state it is a transport failure of the
    /// current exchange (FSM-05): `TIMEOUT_FIRST_BYTE` before the head,
    /// `TIMEOUT_TOTAL` after it.
    fn on_tick(&mut self, config: &RqpEngineConfig, now: Now, out: &mut Vec<RqpEffect>) -> Fate {
        let exchange = match &self.state {
            State::Lookup { deadline } => {
                return if now.mono >= *deadline {
                    self.fail(ErrorCode::StorageUnavailable, out)
                } else {
                    Fate::Stays
                };
            }
            State::Network { exchange, .. } => exchange,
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
    /// decision and its effects. An end of another exchange or before the
    /// head gives no effect.
    fn on_end(
        &mut self,
        config: &RqpEngineConfig,
        now: Now,
        id: ExchangeId,
        out: &mut Vec<RqpEffect>,
    ) -> Fate {
        // The placeholder state never stays: every path below puts the
        // state back, ends the session or puts the fallback exchange in
        // place (`send`).
        let placeholder = State::Lookup {
            deadline: Instant(0),
        };
        let (mut opening, exchange) = match core::mem::replace(&mut self.state, placeholder) {
            State::Network { opening, exchange }
                if exchange.id == id && exchange.head.is_some() =>
            {
                (opening, exchange)
            }
            other => {
                self.state = other;
                return Fate::Stays;
            }
        };
        let Exchange {
            plan,
            sent,
            head,
            body,
            ..
        } = *exchange;
        let Some((head, at)) = head else {
            // Not reached: the match above checked the head. Fail closed.
            return self.fail(ErrorCode::TransportDisconnected, out);
        };
        let snapshot = opening.snapshot.as_ref().map(|(s, _)| s);
        let view = ResponseView {
            final_url: &head.final_url,
            redirected: head.redirected,
            status: head.status,
            fields: &head.fields,
            body: &body,
            fields_visible: head.fields_visible,
            credentials: head.credentials,
            // A change of the account stops the session first
            // (`RqpEngine::partition_changed`), so a session that decides
            // has the partition of its request.
            partition_changed: false,
        };
        let mut decision = decide(&config.navigation, &plan, self.partition, snapshot, &view);
        if decision.next == Next::FallbackLoad && !plan.fallback {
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
        // The decision is final: the base entry of the refresh after a
        // `304` gets the page of S (DL-238 L-3).
        if decision.outcome == RqpOutcome::NotModified {
            opening.page_to_base();
        }
        let response = write::Response {
            head: &head,
            at,
            sent: sent.wall,
            plan: &plan,
        };
        let txn = write::transaction(config, self, &opening, &response, &decision);
        // H-169: the page fields of the shown document, read before S moves
        // out of the opening; `None` gives `LoadUrl` (fail closed).
        let fields = write::shown_fields(&opening, &response, decision.outcome);
        // DL-238 L-3: the document moves into `Show`; no copy.
        let document = match (decision.outcome, decision.next) {
            (RqpOutcome::Stored, Next::Show) if self.shows_full(&head, &plan) => Some(body),
            (RqpOutcome::Patched, Next::Show) => decision.snapshot.take().map(|p| p.original),
            (RqpOutcome::NotModified, Next::Keep) => opening
                .snapshot
                .take()
                .map(|(_, entry)| entry.body.page.into_vec()),
            _ => None,
        };
        self.deliver(document.zip(fields), out);
        if let Some(txn) = txn {
            out.push(RqpEffect::Cache(Box::new(txn)));
        }
        push_metric(&decision, out);
        self.end(decision.outcome, decision.error, out)
    }

    /// DL-238 M-1: the web view shows F with the URL of the session as its
    /// base URL, so F is shown only when it is the page of that URL: the
    /// final URL of the head parses, its U is the U of the request and of
    /// the session, and the response did not come through a redirect.
    /// Else the web view loads the URL itself and follows the redirect with
    /// the real origin; the result of the decision does not change.
    fn shows_full(&self, head: &RqpResponseHead, plan: &RequestPlan) -> bool {
        let session_u = self.url.binding_url();
        !head.redirected
            && plan.url == session_u
            && rivqen_url::parse(&head.final_url).is_ok_and(|url| url.binding_url() == session_u)
    }

    /// The delivery of a decision (H-66, DL-234 (a), H-169): `Show` of a
    /// document (F, P or S after a `304`) with its page fields, or a normal
    /// load by the web view.
    fn deliver(&mut self, shown: Option<(Vec<u8>, Vec<FieldLine>)>, out: &mut Vec<RqpEffect>) {
        match shown {
            Some((document, fields)) => {
                self.shown = true;
                out.push(RqpEffect::Show { document, fields });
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

    /// The session stops (a partition change, DL-229 (a), the stop call of
    /// the engine): a normal load when nothing was shown, the result with
    /// `code`, `Closed`. No write. Always [`Fate::Ends`].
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

    /// A `Result`; `replaced` only for `Stored` over a usable S (DL-238
    /// CR-3).
    fn push_result(
        &mut self,
        outcome: RqpOutcome,
        error: Option<ErrorCode>,
        out: &mut Vec<RqpEffect>,
    ) {
        self.result_given = true;
        out.push(RqpEffect::Result {
            outcome,
            error,
            replaced: outcome == RqpOutcome::Stored && self.opening_s == OpeningS::Usable,
        });
    }
}

/// The largest body that a session buffers (DL-253): the F limit of H-158,
/// `TemplateLimits::max_full_bytes` of the navigation limits. `decide`
/// rejects a larger F, so a larger body never shows.
fn max_body_bytes(config: &RqpEngineConfig) -> usize {
    config.navigation.limits.template().max_full_bytes()
}

/// `Metric` when the decision counts for the kill switch.
fn push_metric(decision: &Decision, out: &mut Vec<RqpEffect>) {
    if decision.metric
        && let Some(code) = decision.error
    {
        out.push(RqpEffect::Metric(code));
    }
}

/// A copy of `entry` without its page (DL-238 L-3): the page of S is kept
/// once, in `StoredRqp::original`.
fn without_page(entry: &StoredEntry) -> StoredEntry {
    StoredEntry {
        meta: entry.meta.clone(),
        version: entry.version,
        body: SnapshotBody {
            page: PageBytes::new(Vec::new()),
            template: entry.body.template.clone(),
            data: entry.body.data.clone(),
            fields: entry.body.fields.clone(),
        },
    }
}
