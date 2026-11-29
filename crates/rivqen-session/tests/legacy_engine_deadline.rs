// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The deadlines of the legacy session (FSM-05; WP-08 S4 T-02) through the
//! public API with the record of `record.rs`: the timer of each network
//! wait, the failure of a wait at its deadline (CL-18 before the head,
//! CL-33 after it, DL-229 (c) for an older generation), and no effect for
//! a `Tick` before a deadline or without a wait.
#![cfg(feature = "legacy")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use rivqen_cache::txn::{EntryVersion, Epoch, Expect, StoredEntry, TxnOp};
use rivqen_model::http::FieldLine;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::Secret;
use rivqen_model::time::{Instant, UnixTime};
use rivqen_proto_legacy::body::{BodyLimits, DATA_BODY_DEPTH};
use rivqen_proto_legacy::message::ResultCode;
use rivqen_session::legacy::engine::LegacyEngine;
use rivqen_session::legacy::record::{self, NewRecord, WriteBasis};
use rivqen_session::legacy::types::VaryKey;
use rivqen_session::legacy::types::{
    DEFAULT_UNAVAILABLE_TIME_MS, Deadlines, Effect, ExchangeId, Input, InterceptId, LegacyConfig,
    LookupResult, Now, OpenContext, Presentation, SessionId,
};
use rivqen_template::legacy::{SplitOutcome, etag_v1, split_v1, template_tag_v1};
use rivqen_template::limits::TemplateLimits;

const PARTITION: PartitionId = PartitionId::from_bytes([7; 32]);
const EPOCH: Epoch = Epoch(5);
const URL: &str = "https://shop.example.com/catalog";
const WALL: u64 = 1_800_000_000;
const HEAD_MS: u64 = 1_000;
const TOTAL_MS: u64 = 3_000;

fn page() -> String {
    "<html><body><!--sonicdiff-a-->1<!--sonicdiff-a-end--></body></html>".to_owned()
}

fn line(name: &str, value: &str) -> FieldLine {
    FieldLine::new(name, value)
}

fn split() -> (String, Vec<rivqen_template::legacy::DataBlock>) {
    let SplitOutcome::Applied(split) =
        split_v1(page().as_bytes(), &TemplateLimits::default()).unwrap()
    else {
        panic!("no split");
    };
    (split.template, split.data)
}

fn legacy_head() -> Vec<FieldLine> {
    let (template, _) = split();
    vec![
        line("content-type", "text/html; charset=utf-8"),
        line("etag", etag_v1(page().as_bytes()).as_str()),
        line("template-tag", template_tag_v1(&template).as_str()),
        line("template-change", "true"),
        line("cache-offline", "true"),
    ]
}

fn config(presentation: Presentation) -> LegacyConfig {
    LegacyConfig {
        presentation,
        accept_diff: true,
        authenticated_cache: false,
        unavailable_time_ms: DEFAULT_UNAVAILABLE_TIME_MS,
        template: TemplateLimits::default(),
        body: BodyLimits::new(1 << 20, DATA_BODY_DEPTH),
        deadlines: Deadlines {
            head_ms: HEAD_MS,
            total_ms: TOTAL_MS,
        },
        max_sessions: 8,
        support_local_server: false,
    }
}

/// The entry that a commit of `page()` for `URL` stores.
fn committed_entry() -> StoredEntry {
    let text = page();
    let (template, data) = split();
    let basis = WriteBasis {
        partition: PARTITION,
        key: record::entry_key(PARTITION, &rivqen_url::parse(URL).unwrap()),
        partition_epoch: EPOCH,
        site_epoch: EPOCH,
        expect: Expect::Absent,
    };
    let txn = record::commit(
        &basis,
        &NewRecord {
            host: "shop.example.com",
            vary: &[],
            page: &text,
            template: &template,
            data: &data,
            fields: &[line("content-type", "text/html; charset=utf-8")],
            etag: etag_v1(text.as_bytes()),
            template_tag: template_tag_v1(&template),
            response_fields: &[],
            request_time: UnixTime(WALL),
            response_time: UnixTime(WALL),
        },
    );
    let TxnOp::Replace { meta, body } = txn.op else {
        panic!("a commit is a replace");
    };
    StoredEntry {
        meta: *meta,
        version: EntryVersion(4),
        body: *body,
    }
}

fn lookup(entry: Option<StoredEntry>) -> Input {
    Input::Lookup(Box::new(LookupResult {
        entry,
        disabled: false,
        partition_epoch: EPOCH,
        site_epoch: EPOCH,
    }))
}

struct Run {
    engine: LegacyEngine,
    id: SessionId,
    mono: u64,
}

impl Run {
    fn new(presentation: Presentation) -> Self {
        Self {
            engine: LegacyEngine::new(config(presentation)),
            id: SessionId(0),
            mono: 0,
        }
    }

    fn now(&self) -> Now {
        Now {
            mono: Instant(self.mono),
            wall: UnixTime(WALL + self.mono / 1000),
        }
    }

    fn step(&mut self, input: Input) -> Vec<Effect> {
        self.engine.handle(self.now(), self.id, input)
    }

    /// A `Tick` at the monotonic time `at`.
    fn tick_at(&mut self, at: u64) -> Vec<Effect> {
        self.mono = at;
        self.step(Input::Tick)
    }

    /// Open a session and send its request at the monotonic time `at`;
    /// the effects of the cookie answer and the exchange.
    fn start(&mut self, entry: Option<StoredEntry>, at: u64) -> (Vec<Effect>, ExchangeId) {
        let context = OpenContext {
            url: rivqen_url::parse(URL).unwrap(),
            partition: PARTITION,
            anonymous: false,
            network_valid: true,
            platform_fields: Vec::new(),
            vary_key: VaryKey(Secret::new([1; 32])),
        };
        let (id, effects) = self.engine.open(self.now(), context);
        self.id = id;
        assert!(matches!(effects.as_slice(), [Effect::Lookup { .. }]));
        assert_eq!(self.step(lookup(entry)), vec![Effect::ReadCookie]);
        self.mono = at;
        let effects = self.step(Input::Cookie(None));
        let exchange = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Send(spec) => Some(spec.exchange),
                _ => None,
            })
            .expect("a request");
        (effects, exchange)
    }

    fn head(&mut self, exchange: ExchangeId, status: u16, fields: Vec<FieldLine>) -> Vec<Effect> {
        self.step(Input::ResponseHead {
            exchange,
            status,
            fields,
        })
    }

    /// The legacy head of a first load and the first 10 body bytes of
    /// `exchange`, then an intercept that gets them as a stream (an
    /// intercept waits for the first body byte).
    fn stream(&mut self, exchange: ExchangeId, intercept: InterceptId) {
        let _ = self.head(exchange, 200, legacy_head());
        let effects = self.step(Input::BodyChunk {
            exchange,
            bytes: page().as_bytes()[..10].to_vec(),
        });
        assert!(timers(&effects).is_empty(), "the deadline did not change");
        let effects = self.step(Input::Intercept(intercept));
        assert!(
            matches!(
                effects.as_slice(),
                [Effect::AnswerDocument { .. }, Effect::StreamChunk { .. }]
            ),
            "{effects:?}"
        );
    }
}

fn timers(effects: &[Effect]) -> Vec<Instant> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::ScheduleTimer(at) => Some(*at),
            _ => None,
        })
        .collect()
}

fn no_cache(effects: &[Effect]) -> bool {
    !effects
        .iter()
        .any(|effect| matches!(effect, Effect::Cache(_)))
}

#[test]
fn legacy_engine_deadline_send_schedules_the_head_deadline() {
    let mut run = Run::new(Presentation::Standard);
    let (effects, _) = run.start(None, 500);
    // The timer follows the request: send + head_ms.
    assert!(matches!(
        effects.as_slice(),
        [Effect::Send(_), Effect::ScheduleTimer(Instant(1_500))]
    ));
}

#[test]
fn legacy_engine_deadline_no_timer_without_a_network_wait() {
    // The lookup and the cookie read are no network waits; without a
    // network (CL-10) nothing is sent, so no timer.
    let mut run = Run::new(Presentation::Quick);
    let context = OpenContext {
        url: rivqen_url::parse(URL).unwrap(),
        partition: PARTITION,
        anonymous: false,
        network_valid: false,
        platform_fields: Vec::new(),
        vary_key: VaryKey(Secret::new([1; 32])),
    };
    let (id, _) = run.engine.open(run.now(), context);
    run.id = id;
    assert_eq!(run.tick_at(10_000), Vec::new());
    assert_eq!(
        timers(&run.step(lookup(Some(committed_entry())))),
        Vec::new()
    );
    assert_eq!(run.tick_at(20_000), Vec::new());
    assert_eq!(timers(&run.step(Input::ClientReady)), Vec::new());
}

#[test]
fn legacy_engine_deadline_tick_before_the_head_deadline_gives_no_effect() {
    let mut run = Run::new(Presentation::Standard);
    let (_, exchange) = run.start(None, 0);
    assert_eq!(run.tick_at(HEAD_MS - 1), Vec::new());
    // The exchange still runs: its head decides as usual.
    let effects = run.head(exchange, 200, legacy_head());
    assert_eq!(timers(&effects), vec![Instant(TOTAL_MS)]);
}

#[test]
fn legacy_engine_deadline_head_deadline_without_an_entry_is_a_normal_load() {
    // CL-18 item 1 without a visible entry: a normal load; the waiting
    // intercept gets `null`; no cache write.
    let mut run = Run::new(Presentation::Standard);
    let (_, exchange) = run.start(None, 0);
    assert_eq!(
        run.step(Input::BindClient),
        Vec::new(),
        "Standard waits for client_ready"
    );
    assert_eq!(run.step(Input::ClientReady), vec![Effect::LoadUrl]);
    assert_eq!(run.step(Input::Intercept(InterceptId(1))), Vec::new());
    let effects = run.tick_at(HEAD_MS);
    assert_eq!(effects, vec![Effect::AnswerNull(InterceptId(1))]);
    // The exchange is over: its late head gives no effect, no new timer.
    assert_eq!(run.head(exchange, 200, legacy_head()), Vec::new());
    let effects = run.step(Input::Destroy);
    assert_eq!(
        effects,
        vec![
            Effect::Result {
                src: ResultCode::NoResult,
                final_code: ResultCode::NoResult
            },
            Effect::Closed
        ]
    );
}

#[test]
fn legacy_engine_deadline_head_deadline_with_an_entry_keeps_the_cached_page() {
    // CL-18 item 1 with a visible entry: the cached page stays, the entry
    // stays (no write).
    let mut run = Run::new(Presentation::Quick);
    let (_, _) = run.start(Some(committed_entry()), 0);
    let effects = run.tick_at(HEAD_MS + 5);
    assert_eq!(effects, Vec::new());
    let mut effects = run.step(Input::BindClient);
    effects.extend(run.step(Input::ClientReady));
    let [Effect::LoadData { body, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(body, page().as_bytes());
    assert!(no_cache(&effects));
}

#[test]
fn legacy_engine_deadline_head_moves_the_timer_to_the_total_deadline() {
    // A first load needs its body: after the head the timer is
    // send + total_ms; the head deadline no longer applies.
    let mut run = Run::new(Presentation::Standard);
    let (_, exchange) = run.start(None, 100);
    run.mono = 600;
    let effects = run.head(exchange, 200, legacy_head());
    assert_eq!(timers(&effects), vec![Instant(100 + TOTAL_MS)]);
    assert_eq!(
        effects.last(),
        Some(&Effect::ScheduleTimer(Instant(100 + TOTAL_MS)))
    );
    assert_eq!(run.tick_at(100 + HEAD_MS), Vec::new());
    assert_eq!(run.tick_at(100 + TOTAL_MS - 1), Vec::new());
}

#[test]
fn legacy_engine_deadline_body_deadline_cuts_the_stream() {
    // CL-33 at the body deadline: the stream ends incomplete, then
    // `LoadUrl`; no commit; the late end of the body changes nothing.
    let mut run = Run::new(Presentation::Standard);
    let (_, exchange) = run.start(None, 0);
    assert_eq!(run.step(Input::ClientReady), Vec::new());
    assert_eq!(run.step(Input::BindClient), vec![Effect::LoadUrl]);
    run.stream(exchange, InterceptId(2));
    let effects = run.tick_at(TOTAL_MS);
    assert_eq!(
        effects,
        vec![
            Effect::StreamEnd {
                intercept: InterceptId(2),
                complete: false
            },
            Effect::LoadUrl
        ]
    );
    assert_eq!(run.step(Input::BodyEnd { exchange }), Vec::new());
    let effects = run.step(Input::Destroy);
    assert_eq!(
        effects.first(),
        Some(&Effect::Result {
            src: ResultCode::NoResult,
            final_code: ResultCode::NoResult
        })
    );
}

#[test]
fn legacy_engine_deadline_complete_body_ends_the_wait() {
    // After a complete body there is no wait: no timer, and a Tick at the
    // old deadline gives no effect.
    let mut run = Run::new(Presentation::Standard);
    let (_, exchange) = run.start(None, 0);
    let _ = run.head(exchange, 200, legacy_head());
    let mut effects = run.step(Input::BodyChunk {
        exchange,
        bytes: page().into_bytes(),
    });
    effects.extend(run.step(Input::BodyEnd { exchange }));
    assert!(timers(&effects).is_empty(), "{effects:?}");
    assert!(
        effects.iter().any(|e| matches!(e, Effect::Cache(_))),
        "the first load commits"
    );
    assert_eq!(run.tick_at(TOTAL_MS), Vec::new());
}

#[test]
fn legacy_engine_deadline_outcome_at_the_head_has_no_body_wait() {
    // A 304 with a visible entry (CL-17) and a 503 (CL-18 item 1) decide at
    // the head: the body is not read, so no timer after the head.
    for status in [304_u16, 503] {
        let mut run = Run::new(Presentation::Quick);
        let (_, exchange) = run.start(Some(committed_entry()), 0);
        let effects = run.head(exchange, status, Vec::new());
        assert!(timers(&effects).is_empty(), "{status}: {effects:?}");
        assert_eq!(run.tick_at(TOTAL_MS + 1), Vec::new(), "{status}");
    }
}

#[test]
fn legacy_engine_deadline_old_generation_stream_ends_at_its_deadline() {
    // A refresh during a streamed first load (CL-35): the old exchange
    // keeps its body deadline; at it the stream ends incomplete and the web
    // view loads normally (DL-229 (c)); no cache effect, no result. The new
    // request has its own head deadline.
    let mut run = Run::new(Presentation::Standard);
    let (_, old) = run.start(None, 0);
    assert_eq!(run.step(Input::ClientReady), Vec::new());
    assert_eq!(run.step(Input::BindClient), vec![Effect::LoadUrl]);
    run.stream(old, InterceptId(3));
    run.mono = 2_500;
    let effects = run.step(Input::Refresh {
        network_valid: true,
    });
    assert!(
        matches!(effects.as_slice(), [Effect::Lookup { .. }]),
        "{effects:?}"
    );
    assert_eq!(run.step(lookup(None)), vec![Effect::ReadCookie]);
    let effects = run.step(Input::Cookie(None));
    // The earliest wait is the old body (0 + 3000), before the new head
    // (2500 + 1000): the timer does not change.
    assert!(timers(&effects).is_empty(), "{effects:?}");
    let effects = run.tick_at(TOTAL_MS);
    // The old stream ends; the new request keeps its wait and gets the
    // timer of its head deadline.
    assert_eq!(
        effects,
        vec![
            Effect::StreamEnd {
                intercept: InterceptId(3),
                complete: false
            },
            Effect::LoadUrl,
            Effect::ScheduleTimer(Instant(2_500 + HEAD_MS)),
        ]
    );
    assert!(no_cache(&effects));
    let effects = run.step(Input::Destroy);
    assert_eq!(
        effects.first(),
        Some(&Effect::Result {
            src: ResultCode::NoResult,
            final_code: ResultCode::NoResult
        })
    );
}

#[test]
fn legacy_engine_deadline_two_waits_get_two_timers() {
    // A refresh during a streamed first load; the new head deadline is
    // before the old body deadline: one Tick fails only the new request,
    // and a timer follows for the old body.
    let mut run = Run::new(Presentation::Standard);
    let (_, old) = run.start(None, 0);
    assert_eq!(run.step(Input::ClientReady), Vec::new());
    assert_eq!(run.step(Input::BindClient), vec![Effect::LoadUrl]);
    run.stream(old, InterceptId(4));
    run.mono = 500;
    let _ = run.step(Input::Refresh {
        network_valid: true,
    });
    let _ = run.step(lookup(None));
    let effects = run.step(Input::Cookie(None));
    assert_eq!(timers(&effects), vec![Instant(500 + HEAD_MS)]);
    // The new request fails as CL-18 item 1 without an entry: a normal load
    // (the old document counts as delivered, CL-35); the old body still
    // waits.
    let effects = run.tick_at(500 + HEAD_MS);
    assert_eq!(
        effects,
        vec![Effect::LoadUrl, Effect::ScheduleTimer(Instant(TOTAL_MS))]
    );
    let effects = run.tick_at(TOTAL_MS);
    assert_eq!(
        effects,
        vec![
            Effect::StreamEnd {
                intercept: InterceptId(4),
                complete: false
            },
            Effect::LoadUrl,
        ]
    );
}

#[test]
fn legacy_engine_deadline_data_update_body_deadline_keeps_the_cached_page() {
    // CL-33 before any delivery with a visible entry: the cached page as
    // CL-18 item 1; no write.
    let mut run = Run::new(Presentation::Quick);
    let (_, exchange) = run.start(Some(committed_entry()), 0);
    let (template, _) = split();
    let effects = run.head(
        exchange,
        200,
        vec![
            line("content-type", "text/html; charset=utf-8"),
            line("etag", "0000000000000000000000000000000000000000"),
            line("template-tag", template_tag_v1(&template).as_str()),
            line("template-change", "false"),
            line("cache-offline", "true"),
        ],
    );
    assert_eq!(timers(&effects), vec![Instant(TOTAL_MS)]);
    let effects = run.tick_at(TOTAL_MS);
    assert!(no_cache(&effects), "{effects:?}");
    let mut effects = run.step(Input::BindClient);
    effects.extend(run.step(Input::ClientReady));
    let [Effect::LoadData { body, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(body, page().as_bytes());
}

#[test]
fn legacy_engine_deadline_late_head_after_the_deadline_gives_no_effect() {
    // After its deadline the exchange is over: its late head gives no
    // effect, not even `StoreCookies`, and removes nothing (a 404 would
    // remove the entry, CL-18 item 2).
    let mut run = Run::new(Presentation::Quick);
    let (_, exchange) = run.start(Some(committed_entry()), 0);
    assert_eq!(run.tick_at(HEAD_MS), Vec::new());
    assert_eq!(
        run.head(exchange, 404, vec![line("set-cookie", "a=1")]),
        Vec::new()
    );
}

#[test]
fn legacy_engine_deadline_older_generation_request_has_no_head_deadline() {
    // A refresh before the head of the first request: that request is of
    // an older generation, nothing waits for its head, so it has no
    // deadline; its late head still gives its cookies (CL-11 item 2).
    let mut run = Run::new(Presentation::Standard);
    let (_, old) = run.start(None, 0);
    let effects = run.step(Input::Refresh {
        network_valid: true,
    });
    assert!(
        matches!(effects.as_slice(), [Effect::Lookup { .. }]),
        "{effects:?}"
    );
    assert_eq!(run.tick_at(HEAD_MS), Vec::new());
    assert_eq!(
        run.head(old, 200, vec![line("set-cookie", "a=1")]),
        vec![Effect::StoreCookies(vec!["a=1".to_owned()])]
    );
    // The new request of the refresh gets its own head deadline.
    assert_eq!(run.step(lookup(None)), vec![Effect::ReadCookie]);
    let effects = run.step(Input::Cookie(None));
    let new = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Send(spec) => Some(spec.exchange),
            _ => None,
        })
        .unwrap();
    assert_eq!(timers(&effects), vec![Instant(HEAD_MS + HEAD_MS)]);
    // No client yet: the normal load has no web view call. The request is
    // over, so its late head gives no effect (no timer of a body wait).
    assert_eq!(run.tick_at(HEAD_MS + HEAD_MS), Vec::new());
    assert_eq!(run.head(new, 200, legacy_head()), Vec::new());
}
