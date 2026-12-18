// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! The engine object `FfiEngine` (ADR-019 §1 to §6, DL-243, H-171, H-173).
//!
//! One `Mutex` holds the core engine, the session table of the FFI and the
//! log queue (DL-243). Under it the code calls only this crate, the core,
//! `rivqen-stream` and the standard library: no foreign function and no
//! callback. Lock order: the engine lock, then the registry lock, then the
//! token lock (a leaf). The C exports take only the registry lock; the
//! store takes its own lock, then the token lock. So no call waits for two
//! locks in the other order.
//!
//! One broken flag: the flag of the [`StreamRegistry`]. A panic in a method
//! sets it; a panic in a C export sets it too. After it, every method
//! except `take_log` gives `EngineFailed` and every export gives `PANIC`.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(feature = "legacy")]
use rivqen_core::action::InterceptAnswer;
use rivqen_core::action::{Action, CacheTxn, LookupSpec};
use rivqen_core::config::{ConfigError, Engine, OriginError};
use rivqen_core::event::{BodyChunk, Event};
use rivqen_core::session::{Now, OpenRequest, SessionHandle};
use rivqen_model::error::ErrorCode;
use rivqen_model::ids::{PartitionId, RequestId};
use rivqen_model::safe::Secret;
use rivqen_stream::{ReadOutcome, StreamLimits};
use zeroize::Zeroize;

use super::log::Log;
use super::map;
use super::types::{
    FfiAction, FfiEngineConfig, FfiEngineError, FfiErrorCode, FfiEvent, FfiLogBatch, FfiLogKind,
    FfiNow, FfiOpenRequest, FfiPressureLevel, FfiSession, FfiSessionActions,
};
use super::{RQ_ABI_VERSION, limits};
use crate::abi::{RegistryError, StreamRegistry};
use crate::handle::Handle;
use crate::store::{FfiStore, LookupOutcome, TokenTable};

/// The session id 0: no session.
const NO_SESSION: FfiSession = FfiSession {
    id: 0,
    generation: 0,
};

/// The most core rounds of one call: the actions of the core, then at most
/// `MAX_ROUNDS - 1` answers `CacheFailed` to a lookup that no token
/// carries. Invariant: the core answers `CacheFailed` with no new lookup
/// (DL-266, DL-267), so one extra round is enough; a longer chain ends the
/// session as a defect.
const MAX_ROUNDS: usize = 4;

fn incomplete_answer(action: &Action) -> bool {
    #[cfg(feature = "legacy")]
    {
        matches!(
            action,
            Action::Intercept(InterceptAnswer::End {
                complete: false,
                ..
            })
        )
    }
    #[cfg(not(feature = "legacy"))]
    {
        let _ = action;
        false
    }
}

/// The input stream of one request. The FFI puts no head or progress
/// deadline on a request: the deadlines are those of the core
/// (`ScheduleTimer`, `Tick`; DL-234 (d), DL-274 (3)).
struct Input {
    handle: Handle,
    /// `Some` when the core reads no more of this request: the drain
    /// discards the rest of the body and ends the stream at this time
    /// (DL-262).
    drain_until: Option<u64>,
}

impl Input {
    const fn discarding(&self) -> bool {
        self.drain_until.is_some()
    }
}

/// The most request ids that one entry remembers as ended by the FFI
/// (DL-274 (6)). The SDK sends one terminal event per request (rule 4 of
/// the SDK rules), which removes the id; the bound keeps an SDK that never
/// sends it from growing the set.
const ENDED: usize = 16;

/// The FFI state of one session. The core keeps the session; this entry
/// keeps the current core handle and the streams and tokens of the session.
struct Entry {
    handle: SessionHandle,
    /// The URL of the navigation (the normal load of a fail-closed end and
    /// the origin of a log record).
    url: String,
    /// The partition of the navigation: `on_partition_changed` fails the
    /// output streams of the entries of that partition (DL-273).
    partition: PartitionId,
    /// An RQP session. The cleanup of the old generation at `reload` is for
    /// RQP only; a legacy refresh keeps its exchanges (DL-274 (1), (2)).
    rqp: bool,
    /// The input stream of each request id.
    inputs: BTreeMap<u64, Input>,
    core_timer: Option<u64>,
    armed: Option<u64>,
    /// The output streams (documents and intercept answers) that the
    /// reader may still read.
    outputs: Vec<Handle>,
    /// The output stream of each intercept id with an open answer.
    intercepts: BTreeMap<u64, Handle>,
    /// The lookup tokens that wait for `CacheLookupDone`.
    lookups: Vec<u64>,
    /// The requests that the FFI ended with `HttpFailed` to the core (a
    /// failed read of the input stream): the terminal event of the SDK for
    /// them does not reach the core (DL-274 (6)).
    ended: BTreeSet<u64>,
}

impl Entry {
    const fn new(handle: SessionHandle, url: String, partition: PartitionId, rqp: bool) -> Self {
        Self {
            handle,
            url,
            partition,
            rqp,
            inputs: BTreeMap::new(),
            core_timer: None,
            armed: None,
            outputs: Vec::new(),
            intercepts: BTreeMap::new(),
            lookups: Vec::new(),
            ended: BTreeSet::new(),
        }
    }

    /// Records that the FFI gave the core the terminal event of `request`.
    fn end(&mut self, request: u64) {
        self.ended.insert(request);
        if self.ended.len() > ENDED {
            // The oldest id (request ids grow, DL-238 M-2).
            self.ended.pop_first();
        }
    }

    fn session(&self) -> FfiSession {
        session(self.handle)
    }
}

const fn session(handle: SessionHandle) -> FfiSession {
    FfiSession {
        id: handle.id(),
        generation: handle.generation(),
    }
}

/// The live part of the engine; `None` after `shutdown` or a panic.
struct Inner {
    core: Engine,
    sessions: BTreeMap<u64, Entry>,
    /// The limits of an input stream (`prefixBufferBytes`, `maxChunkBytes`).
    input: StreamLimits,
    /// How long a discarding drain runs after the core stops reading a
    /// request (`timeoutFirstByte`; DL-262). It ends only the drain, never
    /// a request that the core reads.
    drain_ms: u64,
    /// A legacy intercept answer: `maxDocumentBytes` + `maxChunkBytes`, for
    /// a complete answer and for a live stream (DL-274 (4)).
    #[cfg_attr(not(feature = "legacy"), allow(dead_code))]
    intercept: StreamLimits,
    /// The output streams of the cancelled navigations, with their
    /// partition: `on_partition_changed` fails them too (DL-277). Each
    /// `cancel` first drops the streams that the reader closed, so the list
    /// holds only streams of the registry (at most its capacity).
    cancelled: Vec<(PartitionId, Handle)>,
}

/// The test hooks (`cfg(test)`): a method that panics next and the core
/// actions added to the next session run.
#[cfg(test)]
#[derive(Default)]
pub(super) struct Hooks {
    pub(super) panic_in: Option<&'static str>,
    pub(super) inject: Vec<Action>,
    /// The request id of each terminal HTTP event that reached the core.
    pub(super) terminals: Vec<u64>,
}

/// Everything under the one lock (DL-243).
struct State {
    inner: Option<Inner>,
    log: Log,
    #[cfg(test)]
    hooks: Hooks,
}

/// The engine object of the FFI library: the core engine, the session
/// table, the stream registry and the log queue.
///
/// Rules for the SDK:
///
/// - Call `cancel` for every navigation when it ends (R-9): the core
///   `SessionHandle` has no public constructor, so this object keeps its
///   own session table of at most 2048 entries, and only `cancel` frees an
///   entry.
/// - Keep this object alive during each C call on its registry.
/// - After `EngineFailed`, load each open navigation normally and drop the
///   object.
#[derive(uniffi::Object)]
pub struct FfiEngine {
    state: Mutex<State>,
    registry: Arc<StreamRegistry>,
    tokens: Arc<TokenTable>,
    has_store: bool,
}

/// Drops a value whose destructor can panic (a panic payload, a state after
/// a panic) without a second unwind (FFI-05).
fn guarded_drop<T>(value: T) {
    if let Err(second) = catch_unwind(AssertUnwindSafe(move || drop(value))) {
        std::mem::forget(second);
    }
}

fn engine_failed(op: &str) -> FfiEngineError {
    FfiEngineError::EngineFailed {
        code: FfiErrorCode::InternalError,
        number: map::number(ErrorCode::InternalError),
        op: op.to_owned(),
    }
}

fn config_invalid(detail: String, sdk_abi: u32) -> FfiEngineError {
    FfiEngineError::ConfigInvalid {
        number: map::number(ErrorCode::ConfigInvalid),
        op: "engine_new".to_owned(),
        detail,
        library_abi: RQ_ABI_VERSION,
        sdk_abi,
    }
}

fn invalid_argument(op: &str) -> FfiEngineError {
    FfiEngineError::InvalidArgument {
        number: map::number(ErrorCode::ConfigInvalid),
        op: op.to_owned(),
    }
}

/// 32 bytes, or `None`. The copy of the caller is wiped.
fn key32(mut bytes: Vec<u8>) -> Option<[u8; 32]> {
    let out = <[u8; 32]>::try_from(bytes.as_slice()).ok();
    bytes.zeroize();
    out
}

/// The nonce of the host (DL-265): 16 bytes, not all zero. `Err(())` for a
/// value that breaks the rule (then no nonce: no delta, a full load, and a
/// `BadNonce` record). The copy of the caller is wiped.
fn nonce16(nonce: Option<Vec<u8>>) -> Result<Option<[u8; 16]>, ()> {
    let Some(mut bytes) = nonce else {
        return Ok(None);
    };
    let out = <[u8; 16]>::try_from(bytes.as_slice())
        .ok()
        .filter(|n| n.iter().any(|b| *b != 0));
    bytes.zeroize();
    out.map(Some).ok_or(())
}

/// The end of a registry call on a stream that the reader may have closed
/// or that a panic of the byte channel froze. `UnknownHandle` (the reader
/// removed the stream: it wants no more) and `Broken` (the next method call
/// gives `EngineFailed`) need no more work here; `Full` comes only from
/// `open`.
#[allow(clippy::needless_pass_by_value)] // takes the result to end it
fn settle<T>(result: Result<T, RegistryError>) {
    match result {
        Ok(_) | Err(RegistryError::UnknownHandle | RegistryError::Broken | RegistryError::Full) => {
        }
    }
}

/// The work of one session in one call: the mapped actions and what the
/// call made, for the rollback of a defect.
#[derive(Default)]
struct Call {
    actions: Vec<FfiAction>,
    streams: Vec<Handle>,
    tokens: Vec<u64>,
    /// The session asked for a lookup that no token carries: answer
    /// `CacheFailed` in the next round.
    cache_failed: bool,
    /// The call cannot be mapped: the session ends fail-closed with this
    /// record kind and code.
    defect: Option<(FfiLogKind, FfiErrorCode)>,
}

/// The shared parts that a session run reads, beside the lock content.
struct Ctx<'a> {
    registry: &'a StreamRegistry,
    tokens: &'a TokenTable,
    has_store: bool,
    log: &'a mut Log,
    op: &'static str,
    #[cfg(test)]
    inject: &'a mut Vec<Action>,
    #[cfg(test)]
    terminals: &'a mut Vec<u64>,
}

impl Ctx<'_> {
    /// Gives the core the terminal event (`HttpCompleted` or `HttpFailed`)
    /// of a request.
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn terminal(
        &mut self,
        inner: &mut Inner,
        now: Now,
        handle: SessionHandle,
        event: Event,
    ) -> Vec<Action> {
        #[cfg(test)]
        if let Event::HttpCompleted(request) = &event {
            self.terminals.push(request.get());
        } else if let Event::HttpFailed(failure) = &event {
            self.terminals.push(failure.request.get());
        }
        inner.core.handle(now, handle, event)
    }

    fn record(&mut self, kind: FfiLogKind, code: Option<FfiErrorCode>, entry: &Entry) {
        self.log
            .push(kind, code, self.op, entry.session(), None, Some(&entry.url));
    }

    /// Removes a stream from the registry. A missing stream (the reader
    /// closed it) or a broken registry changes nothing more.
    fn remove_stream(&self, handle: Handle) {
        settle(self.registry.with_table(|table| table.remove(handle)));
    }

    /// Ends the input streams and the waiting lookups of `entry` (the
    /// session reads no more), and fails its open intercept answers.
    fn release(&self, entry: &mut Entry) {
        for (_, input) in std::mem::take(&mut entry.inputs) {
            self.remove_stream(input.handle);
        }
        self.release_answers(entry);
    }

    fn release_answers(&self, entry: &mut Entry) {
        for token in std::mem::take(&mut entry.lookups) {
            self.tokens.discard(token);
        }
        for (_, handle) in std::mem::take(&mut entry.intercepts) {
            settle(self.registry.fail(handle, ErrorCode::TransportDisconnected));
        }
    }

    /// True while the stream of `handle` is in the registry (the reader
    /// did not close it).
    fn live(&self, handle: Handle) -> bool {
        self.registry
            .with_table(|table| table.get(handle).is_some())
            .unwrap_or(false)
    }

    /// Drops the output streams that the reader closed.
    fn prune_outputs(&self, entry: &mut Entry) {
        entry.outputs.retain(|handle| self.live(*handle));
    }

    /// Fails every output stream of `entry` with `AUTH_PARTITION_CHANGED`
    /// (DL-273, DL-277). A stream whose reader read `END` does not change;
    /// a stream that the reader closed is gone (`settle`).
    fn fail_outputs(&self, entry: &Entry) {
        for handle in &entry.outputs {
            settle(self.registry.fail(*handle, ErrorCode::AuthPartitionChanged));
        }
    }

    /// Moves the output streams of a cancelled navigation to `cancelled`
    /// (DL-277), after it drops the streams that the reader closed.
    fn keep_cancelled(&self, cancelled: &mut Vec<(PartitionId, Handle)>, entry: &mut Entry) {
        cancelled.retain(|(_, handle)| self.live(*handle));
        self.prune_outputs(entry);
        let partition = entry.partition;
        cancelled.extend(entry.outputs.drain(..).map(|handle| (partition, handle)));
    }

    /// Opens an output stream, at most [`limits::OUTPUT_STREAMS`] per
    /// session.
    fn open_output(
        &self,
        entry: &mut Entry,
        call: &mut Call,
        open: impl FnOnce() -> Result<Handle, RegistryError>,
    ) -> Option<Handle> {
        self.prune_outputs(entry);
        if entry.outputs.len() >= limits::OUTPUT_STREAMS {
            call.defect = Some((
                FfiLogKind::StreamRefused,
                FfiErrorCode::MemoryBudgetExceeded,
            ));
            return None;
        }
        let Ok(handle) = open() else {
            call.defect = Some((
                FfiLogKind::StreamRefused,
                FfiErrorCode::MemoryBudgetExceeded,
            ));
            return None;
        };
        entry.outputs.push(handle);
        call.streams.push(handle);
        Some(handle)
    }

    /// `CacheLookup`: a token for the store, or `CacheFailed` at once
    /// (fail closed) when there is no store, no free token, or the session
    /// has [`limits::LOOKUPS`] waiting lookups.
    fn put_lookup(&mut self, entry: &mut Entry, call: &mut Call, spec: LookupSpec) {
        if !self.has_store {
            call.cache_failed = true;
            return;
        }
        let token = if entry.lookups.len() < limits::LOOKUPS {
            self.tokens.insert_lookup(spec.request, spec.public)
        } else {
            None
        };
        let Some(token) = token else {
            self.record(FfiLogKind::LookupDropped, None, entry);
            call.cache_failed = true;
            return;
        };
        entry.lookups.push(token);
        call.tokens.push(token);
        call.actions.push(FfiAction::CacheLookup { token });
    }

    /// `CommitCache`: a token for the store, or the transaction is dropped
    /// with a `CommitDropped` record (no store, or no free token).
    fn put_commit(&mut self, entry: &Entry, call: &mut Call, txn: CacheTxn) {
        let token = if self.has_store {
            self.tokens.insert_commit(txn)
        } else {
            None
        };
        match token {
            Some(token) => {
                call.tokens.push(token);
                call.actions.push(FfiAction::CommitCache { token });
            }
            None => self.record(FfiLogKind::CommitDropped, None, entry),
        }
    }

    /// Maps one core action of the session of `entry`.
    fn action(
        &mut self,
        inner: &Inner,
        entry: &mut Entry,
        call: &mut Call,
        action: Action,
        now: Now,
    ) {
        match action {
            Action::SendHttpRequest(spec) => {
                if entry.inputs.len() >= limits::INPUT_STREAMS {
                    call.defect = Some((
                        FfiLogKind::StreamRefused,
                        FfiErrorCode::MemoryBudgetExceeded,
                    ));
                    return;
                }
                let Ok(handle) = self.registry.open(inner.input) else {
                    call.defect = Some((
                        FfiLogKind::StreamRefused,
                        FfiErrorCode::MemoryBudgetExceeded,
                    ));
                    return;
                };
                let request = spec.request.get();
                if spec.fallback {
                    self.discard(inner, entry, now);
                }
                let input = Input {
                    handle,
                    drain_until: None,
                };
                if let Some(old) = entry.inputs.insert(request, input) {
                    // Invariant: request ids of an engine are never used
                    // again (DL-238 M-2), so no old stream is here.
                    self.remove_stream(old.handle);
                }
                call.streams.push(handle);
                call.actions.push(FfiAction::SendHttpRequest {
                    request,
                    fields: map::fields(spec.fields),
                    fallback: spec.fallback,
                    body_stream: handle.raw(),
                });
            }
            Action::CacheLookup(spec) => self.put_lookup(entry, call, spec),
            Action::CommitCache(txn) => self.put_commit(entry, call, txn),
            Action::LoadDocument(doc) => {
                let body = doc.body.into_vec();
                let len = u64::try_from(body.len()).unwrap_or(u64::MAX);
                let Some(handle) = self.open_output(entry, call, || {
                    self.registry
                        .open_document(body, inner.input.max_chunk_bytes)
                }) else {
                    return;
                };
                call.actions.push(FfiAction::LoadDocument {
                    status: doc.status,
                    fields: map::fields(doc.fields),
                    stream: handle.raw(),
                    len,
                });
            }
            Action::LoadNormally(load) => {
                call.actions.push(FfiAction::LoadNormally { url: load.url });
            }
            Action::EmitMetric(metric) => call.actions.push(FfiAction::EmitMetric {
                code: map::code(metric.code),
            }),
            Action::ScheduleTimer(at) => call
                .actions
                .push(FfiAction::ScheduleTimer { deadline_ms: at.0 }),
            Action::Result(result) => call.actions.push(map::result(result)),
            Action::SessionClosed => {
                self.discard(inner, entry, now);
                self.release_answers(entry);
                call.actions.push(FfiAction::SessionClosed);
            }
            #[cfg(feature = "legacy")]
            Action::ReadCookie => call.actions.push(FfiAction::ReadCookie),
            #[cfg(feature = "legacy")]
            Action::StoreCookies(cookies) => call.actions.push(FfiAction::StoreCookies {
                cookies: cookies.into_iter().map(Secret::into_inner).collect(),
            }),
            #[cfg(feature = "legacy")]
            Action::PageMessage(message) => call
                .actions
                .push(FfiAction::PageMessage { text: message.text }),
            #[cfg(feature = "legacy")]
            Action::Intercept(answer) => self.intercept(inner, entry, call, answer),
            // H-173: no FFI variant for `StreamDocument` and
            // `ApplyDataPatch`; no session engine gives `ShowCachedDocument`
            // or `InvalidateCache` today. These and a variant that a later
            // core adds end the session fail-closed.
            _ => call.defect = Some((FfiLogKind::MapDefect, FfiErrorCode::InternalError)),
        }
    }

    /// A legacy intercept answer: the bytes go into the stream of the
    /// intercept (ADR-019 §1 rule 5), never into a record.
    #[cfg(feature = "legacy")]
    fn intercept(
        &mut self,
        inner: &Inner,
        entry: &mut Entry,
        call: &mut Call,
        answer: InterceptAnswer,
    ) {
        match answer {
            InterceptAnswer::Null(id) => call
                .actions
                .push(FfiAction::InterceptNull { intercept: id.0 }),
            InterceptAnswer::Head {
                intercept,
                status,
                fields,
            } => {
                // DL-274 (4): a live answer holds the whole document, as a
                // complete one does.
                let Some(handle) =
                    self.open_output(entry, call, || self.registry.open(inner.intercept))
                else {
                    return;
                };
                if let Some(old) = entry.intercepts.insert(intercept.0, handle) {
                    // Invariant: the legacy session ends an answer before it
                    // gives a new head for the same intercept; fail the old
                    // one if it ever did not.
                    settle(self.registry.fail(old, ErrorCode::InternalError));
                }
                call.actions.push(FfiAction::InterceptHead {
                    intercept: intercept.0,
                    status,
                    fields: map::fields(fields),
                    stream: handle.raw(),
                });
            }
            InterceptAnswer::Chunk { intercept, bytes } => {
                let Some(handle) = entry.intercepts.get(&intercept.0).copied() else {
                    // Invariant: a chunk follows its head; without one the
                    // map cannot place the bytes.
                    call.defect = Some((FfiLogKind::MapDefect, FfiErrorCode::InternalError));
                    return;
                };
                let bytes = bytes.into_vec();
                let written = self.registry.with_stream(handle, |s| {
                    if matches!(s.state(), rivqen_stream::StreamState::Open) {
                        s.write(&bytes) == bytes.len()
                    } else {
                        // The reader closed the stream: it wants no more.
                        true
                    }
                });
                match written {
                    // The reader closed and removed the stream.
                    Ok(true) | Err(RegistryError::UnknownHandle) => {}
                    // A slow reader or a late intercept can exceed the live
                    // prefix bound. Fail closed instead of losing a suffix.
                    _ => {
                        settle(self.registry.fail(handle, ErrorCode::DocumentTooLarge));
                        call.defect =
                            Some((FfiLogKind::StreamRefused, FfiErrorCode::DocumentTooLarge));
                    }
                }
            }
            InterceptAnswer::End {
                intercept,
                complete,
            } => {
                if let Some(handle) = entry.intercepts.remove(&intercept.0) {
                    settle(if complete {
                        self.registry.finish(handle)
                    } else {
                        self.registry.fail(handle, ErrorCode::TransportDisconnected)
                    });
                }
                call.actions.push(FfiAction::InterceptEnd {
                    intercept: intercept.0,
                    complete,
                });
            }
            // A later answer kind: fail closed.
            _ => call.defect = Some((FfiLogKind::MapDefect, FfiErrorCode::InternalError)),
        }
    }

    /// Maps the core actions of one session call, with the rounds of
    /// `CacheFailed`. A defect rolls back the streams and tokens of the
    /// call, ends the core session and gives the three fail-closed actions.
    fn run(
        &mut self,
        inner: &mut Inner,
        now: Now,
        entry: &mut Entry,
        actions: Vec<Action>,
    ) -> Vec<FfiAction> {
        let mut call = Call::default();
        let mut batch = actions;
        #[cfg(test)]
        batch.append(self.inject);
        let mut rounds: usize = 0;
        loop {
            let mut iter = batch.into_iter();
            // Legacy consumes a complete answer in one step.
            #[cfg_attr(not(feature = "legacy"), allow(clippy::while_let_on_iterator))]
            while let Some(action) = iter.next() {
                #[cfg(feature = "legacy")]
                if let Action::Intercept(InterceptAnswer::Head {
                    intercept,
                    status,
                    ref fields,
                }) = action
                    && matches!(iter.as_slice(), [Action::Intercept(InterceptAnswer::Chunk {intercept: id,..}),Action::Intercept(InterceptAnswer::End {intercept: end,complete:true}),..] if *id==intercept && *end==intercept)
                {
                    // A cached or complete response arrives as one atomic
                    // head/chunk/end. Move it like a LoadDocument.
                    // Invariant: the slice above starts with this chunk.
                    let Some(Action::Intercept(InterceptAnswer::Chunk { bytes, .. })) = iter.next()
                    else {
                        call.defect = Some((FfiLogKind::MapDefect, FfiErrorCode::InternalError));
                        break;
                    };
                    let bytes = bytes.into_vec();
                    if bytes.len() > inner.intercept.prefix_buffer_bytes {
                        call.defect =
                            Some((FfiLogKind::StreamRefused, FfiErrorCode::DocumentTooLarge));
                        break;
                    }
                    let Some(handle) = self.open_output(entry, &mut call, || {
                        self.registry
                            .open_document(bytes, inner.input.max_chunk_bytes)
                    }) else {
                        break;
                    };
                    call.actions.push(FfiAction::InterceptHead {
                        intercept: intercept.0,
                        status,
                        fields: map::fields(fields.clone()),
                        stream: handle.raw(),
                    });
                    // The next action emits InterceptEnd.
                    continue;
                }
                self.action(inner, entry, &mut call, action, now);
                if call.defect.is_some() {
                    break;
                }
            }
            if call.defect.is_some() || !std::mem::take(&mut call.cache_failed) {
                break;
            }
            rounds = rounds.saturating_add(1);
            if rounds >= MAX_ROUNDS {
                call.defect = Some((FfiLogKind::MapDefect, FfiErrorCode::InternalError));
                break;
            }
            batch = inner.core.handle(now, entry.handle, Event::CacheFailed);
        }
        let Some((kind, code)) = call.defect else {
            Self::schedule(entry, &mut call.actions);
            return call.actions;
        };
        for handle in &call.streams {
            self.remove_stream(*handle);
        }
        entry
            .inputs
            .retain(|_, h| !call.streams.contains(&h.handle));
        entry.outputs.retain(|h| !call.streams.contains(h));
        entry.intercepts.retain(|_, h| !call.streams.contains(h));
        for token in &call.tokens {
            self.tokens.discard(*token);
        }
        entry.lookups.retain(|t| !call.tokens.contains(t));
        // The core session ends without a delivery of its own: its cancel
        // actions are dropped, the three actions below replace them.
        drop(inner.core.cancel(now, entry.handle));
        self.release(entry);
        self.record(kind, Some(code), entry);
        map::fail_closed(entry.url.clone(), code)
    }

    /// The core reads no more of the open requests of `entry`: each input
    /// stream discards the rest of its body until the request ends or the
    /// drain deadline passes (DL-262), so the writer of the SDK never
    /// blocks.
    fn discard(&self, inner: &Inner, entry: &mut Entry, now: Now) {
        for input in entry.inputs.values_mut() {
            self.discard_input(inner, input, now);
        }
    }

    /// See [`Self::discard`]; a drain that runs keeps its deadline.
    fn discard_input(&self, inner: &Inner, input: &mut Input, now: Now) {
        if input.discarding() {
            return;
        }
        input.drain_until = Some(now.mono.0.saturating_add(inner.drain_ms));
        settle(
            self.registry
                .with_stream(input.handle, rivqen_stream::DocumentStream::discard_input),
        );
    }

    /// The SDK has one timer. An earlier wakeup can stay armed when
    /// progress moves the deadline forward. Tick then arms the next one.
    fn schedule(entry: &mut Entry, actions: &mut Vec<FfiAction>) {
        for action in actions.iter() {
            match action {
                FfiAction::ScheduleTimer { deadline_ms } => {
                    entry.core_timer = Some(*deadline_ms);
                    entry.armed = Some(*deadline_ms);
                }
                FfiAction::SessionClosed => entry.core_timer = None,
                _ => {}
            }
        }
        let next = entry
            .inputs
            .values()
            .filter_map(|i| i.drain_until)
            .chain(entry.core_timer)
            .min();
        if let Some(at) = next
            && entry.armed.is_none_or(|old| old > at)
        {
            let at_index = actions
                .iter()
                .position(|a| matches!(a, FfiAction::SessionClosed))
                .unwrap_or(actions.len());
            if let Some(FfiAction::ScheduleTimer { deadline_ms }) = actions.last_mut() {
                *deadline_ms = at;
            } else {
                actions.insert(at_index, FfiAction::ScheduleTimer { deadline_ms: at });
            }
            entry.armed = Some(at);
        }
    }

    /// Ends the discarding drains whose deadline passed (DL-262). The core
    /// reads none of these requests, so it gets no event.
    fn expire(&self, entry: &mut Entry, now: Now) {
        entry.inputs.retain(|_, input| match input.drain_until {
            Some(at) if at <= now.mono.0 => {
                self.remove_stream(input.handle);
                false
            }
            _ => true,
        });
    }

    /// The FFI ends `request` with `HttpFailed` to the core: its input
    /// stream cannot supply the bytes. The stream goes, and the terminal
    /// event of the SDK for the request does not reach the core (one
    /// terminal event per request, DL-274 (6)).
    fn fail_request(
        &mut self,
        inner: &mut Inner,
        entry: &mut Entry,
        now: Now,
        request: u64,
    ) -> Vec<Action> {
        if let Some(input) = entry.inputs.remove(&request) {
            self.remove_stream(input.handle);
        }
        entry.end(request);
        self.terminal(
            inner,
            now,
            entry.handle,
            Event::HttpFailed(map::failure(
                request,
                super::types::FfiHttpFailureKind::Read,
            )),
        )
    }

    /// Take only the bytes pending at entry, even with a concurrent writer.
    /// Each registry lock covers at most one chunk.
    fn drain(
        &mut self,
        inner: &mut Inner,
        entry: &mut Entry,
        now: Now,
        request: u64,
    ) -> Vec<Action> {
        let Some(input) = entry.inputs.get_mut(&request) else {
            return Vec::new();
        };
        if input.discarding() {
            return Vec::new();
        }
        let handle = input.handle;
        let mut actions = Vec::new();
        let remaining = self.registry.with_stream(handle, |s| {
            inner
                .input
                .prefix_buffer_bytes
                .saturating_add(inner.input.max_chunk_bytes)
                .saturating_sub(s.free())
        });
        let Ok(mut remaining) = remaining else {
            // The producer closed the stream without a terminal event.
            return self.fail_request(inner, entry, now, request);
        };
        while remaining > 0 {
            let mut bytes = vec![0; remaining.min(inner.input.max_chunk_bytes)];
            let Ok(ReadOutcome::Bytes(n)) =
                self.registry.with_stream(handle, |s| s.read(&mut bytes))
            else {
                // A closed or failed stream cannot supply the advertised bytes.
                actions.extend(self.fail_request(inner, entry, now, request));
                break;
            };
            remaining = remaining.saturating_sub(n);
            bytes.truncate(n);
            let batch = inner.core.handle(
                now,
                entry.handle,
                Event::HttpBodyChunk(BodyChunk::new(RequestId::new(request), bytes)),
            );
            let stopped = batch.iter().any(|a| {
                matches!(a, Action::SessionClosed | Action::SendHttpRequest(_))
                    || incomplete_answer(a)
            });
            actions.extend(batch);
            if stopped {
                // Invariant: the input of `request` is still in the entry
                // (only `fail_request` removes it, and it ends the loop).
                if let Some(input) = entry.inputs.get_mut(&request) {
                    self.discard_input(inner, input, now);
                }
                break;
            }
        }
        actions
    }
}

impl FfiEngine {
    /// Runs `body` under the lock in `catch_unwind` (DL-243, DL-244). A
    /// broken flag, a poisoned lock or a panic gives `EngineFailed`; a
    /// panic closes the engine for ever.
    fn call<T>(
        &self,
        op: &'static str,
        body: impl FnOnce(&mut Ctx<'_>, Option<&mut Inner>) -> Result<T, FfiEngineError>,
    ) -> Result<T, FfiEngineError> {
        let mut guard = self.lock();
        if self.registry.is_broken() {
            if guard.inner.is_some() {
                // A panic in a C export: the engine closes with it.
                self.retire(&mut guard, "byte_channel");
            }
            return Err(engine_failed(op));
        }
        let state = &mut *guard;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            #[cfg(test)]
            if state.hooks.panic_in == Some(op) {
                state.hooks.panic_in = None;
                #[allow(clippy::panic)]
                {
                    panic!("injected panic (test hook)");
                }
            }
            let mut ctx = Ctx {
                registry: &self.registry,
                tokens: &self.tokens,
                has_store: self.has_store,
                log: &mut state.log,
                op,
                #[cfg(test)]
                inject: &mut state.hooks.inject,
                #[cfg(test)]
                terminals: &mut state.hooks.terminals,
            };
            body(&mut ctx, state.inner.as_mut())
        }));
        match outcome {
            Ok(result) => result,
            Err(payload) => {
                guarded_drop(payload);
                self.retire(&mut guard, op);
                Err(engine_failed(op))
            }
        }
    }

    /// The lock. A poisoned lock (a panic under it outside `call`) closes
    /// the engine; the state is still used for the log.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| {
            self.registry.mark_broken();
            poisoned.into_inner()
        })
    }

    /// Closes the engine after a panic: the broken flag, the waiting tokens
    /// of the sessions go, the state is dropped, and a `Panic` record.
    fn retire(&self, state: &mut State, op: &str) {
        self.registry.mark_broken();
        if let Some(inner) = state.inner.take() {
            let tokens = &self.tokens;
            let cleanup = catch_unwind(AssertUnwindSafe(|| {
                for entry in inner.sessions.values() {
                    for token in &entry.lookups {
                        tokens.discard(*token);
                    }
                }
            }));
            if let Err(payload) = cleanup {
                guarded_drop(payload);
            }
            guarded_drop(inner);
        }
        state.log.push(
            FfiLogKind::Panic,
            Some(FfiErrorCode::InternalError),
            op,
            NO_SESSION,
            None,
            None,
        );
    }

    /// Test access: runs `body` inside the guard of `call`.
    #[cfg(test)]
    pub(super) fn panic_in_call(
        &self,
        op: &'static str,
        body: impl FnOnce(),
    ) -> Result<(), FfiEngineError> {
        self.call(op, |_, _| {
            body();
            Ok(())
        })
    }

    /// Test access: holds the lock (the `Debug` text while it is held).
    #[cfg(test)]
    pub(super) fn state_for_test(&self) -> impl Sized + '_ {
        self.lock()
    }

    /// Test access: an engine whose commits and lookups go to `tokens`, as
    /// with a store, without the SQLite store (Miri runs these tests).
    #[cfg(test)]
    pub(super) fn with_tokens_for_test(
        config: FfiEngineConfig,
        tokens: Arc<TokenTable>,
    ) -> Result<Arc<Self>, FfiEngineError> {
        let mut engine = Arc::into_inner(Self::new(config, RQ_ABI_VERSION, None)?)
            .ok_or_else(|| engine_failed("engine_new"))?;
        engine.tokens = tokens;
        engine.has_store = true;
        Ok(Arc::new(engine))
    }

    /// Test access: the number of output streams of cancelled navigations
    /// that the engine keeps for `on_partition_changed` (DL-277). Only
    /// the legacy unit tests open an output stream without a store.
    #[cfg(all(test, feature = "legacy"))]
    pub(super) fn cancelled_for_test(&self) -> usize {
        self.lock()
            .inner
            .as_ref()
            .map_or(0, |inner| inner.cancelled.len())
    }

    #[cfg(test)]
    pub(super) fn with_hooks<R>(&self, f: impl FnOnce(&mut Hooks) -> R) -> R {
        f(&mut self.lock().hooks)
    }

    /// Takes the entry of `session` out of the table when its generation
    /// is the current one.
    fn take(inner: &mut Inner, session: FfiSession) -> Option<Entry> {
        let current = inner
            .sessions
            .get(&session.id)
            .is_some_and(|e| e.handle.generation() == session.generation);
        if current {
            inner.sessions.remove(&session.id)
        } else {
            None
        }
    }

    /// The groups of `on_partition_changed` and `on_memory_pressure`.
    /// `revoked` becomes true when the group with no session gave a commit
    /// token.
    fn groups(
        ctx: &mut Ctx<'_>,
        inner: &mut Inner,
        now: Now,
        groups: Vec<(SessionHandle, Vec<Action>)>,
        revoked: &mut bool,
    ) -> Vec<FfiSessionActions> {
        let mut out = Vec::with_capacity(groups.len());
        for (handle, actions) in groups {
            if handle.id() == 0 {
                out.push(FfiSessionActions {
                    session: NO_SESSION,
                    actions: Self::engine_group(ctx, actions, revoked),
                });
                continue;
            }
            let Some(mut entry) = inner.sessions.remove(&handle.id()) else {
                // Invariant: the core gives a group only for a session with
                // a handle, and the FFI removes an entry only at `cancel`,
                // which ends the core session too. Drop it if not.
                continue;
            };
            entry.handle = handle;
            let actions = ctx.run(inner, now, &mut entry, actions);
            if actions.contains(&FfiAction::SessionClosed) {
                ctx.release(&mut entry);
            }
            out.push(FfiSessionActions {
                session: entry.session(),
                actions,
            });
            inner.sessions.insert(handle.id(), entry);
        }
        out
    }

    /// The group with no session: the revoke of a partition (a maintenance
    /// commit, DL-269). Any other action is a defect: dropped and logged.
    /// `revoked` becomes true when a commit got a token, or when the engine
    /// has no store (no cache data to revoke).
    fn engine_group(ctx: &mut Ctx<'_>, actions: Vec<Action>, revoked: &mut bool) -> Vec<FfiAction> {
        let mut out = Vec::new();
        for action in actions {
            let token = match action {
                Action::CommitCache(txn) if ctx.has_store => ctx.tokens.insert_commit(txn),
                Action::CommitCache(_) => {
                    // No store: the engine holds no cache data, so there is
                    // nothing to revoke (DL-274, H-184). No record.
                    *revoked = true;
                    continue;
                }
                _ => {
                    ctx.log.push(
                        FfiLogKind::MapDefect,
                        Some(FfiErrorCode::InternalError),
                        ctx.op,
                        NO_SESSION,
                        None,
                        None,
                    );
                    continue;
                }
            };
            match token {
                Some(token) => {
                    *revoked = true;
                    out.push(FfiAction::CommitCache { token });
                }
                None => ctx.log.push(
                    FfiLogKind::CommitDropped,
                    None,
                    ctx.op,
                    NO_SESSION,
                    None,
                    None,
                ),
            }
        }
        out
    }
}

/// Rust-only items (not exported through `UniFFI`): the C byte channel of
/// a Rust caller and the leak counters of the lifecycle suite (ADR-019
/// verification 1).
impl FfiEngine {
    /// The stream registry of this engine. Share its lifetime with
    /// [`FfiEngine::stream_channel`].
    #[must_use]
    pub fn registry(&self) -> &StreamRegistry {
        &self.registry
    }

    /// The token table of this engine (the table of its store, or its own).
    #[must_use]
    pub fn tokens(&self) -> Arc<TokenTable> {
        Arc::clone(&self.tokens)
    }

    /// The number of entries in the session table (0 after `shutdown` or a
    /// panic).
    #[must_use]
    pub fn session_count(&self) -> usize {
        self.lock()
            .inner
            .as_ref()
            .map_or(0, |inner| inner.sessions.len())
    }
}

/// True when the core serves `url` with RQP (DL-234 (f): the origin is in
/// the RQP allowlist). The engine reads it once at `open`; a URL that does
/// not parse gets no session, so its value is not read.
fn is_rqp(core: &Engine, url: &str) -> bool {
    rivqen_url::parse(url).is_ok_and(|url| {
        core.config()
            .protocols
            .rqp_allowlist
            .iter()
            .any(|entry| entry == url.origin())
    })
}

/// The normal load of `url` with no session.
fn load_only(url: String) -> FfiSessionActions {
    FfiSessionActions {
        session: NO_SESSION,
        actions: vec![FfiAction::LoadNormally { url }],
    }
}

#[uniffi::export]
impl FfiEngine {
    /// Makes an engine. `abi_version` is the value of `ffi_abi_version` in
    /// the bindings of the SDK. With a store, the engine shares its token
    /// table; without one, every lookup goes to the network at once
    /// (`CacheFailed`) and every commit is dropped.
    ///
    /// # Errors
    ///
    /// `ConfigInvalid` for another ABI version, a limit outside its range,
    /// a refused origin, or legacy origins in a build without `legacy`;
    /// `EngineFailed` for a caught panic.
    #[uniffi::constructor]
    pub fn new(
        config: FfiEngineConfig,
        abi_version: u32,
        store: Option<Arc<FfiStore>>,
    ) -> Result<Arc<Self>, FfiEngineError> {
        catch_unwind(AssertUnwindSafe(move || {
            if abi_version != RQ_ABI_VERSION {
                return Err(config_invalid(
                    format!(
                        "ABI version {abi_version:#010x} of the SDK is not {RQ_ABI_VERSION:#010x} of the library"
                    ),
                    abi_version,
                ));
            }
            let config = map::config(config).map_err(|d| config_invalid(d.to_owned(), abi_version))?;
            let sizes = limits::Sizes::of(&config.limits)
                .ok_or_else(|| config_invalid("a limit does not fit this target".to_owned(), abi_version))?;
            let capacity = limits::registry_capacity(config.limits.max_active_sessions);
            let drain_ms = config.limits.timeout_first_byte_ms;
            let core = Engine::new(config).map_err(|e| {
                let detail = ConfigError::of(&e)
                    .map(ToString::to_string)
                    .or_else(|| OriginError::of(&e).map(ToString::to_string))
                    .unwrap_or_else(|| e.to_string());
                config_invalid(detail, abi_version)
            })?;
            let (tokens, has_store) = store
                .map_or_else(|| (Arc::default(), false), |s| (s.tokens(), true));
            Ok(Arc::new(Self {
                state: Mutex::new(State {
                    inner: Some(Inner {
                        core,
                        sessions: BTreeMap::new(),
                        drain_ms,
                        input: sizes.input,
                        intercept: sizes.intercept,
                        cancelled: Vec::new(),
                    }),
                    log: Log::default(),
                    #[cfg(test)]
                    hooks: Hooks::default(),
                }),
                registry: Arc::new(StreamRegistry::new(capacity)),
                tokens,
                has_store,
            }))
        }))
        .unwrap_or_else(|payload| {
            guarded_drop(payload);
            Err(engine_failed("engine_new"))
        })
    }

    /// A new navigation. `partition` and `vary_key` are 32 bytes; `nonce`
    /// is 16 bytes from the CSPRNG of the host (DL-063), not all zero.
    /// A partition or a key of another size gives a normal load with no
    /// session (`BadKey`); a bad nonce gives no delta offer (`BadNonce`).
    /// The copies of the key and the nonce are wiped.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn open(
        &self,
        now: FfiNow,
        request: FfiOpenRequest,
        partition: Vec<u8>,
        vary_key: Vec<u8>,
        nonce: Option<Vec<u8>>,
    ) -> Result<FfiSessionActions, FfiEngineError> {
        let partition = key32(partition);
        let vary_key = key32(vary_key);
        let nonce = nonce16(nonce);
        self.call("open", move |ctx, inner| {
            let FfiOpenRequest {
                url,
                anonymous,
                network_valid,
                platform_fields,
            } = request;
            let Some(inner) = inner else {
                return Ok(load_only(url));
            };
            let (Some(partition), Some(vary_key)) = (partition, vary_key) else {
                ctx.log.push(
                    FfiLogKind::BadKey,
                    None,
                    ctx.op,
                    NO_SESSION,
                    None,
                    Some(&url),
                );
                return Ok(load_only(url));
            };
            if inner.sessions.len() >= limits::SESSIONS {
                ctx.log.push(
                    FfiLogKind::SessionLimit,
                    None,
                    ctx.op,
                    NO_SESSION,
                    None,
                    Some(&url),
                );
                return Ok(load_only(url));
            }
            let partition = PartitionId::from_bytes(partition);
            let rqp = is_rqp(&inner.core, &url);
            let mut open = OpenRequest::new(url.clone(), partition, Secret::new(vary_key));
            open.anonymous = anonymous;
            open.network_valid = network_valid;
            open.platform_fields = map::core_fields(platform_fields);
            open.nonce = nonce.unwrap_or(None);
            let (handle, actions) = inner.core.open(map::now(now), open);
            let mut entry = Entry::new(handle, url, partition, rqp);
            if nonce.is_err() {
                ctx.record(FfiLogKind::BadNonce, None, &entry);
            }
            let actions = ctx.run(inner, map::now(now), &mut entry, actions);
            let result = FfiSessionActions {
                session: entry.session(),
                actions,
            };
            // The id 0 names no session (the ids of the core are used up).
            if handle.id() != 0 {
                inner.sessions.insert(handle.id(), entry);
            }
            Ok(result)
        })
    }

    /// One event of a session. An old generation, an unknown or a cancelled
    /// session gives an empty list.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn handle(
        &self,
        now: FfiNow,
        session: FfiSession,
        event: FfiEvent,
    ) -> Result<Vec<FfiAction>, FfiEngineError> {
        if event == FfiEvent::NavigationCancelled {
            return self.cancel(now, session);
        }
        self.call("handle", move |ctx, inner| {
            let Some(inner) = inner else {
                return Ok(Vec::new());
            };
            let Some(mut entry) = Self::take(inner, session) else {
                return Ok(Vec::new());
            };
            let now = map::now(now);
            let handle = entry.handle;
            let partition_changed = event == FfiEvent::PartitionChanged;
            if matches!(event, FfiEvent::Tick { .. }) {
                entry.armed = None;
                if entry.core_timer.is_some_and(|at| at <= now.mono.0) {
                    entry.core_timer = None;
                }
            }
            ctx.expire(&mut entry, now);
            let actions = match event {
                FfiEvent::CacheLookupDone { token } => {
                    let own = entry.lookups.contains(&token);
                    let event = if own {
                        entry.lookups.retain(|t| *t != token);
                        match ctx.tokens.take_lookup(token) {
                            Some(LookupOutcome::Ready(result)) => Event::CacheResult(result),
                            Some(LookupOutcome::Failed) => Event::CacheFailed,
                            None => {
                                // Not completed by the store (or the table
                                // closed): fail closed, and the token goes.
                                ctx.tokens.discard(token);
                                Event::CacheFailed
                            }
                        }
                    } else {
                        // A token of another session or of none: never its
                        // result here (INV-15); this session goes to the
                        // network.
                        Event::CacheFailed
                    };
                    inner.core.handle(now, handle, event)
                }
                FfiEvent::HttpBodyAvailable { request } => {
                    ctx.drain(inner, &mut entry, now, request)
                }
                FfiEvent::HttpCompleted { request } => {
                    let mut actions = ctx.drain(inner, &mut entry, now, request);
                    if let Some(stream) = entry.inputs.remove(&request) {
                        ctx.remove_stream(stream.handle);
                    }
                    // The FFI already gave the core `HttpFailed` for this
                    // request (a failed read): one terminal event per
                    // request (DL-274 (6)).
                    if !entry.ended.remove(&request) {
                        actions.extend(ctx.terminal(
                            inner,
                            now,
                            handle,
                            Event::HttpCompleted(RequestId::new(request)),
                        ));
                    }
                    actions
                }
                FfiEvent::HttpFailed { request, kind } => {
                    if let Some(stream) = entry.inputs.remove(&request) {
                        ctx.remove_stream(stream.handle);
                    }
                    if entry.ended.remove(&request) {
                        Vec::new()
                    } else {
                        ctx.terminal(
                            inner,
                            now,
                            handle,
                            Event::HttpFailed(map::failure(request, kind)),
                        )
                    }
                }
                other => map::simple_event(other)
                    .map_or_else(Vec::new, |event| inner.core.handle(now, handle, event)),
            };
            let actions = ctx.run(inner, now, &mut entry, actions);
            if partition_changed {
                // DL-277: the account of this navigation changed; its pages
                // are never shown after the event.
                ctx.fail_outputs(&entry);
            }
            inner.sessions.insert(entry.handle.id(), entry);
            Ok(actions)
        })
    }

    /// Legacy: the answer to `ReadCookie` (`None` or empty: no cookie). The
    /// cookie is a method argument, never a record field (H-181). A build
    /// without `legacy` gives an empty list.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn handle_cookie(
        &self,
        now: FfiNow,
        session: FfiSession,
        cookie: Option<String>,
    ) -> Result<Vec<FfiAction>, FfiEngineError> {
        let cookie = cookie.map(Secret::new);
        self.call("handle_cookie", move |ctx, inner| {
            let Some(inner) = inner else {
                return Ok(Vec::new());
            };
            let Some(mut entry) = Self::take(inner, session) else {
                return Ok(Vec::new());
            };
            #[cfg(feature = "legacy")]
            let actions = inner
                .core
                .handle(map::now(now), entry.handle, Event::Cookie(cookie));
            #[cfg(not(feature = "legacy"))]
            let actions = {
                drop(cookie);
                Vec::new()
            };
            let actions = ctx.run(inner, map::now(now), &mut entry, actions);
            inner.sessions.insert(entry.handle.id(), entry);
            Ok(actions)
        })
    }

    /// The user or the app left the page. Frees the entry of the session
    /// (R-9: call it for every navigation). The output streams stay until
    /// the reader closes them; `on_partition_changed` of the partition of
    /// the navigation fails them (DL-277). A second call gives an empty
    /// list.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn cancel(
        &self,
        now: FfiNow,
        session: FfiSession,
    ) -> Result<Vec<FfiAction>, FfiEngineError> {
        self.call("cancel", move |ctx, inner| {
            let Some(inner) = inner else {
                return Ok(Vec::new());
            };
            let Some(mut entry) = Self::take(inner, session) else {
                return Ok(Vec::new());
            };
            let now = map::now(now);
            let actions = inner.core.cancel(now, entry.handle);
            let actions = ctx.run(inner, now, &mut entry, actions);
            ctx.release(&mut entry);
            ctx.keep_cancelled(&mut inner.cancelled, &mut entry);
            Ok(actions)
        })
    }

    /// Reloads a session (H-177): the same id with the next generation.
    /// `nonce` follows the rules of `open` (DL-265); `network_valid` is the
    /// network flag of the legacy refresh. An old, closed or unknown
    /// session gives the same session and no action.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn reload(
        &self,
        now: FfiNow,
        session: FfiSession,
        nonce: Option<Vec<u8>>,
        network_valid: bool,
    ) -> Result<FfiSessionActions, FfiEngineError> {
        let nonce = nonce16(nonce);
        self.call("reload", move |ctx, inner| {
            let unchanged = FfiSessionActions {
                session,
                actions: Vec::new(),
            };
            let Some(inner) = inner else {
                return Ok(unchanged);
            };
            let Some(mut entry) = Self::take(inner, session) else {
                return Ok(unchanged);
            };
            if nonce.is_err() {
                ctx.record(FfiLogKind::BadNonce, None, &entry);
            }
            let now = map::now(now);
            let (handle, actions) =
                inner
                    .core
                    .reload(now, entry.handle, nonce.unwrap_or(None), network_valid);
            if handle != entry.handle && entry.rqp {
                // RQP: the old generation is a navigation that reads no
                // more: its input streams, its core timer and its waiting
                // lookups go. A legacy refresh (CL-35) is the same session:
                // it keeps its requests, its intercept answers, its core
                // timer and a running lookup, and asks no new lookup
                // (DL-274 (1), (2)).
                for (_, stream) in std::mem::take(&mut entry.inputs) {
                    ctx.remove_stream(stream.handle);
                }
                entry.core_timer = None;
                entry.armed = None;
                for token in std::mem::take(&mut entry.lookups) {
                    ctx.tokens.discard(token);
                }
                entry.ended.clear();
            }
            entry.handle = handle;
            let actions = ctx.run(inner, now, &mut entry, actions);
            let result = FfiSessionActions {
                session: entry.session(),
                actions,
            };
            inner.sessions.insert(handle.id(), entry);
            Ok(result)
        })
    }

    /// The account of `partition` (32 bytes) changed. The first group has
    /// the session id 0 and the commit token of the revoke (a maintenance
    /// commit, DL-269); then one group per stopped session. Every output
    /// stream (`LoadDocument`, `InterceptHead`) of the navigations of the
    /// partition, cancelled ones too, fails with `AUTH_PARTITION_CHANGED`,
    /// except a stream whose reader already read `END` (DL-273, DL-277).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when `partition` is not 32 bytes (nothing
    /// changes); `RevokeLost` when no token carries the revoke (a closed
    /// store table; H-184; an engine without a store has no cache data and
    /// gives the groups): the sessions stopped and their streams
    /// closed as above, but the groups are not given. Load the navigations
    /// of the partition normally, open the store again and call this method
    /// again. `RevokeLost` also after `shutdown` (no core engine gives the
    /// revoke). `EngineFailed`.
    pub fn on_partition_changed(
        &self,
        now: FfiNow,
        partition: Vec<u8>,
    ) -> Result<Vec<FfiSessionActions>, FfiEngineError> {
        let partition = key32(partition);
        self.call("on_partition_changed", move |ctx, inner| {
            let Some(partition) = partition else {
                return Err(invalid_argument(ctx.op));
            };
            let op = ctx.op;
            let revoke_lost = move || FfiEngineError::RevokeLost {
                number: map::number(ErrorCode::StorageUnavailable),
                op: op.to_owned(),
            };
            let Some(inner) = inner else {
                // After `shutdown`: no core engine gives the revoke.
                return Err(revoke_lost());
            };
            let now = map::now(now);
            let partition = PartitionId::from_bytes(partition);
            let groups = inner.core.on_partition_changed(now, partition);
            let mut revoked = false;
            let groups = Self::groups(ctx, inner, now, groups, &mut revoked);
            for entry in inner.sessions.values().filter(|e| e.partition == partition) {
                ctx.fail_outputs(entry);
            }
            // DL-277: the streams of the cancelled navigations of the
            // partition fail too and leave the list.
            inner.cancelled.retain(|(of, handle)| {
                if *of != partition {
                    return true;
                }
                settle(ctx.registry.fail(*handle, ErrorCode::AuthPartitionChanged));
                false
            });
            if revoked {
                Ok(groups)
            } else {
                Err(revoke_lost())
            }
        })
    }

    /// The OS asked to reduce memory: `Critical` stops each session that
    /// buffers a body, one group per session in handle order.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn on_memory_pressure(
        &self,
        now: FfiNow,
        level: FfiPressureLevel,
    ) -> Result<Vec<FfiSessionActions>, FfiEngineError> {
        self.call("on_memory_pressure", move |ctx, inner| {
            let Some(inner) = inner else {
                return Ok(Vec::new());
            };
            let now = map::now(now);
            let groups = inner.core.on_memory_pressure(now, map::pressure(level));
            Ok(Self::groups(ctx, inner, now, groups, &mut false))
        })
    }

    /// Drops the core engine and every session (H-176: the name is not
    /// `close`). Every stream of the engine closes; later calls give normal
    /// loads and empty lists. Safe to repeat.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn shutdown(&self) -> Result<(), FfiEngineError> {
        let mut inner = None;
        let result = self.call("shutdown", |ctx, state| {
            if let Some(state) = state {
                for entry in state.sessions.values_mut() {
                    ctx.release(entry);
                    for stream in std::mem::take(&mut entry.outputs) {
                        ctx.remove_stream(stream);
                    }
                }
            }
            self.registry.close_all();
            Ok(())
        });
        if result.is_ok() {
            inner = self.lock().inner.take();
        }
        guarded_drop(inner);
        result
    }

    /// Shares the byte channel. Keep it alive across each native call.
    ///
    /// # Errors
    ///
    /// `EngineFailed`.
    pub fn stream_channel(&self) -> Result<Arc<crate::abi::FfiStreamChannel>, FfiEngineError> {
        self.call("stream_channel", |_, _| {
            Ok(Arc::new(crate::abi::FfiStreamChannel(Arc::clone(
                &self.registry,
            ))))
        })
    }

    /// Takes at most `max` log records (at most 64) and the count of the
    /// dropped ones. Works also after `EngineFailed`, so the SDK can read
    /// the `Panic` record.
    ///
    /// # Errors
    ///
    /// None today; `Result` for the rule of the probe (every exported
    /// method gives `Result`).
    pub fn take_log(&self, max: u32) -> Result<FfiLogBatch, FfiEngineError> {
        let mut guard = self.lock();
        catch_unwind(AssertUnwindSafe(|| guard.log.take(max))).map_err(|payload| {
            guarded_drop(payload);
            self.registry.mark_broken();
            engine_failed("take_log")
        })
    }
}

impl std::fmt::Debug for FfiEngine {
    /// Writes the flags and the counts only. It does not wait for the lock.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("FfiEngine");
        out.field("broken", &self.registry.is_broken())
            .field("has_store", &self.has_store);
        match self.state.try_lock() {
            Ok(state) => out.field(
                "sessions",
                &state.inner.as_ref().map(|inner| inner.sessions.len()),
            ),
            Err(_) => out.field("sessions", &format_args!("<busy>")),
        };
        out.finish_non_exhaustive()
    }
}

/// The bound of the requests that the FFI ended itself (DL-274 (6)): it
/// needs more ended requests in one entry than a core flow gives, so it
/// sets them on the entry and checks the events of the SDK.
#[cfg(test)]
mod ended_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::control::types::FfiHttpFailureKind;

    #[test]
    fn control_ended_bound_keeps_the_16_newest_requests() {
        let mut config = map::default_config();
        config.rqp_allowlist = vec!["https://shop.example.com".to_owned()];
        let engine = FfiEngine::new(config, RQ_ABI_VERSION, None).unwrap();
        let out = engine
            .open(
                FfiNow {
                    mono_ms: 0,
                    wall_s: 1_800_000_000,
                },
                FfiOpenRequest {
                    url: "https://shop.example.com/catalog".to_owned(),
                    anonymous: false,
                    network_valid: true,
                    platform_fields: Vec::new(),
                },
                vec![7; 32],
                vec![1; 32],
                Some(vec![9; 16]),
            )
            .unwrap();
        // The FFI failed 17 requests (100 is the oldest) and the SDK sent
        // none of their terminal events yet.
        let first = 100;
        let count = u64::try_from(ENDED).unwrap() + 1;
        {
            let mut state = engine.lock();
            let entry = state
                .inner
                .as_mut()
                .and_then(|inner| inner.sessions.get_mut(&out.session.id))
                .unwrap();
            for request in first..first + count {
                entry.end(request);
            }
            assert_eq!(entry.ended.len(), ENDED);
        }
        let failed = |request| FfiEvent::HttpFailed {
            request,
            kind: FfiHttpFailureKind::Read,
        };
        let now = FfiNow {
            mono_ms: 1,
            wall_s: 1_800_000_000,
        };
        // The 16th newest request is kept: its terminal event stops in the
        // FFI.
        drop(engine.handle(now, out.session, failed(first + 1)).unwrap());
        assert_eq!(engine.with_hooks(|h| h.terminals.clone()), []);
        // The oldest of the 17 was dropped: its terminal event reaches the
        // core.
        drop(engine.handle(now, out.session, failed(first)).unwrap());
        assert_eq!(engine.with_hooks(|h| h.terminals.clone()), [first]);
    }
}
