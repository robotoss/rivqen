// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The map between the public events and actions and the inputs and
//! effects of the legacy session (WP-08 S4, T-03; DL-234 (g); legacy client
//! section 9).

use std::collections::BTreeMap;

use rivqen_cache::txn::TxnOp;
use rivqen_model::error::ErrorCode;
use rivqen_model::ids::PartitionId;
use rivqen_model::safe::{PageBytes, Secret};
use rivqen_session::common::{Now, SessionId};
use rivqen_session::legacy::engine::LegacyEngine;
use rivqen_session::legacy::types::{
    Effect, Input, InterceptId as LegacyInterceptId, LookupResult,
};

use super::rqp::transport;
use super::{Kind, Out, Sessions, Slot};
use crate::action::{
    Action, CacheKey, CacheTxn, Document, FallbackReason, InterceptAnswer, LegacyCodes, LookupSpec,
    NavigationResult, Outcome, PageMessage, RequestSpec,
};
use crate::event::{Event, InterceptId, Snapshot};

/// The inputs of a legacy session for `event`, in order (none, one or
/// two). An HTTP event with a request id that the handle `slot` did not
/// give has no input (DL-238 M-2).
///
/// `WebViewReady` is the step `bind_client`, then the step `client_ready`:
/// the session presents at the state where both hold (CL-20 items 2, 3 and
/// 7). `PageRendered` is the step `page_finished` (CL-36).
pub(super) fn inputs(event: Event, slot: &Slot) -> Vec<Input> {
    match event {
        Event::CacheResult(result) => vec![Input::Lookup(Box::new(LookupResult {
            entry: result.request.map(Snapshot::into_entry),
            disabled: result.disabled,
            partition_epoch: result.request_epoch,
            site_epoch: result.site_epoch,
        }))],
        Event::CacheFailed => vec![Input::LookupFailed],
        Event::HttpResponseHead(meta) => slot
            .exchange(meta.request)
            .map(|exchange| Input::ResponseHead {
                exchange,
                status: meta.status,
                fields: meta.fields,
            })
            .into_iter()
            .collect(),
        Event::HttpBodyChunk(chunk) => slot
            .exchange(chunk.request)
            .map(|exchange| Input::BodyChunk {
                exchange,
                bytes: chunk.bytes,
            })
            .into_iter()
            .collect(),
        Event::HttpCompleted(request) => slot
            .exchange(request)
            .map(|exchange| Input::BodyEnd { exchange })
            .into_iter()
            .collect(),
        Event::HttpFailed(failure) => slot
            .exchange(failure.request)
            .map(|exchange| Input::TransportFailed {
                exchange,
                error: transport(failure.kind),
            })
            .into_iter()
            .collect(),
        Event::Tick(_) => vec![Input::Tick],
        Event::WebViewReady => vec![Input::BindClient, Input::ClientReady],
        Event::PageRendered => vec![Input::PageFinished],
        Event::Cookie(cookie) => vec![Input::Cookie(cookie.map(Secret::into_inner))],
        Event::Intercept(InterceptId(id)) => vec![Input::Intercept(LegacyInterceptId(id))],
        Event::PageMessageRequest => vec![Input::GetDiff],
        // No legacy input; the cancel is `Engine::cancel` and the partition
        // change `Engine::stop`.
        Event::BridgeReady
        | Event::NavigationCancelled
        | Event::PartitionChanged
        | Event::MemoryPressure(_) => Vec::new(),
    }
}

/// The outcome of a source result code (core API section 3; legacy client
/// section 4, CL-22): `1000` first load, `2000` template change, `200` data
/// update, `304` not modified, else (`-1`) a fallback with no error.
///
/// The source code says what the response was; the final code says what
/// the page got (`304` when the web view already has the current document
/// complete, so a first load is `1000 / 304`). The outcome is the source.
const fn outcome(src: i32) -> Outcome {
    match src {
        1000 => Outcome::FirstLoad,
        2000 => Outcome::TemplateChanged,
        200 => Outcome::DataUpdated,
        304 => Outcome::CacheHitNotModified,
        _ => Outcome::Fallback(FallbackReason { code: None }),
    }
}

/// The public result of the codes `src` and `final_code`.
pub(super) const fn result(src: i32, final_code: i32) -> NavigationResult {
    NavigationResult {
        outcome: outcome(src),
        error: None,
        legacy: Some(LegacyCodes { src, final_code }),
    }
}

/// The public id of an intercept.
const fn intercept(id: LegacyInterceptId) -> InterceptId {
    InterceptId(id.0)
}

/// Each effect as one action, in order. An effect that the facade does not
/// know marks a defect.
fn map(out: &mut Out<'_>, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Lookup { partition, key } => out.push(Action::CacheLookup(LookupSpec {
                request: CacheKey::new(partition, key),
                public: None,
            })),
            Effect::ReadCookie => out.push(Action::ReadCookie),
            Effect::Send(spec) => match out.request(spec.exchange) {
                Some(id) => out.push(Action::SendHttpRequest(RequestSpec {
                    request: id,
                    fields: spec.fields,
                    fallback: false,
                })),
                // No request id: the session cannot get its answers.
                None => out.defect(),
            },
            Effect::StoreCookies(values) => out.push(Action::StoreCookies(
                values.into_iter().map(Secret::new).collect(),
            )),
            Effect::LoadUrl => out.load_normally(),
            Effect::LoadData { head, body } => out.push(Action::LoadDocument(Document {
                status: head.status,
                fields: head.fields,
                body: PageBytes::new(body),
            })),
            Effect::AnswerNull(id) => {
                out.push(Action::Intercept(InterceptAnswer::Null(intercept(id))));
            }
            Effect::AnswerDocument {
                intercept: id,
                head,
            } => out.push(Action::Intercept(InterceptAnswer::Head {
                intercept: intercept(id),
                status: head.status,
                fields: head.fields,
            })),
            Effect::StreamChunk {
                intercept: id,
                bytes,
            } => out.push(Action::Intercept(InterceptAnswer::Chunk {
                intercept: intercept(id),
                bytes: PageBytes::new(bytes),
            })),
            Effect::StreamEnd {
                intercept: id,
                complete,
            } => out.push(Action::Intercept(InterceptAnswer::End {
                intercept: intercept(id),
                complete,
            })),
            Effect::Message(text) => out.push(Action::PageMessage(PageMessage { text })),
            Effect::Result { src, final_code } => {
                out.push(Action::Result(result(src.value(), final_code.value())));
            }
            Effect::Cache(txn) => out.push(Action::CommitCache(CacheTxn::from_box(txn))),
            Effect::ScheduleTimer(at) => out.push(Action::ScheduleTimer(at)),
            Effect::Closed => out.close(),
            _ => out.defect(),
        }
    }
}

/// The actions of `effects`; after a defect, the normal load and the
/// effects of `destroy` (fail closed).
pub(super) fn apply(
    out: &mut Out<'_>,
    effects: Vec<Effect>,
    destroy: impl FnOnce() -> Vec<Effect>,
) {
    map(out, effects);
    if out.take_defect() {
        map(out, destroy());
        out.close();
    }
}

/// The stop of a legacy session under memory pressure (DL-238 L-3,
/// DL-264): the effects of `LegacyEngine::stop` without their `Closed`,
/// then a normal load when a stream to the web view ended incomplete (the
/// page is cut) or, at the close, when nothing was delivered (FSM-06), then
/// [`Action::SessionClosed`]. Each result names `MEMORY_BUDGET_EXCEEDED`:
/// the outcome is a fallback with that code, the legacy codes stay.
pub(super) fn stop_for_memory(out: &mut Out<'_>, mut effects: Vec<Effect>) {
    effects.retain(|effect| !matches!(effect, Effect::Closed));
    apply(out, effects, Vec::new);
    let cut = out.actions.iter().any(|action| {
        matches!(
            action,
            Action::Intercept(InterceptAnswer::End {
                complete: false,
                ..
            })
        )
    });
    if cut {
        out.load_normally();
    }
    out.close();
    let code = Some(ErrorCode::MemoryBudgetExceeded);
    for action in &mut out.actions {
        if let Action::Result(result) = action {
            result.error = code;
            result.outcome = Outcome::Fallback(FallbackReason { code });
        }
    }
}

/// The partition change of the legacy engine (CL-06), as the effects of
/// each stopped session with a handle, in handle order: `(handle id,
/// session, effects)`. The revoke of the engine is left out: the facade
/// gives the one revoke of the partition. An effect of a session without a
/// handle names no handle, so no action can carry it.
pub(super) fn stopped(
    sessions: &Sessions,
    engine: &mut LegacyEngine,
    now: Now,
    partition: PartitionId,
) -> Vec<(u64, SessionId, Vec<Effect>)> {
    let mut groups: BTreeMap<u64, (SessionId, Vec<Effect>)> = BTreeMap::new();
    for (session, effect) in engine.partition_changed(now, partition) {
        if let Effect::Cache(txn) = &effect
            && matches!(txn.op, TxnOp::RevokePartition { .. })
        {
            continue;
        }
        let Some(session) = session else {
            continue;
        };
        let Some(id) = sessions.find(Kind::Legacy(session)) else {
            continue;
        };
        groups
            .entry(id)
            .or_insert_with(|| (session, Vec::new()))
            .1
            .push(effect);
    }
    groups
        .into_iter()
        .map(|(id, (session, effects))| (id, session, effects))
        .collect()
}
