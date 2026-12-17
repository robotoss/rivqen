# Session state machine

The session state machine (`rivqen-session`) decides, for one navigation, what to show and when. It is deterministic: the same events in the same order give the same actions.

**Status:** <Badge type="info" text="DESIGN" /> Based on the upstream flow documented in [legacy client behavior](/engineering/protocol/legacy-client).

[[toc]]

## 1. States

```mermaid
stateDiagram-v2
  [*] --> New
  New --> CacheLookup: open
  CacheLookup --> ShowingCache: snapshot found
  CacheLookup --> Fetching: no snapshot
  ShowingCache --> Revalidating: send request
  Fetching --> Streaming: first chunk
  Fetching --> FullReady: full body
  Streaming --> FullReady: complete, valid
  Revalidating --> NotModified: 304
  Revalidating --> DataPatch: same template
  Revalidating --> TemplateChanged: new template
  DataPatch --> Commit: patch valid
  TemplateChanged --> FullReady: new HTML
  FullReady --> Commit
  NotModified --> Ready
  Commit --> Ready
  Fetching --> Fallback: error
  Revalidating --> Fallback: error
  Streaming --> Fallback: bad stream
  DataPatch --> Fallback: wrong base
  Fallback --> Ready: normal load
  Ready --> [*]
```

| State | Meaning | Exit conditions |
|---|---|---|
| `New` | Created, nothing started | `open` |
| `CacheLookup` | Waiting for the storage driver | `CacheResult`, `CacheFailed` (H-179) |
| `ShowingCache` | Cached snapshot delivered to the WebView | Request sent |
| `Fetching` | Request sent, no body yet (cold path) | First chunk, full body, error, timeout |
| `Streaming` | Body chunks flow to the WebView | Completion, truncation, cancel |
| `Revalidating` | Conditional request for a cached page | Status and headers decide |
| `NotModified` | Server confirmed the snapshot | Metadata update |
| `DataPatch` | Data update validated or being validated | Commit or fallback |
| `TemplateChanged` | Full new document needed | New document ready |
| `FullReady` | A complete, validated document exists | Commit |
| `Commit` | Cache transaction planned and executed | Done |
| `Fallback` | Normal HTTPS load requested | WebView loads normally |
| `Ready` | The UI operation for this generation is finished | Close, reload, cancel |

## 2. Rules

| ID | Rule |
|---|---|
| FSM-01 | Only `reload`, `cancel` and a partition change increment the **generation**. Normal state changes do not. <Badge type="tip" text="FACT" /> In the facade (WP-09 S2) only `Engine::reload` increments the generation of a `SessionHandle`; `cancel` and a partition change end the session instead, so no later generation exists for them (§6.3, `core_reload_*`). |
| FSM-02 | Every event carries `generation`; events of an older generation are ignored. |
| FSM-03 | `Ready` means the UI operation for this generation is done. Background revalidation is a **separate operation** with its own request id. |
| FSM-04 | `cancel` from any state goes to the terminal state and returns cleanup actions (close streams, drop buffers). |
| FSM-05 | Every non-terminal state has a deadline. A missed deadline is an event (`Tick`) that leads to `Fallback`. |
| FSM-06 | `Fallback` is always reachable and always ends in a normal load. |
| FSM-07 | A commit happens only from `FullReady` or a validated `DataPatch`. |

## 3. Mapping to upstream modes

<Badge type="tip" text="FACT" /> Upstream has **four session states** only (none, running, ready, destroy) and boolean flags for the rest, the same in Quick and Standard mode ([legacy client](/engineering/protocol/legacy-client#_2-1-upstream-state-model) §2.1). The 13 states of section 1 are a Rivqen design; there is no one-to-one map. Upstream "ready" means "the session can answer the intercepted request", not "the UI operation is done" (Rivqen `Ready`).

| Upstream state or flag | Nearest Rivqen state |
|---|---|
| none | `New` |
| running | `CacheLookup` to `Streaming`, `Revalidating`, `DataPatch`, `TemplateChanged` (several) |
| ready | No state: a condition inside `ShowingCache`, `Streaming` or `FullReady` |
| destroy | Terminal state after `cancel` (FSM-04) |
| `wasLoadDataInvoked` (Quick) | `ShowingCache` entered (cached page given as data) |
| `wasInterceptInvoked` | The WebView asked for the main document |

| Upstream | Rivqen |
|---|---|
| Quick mode: the cached or rebuilt HTML goes to the client as data after `clientReady()`; a data update goes to the page as a diff only if the cached page was **already given as data**, else the rebuilt page is loaded as data | Policy `presentation = quick`: show cached or rebuilt HTML directly when the WebView is ready; deliver data updates through the bridge after load. On Android, Rivqen keeps response security headers (see U-05). |
| Standard mode: always `loadUrl`; the session answers the intercepted request; a data update goes to the page as a diff only if the WebView **already intercepted**, else the rebuilt page replaces the pending stream | Policy `presentation = standard`: always navigate normally; answer the main document request from the session (intercepted stream). |
| `cache-offline: http`: the session id (URL and account) is unavailable for 6 h. With a cached page, Quick loads the URL normally and Standard **keeps serving the cached page**; with no cache, both let the WebView load normally ([legacy client](/engineering/protocol/legacy-client) Q5, Q16, S4) | `Fallback(ServiceUnavailable)` + per-origin disable timer (default 6 h) |
| Result codes `src / final` 1000 / 2000 / 200 / 304, and `-1` when no branch reports (errors, `http`, cache removed, no request). The final code can differ from the source code (for example 200 / 304) | Outcomes `FirstLoad` / `TemplateChanged` / `DataUpdated` / `CacheHitNotModified`, mapped in the compatibility shim |

Notes on the mapping (no change to the design above):

1. <Badge type="tip" text="FACT" /> The Rivqen `cache-offline: http` row matches Quick with a cached page. It does not match Standard (cached page kept), and the upstream timer is per session id, not per origin. The architect decides whether the `standard` policy follows upstream here (open design question, WP-01 S1 T-01 report).
2. <Badge type="tip" text="FACT" /> Upstream keeps a shown cached page on an HTTP error or a connection error (default `RELOAD_IN_BAD_NETWORK` off; Q15, S13), and it removes the cache without an update on `cache-offline` absent or `false` (Q17, S14). The Rivqen transitions `Revalidating → Fallback` and `DataPatch`/`TemplateChanged` do not name these cases (open design question, same report).

## 4. Races

The core must give the same final result for every interleaving of these events:

| Event A | Event B | Required result |
|---|---|---|
| `WebViewReady` | `HttpCompleted` | Same bytes rendered; one cache commit |
| `HttpResponseHead(304)` | `ShowCachedDocument` not yet executed | Cached page shown once; no reload |
| Data update ready | Page not yet loaded | Rebuilt page loaded directly; no separate patch |
| Data update ready | Page loaded | Patch delivered through the bridge |
| `cancel` | Any I/O completion | No action after cancel |
| `PartitionChanged` | Any event | Session stops; snapshot of the old partition never shown again |

These are property tests in `rivqen-testkit` (random interleavings, fixed seeds in CI).

### Compatibility notes

The required results above are Rivqen design. They are stricter than upstream in several orders. Upstream behavior, from [legacy client](/engineering/protocol/legacy-client) §2 and §3:

| Topic | Upstream behavior | Rows |
|---|---|---|
| "Page loaded" | Upstream does not use page load to choose the path. Quick asks "was the cached page given as data?" (`wasLoadDataInvoked`); Standard asks "did the WebView intercept?" (`wasInterceptInvoked`). Page finish matters only for the template-change read | Q8, Q10, S6, S7 |
| Data update, page loaded | <Badge type="warning" text="RESEARCH" /> Upstream can lose the update: if the Quick preload runs between the check and the message, the page reports 200 / 304 and keeps the old content. Standard can report 200 / 304 while the old cached page shows. No upstream parity is claimed for the row "Patch delivered through the bridge" | Q8 note 4, S7 note 3 |
| `HttpResponseHead(304)` | The cached page is shown once and the result is 304 / 304 in both modes; matches the required result | Q7, S5 |
| One-slot hold (Quick) | Before `clientReady()`, a newer core message replaces the held one | §3.1 |
| `store` | Quick: 200 / 304 with no diff; Standard data update: no result at all | M-15 |
| Cache writes | Standard can post two saves for one first load; a delayed save (1.5 s) stops if the page closes first; Standard writes a data update even when the write is not allowed | M-12, M-13, §2.6 |
| `cancel` | Upstream `destroy()` blocks no I/O completion; it drops later messages and waits up to 6 s for open saves. A forced destroy does not disconnect | §2.6 |
| `PartitionChanged` | No upstream counterpart: the account is fixed at session creation and no code detects a change | §2.8 |

## 5. The legacy session (WP-08 S2, S4)

<Badge type="tip" text="FACT" /> The crate `rivqen-session` (feature `legacy`) runs the rules of the Rivqen canonical client ([legacy client](/engineering/protocol/legacy-client) §9, CL-05 to CL-37) as a sans-I/O state machine. `legacy::engine::LegacyEngine` holds the sessions of one engine; the private module `legacy::fsm` holds the logic of one session. Inputs are `legacy::types::Input`; effects are `legacy::types::Effect`, in order.

<Badge type="tip" text="FACT" /> The session is a product of small parts, not one enum: the request flow (lookup, cookie read, request), the current document and its delivery (CL-20), the result (CL-22) and the exchanges (one per request). The 13 states of section 1 are views of these parts.

### 5.1 States

| State | Legacy session | CL rules | Effects |
|---|---|---|---|
| `New` | Before `LegacyEngine::open` | CL-05 | — |
| `CacheLookup` | Waiting for the lookup, then for the cookie; the cookie answer decides the visible entry | CL-07, CL-08, CL-12, CL-40 | `Lookup`, `ReadCookie`, `Closed`, `Cache` (remove a damaged entry) |
| `ShowingCache` | The current document is the cached page | CL-10, CL-20 | `LoadData`, `AnswerDocument` |
| `Fetching` | A request without a head, no visible entry | CL-09, CL-11, CL-18 | `Send`, `StoreCookies`, `ScheduleTimer` |
| `Revalidating` | A request without a head, with the validators of a visible entry | CL-09, CL-13 | `Send`, `StoreCookies`, `ScheduleTimer` |
| `Streaming` | A first load or a template change whose body is open | CL-16, CL-20, CL-32, CL-33 | `AnswerDocument`, `StreamChunk` |
| `NotModified` | A `304` (or a `200` with the stored etag) that passed `is_safe_head` | CL-17, DL-226 | `Cache`, `Result` |
| `DataPatch` | A data update until the end of its body, then a `Rebuilt` | CL-27 to CL-30 | `Message`, `Result`, `Cache`, `ScheduleTimer` |
| `TemplateChanged` | A template change after the delivery of the cached page | CL-30, CL-31 | `LoadData` or `LoadUrl`, `ScheduleTimer` |
| `FullReady` | The body ended complete, is not empty and is valid UTF-8 | CL-16, CL-25, CL-32 | `StreamEnd` |
| `Commit` | A transaction of `record::commit` | CL-26, CL-38 | `Cache` |
| `Fallback` | A normal load | CL-14, CL-18, CL-19, CL-29, CL-32, CL-33, CL-44 | `LoadUrl`, `AnswerNull`, `Cache` |
| `Ready` | The result is set; the end is `Closed` | CL-22, CL-34, CL-06 | `Result`, `Closed` |

The effect `ScheduleTimer` (FSM-05) comes in the states with a network wait: the head of a request, or the end of a buffered body. A body that streams to the web view (`Streaming`) is a buffered body, so it has the body deadline too; since WP-09 S1 it also has a progress deadline (DL-254, §5.3 "Deadlines"). <Badge type="tip" text="FACT" /> Source: `crates/rivqen-session/src/legacy/fsm/session.rs` (`schedule`, `deadline_of`). The first text of this section said that a streamed body has no deadline; the code of WP-08 S4 already gave it the body deadline.

### 5.2 Rules FSM-01 to FSM-07

| Rule | Legacy session |
|---|---|
| FSM-01 | <Badge type="tip" text="FACT" /> Only `Input::Refresh` starts a generation (CL-35). `Destroy`, `partition_changed` and `stop` end the session with `Closed` |
| FSM-02 | <Badge type="tip" text="FACT" /> Each response input names its exchange. An exchange of an older generation gives only `StoreCookies` for its first head (CL-11 item 2), the bytes of its own streams and, when its body fails, the end of the document that reads it (DL-229 (c)); never a cache effect or a result |
| FSM-03 | <Badge type="tip" text="FACT" /> Not used: the legacy request is the revalidation (CL-39), there is no background request |
| FSM-04 | <Badge type="tip" text="FACT" /> `Destroy`: `Result`, `AnswerNull` for each waiting intercept, `StreamEnd` with `complete: false` for each open stream, then `Closed`. After `Closed` an input of the session gives no effect |
| FSM-05 | <Badge type="tip" text="FACT" /> S4. Each network wait has a deadline from the send of its request (`LegacyConfig::deadlines`, `Deadlines::from_limits`): the head of the current request by send + `head_ms`, the body of a buffered response by send + `total_ms`, and a body with an open stream also by its last progress + `progress_ms` (WP-09 S1, DL-254; the earlier deadline counts). At the end of an input the session gives `ScheduleTimer` for the earliest deadline when it changed; without a wait it gives no timer. A `Tick` at or after a deadline fails that exchange as a read error: CL-18 item 1 before the head, CL-33 after it, DL-229 (c) for an older generation. A `Tick` before every deadline gives no effect |
| FSM-06 | <Badge type="tip" text="FACT" /> Every failure ends in a normal load: `LoadUrl` after a delivery, `AnswerNull` for an intercept |
| FSM-07 | <Badge type="tip" text="FACT" /> A commit comes only from a complete page that passed CL-25 (`page_commit`), from a `Rebuilt` (`data_commit`), or from the field update of a checked `304` (CL-17) |

### 5.3 Contract readings

- <Badge type="tip" text="FACT" /> **Open.** `open` gives `Closed` when the key (partition and canonical URL) has a session that is not destroyed (CL-07), and at the bounds below. A disabled key closes the session at the lookup answer (CL-08).
- <Badge type="tip" text="FACT" /> **Session that does not open (WP-09 S2, CL-08, DL-267, DL-268).** A disabled key at the opening lookup and a failed opening read (`Input::LookupFailed`) go through one path, `Session::not_opened`: each waiting intercept gets `AnswerNull` in arrival order, then `Closed`. No result and no write; the key is free at once. The facade counts `Intercept(Null)` as the delivery: it adds `LoadNormally` only when no intercept waited, and `SessionClosed` comes last. All 106 legacy client fixtures pass with no change (tests `legacy_engine_lookup_failed_opening_closes_like_a_disabled_key`, `legacy_engine_open_disabled_key_answers_waiting_intercepts_then_closes`).
- <Badge type="tip" text="FACT" /> **Failed refresh read (WP-09 S2, DL-267).** `Input::LookupFailed` at the lookup of a refresh (CL-35) is a miss: the generation goes on with no entry (the cookie read, or without a network the normal load of CL-10), and the epochs of the opening stay. Until the session ends, `Session::handle` blocks `Replace` and `UpdateFields` (H-185). It keeps `DisableKey` for `cache-offline: http` (CL-19) and `Remove` for a damaged entry on a later refresh (CL-40). Out of the lookup step the input changes nothing (test `legacy_engine_lookup_failed_refresh_*`). The cookie answer decides the visible entry; without a valid network the `Vary` match has no cookie (CL-10 reads no cookie).
- <Badge type="tip" text="FACT" /> **Two early intercepts (DL-237).** An intercept that came before any delivery and the first intercept after a `LoadUrl` both get the document (CL-20 item 4 as the reference model reads it); CL-20 item 5 gives null only to an intercept after the document was given.
- <Badge type="tip" text="FACT" /> **Network state (S4, DL-228).** `OpenContext::network_valid` is the state at the open; `Input::Refresh { network_valid }` gives the state of each refresh (CL-10, CL-35). A refresh without a network sends no request and reads no cookie: the cached page of a visible entry, else a normal load. When the refresh comes while a cookie read runs, the cookie answer follows the new state.
- <Badge type="tip" text="FACT" /> **Deadlines (S4, FSM-05).** A timeout is a read error that is not a TLS error, so it never removes an entry by itself and never writes (DL-229): before the head the cached page of a visible entry stays (CL-18 item 1); after the head of a first load, a template change or a data update the body is cut (CL-33). After its deadline the exchange is over: its late head, body or end gives no effect, also no `StoreCookies`. An outcome that the head decides (CL-17, CL-18, CL-19, CL-44, CL-14) does not read the body, so it has no body deadline. The lookup and the cookie read are adapter answers, not network waits: they have no deadline.
- <Badge type="tip" text="FACT" /> **Progress deadline of a streamed body (WP-09 S1, DL-254).** A body that streams to the web view (an exchange with an open stream, of this or of an older generation) has a second deadline: its last progress plus `Deadlines::progress_ms` (`timeoutFirstByte`, `Deadlines::from_limits`). The progress is the arrival of the head, then of each chunk that the buffer took with at least one byte (`Exchange::progress_at`); an empty chunk is no progress. The earlier of this deadline and the body deadline counts. A `Tick` at or after it is a read error as above: the stream ends incomplete, then `LoadUrl` (CL-33), no commit, the codes `-1 / -1`; for an older generation DL-229 (c). A buffered body that no stream reads has only the body deadline. A stream that starts after a gap longer than `progress_ms` gets a timer that already passed, so the next `Tick` ends it. Each chunk that moves the earliest deadline gives a new `ScheduleTimer`. No legacy fixture changed: the 106 fixture runs give the same results.
- <Badge type="tip" text="FACT" /> **Commit host (S4, DL-233 L-3).** The record takes its host from `ParsedUrl::host` (ASCII lower case, no port, an IPv6 literal in brackets). The session commits through `record::commit_for`: when the host of the record is not the host of the session URL, or the key is not the key of that URL in the partition, the commit is the removal of the entry (fail closed). A data update builds its record with `NewRecord::from_rebuilt` (DL-226 I-5).
- <Badge type="tip" text="FACT" /> **Local server (S4, CL-37).** `LegacyConfig::support_local_server` exists, default `false`. No rule reads it yet: with `true` a `200` that is not a legacy response is still a normal load (CL-14), as in the reference client model.
- <Badge type="tip" text="FACT" /> **Visible entry.** The session reads an entry through `record::check_visible_in`: an entry whose stored partition or key is not the one of the session is damage (removed, CL-40), before the `Vary` match (DL-229 (f)). The page fields of the entry pass the filter of DL-226 (b) and CL-21: a line that is not a valid field line, or whose name never goes to the web view (`Set-Cookie`, a hop-by-hop field, a legacy control field), never reaches `DocumentHead` or the field update of CL-17 (DL-229 (d)). A record that a commit of the session wrote does not change.
- <Badge type="tip" text="FACT" /> **Epochs.** Every write of a session names the epochs of its opening lookup (DL-220). A later lookup (a refresh, CL-35) that reports another partition epoch or site epoch stops the session as CL-06: `Result`, `AnswerNull` for each waiting intercept, `StreamEnd` with `complete: false` for each open stream, then `Closed`; no write (DL-229 (a), RSK-06).
- <Badge type="tip" text="FACT" /> **Cookies.** `StoreCookies` comes once per exchange, for its first head, before the session acts on it (CL-11 item 2). A head of an unknown exchange, of an exchange that has a head or that ended gives no effect. The session keeps the ids of at most 16 exchanges of older generations that it dropped before their head; the head of such an exchange gives only `StoreCookies`. Over 16 the oldest id is forgotten, and its head gives no effect (DL-229 (e)).
- <Badge type="tip" text="FACT" /> **Result.** `Effect::Result` comes each time the result is set or changed (CL-22, CL-28), and once more before `Closed`. The last `Result` before `Closed` is the result of the session.
- <Badge type="tip" text="FACT" /> **Closed session.** An intercept of a closed session gives no effect: the adapter answers it with no document (CL-20 item 5).
- <Badge type="tip" text="FACT" /> **Partition change.** `partition_changed` gives one `RevokePartition` first (a maintenance write, DL-220), named by the first stopped session or by no session, then the stop effects of each session, as `stop` gives them. A stopped session keeps its key until its `Destroy` (CL-07).
- <Badge type="tip" text="FACT" /> **Stop of one session (WP-09 S1, DL-238, DL-246).** `LegacyEngine::stop(now, session)` stops one open session as CL-06 stops each session of a partition, without the revoke: `Result` with the codes of the session (`-1 / -1` before a result, CL-22), `AnswerNull` for each waiting intercept, `StreamEnd` with `complete: false` for each open stream, then `Closed`. It writes nothing (FSM-07), gives no document and no timer, and reads no time. The session keeps its key until its `Destroy` (CL-07) and does not count in the bound of open sessions (DL-229 (h)). A stopped, destroyed, refused or unknown session gives no effect, so a second `stop` gives an empty list.
- <Badge type="tip" text="FACT" /> **After a commit.** A commit or a field update makes the version of the entry unknown: no later removal of the same generation runs, so no removal uses `Expect::Any` (DL-229 (g)).
- <Badge type="tip" text="FACT" /> **Body tests.** The session tests CL-16 (valid UTF-8) and CL-32 (not empty) while the body arrives and at its end, for every buffered body, also of an older generation (DL-229 (c)). A stream gets only bytes of the valid UTF-8 prefix, also at a failed end: a chunk with an invalid byte is not kept, and an incomplete tail is never sent (DL-229 (b)). An intercept waits for the first body byte, so an empty body gives `AnswerNull`. A body that fails a test after a stream started ends the stream incomplete, then `LoadUrl` (as CL-33). A failed body is never a complete document. When the failed body is of an older generation, the session has no document until the current generation gives one, and it gives no cache effect and no result (CL-35).
- <Badge type="tip" text="FACT" /> **CL-33 scope.** A body error ends a first load, a template change or a data update (CL-33). A body error after an outcome that the head decided (CL-17, CL-18, CL-19, CL-44, CL-14) changes nothing.
- <Badge type="tip" text="FACT" /> **Bounds.** A body is buffered only for an outcome that needs it: at most `template.max_document_bytes` for a page and `body.max_bytes` for a data body. A larger body is a body failure (CL-33). An engine holds at most `LegacyConfig::max_sessions` open sessions (`maxActiveSessions`, S4) and never more than 256; over the bound `open` gives `Closed` (fail closed, a normal load), not the cancel of the oldest session of the resource limits table. A stopped session does not count (DL-229 (h)). When the session ids are used up, `open` gives `Closed` and opens no session; an id is never given twice (DL-238 I-1). The engine keeps only the key of a stopped session until its `Destroy`; at 1024 such keys `open` gives `Closed` until the app destroys a stopped session (fail closed). A session keeps at most 4 exchanges and 16 ids of dropped exchanges whose head is due.

### 5.4 Tests

<Badge type="tip" text="FACT" /> `crates/rivqen-session/tests/legacy_engine_flow.rs` (`legacy_engine_open_*`, `legacy_engine_classify_*`, `legacy_engine_delivery_*`, `legacy_engine_codes_*`, `legacy_engine_outcome_*`, `legacy_engine_stop_*`, `legacy_engine_writes_name_the_request_partition`) tests the public API with `record.rs`; `legacy_engine_stop_one_*` (WP-09 S1) tests `LegacyEngine::stop` in each wait state (the lookup, the cookie read, the head, a waiting intercept, an open stream, a result that is set), the held key, the bound of open sessions, the same effects as `partition_changed`, and an unknown, destroyed, refused or stopped session. The unit tests in `src/legacy/fsm/tests.rs` give fake record functions for the paths with a visible entry (CL-17, CL-27 to CL-31, CL-40) and check the commit content. Every test checks that each `Cache` effect names the request partition and the epochs of its lookup. `legacy_engine_prop_*` (in `tests/legacy_engine_prop.rs` with the record of `record.rs`, and in `src/legacy/fsm/tests.rs` with a fake record) runs random input sequences with `Tick`, refreshes with and without a network and (WP-09 S1) `stop` as one more step: no panic, no effect after `Closed`, the same effects for the same inputs; a `stop` of an open session gives its `Result` first and `Closed` last, with only `AnswerNull` and incomplete `StreamEnd` between, and of any other session no effect; a timer is the last effect of a call and never comes with `Closed`; a `Tick` never writes, gives no effect before the scheduled deadline and leaves no wait whose deadline passed. `tests/legacy_engine_deadline.rs` (`legacy_engine_deadline_*`) tests each deadline rule, and (WP-09 S1, DL-254) `legacy_engine_deadline_progress_*` the progress deadline: a stall cuts the stream, each byte moves the deadline, an empty chunk does not, the body deadline still comes first when it is earlier, no stream no progress deadline, a stream after a gap, an older generation; `legacy_engine_prop_*` runs with a progress deadline shorter than the head deadline; `legacy_engine_refresh_*`, `legacy_engine_open_bound_*`, `legacy_engine_commit_host_*` and `legacy_engine_local_server_*` test the other S4 rules, and `legacy_record_commit_for_*` and `legacy_record_new_record_from_rebuilt_*` the record. The canonical client fixtures run through `rivqen_testkit::legacy_client` (test `legacy_client_fixtures_pass`): all 106 pass (WP-08 S2 T-05; again in S4 with the deadlines of the default resource limits, `maxActiveSessions` 8 and the network state of each `refresh`).

### 5.5 Types in the code

<Badge type="tip" text="FACT" /> Source: `crates/rivqen-session/src/legacy/record.rs` and `legacy/types.rs` (feature `legacy`).

| Name in the code | Kind | Meaning |
|---|---|---|
| `LegacyRecord` | struct | A visible entry (CL-38): it passed the `Vary` match (CL-12) and the SHA-1 checks of CL-40. Fields: `version` (the precondition of a replace), `page`, `template`, `data: Vec<DataBlock>` (stored order), `fields` (the page fields, CL-21), `vary: Vec<VaryEntry>`, `etag` (SHA-1 of the page), `template_tag` (SHA-1 of the template). `Debug` writes lengths and counts |
| `NotVisible` | enum, `#[non_exhaustive]` | Why an entry is not visible: `OtherVariant` (other request values; the entry stays) or `Damaged` (it fails CL-40 or the `Vary` form; the session removes it) |
| `Presentation` | enum | `Quick`: `load_data` of a complete document at `ClientReady`, else `LoadUrl`. `Standard`: always `LoadUrl`, and the session answers the intercepted request (CL-20) |
| `DIFF_MAX_AGE_MS` | `u64` constant | 30 000 (30 s): a message with a diff older than this at its delivery is not sent (CL-28) |
| `DEFAULT_UNAVAILABLE_TIME_MS` | `u64` constant | 21 600 000 (6 h): the default `http` period of CL-19. The facade uses it as the default of `LegacyOptions::unavailable_time_ms` |
| `LegacyEngine::stop` | method, `(&mut self, now: Now, session: SessionId) -> Vec<Effect>` | The stop of CL-06 for one session, without the revoke (§5.3, WP-09 S1, DL-246). Source: `crates/rivqen-session/src/legacy/engine.rs` |
| `LegacyEngine::is_buffering` | method, `(&self, session: SessionId) -> bool` | True when an exchange of the open session keeps a body in memory (a document or a data body) that did not end yet; false for a stopped, destroyed or unknown session (WP-09 S2, DL-238 L-3). The facade stops such a session at `on_memory_pressure(Critical)`. The reload of the facade is `Input::Refresh` (CL-35). Tests `legacy_engine_reload_*` |

## 6. The RQP session (WP-08 S4)

<Badge type="tip" text="FACT" /> `rivqen_session::rqp::engine::RqpEngine` runs one RQP navigation as a sans-I/O state machine around the pure functions of `rqp::navigation` (`plan_request`, `decide`) and `rqp::record` ([negotiation §6.5](/engineering/protocol/negotiation#_6-5-the-rust-core-wp-08-s3)). Inputs are `RqpInput`; effects are `RqpEffect`, in order. The private module `rqp::engine::session` holds one session, `rqp::engine::write` the cache write of a decision. The time comes in each call (`common::Now`, H-162); the adapter gives the nonce of the first network attempt (DL-063).

<Badge type="tip" text="FACT" /> A session waits in one of two states: the answer to its `Lookup`, or the network (the head, the body or the end of its current exchange). Every other state of section 1 is one call: the end of the body decides, delivers, writes and closes the session in that call, or it starts the fallback load.

### 6.1 States

| State | RQP session | Effects |
|---|---|---|
| `New` | Before `RqpEngine::open` | — |
| `CacheLookup` | Waits for the lookup of the request key and, with `public_enabled`, of the `public` key, until the lookup deadline | `Lookup`, `ScheduleTimer` |
| `ShowingCache` | Not in S4: S is shown only after a `304` (DL-234 (b)) | — |
| `Fetching` | A request without validators, before its head | `Send`, `ScheduleTimer` |
| `Revalidating` | A request with the validators of S (and a delta offer with a nonce), before its head | `Send`, `ScheduleTimer` |
| `Streaming` | Not in S4: the body is buffered (DL-234 (a)) | — |
| `NotModified` | A `304` that `decide` keeps | `Show` of S, `Cache` (refresh) |
| `DataPatch` | A delta that passes every check | `Show` of P, `Cache` |
| `TemplateChanged` | A full document F after a request with S | `Show` of F, `Cache` |
| `FullReady` | A full document F with a valid manifest | `Show` of F (no redirect, final U = U), else `LoadUrl`; `Cache` |
| `Commit` | A write of `record::commit` or `record::remove` | `Cache` |
| `Fallback` | The one fallback load, or a normal load by the web view | `Send`, `LoadUrl` |
| `Ready` | The result is set | `Result`, `Closed` |

### 6.2 Rules FSM-01 to FSM-07

| Rule | RQP session |
|---|---|
| FSM-01 | <Badge type="tip" text="FACT" /> The RQP session has no generation of its own: one session is one navigation. `Destroy`, `partition_changed` and `stop` end it with `Closed`. The facade keeps the generation (WP-08 S4 T-03). A reload of the facade is a new RQP session: `RqpEngine::reload` (WP-09 S2, H-177) ends the old session with no effect and opens a new one (§6.3) |
| FSM-02 | <Badge type="tip" text="FACT" /> Each response input names its exchange (`ExchangeId(0)` for the request, `ExchangeId(1)` for the fallback load). An input of another exchange, a second head, bytes or an end before the head give no effect |
| FSM-03 | <Badge type="tip" text="FACT" /> Not used: the request is the revalidation (DL-234 (b)); there is no background request |
| FSM-04 | <Badge type="tip" text="FACT" /> `Destroy`: `Result` (outcome `Normal`, no code) when the session gave no `Result`, then `Closed`. After `Closed` every input of the session gives no effect |
| FSM-05 | <Badge type="tip" text="FACT" /> `Send` comes with `ScheduleTimer` at the send time plus `Deadlines::head_ms`; the first head moves it to the send time plus `total_ms`. A `Tick` at or after the deadline of the current wait is a transport failure: `TIMEOUT_FIRST_BYTE` before the head, `TIMEOUT_TOTAL` after it. A `Tick` before it gives no effect. The lookup has a deadline too (DL-238 L-2): `open` gives `ScheduleTimer` at the open time plus `head_ms` after `Lookup`; a `Tick` at or after it while the session waits for the lookup gives `LoadUrl`, `Result` (`Rejected`, `STORAGE_UNAVAILABLE`) and `Closed` |
| FSM-06 | <Badge type="tip" text="FACT" /> Every end other than `Destroy` is a `Show` or a `LoadUrl`: a failure, a rejected response, a normal page, a stop and an open that the engine refuses give `LoadUrl` |
| FSM-07 | <Badge type="tip" text="FACT" /> A write comes only from a decision: a full document or a patched snapshot with `Decision::stored`, or a `304` that confirmed S (the refresh). A failure, a timeout, a stop and `Destroy` never write |

### 6.3 Contract readings

- <Badge type="tip" text="FACT" /> **Open.** `open` gives `LoadUrl` and `Closed`, with no lookup, when `plan_request` would send no RQP field to the URL (the allowlist, the scheme of the build; a `ParsedUrl` has no user information), when `max_sessions` sessions are open, or when the session ids are used up. The id is new also then. Else it gives `Lookup` and `ScheduleTimer` of the lookup deadline.
- <Badge type="tip" text="FACT" /> **Reload (WP-09 S2, H-177, DL-063).** `RqpEngine::reload(now, session, nonce) -> Option<(SessionId, Vec<RqpEffect>)>` drops the open session `session` with no effect (no write: a session writes only at its decision, which ends it; its `Result` and `Closed` belong to the generation that the facade replaces) and opens a new session as `open` does, with the URL, the partition, the platform fields and the `Vary` key of the old one and `nonce` for the first network attempt. The new id is new; the open can also refuse (`LoadUrl`, `Closed`). A `nonce` equal to the nonce of the old session is no nonce: the request offers no delta (DL-063). An unknown or closed session gives `None` (tests `rqp_engine_reload_*`).
- <Badge type="tip" text="FACT" /> **Buffering (WP-09 S2, DL-238 L-3).** `RqpEngine::is_buffering(session)` is true while the session waits for the network: it holds the buffer of its exchange (up to the F limit) and the S of its opening lookup. It is false while the session waits for its lookup, and for an unknown or closed session. The facade stops such a session at `on_memory_pressure(Critical)` with `RqpEngine::stop` and `MEMORY_BUDGET_EXCEEDED`.
- <Badge type="tip" text="FACT" /> **Failed lookup (WP-09 S2, H-179, DL-266).** `RqpInput::LookupFailed` while the session waits for its lookup sends the request at once as a miss: no S, so no validators and no delta offer; `Send` and the head deadline, as after a lookup with nothing found. `Session::handle` then blocks `Replace` and `UpdateFields` (H-185). A `Remove` for invalid page fields keeps the zero epochs and `Expect::Absent`, so it cannot remove an unseen entry. The opening has no lookup epochs, so a later `Lookup` gives no effect (no epoch check, no hit). In the network state, and for an unknown or closed session, `LookupFailed` gives no effect. A reload starts a new session with the write on (tests `rqp_engine_lookup_failed_*`).
- <Badge type="tip" text="FACT" /> **Lookup deadline (DL-238 L-2).** The lookup deadline is the monotonic time of `open` plus `Deadlines::head_ms` (saturating). A `Tick` at or after it while the session waits for the lookup ends the session: `LoadUrl`, `Result` (`Rejected`, `STORAGE_UNAVAILABLE`), `Closed`, no write. A `Tick` before it gives no effect. The answer to the lookup replaces the deadline with the head deadline of the send; an answer after the deadline and before the `Tick` is still used.
- <Badge type="tip" text="FACT" /> **Lookup (DL-039).** S is the entry of the request partition when `record::stored_snapshot` reads it back, else the `public` entry when the session asked for it. An entry that does not read back is not S; a `public` entry that the session did not ask for is ignored. The request values of the `Vary` check are the platform fields of `RqpOpen` (the engine has no request field of its own).
- <Badge type="tip" text="FACT" /> **Request.** The session always sends (DL-234 (b)): the fields of `plan_request` with S and the nonce of `RqpOpen`. A plan without RQP fields (the fields of S break their invariant) gives `LoadUrl`, `Result` (`Normal`) and `Closed`.
- <Badge type="tip" text="FACT" /> **Response.** The session keeps the first head of the current exchange and buffers the body up to the F limit of H-158: `TemplateLimits::max_full_bytes` of the navigation limits (`maxDocumentBytes` capped at the M-01 input limit, plus the largest manifest element, 65 593 bytes; WP-09 S1, DL-253). The check is on the sum, before the copy. A larger body gives `LoadUrl`, `Result` with `DOCUMENT_TOO_LARGE` and `Closed` at the chunk that passes the limit. WP-09 S2 removes the field `RqpEngineConfig::max_document_bytes` (before DL-253 it was the limit, below the F limit; after DL-253 nothing read it). At the end of the body, `decide` runs with `partition_changed` false: a partition change stops the session before (`partition_changed` of the engine).
- <Badge type="tip" text="FACT" /> **Delivery (DL-234 (a), H-66).** `Show` gives F (the response body as it arrived, with its manifest element and a leading byte order mark), P (the patched document of the decision) or S (its stored page, after a `304` that `decide` keeps). Every other decision gives `LoadUrl`: a normal page, a full document with `MANIFEST_INVALID` (`next: show`; the protocol text says the same since DL-252), and `next: webview-load`. The document moves into `Show`: the session keeps no copy (DL-238 L-3). `Show` has the page fields of the document (next item).
- <Badge type="tip" text="FACT" /> **Shared filter (DL-263).** Both protocols use `rivqen_proto::fields::page`. Its `page_fields` takes the resolved etag name for legacy and `None` for RQP. Both keep `Rq-*` response fields unless another rule excludes them (DL-255). The filter checks `CL21_FIELDS` in both views and `RQP_ONLY_FIELDS` in RQP. It checks the tokens of `CONNECTION` with `is_protected_field` against `PROTECTED_FIELDS` and `PROTECTED_FIELD_PREFIX`. The function `is_valid_field_line` checks the name with `is_token` and checks the value for forbidden control bytes.
- <Badge type="tip" text="FACT" /> **Page fields (WP-09 S1, H-169).** `RqpEffect::Show` has `fields`: the response fields that go with the document, the filter of legacy CL-21 without `Content-Type` (`rqp::fields::page_fields`; H-66 sets the type). F has the filtered fields of its response, also when the decision writes nothing. P has the stored fields of S updated by name with the fields of the delta response, as a `304` does (DL-256): a newer CSP or a rotated nonce of the delta reaches the patched page (INV-03, ADR-003 rule 3), and a delta without a CSP keeps the CSP of S. S after a `304` has its stored fields updated by name with the fields of the `304` (`rqp::fields::merge_page_fields`, as CL-17; RFC 9111 §4.3.4), also when the `304` writes nothing. The cache write of the decision stores the same lines: `record::commit` takes them from its freshness inputs (`record::entry_fields`), and the session gives the web view `entry_fields` of the same inputs. The filter keeps `Content-Security-Policy`, `Referrer-Policy`, `Permissions-Policy`, `Cross-Origin-*`, `X-Frame-Options` and the other protected fields of DL-226 (a) and DL-258 (`Feature-Policy`, `Origin-Agent-Cluster`, `Document-Policy`, `Document-Isolation-Policy`, `Integrity-Policy`, `X-XSS-Protection`, `Reporting-Endpoints`; both protocols protect these seven, DL-260); a `Connection` line never takes a protected field out. It drops `Set-Cookie`, the hop-by-hop fields and the names that `Connection` lists, the cache fields (`Cache-Control`, `Expires`, `ETag`, `Vary`, `CDN-Cache-Control`, `Surrogate-Control`), `Content-Encoding`, `Content-Length`, the legacy control fields, the action fields of DL-129 and every line that is not a valid field line (DL-226 (b)). But the session never shows or stores a field set with such a line (DL-257): one line in the response fields or in the stored fields of S that is not a valid field line (a name that is not a token, a control byte other than HTAB in a value) makes `record::entry_fields` give `None`. The session then gives `LoadUrl` in place of `Show`, and the write of the decision is the removal of the entry (for a `304`, of S: the path of DL-255); the result does not change. A dropped line could be the CSP, so the page would be weaker than a normal load. Unlike CL-21, RQP does not read `sonic-etag-key` as the name of an etag field: it drops that line and `ETag`. The page fields are at most the head gate: 64 KiB for one line (name and value), 256 KiB for all lines (`rqp::fields::within_head_limits`, the gate of `decide`). Only a merge, of a delta or of a `304`, can pass it: then the session gives `LoadUrl` in place of `Show`, and the write is the removal of S (fail closed, DL-255); the result does not change.
- <Badge type="tip" text="FACT" /> **A stored CSP repeats its nonce (H-169).** A `Content-Security-Policy` with a nonce that F stored goes again with each later show of S, as in an HTTP cache: the stored page has the scripts of that nonce, and the nonce changes only when a new F, a delta (DL-256) or a `304` with a new `Content-Security-Policy` replaces the field. This is the design, not a defect (tests `rqp_engine_page_fields_304_without_the_field_repeats_the_stored_csp_nonce`, `core_session_rqp_document_fields_304_repeats_the_stored_csp_nonce`).
- <Badge type="tip" text="FACT" /> **Full document after a redirect (DL-238 M-1).** The web view shows a document with the URL of the session as its base URL. So `Show` of F comes only when the final URL of the head parses, its U is `RequestPlan::url` and the U of the session, and `redirected` is false. Else the session gives `LoadUrl`: the web view loads the URL itself and follows the redirect with the real origin. The `Result` and the cache write of the decision do not change. This replaces the "shown" part of DL-236 (a); a redirect costs a second request.
- <Badge type="tip" text="FACT" /> **Fallback load.** A decision with `next: fallback-load` on the request gives `Metric` (when the decision counts), the `Result` of the rejected delta, then `Send` of `plan_request` with `fallback` (no S, no nonce) and its deadline. The session sends at most twice. The `Result` comes each time a decision is made; the last `Result` before `Closed` is the result of the navigation.
- <Badge type="tip" text="FACT" /> **Failures.** A transport failure of the current exchange, before or after its head, and on the fallback load: `LoadUrl`, `Result` (outcome `Rejected`) with `TLS_ERROR` for a TLS error, else `TRANSPORT_DISCONNECTED`, and `Closed`. A failure of an older exchange gives no effect.
- <Badge type="tip" text="FACT" /> **Cache write (DL-220, DL-231 (a)).** A full document is written with `Freshness::Response` and a patched snapshot with `Freshness::Patched` (the base is the stored entry of S), only when `Decision::stored` is true. The target is the partition of the result. The write names the request writer with the epochs of the opening lookup, the epoch of the target partition at that lookup, and the version of the entry that the lookup saw under the key of the target (`Expect::Absent` when there was none). No write when the lookup did not read the key of the target: a result whose U is not U of the request (a redirect to another URL), or a `public` target without the `public` lookup. A transaction of `None` gives no effect. The entry stores the page fields of the decision (the "Page fields" item above; before WP-09 S1 it stored none); with no page fields (DL-257, the head gate) the write is the removal. The host of the entry is `ParsedUrl::host` of the URL of the session (DL-238 CR-4).
- <Badge type="tip" text="FACT" /> **Refresh after a `304` (DL-233 CR-1).** `Freshness::NotModified` keeps the page, the `Vary` entries and the snapshot values of S, and updates its page fields by name with the `304` (WP-09 S1, H-169); page fields over the head gate or a line that is not a valid field line (DL-257) give the removal of S; the policy takes `Date`, `Age` and the times of the `304`, and its `Cache-Control` and `Expires` only when the `304` has these fields (RFC 9111 §4.3.4). The precondition is the version of S. The store decision of the `304` (its `Cache-Control`, or the one of S without the field): `no-store` or `Vary: *` gives the removal of S; a credentialed `304` without the consent of H-150 writes nothing. For S in `public`, only a `304` that meets the conditions of RQP-25 writes (DL-040 I-3); another `304` leaves S as it is. A `304` never moves S. `record::commit` gives the removal when the base is not the entry of the basis (another version, partition, key, host, page or snapshot values, or a patched snapshot) or when the `Vary` of the `304` names a field that S has no entry for.
- <Badge type="tip" text="FACT" /> **Epochs (DL-229 (a)).** A later `Lookup` that reports another request epoch, site epoch or (when the session asked for it) `public` epoch than the opening lookup stops the session: `LoadUrl`, `Result` with `AUTH_PARTITION_CHANGED`, `Closed`, no write. The same epochs change nothing.
- <Badge type="tip" text="FACT" /> **Partition change.** `partition_changed` stops every session of the partition, in id order, as `stop` with `AUTH_PARTITION_CHANGED` stops it: `LoadUrl` (nothing was shown), `Result` with `AUTH_PARTITION_CHANGED`, `Closed`. It gives no revoke: the facade or the legacy engine revokes the partition.
- <Badge type="tip" text="FACT" /> **Stop of one session (WP-09 S1, DL-238, DL-246).** `RqpEngine::stop(now, session, code)` stops one open session: `LoadUrl` when it showed no document, `Result` (`Rejected`, `code`, `replaced` false), `Closed`, and drops it. An open session never showed a document (a `Show` closes the session in the same call), so the stop always gives `LoadUrl`. The stop writes nothing (FSM-07), gives no `Show` and reads no time. An unknown or closed session (also the id of an open that the engine refused) gives no effect, so a second `stop` gives an empty list. A stopped session frees its place in `max_sessions`.
- <Badge type="tip" text="FACT" /> **Template change (WP-09 S1, DL-238 CR-3).** `RqpEffect::Result` has the field `replaced`: true only when the outcome is `Stored` and the opening lookup gave an S that `record::stored_snapshot` read back (the Lookup rule above). No entry, an entry that does not read back, an entry of another partition and a `public` entry that the session did not ask for give `replaced` false. The S of the opening lookup counts also for the fallback load, which sends no S: a stored F there replaces it. Every other outcome, a stop, a failure and `Destroy` give false. The facade maps `Stored` with `replaced` to `TemplateChanged` ([core API §3](/engineering/core/api#_3-outcomes)).
- <Badge type="tip" text="FACT" /> **Bounds.** At most `max_sessions` open sessions; a closed session is dropped at once. A session holds at most two exchanges and one body of at most `TemplateLimits::max_full_bytes` (DL-253). The page fields of a `Show` and of a write are at most 256 KiB (the head gate). While it waits, a session keeps the page of S once (in S; the kept stored entry has no page, DL-238 L-3); the refresh after a `304` moves the page into the stored entry, its base. `Debug` of the engine and of every input and effect writes no URL, field value, nonce, page byte or digest.

### 6.4 Tests

<Badge type="tip" text="FACT" /> In `crates/rivqen-session/tests/`:

- `rqp_engine_flow.rs`: `rqp_engine_open_*`, `rqp_engine_lookup_*`, `rqp_engine_response_*` (with `rqp_engine_response_redirected_full_document_is_not_shown`, DL-238 M-1), `rqp_engine_cache_*`, `rqp_engine_deadline_*` (with `rqp_engine_deadline_lookup_*`, DL-238 L-2), `rqp_engine_failure_*`, `rqp_engine_partition_*`, with inputs from the RQP client fixtures.
- `rqp_engine_fixtures.rs` (`rqp_engine_fixtures_pass`): every RQP client fixture of the ledger with a URL that `rivqen_url::parse` accepts (151 of 153) runs through `open`, the lookup (S as a stored entry that a commit writes), the request, the response and its end. A fixture with `navigation: fallback` first gets a rejected delta, then its response on the fallback load. The run compares the `Result`, the delivery, the `Metric`, the request fields and the content of a write with `expected.json`. For the 6 fixtures with the outcome `stored`, `next: show` and a redirect or another final U (DL-238 M-1), the expected delivery is `LoadUrl`; the run pins that list (`M1_LOAD_URL`). No fixture changes. The two other fixtures have a URL that the core does not parse: the facade opens no session (H-159, H-68).
- `rqp_engine_prop.rs`: `rqp_engine_prop_*` (random sequences of opens, lookups, response parts of any exchange, failures, ticks, `Destroy` and partition changes): no panic, the same effects for the same inputs, at most two `Send`, no effect after `Closed`, every write with the request writer and the epochs of the opening lookup, every end other than `Destroy` with `Show` or `LoadUrl`.
- `rqp_record_refresh.rs`: `rqp_record_refresh_*` for `Freshness::NotModified` (WP-09 S1: `rqp_record_refresh_updates_the_page_fields_by_name`, `rqp_record_refresh_removes_when_the_merged_fields_are_over_the_head_gate`, `rqp_record_refresh_removes_when_a_line_is_not_valid` (DL-257)).
- <Badge type="tip" text="FACT" /> WP-09 S1 (H-169, DL-253): `rqp_fields.rs` (`rqp_fields_*`: one test per refused kind of field, the `Connection` rule, the protected fields, the order, the merge by name, the head gate; `rqp_fields_prop_*`; `rqp_fields_connection_never_refuses_the_dl_258_fields` (DL-258); with the feature `legacy`, `rqp_fields_lists_are_the_lists_of_cl_21` and `rqp_fields_prop_same_as_the_legacy_filter` pin the same answers as the legacy filter for every input without `sonic-etag-key` and without the seven names of DL-258); `rqp_engine_page_fields.rs` (`rqp_engine_page_fields_*`: F, P, S after a `304`, with and without a write, the repeated CSP nonce, the head gate, `Debug`; DL-256: `rqp_engine_page_fields_patched_document_takes_the_new_csp_of_the_delta`, `rqp_engine_page_fields_patched_document_without_a_csp_keeps_the_csp_of_s`; DL-257, each for a protected and a not protected line and an invalid name: `rqp_engine_page_fields_invalid_line_of_f_loads_normally`, `rqp_engine_page_fields_invalid_line_of_the_delta_loads_normally_and_removes_s`, `rqp_engine_page_fields_invalid_line_of_a_304_loads_normally_and_removes_s`, `rqp_engine_page_fields_damaged_stored_line_loads_normally_and_removes_s`); `rqp_engine_response_body_over_the_f_limit_loads_normally` (at the F limit and one byte over) and `rqp_engine_response_body_over_max_document_bytes_is_still_buffered` in `rqp_engine_flow.rs`; `rqp_record_commit_entry_fields_are_the_stored_page_fields`, `rqp_record_commit_patched_fields_are_the_fields_of_s_updated_by_the_delta` (DL-256), `rqp_record_commit_removes_when_a_response_line_is_not_valid` and `rqp_record_commit_removes_when_a_stored_line_of_s_is_not_valid` (DL-257); in `crates/rivqen-core/tests/core_session_rqp_fields.rs`, `core_session_rqp_document_fields_*` through the facade and the store (with `core_session_rqp_document_fields_304_with_an_invalid_line_loads_normally_and_removes_s`, DL-257).
- `rqp_engine_stop.rs` (WP-09 S1): `rqp_engine_stop_*` (the stop in each wait state: the lookup, the head, the body, the fallback load; the code of the call; an unknown id, a second stop, a closed session; only its session and its place; the same effects as `partition_changed`) and `rqp_engine_result_*` (`replaced` only for a usable S, also on the fallback load; never for a patch, a `304`, a normal page, a failure or `Destroy`).
- <Badge type="tip" text="FACT" /> WP-09 S1 adds to `rqp_engine_prop_*` the step `stop` (an open session gives `LoadUrl`, the `Rejected` result with the code of the call and `Closed`; any other session gives no effect) and the check that `replaced` is true exactly for `Stored` over a usable S; `rqp_engine_prop_checks_see_a_replace_and_a_stop` pins a sequence that reaches both. The fixture run checks `replaced` too: the 27 fixtures with the outcome `stored` have no S and give false; no fixture stores over an S.

### 6.5 Types in the code

<Badge type="tip" text="FACT" /> Source: `crates/rivqen-session/src/rqp/engine.rs` and `rqp/types.rs`. The core facade builds these types from its own configuration and events ([core API §1.1](/engineering/core/api#_1-1-configuration-and-open-request)).

| Name in the code | Kind | Fields or variants |
|---|---|---|
| `RqpEngineConfig` | struct | `navigation: RqpConfig` (allowlist, build, `public`, consent, patch limits; the buffer limit is `navigation.limits.template().max_full_bytes()`, DL-253), `max_document_bytes: usize` (`maxDocumentBytes`; not read since DL-253), `max_sessions: usize` (more open sessions: a web view load, no session), `deadlines: Deadlines` (FSM-05) |
| `Deadlines` | struct (`common`) | `head_ms`, `total_ms`, and (WP-09 S1, DL-254) `progress_ms`: `timeoutFirstByte`, the progress deadline of a streamed legacy body (§5.3). `from_limits` sets it. `Debug` writes the three numbers |
| `RqpEffect::Show` | enum variant | `document: Vec<u8>`, and (WP-09 S1, H-169) `fields: Vec<FieldLine>`, the page fields (§6.3). `Debug` writes `len` and the count of `fields`, never a value |
| `rqp::fields` | module | The page fields of an RQP document (H-169). `page_fields(fields)`: the filter (§6.3 "Page fields"). `merge_page_fields(stored, response)`: the update by name of a `304` and of a delta (DL-256). `is_valid_field_line`, `is_protected_field` (DL-226). `head_limits()`, `within_head_limits(fields)`: the head gate of `decide` (64 KiB, 256 KiB). Constants: `CL21_FIELDS` (the 24 names of CL-21, equal to the legacy list), `RQP_ONLY_FIELDS` (`etag`, `content-type`), `PROTECTED_FIELDS` (14 names: the 7 of the legacy list and the 7 of DL-258), `PROTECTED_FIELD_PREFIX` (`cross-origin-`). Source: `crates/rivqen-session/src/rqp/fields.rs` |
| `record::entry_fields` | function, `(Freshness) -> Option<Vec<FieldLine>>` | The page fields of a write (F: of the response; P and S after a `304`: the fields of S merged by name with the response, DL-256), `None` when a line of the response or of S is not a valid field line (DL-257) or over the head gate. `record::commit` has no `page_fields` parameter since WP-09 S1: it takes the fields from here (H-169). Source: `crates/rivqen-session/src/rqp/record.rs` |
| `RqpLookup` | struct, answer to `RqpEffect::Lookup` | `request: Option<StoredEntry>`, `public: Option<StoredEntry>`, `request_epoch`, `public_epoch`, `site_epoch` (all `Epoch`). `Debug` writes the entry versions only |
| `RqpResponseHead` | struct, a response head | `exchange`, `status: u16`, `fields: Vec<FieldLine>`, `final_url: String`, `redirected: bool` (H-67), `fields_visible: bool` (H-64), `credentials: Credentials` (H-62). `Debug` writes counts, not field values |
| `RqpOutcome` | enum, `#[non_exhaustive]` | `Stored` (full document, new snapshot), `Patched` (delta passed, patched snapshot replaces S), `Normal` (no RQP, no error), `NotModified` (a `304` confirmed S), `Rejected` (a check failed; `Decision::error` names it). The facade maps it to `Outcome` ([core API §3](/engineering/core/api#_3-outcomes)) |
| `RqpEffect::Result` | enum variant | `outcome: RqpOutcome`, `error: Option<ErrorCode>`, `replaced: bool` (WP-09 S1, DL-238 CR-3: `Stored` over a usable S, §6.3). `Debug` writes the three fields |
| `RqpEngine::stop` | method, `(&mut self, now: Now, session: SessionId, code: ErrorCode) -> Vec<RqpEffect>` | The stop of one session (§6.3, WP-09 S1, DL-246) |

## Related

- [Core API](/engineering/core/api)
- [Streaming](/engineering/core/streaming)
- [legacy client behavior](/engineering/protocol/legacy-client)
