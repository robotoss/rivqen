// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The map between the public events and actions and the inputs and
//! effects of the RQP session (WP-08 S4, T-03; DL-234).

use rivqen_cache::key::Partition;
use rivqen_model::error::ErrorCode;
use rivqen_model::ids::CacheKey as ModelCacheKey;
use rivqen_model::safe::PageBytes;
use rivqen_session::common::TransportError;
use rivqen_session::rqp::engine::{RqpEffect, RqpInput, RqpLookup, RqpResponseHead};
use rivqen_session::rqp::types::RqpOutcome;

use super::{Out, Slot};
use crate::action::{
    Action, CacheKey, CacheTxn, Document, FallbackReason, LookupSpec, Metric, NavigationResult,
    Outcome, RequestSpec,
};
use crate::event::{Event, HttpFailureKind, Snapshot};

/// The status of a document that the RQP session gives to the web view.
const DOCUMENT_STATUS: u16 = 200;

/// The transport error of a failure kind.
pub(super) const fn transport(kind: HttpFailureKind) -> TransportError {
    match kind {
        HttpFailureKind::Refused => TransportError::Refused,
        HttpFailureKind::Connection => TransportError::Connection,
        HttpFailureKind::Tls => TransportError::Tls,
        HttpFailureKind::Read => TransportError::Read,
    }
}

/// The input of an RQP session for `event`, or `None` when the session has
/// no input for it: also an HTTP event with a request id that the handle
/// did not give (DL-238 M-2). A lookup answer sets [`Slot::found`].
pub(super) fn input(event: Event, slot: &mut Slot) -> Option<RqpInput> {
    match event {
        Event::CacheResult(result) => {
            slot.found = result.request.is_some() || result.public.is_some();
            Some(RqpInput::Lookup(Box::new(RqpLookup {
                request: result.request.map(Snapshot::into_entry),
                public: result.public.map(Snapshot::into_entry),
                request_epoch: result.request_epoch,
                public_epoch: result.public_epoch,
                site_epoch: result.site_epoch,
            })))
        }
        Event::HttpResponseHead(meta) => Some(RqpInput::ResponseHead(Box::new(RqpResponseHead {
            exchange: slot.exchange(meta.request)?,
            status: meta.status,
            fields: meta.fields,
            final_url: meta.final_url,
            redirected: meta.redirected,
            fields_visible: meta.fields_visible,
            credentials: meta.credentials,
        }))),
        Event::HttpBodyChunk(chunk) => Some(RqpInput::BodyChunk {
            exchange: slot.exchange(chunk.request)?,
            bytes: chunk.bytes,
        }),
        Event::HttpCompleted(request) => Some(RqpInput::BodyEnd {
            exchange: slot.exchange(request)?,
        }),
        Event::HttpFailed(failure) => Some(RqpInput::TransportFailed {
            exchange: slot.exchange(failure.request)?,
            error: transport(failure.kind),
        }),
        Event::Tick(_) => Some(RqpInput::Tick),
        // RQP has no web view, page or bridge input in WP-08; the cancel
        // is `Engine::cancel` and the partition change `Engine::stop`.
        Event::WebViewReady
        | Event::BridgeReady
        | Event::PageRendered
        | Event::NavigationCancelled
        | Event::PartitionChanged
        | Event::MemoryPressure(_) => None,
        #[cfg(feature = "legacy")]
        Event::Cookie(_) | Event::Intercept(_) | Event::PageMessageRequest => None,
    }
}

/// The public key of a session key.
const fn key((partition, key): (Partition, ModelCacheKey)) -> CacheKey {
    CacheKey::new(partition, key)
}

/// The public result of an RQP result (core API section 3). An error is a
/// fallback; `Stored` is `TemplateChanged` when the opening lookup found an
/// entry, else `FirstLoad`.
pub(super) const fn result(
    outcome: RqpOutcome,
    error: Option<ErrorCode>,
    found: bool,
) -> NavigationResult {
    let outcome = match (outcome, error) {
        (RqpOutcome::Stored, None) if found => Outcome::TemplateChanged,
        (RqpOutcome::Stored, None) => Outcome::FirstLoad,
        (RqpOutcome::Patched, None) => Outcome::DataUpdated,
        (RqpOutcome::NotModified, None) => Outcome::CacheHitNotModified,
        _ => Outcome::Fallback(FallbackReason { code: error }),
    };
    NavigationResult {
        outcome,
        error,
        #[cfg(feature = "legacy")]
        legacy: None,
    }
}

/// Each effect as one action, in order. An effect that the facade does not
/// know marks a defect.
fn map(out: &mut Out<'_>, effects: Vec<RqpEffect>) {
    for effect in effects {
        match effect {
            RqpEffect::Lookup { request, public } => {
                out.push(Action::CacheLookup(LookupSpec {
                    request: key(request),
                    public: public.map(key),
                }));
            }
            RqpEffect::Send(request) => match out.request(request.exchange) {
                Some(id) => out.push(Action::SendHttpRequest(RequestSpec {
                    request: id,
                    fields: request.fields,
                    fallback: request.fallback,
                })),
                // No request id: the session cannot get its answers.
                None => out.defect(),
            },
            RqpEffect::Show { document } => out.push(Action::LoadDocument(Document {
                status: DOCUMENT_STATUS,
                fields: Vec::new(),
                body: PageBytes::new(document),
            })),
            RqpEffect::LoadUrl => out.load_normally(),
            RqpEffect::Cache(txn) => out.push(Action::CommitCache(CacheTxn::from_box(txn))),
            RqpEffect::Metric(code) => out.push(Action::EmitMetric(Metric { code })),
            RqpEffect::ScheduleTimer(at) => out.push(Action::ScheduleTimer(at)),
            RqpEffect::Result { outcome, error } => {
                let found = out.slot.found;
                out.push(Action::Result(result(outcome, error, found)));
            }
            RqpEffect::Closed => out.close(),
            _ => out.defect(),
        }
    }
}

/// The actions of `effects`; after a defect, the normal load and the
/// effects of `destroy` (fail closed).
pub(super) fn apply(
    out: &mut Out<'_>,
    effects: Vec<RqpEffect>,
    destroy: impl FnOnce() -> Vec<RqpEffect>,
) {
    map(out, effects);
    if out.take_defect() {
        map(out, destroy());
        out.close();
    }
}

/// The stop of an RQP session for `Event::PartitionChanged` (DL-238 L-1):
/// `destroy` are the effects of the destroy of the session. Its result and
/// its close are replaced by the stop of the RQP engine: a normal load when
/// nothing was delivered, the result `Rejected` with `code`, the close. The
/// destroy gives no other effect; one that the facade does not know only
/// marks a defect, and the normal load and the close follow anyway (the
/// session is already gone in its engine).
pub(super) fn stop(out: &mut Out<'_>, destroy: Vec<RqpEffect>, code: ErrorCode) {
    let rest = destroy
        .into_iter()
        .filter(|effect| !matches!(effect, RqpEffect::Result { .. } | RqpEffect::Closed))
        .collect();
    map(out, rest);
    if !out.slot.delivered {
        out.load_normally();
    }
    let found = out.slot.found;
    out.push(Action::Result(result(
        RqpOutcome::Rejected,
        Some(code),
        found,
    )));
    out.close();
}
