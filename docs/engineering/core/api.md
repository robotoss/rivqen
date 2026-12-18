# Core API

This page defines how adapters call the Rust core. The core is a deterministic **event → action** machine. It has no hidden threads and no I/O.

**Status:** <Badge type="tip" text="FACT" /> Section 1 shows the signatures of the crate `rivqen-core` (WP-08 S4, H-161, H-162, DL-234). Planned API — not released. The FFI form is `rivqen_ffi::control::FfiEngine` (WP-09 S2, [FFI boundary](/engineering/core/ffi) §10); the threading wrappers come with the SDKs (WP-10, WP-11).

<Badge type="tip" text="FACT" /> WP-05 adds the crate `rivqen-core` as a skeleton: `config::EngineConfig` (the resource limits), `config::Engine::new`, which rejects a limit outside its [safe range](/engineering/core/resource-limits#_1-1-safe-ranges) with `CONFIG_INVALID` (H-141) and a `ConfigError` cause, `event::Event` and `action::Action` with the variants of [data model §5](/engineering/core/data-model#_5-events-and-actions), and `action::Outcome` with the variants of §3. The enums are `#[non_exhaustive]`. WP-07 defines the cache payloads (`DocumentRef`, `CacheTxn`, `CacheKey`, `Snapshot`, `PressureLevel`). WP-08 S4 adds the session calls of §1, the other payloads and the new variants of data model §5. Only `StreamToken` (WP-09) and `ValidatedPatch` (the bridge patch, not in WP-08, DL-234 (a)) stay opaque placeholders with no public constructor.

[[toc]]

## 1. Shape of the API

```rust
// Planned API — not released (rivqen-core, WP-08 S4)
pub struct Engine { /* config, RQP engine, legacy engine, handles */ }
pub struct SessionHandle { /* id: u64, generation: u32 */ }
pub struct Now { pub mono: Instant, pub wall: UnixTime }

impl Engine {
    pub fn new(config: EngineConfig) -> Result<Engine, RivqenError>;
    pub fn config(&self) -> &EngineConfig;
    pub fn open(&mut self, now: Now, request: OpenRequest)
        -> (SessionHandle, Vec<Action>);
    pub fn handle(&mut self, now: Now, session: SessionHandle, event: Event)
        -> Vec<Action>;
    pub fn cancel(&mut self, now: Now, session: SessionHandle) -> Vec<Action>;
    pub fn reload(&mut self, now: Now, session: SessionHandle,
        nonce: Option<[u8; 16]>, network_valid: bool)
        -> (SessionHandle, Vec<Action>);
    pub fn on_partition_changed(&mut self, now: Now, partition: PartitionId)
        -> Vec<(SessionHandle, Vec<Action>)>;
    pub fn on_memory_pressure(&mut self, now: Now, level: PressureLevel)
        -> Vec<(SessionHandle, Vec<Action>)>;
}
```

Each call returns a list of [actions](/engineering/core/data-model#_5-events-and-actions). The adapter executes them and reports results as new events. `diagnostics` and `shutdown` are not in WP-08.

<Badge type="tip" text="FACT" /> The rules of the facade (WP-08 S4, T-03; tests `core_session_*` in `crates/rivqen-core`):

| Topic | Rule |
|---|---|
| One engine | One `Engine` serves RQP and legacy (H-161). The methods take `&mut self`: the platform calls the engine from one logical thread (§4). The types of `rivqen-session` stay internal |
| Time | Every call takes `Now`: the monotonic time for the deadlines, the wall time for the cache (H-162). The engine reads no clock |
| No `Result` | Only `Engine::new` returns `Result`. The session calls return action lists: every failure is a normal load (DL-234 (c)) |
| Configuration | `Engine::new` checks the limits, then every entry of `rqp_allowlist`, `public_origins` and `legacy_origins`: an entry that is not its own serialized origin (H-69), that holds `*` (H-70), that has another scheme (DL-041), user information, or a host that `rivqen_url::parse` refuses (not ASCII, punycode) is `CONFIG_INVALID` with an `OriginError` cause. The error names the list, the index and the reason, never the entry (DL-042). The RQP engine gets the settings of `ProtocolConfig`, the patch limits (with `maxDocumentBytes`), `maxActiveSessions` and the deadlines of `Deadlines::from_limits` (WP-09 S1: also `progress_ms`, `timeoutFirstByte`, DL-254). The RQP engine buffers a body up to the F limit of H-158 (`TemplateLimits::max_full_bytes` of the patch limits: `maxDocumentBytes` capped at the M-01 input limit, plus 65 593 bytes; DL-253). WP-09 S2 removed the unread field `RqpEngineConfig::max_document_bytes` (DL-253) |
| Protocol | `open` parses the URL with `rivqen_url::parse`. RQP when its origin is in `rqp_allowlist` (exact match); else legacy when it is in `legacy_origins`; else no session (DL-234 (f)). A URL that does not parse gets no session. With no session, the actions are `LoadNormally` only |
| Map | Each event maps to the input of the session of the handle. Each effect maps to one action, in order |
| Request ids | Each `SendHttpRequest` has a new `RequestId` from one checked counter of the engine: no two requests of one engine have the same id, and no id is used again (data model §1, DL-238 M-2). Each handle maps its ids to the requests of its session (at most 8; a full legacy map drops its oldest entry, because a legacy session sends one request per generation; an RQP reload starts an empty map). An HTTP event with an id that its handle did not give (an id of another session, or of no request) gives an empty list. When the ids run out, the session gets `LoadNormally` and closes |
| Normal load (FSM-06) | A session that closes before the web view got a document, a normal load or an intercept answer gets `LoadNormally` before `SessionClosed`, except after `cancel` and `Event::NavigationCancelled` |
| Close | After `SessionClosed` every event of the handle gives an empty list. A legacy session keeps its handle until `cancel`, because the legacy engine keeps the key of a stopped session until its destroy (CL-07); this holds also after `Event::PartitionChanged` (WP-09 S1). The adapter must call `cancel` after the `SessionClosed` of a legacy session, to free its key. Until then an open of the same partition and URL gets `LoadNormally` and `SessionClosed` |
| Document fields | `LoadDocument` of an RQP document has the page fields of the session (WP-09 S1, H-169): the filter of legacy CL-21 without `Content-Type` (`rivqen_session::rqp::fields`), names in lower case, in a stable order by name. F has the filtered fields of its response, P the fields of S, S after a `304` its stored fields updated by name with the `304`. The cache entry stores the same lines. A legacy document has the page fields of CL-21. `Document`'s `Debug` writes the count of the fields, never a value (tests `core_session_rqp_document_fields_*`) |
| Defect | An effect that the facade does not know gives `LoadNormally` and destroys the session (fail closed) |
| Partition | `on_partition_changed` does the account change: it gives first the entry with the handle id 0 (no session) with the one revoke of the partition (R-CACHE-04), then the actions of each stopped session of the partition in handle order. `Event::PartitionChanged` stops only the session of its handle, as a partition change stops it: its result (RQP: `AUTH_PARTITION_CHANGED`, a fallback), `LoadNormally` when nothing was delivered, `SessionClosed`. It gives no revoke and stops no other session; the adapter calls `on_partition_changed` for the account change (DL-238 L-1). The facade uses the stop call of the session engine for it (`RqpEngine::stop`, `LegacyEngine::stop`; WP-09 S1, DL-246). `Event::NavigationCancelled` is `cancel` |
| Reload | `reload` (WP-09 S2, H-173, H-177, DL-238 CR-5) gives the same id with the next generation (FSM-01) and the actions of the new generation; the old handle then gives an empty list for every call. Legacy: the refresh of CL-35 with `network_valid` (CL-10); the session stays, the waiting intercepts get `null`, and the request of the new generation has its own request id. RQP: a new navigation to the same URL, partition, platform fields and `Vary` key with `nonce` for the first network attempt (`RqpEngine::reload`); the old RQP session ends with no action (no write, no result). A nonce equal to the nonce of the old RQP session is no nonce (DL-063): the request offers no delta. A closed handle, an old handle and a handle with no session give back the same handle and an empty list. A handle at the last generation (`u32::MAX`) ends its session as a defect does (`LoadNormally`, the destroy, `SessionClosed`) and comes back unchanged (tests `core_reload_*`, `rqp_engine_reload_*`) |
| Memory | `on_memory_pressure` (WP-09 S2, DL-238 L-3, DL-264) returns one `(handle, actions)` group per stopped session, in handle order, with no group for the engine. `Moderate` stops no session: the facade holds no cache data. `Critical` stops each session that buffers a body: an RQP session that waits for the network (`RqpEngine::is_buffering`), a legacy session with a buffered body that did not end (`LegacyEngine::is_buffering`). RQP: `LoadNormally`, the result `Fallback` with `MEMORY_BUDGET_EXCEEDED`, `SessionClosed`. Legacy: the stop of CL-06 with `MEMORY_BUDGET_EXCEEDED` as the error and the fallback code of the result (the legacy codes stay), `LoadNormally` when nothing was delivered or when an intercept stream ended incomplete, `SessionClosed`; the handle stays until `cancel` (CL-07). The stop writes nothing (tests `core_memory_pressure_*`) |
| Bounds | At most 2048 handles with a session. When the table is full, `open` first destroys the closed legacy sessions, oldest handle first (this frees their CL-07 keys, DL-238 CR-1); when no closed session remains, `open` gives a normal load. The facade copies no body; it keeps the URL of each session (at most 8192 bytes) |

<Badge type="tip" text="FACT" /> `Engine::new` builds the legacy engine (feature `legacy`) when `legacy_origins` is not empty, with `ProtocolConfig::legacy` and the limits (DL-236).

<Badge type="tip" text="FACT" /> WP-09 S1 (DL-246): each session engine has a public stop of one session ([session state machine §5.3 and §6.3](/engineering/core/session-fsm#_6-3-contract-readings)). For `Event::PartitionChanged`, the facade calls `RqpEngine::stop` with `AUTH_PARTITION_CHANGED` or `LegacyEngine::stop` (the stop of CL-06: the result codes, the null answers of the waiting intercepts, the end of the open streams), and adds the normal load of FSM-06 when nothing was delivered. The actions are the ones of `on_partition_changed` for that session. Before WP-09 the facade gave the session its destroy: the RQP actions are the same; a legacy handle now stays, closed, until `cancel`, because the legacy engine keeps the key (CL-07) as after `on_partition_changed` (tests `core_session_partition_event_*`, `core_session_partition_event_legacy_key_stays_until_cancel`).

### 1.1 Configuration and open request

<Badge type="tip" text="FACT" /> Source: `crates/rivqen-core/src/config.rs` and `session.rs`. The structs are `#[non_exhaustive]`: build them with `Default` or `new` and set the public fields. Rows marked "legacy" exist only with the feature `legacy` ([Cargo features](/engineering/core/index#cargo-features)).

`rivqen_core::config::EngineConfig`:

| Field or function | Type | What it does |
|---|---|---|
| `limits` | `ResourceLimits` | The [resource limits](/engineering/core/resource-limits#_1-1-safe-ranges). `Engine::new` checks them |
| `protocols` | `ProtocolConfig` | The protocol settings of the app (next table) |
| `EngineConfig::new(limits)` | function | A configuration with these limits and `ProtocolConfig::default()` |
| `EngineConfig::check()` | function | The limit check of `Engine::new`: ranges in the order of `Limit::ALL`, then the pairs of `Limit::NOT_ABOVE`. The first failure wins |

`rivqen_core::session::ProtocolConfig` (`Default`: every list empty, every flag off, `build` is `None`):

| Field | Type | Meaning |
|---|---|---|
| `rqp_allowlist` | `Vec<String>` | Serialized origins that use RQP. Empty: no RQP |
| `build` | `Option<Build>` | `Build::Release` or `Build::Debug` (H-49). `None` is a release build |
| `allow_http` | `bool` | Debug builds only: RQP fields also go to `http` origins (H-49) |
| `public_enabled` | `bool` | The `public` partition setting (H-81) |
| `public_origins` | `Vec<String>` | Origins that the app declares public (H-61) |
| `authenticated_cache` | `bool` | The app allows authenticated caching (H-150) |
| `legacy_origins` (legacy) | `Vec<String>` | Serialized origins in legacy mode. Empty: no legacy engine. An origin in both lists is RQP |
| `legacy` (legacy) | `LegacyOptions` | The settings of the legacy session (next table) |

`rivqen_core::session::LegacyOptions` (legacy; `Default` gives the values below):

| Field | Type | Default | Meaning |
|---|---|---|---|
| `presentation` | `Presentation` | `Quick` | `Quick` or `Standard` ([session state machine](/engineering/core/session-fsm#_5-the-legacy-session-wp-08-s2-s4)) |
| `accept_diff` | `bool` | `true` | The request sends `accept-diff: true` |
| `unavailable_time_ms` | `u64` | 21 600 000 (6 h) | The `http` period of CL-19, in milliseconds |
| `support_local_server` | `bool` | `false` | The CL-37 switch. No rule reads it (DL-235 (b)) |

`rivqen_core::session::OpenRequest`. Build it with `OpenRequest::new(url, partition, vary_key)`; set the other fields after that:

| Field | Type | Default of `new` | Meaning |
|---|---|---|---|
| `url` | `String` | argument | The URL of the navigation as the web view gives it |
| `partition` | `PartitionId` | argument | The partition of the account |
| `anonymous` | `bool` | `false` | The account is anonymous (legacy CL-05) |
| `network_valid` | `bool` | `true` | The platform reports a network (legacy CL-10) |
| `platform_fields` | `Vec<FieldLine>` | empty | Request fields that the platform adds (the `Vary` values, H-160) |
| `vary_key` | `Secret<[u8; 32]>` | argument | The key of the `Vary` digests (key port of the adapter, H-147) |
| `nonce` | `Option<[u8; 16]>` | `None` | A nonce from the CSPRNG for the first network attempt (DL-063). `None` when the CSPRNG failed |

Small types:

| Type | Fields and accessors | Meaning |
|---|---|---|
| `session::SessionHandle` | `id() -> u64`, `generation() -> u32` | The opaque handle of one session. Only the engine makes it. `Copy`, `Ord`, `Hash` |
| `session::Now` (from `rivqen-session`) | `mono: Instant`, `wall: UnixTime` | The monotonic time in milliseconds and the wall time in seconds since the Unix epoch |
| `session::Build` (from `rivqen-session`) | `Release`, `Debug` | The kind of build |
| `session::Presentation` (legacy) | `Quick`, `Standard` | How the legacy session gives the document to the web view |

The causes of `CONFIG_INVALID` and the operation name `CONFIG_OP` (`engine_new`) are in [errors §5](/engineering/core/errors#_5-core-configuration-errors).

## 2. The event loop contract

The diagram shows the loop between an adapter and the core.

```mermaid
sequenceDiagram
  participant A as Adapter
  participant C as Core
  A->>C: open(now, request)
  C-->>A: [CacheLookup]
  A->>A: run I/O
  A->>C: handle(CacheResult)
  C-->>A: [SendHttpRequest, ScheduleTimer]
  A->>C: handle(HttpResponseHead)
  C-->>A: [ScheduleTimer]
  A->>C: handle(HttpBodyChunk) ×N
  A->>C: handle(HttpCompleted)
  C-->>A: [LoadDocument, CommitCache, Result, SessionClosed]
```

<Badge type="info" text="DESIGN" /> The diagram shows an RQP first visit as the event loop of WP-08 S4 (lane L1) gives it. A legacy session also asks for the cookie (`ReadCookie`, `Event::Cookie`) before the request, and delivers at `WebViewReady` (legacy client CL-20).

Rules:

1. The adapter calls the core for one session **from one logical thread at a time**. The core is `Send` but session methods are not re-entrant.
2. The adapter executes actions **in the order** the core returns them.
3. The adapter reports the result of each I/O action as an event with the same `request_id`. <Badge type="tip" text="FACT" /> `RequestSpec::request` is the `RequestId`; `ResponseMeta`, `BodyChunk`, `HttpCompleted` and `HttpFailure` carry it. The answer to `CacheLookup` is `CacheResult`, or `CacheFailed` when the read gave an error (WP-09 S2, H-179: the session leaves the lookup wait at once and allows only removal and disable until it ends, H-185; DL-266 to DL-268, tests `core_session_cache_failed_*`); the answer to `ReadCookie` is `Cookie`. The handle names the session. The id is unique in the engine; an event with an id that the handle did not give gives an empty list (tests `core_session_handle_request_ids_*`).
4. An event with an old `generation` returns an empty action list. It is not an error. <Badge type="tip" text="FACT" /> Only `reload` changes the generation of a handle (WP-09 S2). A handle with another generation than the current one, of a closed session, or of no session gives an empty list, also for `cancel` and `reload`.
5. `cancel` is idempotent. After `cancel`, every event for that session returns an empty list. <Badge type="tip" text="FACT" /> `cancel` gives the destroy actions of the session (its result, the end of its intercept answers) and `SessionClosed`, with no normal load; a second `cancel` gives an empty list.
6. The core never blocks. Long work (parsing a large document) is split into chunks by the stream API.

## 3. Outcomes

`Outcome` tells the adapter and the app what happened to a navigation.

| Outcome | Meaning | Upstream analogue (legacy) |
|---|---|---|
| `FirstLoad` | No cache. Full document from network. | First load |
| `CacheHitNotModified` | Cached document is current. | `304` |
| `DataUpdated` | Same template, data blocks updated. | Data change |
| `TemplateChanged` | New template, full reload. | Template change |
| `ServedStale` | Cached document shown under `stale-while-revalidate` or offline policy. | `cache-offline` cases |
| `Fallback(reason)` | Normal HTTPS load. | Error / `cache-offline: http` |

The upstream result codes map to these outcomes in [legacy client behavior](/engineering/protocol/legacy-client).

<Badge type="tip" text="FACT" /> The action `Result(NavigationResult)` carries the outcome, the catalog code of a failure, and (legacy) the two result codes. The facade maps the results of the sessions as follows (WP-08 S4; the `TemplateChanged` rule of RQP: WP-09 S1, DL-238 CR-3):

| Session result | Outcome |
|---|---|
| RQP `Stored`, no error, `replaced` false (no usable S at the opening lookup: no entry, or an entry that does not read back) | `FirstLoad` |
| RQP `Stored`, no error, `replaced` true (the opening lookup gave an S that reads back) | `TemplateChanged` |
| RQP `Patched`, no error | `DataUpdated` |
| RQP `NotModified`, no error | `CacheHitNotModified` |
| RQP `Normal`, `Rejected`, or any result with an error | `Fallback` with the code (`None` for a normal page) |
| Legacy source code `1000` / `2000` / `200` / `304` | `FirstLoad` / `TemplateChanged` / `DataUpdated` / `CacheHitNotModified` |
| Legacy source code `-1` | `Fallback` with no code |

The legacy outcome comes from the source code: the final code says what the page got, so a first load is `1000 / 304` when the web view already has the complete document (CL-22). The facade gives no `ServedStale` in WP-08 (DL-234 (b)).

<Badge type="tip" text="FACT" /> The RQP session sets `replaced` of its result effect ([session state machine §6.3](/engineering/core/session-fsm#_6-3-contract-readings)); the facade reads no lookup answer for the outcome. Before WP-09 the facade gave `TemplateChanged` for every entry at the lookup, also for one that did not read back as S (tests `core_session_outcome_rqp_results_map_as_core_api_section_3`, `core_session_rqp_template_changed_needs_usable_s`).

## 4. Threading per platform

| Platform | Who calls the core | Where actions run |
|---|---|---|
| Android | A single-threaded coroutine dispatcher per engine (`limitedParallelism(1)`) | WebView actions on the main thread; I/O on `Dispatchers.IO` |
| iOS | A Swift `actor` that owns the engine | WebView actions on `@MainActor`; I/O in `URLSession` tasks |
| Tests | The test thread | Fake transport and fake clock |

## 5. Verification

- <Badge type="tip" text="FACT" /> Property test `core_prop_any_event_sequence_keeps_the_facade_rules` (`crates/rivqen-core/tests/core_prop_sessions.rs`): random events, cancels and partition changes in one engine with an RQP origin, a legacy origin and an origin with no session, with lookups from the fake store of `rivqen-testkit`. No action for a closed or cancelled session; a close other than `cancel` comes after a delivery (FSM-06); at most one fallback load per RQP navigation; every write names the request writer and the epoch of its opening lookup; the same steps give the same actions.
- <Badge type="tip" text="FACT" /> Property tests `core_prop_delivery_*` (`core_prop_delivery.rs`): for any chunk split and any position of the web view events, the delivered document is the network bytes; after a `304` the RQP session delivers the stored page of S ([session state machine §6](/engineering/core/session-fsm#_6-the-rqp-session-wp-08-s4)).
- <Badge type="tip" text="FACT" /> Fuzz target `session_events` (`fuzz/fuzz_targets/session_events.rs`): arbitrary steps through the facade with the same invariants as assertions.
- <Badge type="tip" text="FACT" /> Golden tests: each canonical legacy client fixture gives its expected result (`legacy_client_fixtures_pass`; DL-110, DL-215), and each RQP client fixture with a parsed URL gives its expected result through the RQP engine (`rqp_engine_fixtures_pass`).

## Related

- [Data model](/engineering/core/data-model)
- [FFI boundary](/engineering/core/ffi)
- [Errors](/engineering/core/errors)
