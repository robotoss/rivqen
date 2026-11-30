// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Properties of the RQP engine for random input sequences (WP-08 S4
//! T-01): several sessions, lookups with S, a damaged entry or other epochs,
//! the parts of responses from the RQP client fixtures in any order and
//! for any exchange, transport failures, ticks, `Destroy` and partition
//! changes.
//!
//! - No input panics, and the same inputs give the same effects.
//! - A session gives at most two `Send` effects (the request and the one
//!   fallback load), with two different exchange ids.
//! - No effect names a session after its `Closed`.
//! - Every `Cache` effect names the request writer of the session with the
//!   epochs of its opening lookup (DL-220), and the epoch of the request
//!   partition or of `public` as the target epoch.
//! - A session that closes for another reason than `Destroy` ends with a
//!   delivered document or a normal load (FSM-06), and its last `Result`
//!   comes before `Closed` (a session that never opened has neither).
//! - `RqpEngine::stop` (WP-09 S1 T-03): an open session gives `LoadUrl`,
//!   the `Rejected` result with the code of the call and `Closed`, never a
//!   write or a `Show`; a closed or unknown session gives no effect.
//! - `replaced` of a `Result` (DL-238 CR-3) is true exactly when the
//!   outcome is `Stored` and the opening lookup gave an S that reads back.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod rqp_engine_support;
mod rqp_navigation_support;

use std::collections::BTreeMap;

use proptest::prelude::*;
use rivqen_cache::key::Partition;
use rivqen_cache::partition::Credentials;
use rivqen_cache::txn::{Epoch, StoredEntry, Writer};
use rivqen_model::error::ErrorCode;
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_session::common::{ExchangeId, Now, SessionId, TransportError};
use rivqen_session::rqp::engine::{
    RqpEffect, RqpEngine, RqpEngineConfig, RqpInput, RqpLookup, RqpOpen, RqpResponseHead,
};
use rivqen_session::rqp::types::RqpOutcome;
use rqp_engine_support::{engine_config, entry_of, vary_key};
use rqp_navigation_support::{
    P, Q, URL, body, fields, lines, nonce_of, public_config, snapshot, url,
};

const DELTA: &str = "FX-RQ-C32-NONCE-ACCEPTED";
const STORED: &str = "FX-RQ-C05-TYPE-UPPERCASE";
const PUBLIC: &str = "FX-RQ-C24-PUBLIC-NO-CREDENTIALS";
const PUBLIC_304: &str = "FX-RQ-C27-PUBLIC-SNAPSHOT-304";
const SCRIPT: &str = "FX-RQ-C08-SCRIPT";

/// One step of a run.
#[derive(Debug, Clone)]
enum Op {
    Open {
        q: bool,
        nonce: bool,
    },
    Lookup {
        session: usize,
        entry: u8,
        epochs: u8,
    },
    Head {
        session: usize,
        exchange: u64,
        kind: u8,
        credentials: u8,
        redirected: bool,
    },
    Chunk {
        session: usize,
        exchange: u64,
        kind: u8,
        part: u8,
    },
    End {
        session: usize,
        exchange: u64,
    },
    Respond {
        session: usize,
        exchange: u64,
        kind: u8,
        credentials: u8,
    },
    Fail {
        session: usize,
        exchange: u64,
        tls: bool,
    },
    Tick {
        session: usize,
        advance: u16,
    },
    Destroy {
        session: usize,
    },
    Stop {
        session: usize,
        code: u8,
    },
    PartitionChanged {
        q: bool,
    },
}

fn op() -> impl Strategy<Value = Op> {
    let s = 0_usize..4;
    let x = 0_u64..3;
    prop_oneof![
        (any::<bool>(), any::<bool>()).prop_map(|(q, nonce)| Op::Open { q, nonce }),
        (s.clone(), 0_u8..5, 0_u8..4).prop_map(|(session, entry, epochs)| Op::Lookup {
            session,
            entry,
            epochs
        }),
        (s.clone(), x.clone(), 0_u8..8, 0_u8..3, any::<bool>()).prop_map(
            |(session, exchange, kind, credentials, redirected)| Op::Head {
                session,
                exchange,
                kind,
                credentials,
                redirected
            }
        ),
        (s.clone(), x.clone(), 0_u8..8, 0_u8..3).prop_map(|(session, exchange, kind, part)| {
            Op::Chunk {
                session,
                exchange,
                kind,
                part,
            }
        }),
        (s.clone(), x.clone()).prop_map(|(session, exchange)| Op::End { session, exchange }),
        (s.clone(), x.clone(), 0_u8..8, 0_u8..3).prop_map(
            |(session, exchange, kind, credentials)| Op::Respond {
                session,
                exchange,
                kind,
                credentials
            }
        ),
        (s.clone(), x, any::<bool>()).prop_map(|(session, exchange, tls)| Op::Fail {
            session,
            exchange,
            tls
        }),
        (s.clone(), any::<u16>()).prop_map(|(session, advance)| Op::Tick { session, advance }),
        s.clone().prop_map(|session| Op::Destroy { session }),
        (s, 0_u8..3).prop_map(|(session, code)| Op::Stop { session, code }),
        any::<bool>().prop_map(|q| Op::PartitionChanged { q }),
    ]
}

/// The inputs that the runs share (built once per case).
struct World {
    s_scoped: StoredEntry,
    s_public: StoredEntry,
    damaged: StoredEntry,
    responses: Vec<(u16, Vec<FieldLine>, Vec<u8>)>,
}

fn world() -> World {
    let s_scoped = entry_of(&snapshot(DELTA, Partition::Scoped(P)), &[]);
    let s_public = entry_of(&snapshot(PUBLIC_304, Partition::Public), &[]);
    let mut damaged = s_scoped.clone();
    damaged.body.page = rivqen_model::safe::PageBytes::new(b"<p>no blocks</p>".to_vec());
    let revision = snapshot(DELTA, Partition::Scoped(P)).meta.page_revision;
    let responses = vec![
        (200, fields(STORED), body(STORED)),
        (200, fields(DELTA), body(DELTA)),
        (
            304,
            lines(&[("etag", &format!("\"{revision}\""))]),
            Vec::new(),
        ),
        (200, fields(SCRIPT), body(SCRIPT)),
        (200, fields(PUBLIC), body(PUBLIC)),
        (
            200,
            lines(&[("content-type", "text/html; charset=utf-8")]),
            b"<p>plain</p>".to_vec(),
        ),
        (304, lines(&[("cache-control", "no-store")]), Vec::new()),
        (500, Vec::new(), b"error".to_vec()),
    ];
    World {
        s_scoped,
        s_public,
        damaged,
        responses,
    }
}

const fn credentials(value: u8) -> Credentials {
    match value {
        0 => Credentials::Absent,
        1 => Credentials::Present,
        _ => Credentials::Unknown,
    }
}

/// The part `part` of 3 of `body`.
fn part_of(body: &[u8], part: u8) -> &[u8] {
    let third = body.len().div_ceil(3);
    let start = (usize::from(part) * third).min(body.len());
    let end = (start + third).min(body.len());
    &body[start..end]
}

/// What the run saw of one session.
#[derive(Default)]
struct Seen {
    partition: Option<PartitionId>,
    opening: Option<(Epoch, Epoch, Epoch)>,
    /// The opening lookup gave an S that reads back (the model of the
    /// lookup rules of DL-039 for the entries of [`World`]).
    usable_s: bool,
    sends: Vec<ExchangeId>,
    closed: bool,
    result: bool,
}

/// The catalog code of the stop step `code`.
const fn stop_code(code: u8) -> ErrorCode {
    match code {
        0 => ErrorCode::AuthPartitionChanged,
        1 => ErrorCode::StorageUnavailable,
        _ => ErrorCode::InternalError,
    }
}

/// The opening lookup `entry` of [`inputs_of`] gives a usable S to a
/// session of `partition` that asked for `public` (the runs use
/// `public_config`): the scoped S belongs to [`P`], the damaged entry does
/// not read back, and the `public` S reads back for every partition.
fn usable(entry: u8, partition: PartitionId) -> bool {
    match entry {
        1 => partition == P,
        2 | 4.. => true,
        _ => false,
    }
}

/// The effects of every call, with the session of each call.
type Trace = Vec<(SessionId, Vec<RqpEffect>)>;

fn run(config: &RqpEngineConfig, world: &World, ops: &[Op]) -> Result<Trace, TestCaseError> {
    let mut engine = RqpEngine::new(config.clone());
    let mut ids: Vec<SessionId> = Vec::new();
    let mut seen: BTreeMap<SessionId, Seen> = BTreeMap::new();
    let mut trace = Vec::new();
    let mut mono = 0_u64;
    for op in ops {
        mono += 1;
        let now = Now {
            mono: Instant(mono),
            wall: UnixTime(1_800_000_000 + mono / 1_000),
        };
        let pick = |i: usize| (!ids.is_empty()).then(|| ids[i % ids.len()]);
        let mut calls: Vec<(SessionId, Vec<RqpEffect>, bool)> = Vec::new();
        match op {
            Op::Open { q, nonce } => {
                let partition = if *q { Q } else { P };
                let open = RqpOpen {
                    url: url(URL),
                    partition,
                    nonce: nonce.then(|| nonce_of(DELTA)),
                    platform_fields: Vec::new(),
                    vary_key: vary_key(),
                };
                let (id, effects) = engine.open(now, open);
                prop_assert!(!seen.contains_key(&id), "a new id");
                let entry = seen.entry(id).or_default();
                entry.partition = Some(partition);
                if effects == [RqpEffect::LoadUrl, RqpEffect::Closed] {
                    entry.result = true; // a session that never opened
                } else {
                    // The lookup and its deadline (DL-238 L-2).
                    let deadline = Instant(now.mono.0 + engine.config().deadlines.head_ms);
                    let lookup = matches!(
                        effects.as_slice(),
                        [RqpEffect::Lookup { .. }, RqpEffect::ScheduleTimer(at)] if *at == deadline
                    );
                    prop_assert!(lookup, "the open: {:?}", effects);
                }
                ids.push(id);
                calls.push((id, effects, false));
            }
            Op::PartitionChanged { q } => {
                for (id, effects) in engine.partition_changed(now, if *q { Q } else { P }) {
                    calls.push((id, effects, false));
                }
            }
            Op::Stop { session, code } => {
                let Some(id) = pick(*session) else {
                    continue;
                };
                let was_open = seen.get(&id).is_some_and(|state| !state.closed);
                let effects = engine.stop(now, id, stop_code(*code));
                if was_open {
                    // An open session never showed a document: a `Show`
                    // closes it in the same call.
                    let stopped = [
                        RqpEffect::LoadUrl,
                        RqpEffect::Result {
                            outcome: RqpOutcome::Rejected,
                            error: Some(stop_code(*code)),
                            replaced: false,
                        },
                        RqpEffect::Closed,
                    ];
                    prop_assert_eq!(effects.as_slice(), &stopped, "the stop of an open session");
                } else {
                    prop_assert!(effects.is_empty(), "a stop after Closed: {:?}", effects);
                }
                calls.push((id, effects, false));
            }
            other => {
                let session = match other {
                    Op::Lookup { session, .. }
                    | Op::Head { session, .. }
                    | Op::Chunk { session, .. }
                    | Op::End { session, .. }
                    | Op::Respond { session, .. }
                    | Op::Fail { session, .. }
                    | Op::Tick { session, .. }
                    | Op::Destroy { session } => *session,
                    Op::Open { .. } | Op::PartitionChanged { .. } | Op::Stop { .. } => 0,
                };
                let Some(id) = pick(session) else {
                    continue;
                };
                let inputs = inputs_of(other, world, &mut mono, &mut seen, id);
                let now = Now {
                    mono: Instant(mono),
                    wall: UnixTime(1_800_000_000 + mono / 1_000),
                };
                let mut effects = Vec::new();
                for input in inputs {
                    effects.extend(engine.handle(now, id, input));
                }
                calls.push((id, effects, matches!(other, Op::Destroy { .. })));
            }
        }
        for (id, effects, destroy) in calls {
            check(&mut seen, id, &effects, destroy)?;
            trace.push((id, effects));
        }
    }
    Ok(trace)
}

/// The inputs of one step for the session `id`.
fn inputs_of(
    op: &Op,
    world: &World,
    mono: &mut u64,
    seen: &mut BTreeMap<SessionId, Seen>,
    id: SessionId,
) -> Vec<RqpInput> {
    let head = |exchange: u64, kind: u8, credentials_value: u8, redirected: bool| {
        let (status, fields, _) = &world.responses[usize::from(kind)];
        RqpInput::ResponseHead(Box::new(RqpResponseHead {
            exchange: ExchangeId(exchange),
            status: *status,
            fields: fields.clone(),
            final_url: URL.to_owned(),
            redirected,
            fields_visible: true,
            credentials: credentials(credentials_value),
        }))
    };
    match op {
        Op::Lookup { entry, epochs, .. } => {
            let (request, public) = match entry {
                0 => (None, None),
                1 => (Some(world.s_scoped.clone()), None),
                2 => (None, Some(world.s_public.clone())),
                3 => (Some(world.damaged.clone()), None),
                _ => (Some(world.s_scoped.clone()), Some(world.s_public.clone())),
            };
            let shift = |n: u8| u64::from(*epochs == n);
            let lookup = RqpLookup {
                request,
                public,
                request_epoch: Epoch(1 + shift(1)),
                public_epoch: Epoch(2 + shift(2)),
                site_epoch: Epoch(3 + shift(3)),
            };
            let state = seen.entry(id).or_default();
            if state.opening.is_none() {
                state.opening =
                    Some((lookup.request_epoch, lookup.public_epoch, lookup.site_epoch));
                state.usable_s = state.partition.is_some_and(|p| usable(*entry, p));
            }
            vec![RqpInput::Lookup(Box::new(lookup))]
        }
        Op::Head {
            exchange,
            kind,
            credentials,
            redirected,
            ..
        } => vec![head(*exchange, *kind, *credentials, *redirected)],
        Op::Chunk {
            exchange,
            kind,
            part,
            ..
        } => vec![RqpInput::BodyChunk {
            exchange: ExchangeId(*exchange),
            bytes: part_of(&world.responses[usize::from(*kind)].2, *part).to_vec(),
        }],
        Op::End { exchange, .. } => vec![RqpInput::BodyEnd {
            exchange: ExchangeId(*exchange),
        }],
        Op::Respond {
            exchange,
            kind,
            credentials,
            ..
        } => vec![
            head(*exchange, *kind, *credentials, false),
            RqpInput::BodyChunk {
                exchange: ExchangeId(*exchange),
                bytes: world.responses[usize::from(*kind)].2.clone(),
            },
            RqpInput::BodyEnd {
                exchange: ExchangeId(*exchange),
            },
        ],
        Op::Fail { exchange, tls, .. } => vec![RqpInput::TransportFailed {
            exchange: ExchangeId(*exchange),
            error: if *tls {
                TransportError::Tls
            } else {
                TransportError::Read
            },
        }],
        Op::Tick { advance, .. } => {
            *mono += u64::from(*advance);
            vec![RqpInput::Tick]
        }
        Op::Destroy { .. } => vec![RqpInput::Destroy],
        Op::Open { .. } | Op::PartitionChanged { .. } | Op::Stop { .. } => Vec::new(),
    }
}

/// The properties of the module documentation for one call.
fn check(
    seen: &mut BTreeMap<SessionId, Seen>,
    id: SessionId,
    effects: &[RqpEffect],
    destroy: bool,
) -> Result<(), TestCaseError> {
    let state = seen.entry(id).or_default();
    if state.closed {
        prop_assert!(effects.is_empty(), "an effect after Closed: {effects:?}");
        return Ok(());
    }
    for (i, effect) in effects.iter().enumerate() {
        match effect {
            RqpEffect::Send(request) => {
                prop_assert!(!state.sends.contains(&request.exchange));
                state.sends.push(request.exchange);
                prop_assert!(state.sends.len() <= 2, "a third send");
                prop_assert_eq!(request.fallback, state.sends.len() == 2);
            }
            RqpEffect::Cache(txn) => {
                let (request_epoch, public_epoch, site_epoch) =
                    state.opening.expect("a write after the opening lookup");
                let partition = state.partition.expect("an opened session");
                prop_assert_eq!(txn.pre.writer, Writer::request(partition, request_epoch));
                prop_assert_eq!(txn.pre.site_epoch, site_epoch);
                prop_assert!(
                    txn.pre.partition_epoch == request_epoch
                        || txn.pre.partition_epoch == public_epoch
                );
            }
            RqpEffect::Result {
                outcome, replaced, ..
            } => {
                prop_assert_eq!(
                    *replaced,
                    *outcome == RqpOutcome::Stored && state.usable_s,
                    "DL-238 CR-3: {:?}",
                    effect
                );
                state.result = true;
            }
            RqpEffect::Closed => {
                prop_assert_eq!(i + 1, effects.len(), "Closed is the last effect");
                prop_assert!(state.result, "a Result before Closed: {:?}", effects);
                if !destroy {
                    prop_assert!(
                        effects
                            .iter()
                            .any(|e| matches!(e, RqpEffect::Show { .. } | RqpEffect::LoadUrl)),
                        "FSM-06: {:?}",
                        effects
                    );
                }
                state.closed = true;
            }
            RqpEffect::Lookup { .. }
            | RqpEffect::Show { .. }
            | RqpEffect::LoadUrl
            | RqpEffect::Metric(_)
            | RqpEffect::ScheduleTimer(_) => {}
            _ => prop_assert!(false, "an unknown effect"),
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn rqp_engine_prop_any_input_sequence_keeps_the_rules(
        ops in proptest::collection::vec(op(), 0..48),
        small in any::<bool>(),
    ) {
        let mut config = engine_config(public_config());
        config.max_sessions = 3;
        if small {
            config.max_document_bytes = 512;
        }
        let world = world();
        let first = run(&config, &world, &ops)?;
        let second = run(&config, &world, &ops)?;
        prop_assert_eq!(first, second, "the same inputs give the same effects");
    }
}

/// A sequence that reaches every write path: a full document, a patched
/// snapshot and a refresh after a `304` (the random run above reaches them
/// only by chance; this pins that the checks of `check` see writes).
#[test]
fn rqp_engine_prop_checks_see_every_kind_of_write() {
    let config = engine_config(public_config());
    let world = world();
    let mut writes = 0;
    for (entry, kind) in [(0, 0), (1, 1), (1, 2)] {
        let ops = [
            Op::Open {
                q: false,
                nonce: true,
            },
            Op::Lookup {
                session: 0,
                entry,
                epochs: 0,
            },
            Op::Respond {
                session: 0,
                exchange: 0,
                kind,
                credentials: 0,
            },
        ];
        let trace = run(&config, &world, &ops).unwrap();
        writes += trace
            .iter()
            .flat_map(|(_, effects)| effects)
            .filter(|e| matches!(e, RqpEffect::Cache(_)))
            .count();
    }
    assert_eq!(writes, 3);
}

/// A sequence that reaches a result with `replaced` and a stop of an open
/// session (the random run reaches them only by chance; this pins that the
/// checks of `check` and of the stop step see them).
#[test]
fn rqp_engine_prop_checks_see_a_replace_and_a_stop() {
    let config = engine_config(public_config());
    let world = world();
    let ops = [
        Op::Open {
            q: false,
            nonce: true,
        },
        Op::Lookup {
            session: 0,
            entry: 1,
            epochs: 0,
        },
        Op::Respond {
            session: 0,
            exchange: 0,
            kind: 0,
            credentials: 0,
        },
        Op::Open {
            q: true,
            nonce: false,
        },
        Op::Stop {
            session: 1,
            code: 1,
        },
        Op::Stop {
            session: 1,
            code: 0,
        },
    ];
    let trace = run(&config, &world, &ops).unwrap();
    let replaced = trace
        .iter()
        .flat_map(|(_, effects)| effects)
        .filter(|e| matches!(e, RqpEffect::Result { replaced: true, .. }))
        .count();
    assert_eq!(replaced, 1, "{trace:?}");
    let after: Vec<&Vec<RqpEffect>> = trace[3..].iter().map(|(_, e)| e).collect();
    assert_eq!(after.len(), 3, "the open and two stops: {trace:?}");
    assert_eq!(after[1].len(), 3, "the first stop: {trace:?}");
    assert!(after[2].is_empty(), "the second stop: {trace:?}");
}
