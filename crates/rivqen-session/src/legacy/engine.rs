// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Every open legacy session of one engine (WP-08 S2 contract; legacy
//! client CL-05 to CL-37).
//!
//! Owner of the bodies and of the private items: lane L1 (T-01). The public
//! items are the contract.
//!
//! # Rules
//!
//! - [`LegacyEngine::open`] (CL-05, CL-07): a session for a key (partition
//!   and canonical URL, H-160) that has an open session (until its
//!   `Destroy`) does not open: the effects are only [`Effect::Closed`]. Else
//!   the first effect is [`Effect::Lookup`]; the answer can still close the
//!   session for a disabled key (CL-08).
//! - [`LegacyEngine::handle`]: an input of an unknown or closed session
//!   gives no effect (FSM-02, CL-34). The session logic is the private
//!   module `crate::legacy::fsm`.
//! - [`LegacyEngine::partition_changed`] (CL-06, CL-45): one revoke of the
//!   old partition, then every open session of it stops at once. A session
//!   also stops when a later lookup reports other epochs (DL-229 (a)). A
//!   stopped session keeps its key until its `Destroy` (CL-07) and gives no
//!   effect.
//! - [`LegacyEngine::stop`] (DL-238, DL-246): the stop of CL-06 for one
//!   session, without the revoke.
//! - The reload of a session is [`Input::Refresh`] (CL-35, H-177): a new
//!   generation of the same session with the network state of the reload.
//! - [`LegacyEngine::is_buffering`] (DL-238 L-3): the session buffers a
//!   body that did not end; the facade stops such a session under memory
//!   pressure.
//!
//! # Bounds
//!
//! At most `LegacyConfig::max_sessions` open sessions (`maxActiveSessions`
//! of the resource limits), and never more than [`MAX_SESSIONS`]; over the
//! bound a new session does not open (`Closed`, fail closed). A stopped
//! session does not count
//! in that bound (DL-229 (h)): the engine drops its state and keeps only
//! its key (partition and canonical URL) in a separate set until its
//! `Destroy`. When that set holds [`MAX_HELD_KEYS`] keys, a new session
//! does not open (fail closed: `Closed`, a normal load) until the app
//! destroys a stopped session. A stop is never refused, so the set holds
//! fewer than `MAX_HELD_KEYS + MAX_SESSIONS` keys. Over [`MAX_SESSIONS`]
//! open sessions a new session does not open either. Both are `BTreeMap`s,
//! so every walk over them is in id order and the effects are
//! deterministic.

use core::fmt;
use std::collections::BTreeMap;

use rivqen_cache::key::Partition;
use rivqen_cache::txn::{CacheTransaction, Epoch, Expect, Preconditions, TxnOp, Writer};
use rivqen_model::ids::PartitionId;

use crate::legacy::fsm::port::RecordPort;
use crate::legacy::fsm::session::{Env, Fate, Session};
use crate::legacy::record;
use crate::legacy::types::{Effect, Input, LegacyConfig, Now, OpenContext, SessionId};

/// The most open sessions of one engine, whatever
/// `LegacyConfig::max_sessions` says. A web view has one main frame, so a
/// real app has few; the limit bounds the memory when an adapter never
/// destroys its sessions.
const MAX_SESSIONS: usize = 256;

/// The number of keys of stopped sessions (not yet destroyed) at which a
/// new session does not open. A held key is small (a partition id and a
/// canonical URL), so the bound is larger than [`MAX_SESSIONS`].
const MAX_HELD_KEYS: usize = 1024;

/// The key of a stopped session that is not destroyed yet (CL-07).
struct HeldKey {
    partition: PartitionId,
    url_id: String,
}

impl fmt::Debug for HeldKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldKey")
            .field("url_len", &self.url_id.len())
            .finish_non_exhaustive()
    }
}

/// The legacy sessions of one engine (CL-05 to CL-37).
#[derive(Debug)]
pub struct LegacyEngine {
    config: LegacyConfig,
    next_id: u64,
    /// The open sessions.
    sessions: BTreeMap<SessionId, Session>,
    /// The keys of the stopped sessions until their `Destroy`.
    held: BTreeMap<SessionId, HeldKey>,
    port: RecordPort,
}

/// Move the stopped session `id` from `sessions` to `held`: its state is
/// dropped, its key stays taken (CL-07).
fn hold(
    sessions: &mut BTreeMap<SessionId, Session>,
    held: &mut BTreeMap<SessionId, HeldKey>,
    id: SessionId,
) {
    if let Some(session) = sessions.remove(&id) {
        held.insert(
            id,
            HeldKey {
                partition: session.partition,
                url_id: session.url_id,
            },
        );
    }
}

impl LegacyEngine {
    /// An engine with no session.
    #[must_use]
    pub const fn new(config: LegacyConfig) -> Self {
        Self::with_port(config, RecordPort::RECORD)
    }

    /// An engine with other record functions (unit tests).
    pub(crate) const fn with_port(config: LegacyConfig, port: RecordPort) -> Self {
        Self {
            config,
            next_id: 0,
            sessions: BTreeMap::new(),
            held: BTreeMap::new(),
            port,
        }
    }

    /// The configuration.
    #[must_use]
    pub const fn config(&self) -> &LegacyConfig {
        &self.config
    }

    /// The step `create_session`: a new session for the navigation of
    /// `context`. The id is new even when the session does not open; then
    /// the effects end with [`Effect::Closed`] (CL-07, CL-08). When the ids
    /// are used up, no session opens (only [`Effect::Closed`]).
    pub fn open(&mut self, now: Now, context: OpenContext) -> (SessionId, Vec<Effect>) {
        let _ = now; // the open reads nothing; the lookup answer carries the store state
        let id = SessionId(self.next_id);
        // DL-238 I-1: ids are never used again. The last id opens no
        // session, so no open can replace a session under a used id.
        let Some(next) = self.next_id.checked_add(1) else {
            return (id, vec![Effect::Closed]);
        };
        self.next_id = next;
        let bound = self.config.max_sessions.min(MAX_SESSIONS);
        if self.sessions.len() >= bound || self.held.len() >= MAX_HELD_KEYS {
            return (id, vec![Effect::Closed]);
        }
        let url_id = context.url.cache_url(&[]);
        let partition = context.partition;
        let taken = self
            .sessions
            .values()
            .any(|session| session.partition == partition && session.url_id == url_id)
            || self
                .held
                .values()
                .any(|key| key.partition == partition && key.url_id == url_id);
        if taken {
            return (id, vec![Effect::Closed]); // CL-07
        }
        let key = record::entry_key(partition, &context.url);
        let session = Session::new(context, key, url_id);
        let effects = vec![session.lookup_effect()];
        self.sessions.insert(id, session);
        (id, effects)
    }

    /// One input of a session. An input of an unknown or closed session
    /// gives no effect.
    pub fn handle(&mut self, now: Now, session: SessionId, input: Input) -> Vec<Effect> {
        let Self {
            config,
            sessions,
            held,
            port,
            ..
        } = self;
        if held.contains_key(&session) {
            // CL-06 then `destroy`: the key is free again (CL-07).
            if input == Input::Destroy {
                held.remove(&session);
            }
            return Vec::new();
        }
        let Some(state) = sessions.get_mut(&session) else {
            return Vec::new();
        };
        let env = Env { config, port, now };
        let mut out = Vec::new();
        match state.handle(&env, input, &mut out) {
            Fate::Stays => {}
            Fate::Stopped => hold(sessions, held, session),
            Fate::Gone => {
                sessions.remove(&session);
            }
        }
        out
    }

    /// Stops the open session `session` as CL-06 stops each session of a
    /// partition (DL-238, DL-246: the public stop of one session), without
    /// the revoke of the partition.
    ///
    /// The effects are [`Effect::Result`] with the codes of the session,
    /// [`Effect::AnswerNull`] for each waiting intercept,
    /// [`Effect::StreamEnd`] with `complete: false` for each open stream,
    /// then [`Effect::Closed`]. The stop writes nothing (FSM-07) and gives
    /// no document. The session keeps its key until its `Destroy` (CL-07),
    /// as after [`Self::partition_changed`]. A stopped, destroyed or unknown
    /// session gives no effect, so a second stop gives an empty list.
    pub fn stop(&mut self, now: Now, session: SessionId) -> Vec<Effect> {
        let _ = now; // the stop reads no time
        let Some(state) = self.sessions.get_mut(&session) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        state.close(&mut out);
        hold(&mut self.sessions, &mut self.held, session);
        out
    }

    /// The open session `session` buffers a body (DL-238 L-3): one of its
    /// exchanges keeps its body in memory (a document or a data body,
    /// CL-25, CL-27, CL-31) and that body did not end yet. False for a
    /// stopped, destroyed or unknown session.
    #[must_use]
    pub fn is_buffering(&self, session: SessionId) -> bool {
        self.sessions.get(&session).is_some_and(Session::buffers)
    }

    /// The account changed (CL-06): every open session of `old` stops at
    /// once as [`Self::stop`] stops it, and the entries of `old` are
    /// removed. The effects name their session; the revoke of the
    /// partition is one [`Effect::Cache`] of the first session in the list,
    /// or of no session when none is open (`None`).
    pub fn partition_changed(
        &mut self,
        now: Now,
        old: PartitionId,
    ) -> Vec<(Option<SessionId>, Effect)> {
        // At most `MAX_SESSIONS` ids.
        let ids: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.partition == old)
            .map(|(id, _)| *id)
            .collect();
        let stopped: Vec<(SessionId, Vec<Effect>)> =
            ids.into_iter().map(|id| (id, self.stop(now, id))).collect();
        let first = stopped.first().map(|(id, _)| *id);
        let mut out = vec![(first, Effect::Cache(Box::new(revoke(old))))];
        for (id, effects) in stopped {
            out.extend(effects.into_iter().map(|effect| (Some(id), effect)));
        }
        out
    }
}

/// The revoke of a partition (R-CACHE-04). A maintenance write (DL-220): no
/// session of the partition writes it, and a driver never refuses it, so its
/// preconditions are not read.
const fn revoke(partition: PartitionId) -> CacheTransaction {
    CacheTransaction {
        op: TxnOp::RevokePartition {
            partition: Partition::Scoped(partition),
        },
        pre: Preconditions {
            entry: Expect::Any,
            writer: Writer::Maintenance,
            partition_epoch: Epoch(0),
            site_epoch: Epoch(0),
        },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use rivqen_model::ids::PartitionId;
    use rivqen_model::limits::ResourceLimits;
    use rivqen_model::safe::Secret;
    use rivqen_model::time::{Instant, UnixTime};
    use rivqen_proto_legacy::body::{BodyLimits, DATA_BODY_DEPTH};
    use rivqen_template::limits::TemplateLimits;

    use super::{LegacyEngine, MAX_SESSIONS};
    use crate::legacy::types::{
        DEFAULT_UNAVAILABLE_TIME_MS, Deadlines, Effect, Input, LegacyConfig, Now, OpenContext,
        Presentation, SessionId, VaryKey,
    };

    const NOW: Now = Now {
        mono: Instant(0),
        wall: UnixTime(1_800_000_000),
    };

    fn config() -> LegacyConfig {
        LegacyConfig {
            presentation: Presentation::Quick,
            accept_diff: true,
            authenticated_cache: false,
            unavailable_time_ms: DEFAULT_UNAVAILABLE_TIME_MS,
            template: TemplateLimits::default(),
            body: BodyLimits::new(1 << 20, DATA_BODY_DEPTH),
            deadlines: Deadlines::from_limits(&ResourceLimits::default()),
            max_sessions: MAX_SESSIONS,
            support_local_server: false,
        }
    }

    fn context(path: &str) -> OpenContext {
        OpenContext {
            url: rivqen_url::parse(&format!("https://shop.example.com/{path}")).unwrap(),
            partition: PartitionId::from_bytes([7; 32]),
            anonymous: false,
            network_valid: true,
            platform_fields: Vec::new(),
            vary_key: VaryKey(Secret::new([9; 32])),
        }
    }

    #[test]
    fn legacy_engine_open_refuses_when_the_ids_run_out() {
        // DL-238 I-1: with a saturating id, the last id would open a
        // second session under the id of the first one and replace it.
        let mut engine = LegacyEngine::new(config());
        engine.next_id = u64::MAX - 1;
        let (first, effects) = engine.open(NOW, context("a"));
        assert_eq!(first, SessionId(u64::MAX - 1));
        assert!(
            matches!(effects[..], [Effect::Lookup { .. }]),
            "{effects:?}"
        );
        for path in ["b", "c"] {
            let (id, effects) = engine.open(NOW, context(path));
            assert_eq!(id, SessionId(u64::MAX));
            assert_eq!(effects, [Effect::Closed], "no session opens");
        }
        assert_eq!(engine.sessions.len(), 1);
        assert!(engine.sessions.contains_key(&first));
        assert_eq!(engine.next_id, u64::MAX);
        // The refused id names no session; the open session goes on.
        assert_eq!(engine.handle(NOW, SessionId(u64::MAX), Input::Destroy), []);
        let effects = engine.handle(NOW, first, Input::Destroy);
        assert_eq!(effects.last(), Some(&Effect::Closed), "{effects:?}");
    }
}
