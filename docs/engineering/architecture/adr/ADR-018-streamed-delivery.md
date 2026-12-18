# ADR-018: Streamed delivery against the RQP checks

- Status: **Accepted** (human, 2026-12-01, H-170)
- Date: 2026-11-30
- Owner: WP-09 (S1 writes the draft; S2 builds the decision)
- Reviewers: security reviewer (before the human), architecture lead, Android SDK owner (WP-10), iOS SDK owner (WP-11)

This record answers question Q-B of [WP-09 S1](/engineering/plan/sprints/WP-09-S1): which document bytes may reach the web view before the checks of the session end. It gives the facts, the attack paths and the options. It decides nothing: the security review of the draft is done ([Security review](#security-review), 2026-11-30), and the human decides.

**Status:** <Badge type="info" text="DESIGN" /> for the options and the recommendation. <Badge type="tip" text="FACT" /> for the statements with a path, a test name or a catalog row. <Badge type="warning" text="RESEARCH" /> for statements that no test pins. NOT FOUND where the repository has no evidence.

[[toc]]

## Context

<Badge type="tip" text="FACT" /> WP-09 adds the bounded document stream `rivqen-stream` ([ADR-009](/engineering/architecture/adr/ADR-009-streaming-abi), [Streaming](/engineering/core/streaming)), so that the web view can parse a document before its body ends. Today the two session engines deliver in two ways:

| Engine | Delivery today | Source |
|---|---|---|
| Legacy | Streams the intercept answer while the body arrives | CL-20 item 4; `Effect::StreamChunk` |
| RQP | Buffers the body; shows F only after `decide` | DL-234 (a); FSM §6.3 |

<Badge type="tip" text="FACT" /> The RQP session buffers the body up to `max_document_bytes`, runs `decide` at the end of the body, and only then gives `Show` or `LoadUrl` ([session state machine](/engineering/core/session-fsm) §6.1, §6.3 "Response", "Delivery"; `crates/rivqen-session/src/rqp/engine/session.rs`, `on_chunk`, `on_end`). The state `Streaming` is "Not in S4" (§6.1). <Badge type="tip" text="FACT" /> Since WP-09 S1 T-08 (DL-253) the limit is `max_full_bytes` (the F limit of H-158).

<Badge type="info" text="DESIGN" /> The question is a security boundary (B2 network, B5 partition; [threat model](/engineering/security/threat-model) §3). A check that ends after the web view has bytes cannot stop what those bytes already did.

### Evidence: what the RQP session checks, and when

<Badge type="tip" text="FACT" /> The checks of a full document F (`crates/rivqen-session/src/rqp/navigation.rs`, module text "Response" and `full`; [negotiation](/engineering/protocol/negotiation#_6-3-response) §6.3 item 3; [manifest and patch](/engineering/protocol/manifest-patch#_1-8-client-checks-of-the-manifest) §1.7, §1.8). `decide` runs H1 to H4, E1, H6, then M1, M2, B1 to B3 (in `read_full_document`). The engine runs H5 after `decide` (DL-238 M-1, `shows_full`).

| # | Check | Input it needs |
|---|---|---|
| H1 | The request had RQP fields (`plan.rqp`) | The request |
| H2 | Head gate (DL-153) | The head |
| H3 | Final URL parses; allowlist; scheme (H-62, H-68) | The head |
| H4 | Status `200`, `text/html`, `Rq-Version: 1` | The head |
| H5 | No redirect; final U = U of the request and session (H-67, DL-238 M-1) | The head |
| H6 | UTF-8: a byte order mark or a UTF-8 charset (H-62, RQP-26) | Head + 3 body bytes |
| M1 | First manifest element at the insertion point P (client item 3, C2) | Bytes to the manifest end |
| M2 | M at most 64 KiB; JSON; schema; `origin` and `path` (§1.8 items 1, 2, 4) | Bytes to the manifest end |
| B1 | Exactly one manifest element (client item 2, M-13) | Whole body |
| B2 | Markup analysis of O; computed page revision = `page_revision` (§1.8 item 5) | Whole body |
| B3 | Size of F and O (H-158) | Whole body |
| E1 | No partition change (DL-231 (g)) | An event, at any time |
| E2 | Body deadline `total_ms` (FSM-05) | The clock |

Notes on the table:

1. <Badge type="tip" text="FACT" /> H1 reads the request plan; H2 to H5 read only the head. `rivqen_url::parse` of the final URL and `ResponseHead::check` run on `RqpResponseHead` (`final_url`, `redirected`, `status`, `fields`), which the session keeps at the head (`on_head`).
2. <Badge type="tip" text="FACT" /> H6 needs the first 3 body bytes only when the `Content-Type` charset is not a UTF-8 label: the byte order mark `EF BB BF` also makes the document UTF-8 (client item 6; fixtures `FX-RQ-C26-*`; `decoded_as_utf8` in `crates/rivqen-proto/src/fields/response.rs` reads only the first 3 bytes of the body). **H6 alone does not make the display UTF-8.** When the charset is a UTF-8 label, H6 does not read the body, so a body that starts with the UTF-16 byte order mark `FE FF` or `FF FE` passes H6. In the HTML encoding sniffing algorithm, BOM sniffing comes before the transport-layer encoding (WHATWG HTML, steps 1 and 4; [negotiation](/engineering/protocol/negotiation) §4), so the byte order mark overrides the `utf-8` that the adapter gives (H-66). The buffered path is safe only because B2 rejects a body that is not UTF-8 (markup rule M-02, `core::str::from_utf8` in `analyze`, `crates/rivqen-template/src/rqp/analysis.rs`; `FE` and `FF` never occur in UTF-8), so such an F gives `LoadUrl`. A web view run with a UTF-16 byte order mark and the encoding `utf-8`: NOT FOUND.
3. <Badge type="tip" text="FACT" /> **Where the manifest element is.** The server puts it immediately after the `>` of the head start tag of the document, or at the `<` of the start tag that implies the head (§1.7 server item 2, H-72, H-79a). The element is at most 65 593 bytes: 48 bytes of start tag, at most 65 536 bytes of text, 9 bytes of end tag (§1.7 "Size of F", H-158). A compact manifest is at most 4 819 bytes (§1.8 item 1), so a compact element is at most 4 876 bytes. Before P, the protocol allows white space, comments, DOCTYPE tokens, `html` start tags and ignored end tags of any length ("Document head" item 1). So the protocol bounds the end of the manifest element only by the size limit of F. The offset of the manifest end in real pages: NOT FOUND (no measurement in the repository).
4. <Badge type="tip" text="FACT" /> **Exactly one manifest needs the whole body.** The locator reads F only up to the first match; the second element is in O, and the markup analysis of O rejects it (`crates/rivqen-template/src/rqp/locate.rs`, module text; DL-172). Test: `rqp_engine_response_normal_page_and_invalid_manifest_load_normally` (fixture `FX-RQ-C13-TWO-MANIFESTS`).
5. <Badge type="tip" text="FACT" /> **Size.** The client rejects F over `max_full_bytes` (O limit plus 65 593 bytes) and O over the O limit (`crates/rivqen-template/src/limits.rs`, `max_full_bytes`; tests `crates/rivqen-template/tests/rqp_full_size.rs`). A running count can stop a body as soon as it passes a limit. The final O check needs the length of the manifest element. The RQP engine stops the body earlier, at `max_document_bytes` (`on_chunk`), and the facade sets that value to `maxDocumentBytes` (`crates/rivqen-core/src/config.rs`, `RqpEngineConfig`), not to the F limit of H-158. This fails closed (a normal load). DL-253 (security review F-4) changes the engine limit to `TemplateLimits::max_full_bytes()`; not built at the date of this record.
6. <Badge type="tip" text="FACT" /> **Store decision.** `Cache-Control`, `Vary`, `Set-Cookie`, the credentials and H-150 are head facts (`rqp/navigation/store.rs`, `Exchange::new`). The `public` partition also needs the manifest `mode` (`store::is_public`). These facts change only the cache write, not the display.
7. <Badge type="tip" text="FACT" /> **Partition change.** The engine stops the session before `decide` (`RqpEngine::partition_changed`; `decide` gets `partition_changed: false`, `on_end`). The stop gives `LoadUrl` only when nothing was shown (`Session::stop`). Test: `rqp_engine_partition_changed_stops_every_session_of_the_partition`.

### Evidence: what the RQP engine shows today

<Badge type="tip" text="FACT" /> Source: `crates/rivqen-session/src/rqp/engine/session.rs` (`on_end`, `shows_full`, `deliver`); [session state machine](/engineering/core/session-fsm) §6.3.

- `Show` of F only for the outcome `Stored` with `next: show` and `shows_full` (H5). Tests: `rqp_engine_response_full_document_shows_f`, `rqp_engine_response_redirected_full_document_is_not_shown`, `rqp_engine_response_fallback_load_full_document_shows_f`.
- Every check failure of F gives `LoadUrl`, also `MANIFEST_INVALID` with `next: show`. Test: `rqp_engine_response_normal_page_and_invalid_manifest_load_normally`.
- A body over `max_document_bytes` gives `LoadUrl` and `DOCUMENT_TOO_LARGE` (`rqp_engine_response_body_over_the_document_limit_loads_normally`). A transport failure after the head gives `LoadUrl` (`rqp_engine_failure_after_the_head_loads_normally`). The body deadline gives `TIMEOUT_TOTAL` (`rqp_engine_deadline_of_the_body`). Since T-08 (DL-253) the limit is `max_full_bytes`, and the test is `rqp_engine_response_body_over_the_f_limit_loads_normally`.
- The cache write comes only from a decision (FSM-07; tests `rqp_engine_cache_*`).

<Badge type="tip" text="FACT" /> **The protocol is less strict than the engine for an invalid manifest.** Manifest and patch §1.8 and negotiation §6.3 item 3 say: on `MANIFEST_INVALID` the client "shows the document as a normal page" and stores no snapshot. The engine gives `LoadUrl` (a second request). DL-252 (security review F-2, H-80) keeps the engine rule, and the protocol text changes to "the web view loads the URL normally"; the text change is not made at the date of this record. <Badge type="tip" text="FACT" /> Since WP-09 S1 T-08 (DL-252) the protocol text says that the web view loads the URL normally: the two agree.

<Badge type="tip" text="FACT" /> **A shown or stored RQP document has no response fields (security review F-1).** The facade maps `Show` to `LoadDocument` with `fields: Vec::new()` (`crates/rivqen-core/src/session/rqp.rs`, the `RqpEffect::Show` arm; `crates/rivqen-core/src/action.rs`, `Document::fields`: "empty for RQP"; [data model](/engineering/core/data-model) §5.1). The cache write passes `&[]` as `page_fields` to `record::commit` (`crates/rivqen-session/src/rqp/engine/write.rs`), so a stored snapshot has no fields either. A normal load gives the web view the fields of the response, for example `Content-Security-Policy`. This breaks INV-03 ("Acceleration never disables … CSP") and rule 3 of the Accepted [ADR-003](/engineering/architecture/adr/ADR-003-ios-navigation) (the SDK gives the CSP field of the fetched or stored response to `loadSimulatedRequest` unchanged). It is the same for a buffered and a streamed F. The fix is a separate decision of the human (F-1, pending); options (b) to (d) depend on it. <Badge type="tip" text="FACT" /> **Fixed in WP-09 S1 T-08 (H-169):** F, P and S now carry the filtered page fields (`rivqen_session::rqp::fields`, CL-21 without `Content-Type`), and the cache entry stores the same lines. The text above records the state that the review found.

### Evidence: legacy streaming

<Badge type="tip" text="FACT" /> The legacy session streams in both presentations, not only in Quick. CL-20 item 4: the first intercept "gets the current document: complete when its body has ended, else a stream that ends with the body". Standard answers every document through the intercept. Quick gives `load_data` only for a complete document at `client_ready`, else `load_url`, and the intercept then gets the stream ([legacy client](/engineering/protocol/legacy-client) §9.4; FSM §5.5 `Presentation`). Tests: `legacy_engine_delivery_quick_streams_a_document_that_is_not_complete`, `legacy_engine_delivery_stream_gets_each_chunk_as_it_arrives`.

<Badge type="tip" text="FACT" /> Legacy checks while it streams (FSM §5.3 "Body tests"; CL-16, CL-25, CL-32, CL-33):

- Head: the legacy response test (CL-14) and the charset (CL-16).
- Progressive: valid UTF-8 (only the valid prefix is streamed; an incomplete tail is never sent) and a body that is not empty (an intercept waits for the first byte). Test: `legacy_engine_classify_failed_body_streams_only_the_valid_prefix`.
- Whole body: the SHA-1 of the page against the etag and the template tag (CL-25). A failure gives no commit, and "the page is still shown" (CL-25).
- A body error after the stream started ends the stream incomplete, then `load_url` (CL-33). Test: `legacy_engine_outcome_cut_stream_ends_incomplete_then_load_url`.
- A streamed body has no deadline (FSM §5.1, `deadline_of`). DL-254 (security review F-3) adds a progress deadline: no new byte within `timeoutFirstByte` ends the stream with the CL-33 load; WP-09 S2 turns it on. Since WP-09 S1 T-08 the progress deadline is built (`Deadlines::progress_ms`); the old text "no deadline" was not exact: the total deadline applied.

<Badge type="info" text="DESIGN" /> So the legacy protocol already shows bytes whose integrity check comes later. INV-01 keeps this behavior while the legacy module exists. This record does not change it.

### Evidence: a failed stream in the web view (Android)

<Badge type="tip" text="FACT" /> CAP-A-08 ([Android SDK](/engineering/platforms/android) §5; [Android matrix](/engineering/platforms/android-matrix) row 8; WebView 145 on API 37 and WebView 91 on API 29, 3 runs each):

| Error comes | What the web view does |
|---|---|
| Before the commit | Error page (`net::ERR_FAILED`); the bytes are not shown |
| After the commit | `onReceivedError`, but the partial page stays (`readyState` loading); no error page |

<Badge type="tip" text="FACT" /> In the partial-page set ([WP-04 S3](/engineering/plan/sprints/WP-04-S3), T-02), the delivered part ran before the cut: on API 37 the chunk script probed `chunk` 0, and on both APIs the beacon of chunk 0 reached the host. On WebView 91 the page had only the first full 64 KiB read block. In both cases the session must detect the error and load the URL again (CL-33). ADR-009 records this result ("Evidence: a stream that ends with an error", rule 5): its error page holds only before the commit. The byte count at which the web view commits a document: NOT FOUND (a cut after 100 000 of 200 000 bytes still came before the commit in one exploration run on API 37, not stored).

<Badge type="tip" text="FACT" /> The web view fills each read block before it passes bytes on (CAP-A-01; ADR-009 "Evidence: the WebView reads in blocks"): 2048 bytes on WebView 145, 64 KiB on WebView 91. A partial block waits for more bytes or the end of the stream.

### Evidence: iOS

<Badge type="tip" text="FACT" /> iOS has no public API that streams an `https` main document (CAP-I-07). [ADR-003](/engineering/architecture/adr/ADR-003-ios-navigation) (Accepted, H-136): public pages and offline snapshots use `loadSimulatedRequest`, which takes one `Data` for the whole body; authenticated pages (IOS-P2) show the cached snapshot first through `loadSimulatedRequest`, then use a real navigation, where WebKit loads the page itself; only the own scheme streams, and never for a page of a site. So no option of this record gives a progressive RQP page on iOS. Only Android can gain.

<Badge type="tip" text="FACT" /> The core gives no response fields for the RQP documents that iOS loads with `loadSimulatedRequest`: a fetched F of a public page, an offline snapshot, and the cached snapshot of the first IOS-P2 step (F-1, "What the RQP engine shows today"). So an adapter that follows ADR-003 rule 3 has no `Content-Security-Policy` field to give. This does not depend on a stream. Fixed by T-08 (H-169).

### Evidence: the web SDK of the page

<Badge type="info" text="DESIGN" /> The bridge contract ([JS bridge](/engineering/platforms/js-bridge) §3): the page sends `rivqen.hello`; native answers `rivqen.session` with `navigation_id`, `page_revision` and `mode`. The web SDK is not built (WP-12). With a stream, page scripts run before `decide` ends (CAP-A-08 partial set), so `rivqen.hello` can come before native has a checked page revision. What the web SDK does without an answer: NOT FOUND.

### Evidence: cookies

<Badge type="tip" text="FACT" /> The RQP engine has no cookie effect (`RqpEffect` in `crates/rivqen-session/src/rqp/engine.rs`). The adapter copies the cookies of a native fetch into the web view store (iOS: ADR-003 rule 2, with a wait for the completion before the load; Android: `RivqenCookieSync`, [Android SDK](/engineering/platforms/android) §2). The `Set-Cookie` lines are head facts. A core rule for the order of the Android cookie copy and the first document byte: NOT FOUND.

### Not measured

| Item | State |
|---|---|
| Gain of a streamed F (first paint) over a buffered F | NOT FOUND |
| Offset of the manifest end in real pages | NOT FOUND |
| Byte count at which the web view commits | NOT FOUND |
| Rate of `MANIFEST_INVALID` from a server SDK in the field | NOT FOUND |
| Web SDK behavior before `rivqen.session` | NOT FOUND (WP-12) |

## Response classes

<Badge type="tip" text="FACT" /> What the session knows at the head, and which check needs the whole body (sources: the sections above; FSM §5.3, §6.3).

| Class | Known at the head | Needs the whole body |
|---|---|---|
| Legacy Quick | CL-14, CL-16 charset | UTF-8 (progressive); CL-25 SHA-1 (commit only); CL-29 (data update) |
| Legacy Standard | The same | The same |
| RQP F, first visit | H1 to H5; H6 with 3 bytes | B1, B2, B3 |
| RQP F, request with S | The same | The same |
| RQP F, redirect | H5 fails | — (never shown) |
| RQP P (delta) | Media type, H-58 key, offer | `validate`; P exists only after it |
| RQP S after `304` | §6.3 item 1, all four sub-items | None (no body) |
| Normal page | Not RQP (H1, H3 or H4) | None |
| Fallback load | As F (no S, no nonce) | As F |

<Badge type="tip" text="FACT" /> What the web view shows today, and <Badge type="info" text="DESIGN" /> what a stream would show before the last check:

| Class | Shows today | A stream shows before the check |
|---|---|---|
| Legacy Quick | Complete page by `load_data`, or a stream | Unchanged (CL-20) |
| Legacy Standard | A stream through the intercept | Unchanged (CL-20) |
| RQP F, first visit | Nothing until `decide`; then F or a normal load | F bytes before B1 to B3 |
| RQP F, request with S | The same | The same |
| RQP F, redirect | A normal load (M-1) | Nothing, if H5 runs first |
| RQP P (delta) | P after all checks | Nothing: P is built after the checks |
| RQP S after `304` | S after the head checks | S is complete at the head; no gain |
| Normal page | A normal load (`LoadUrl`) | Nothing: the web view loads itself |
| Fallback load | As F | As F |

<Badge type="info" text="DESIGN" /> So the question is only about RQP F (three rows and the fallback load). P cannot stream before its checks, S has nothing to stream, and legacy keeps its protocol.

## What a streamed F can do that the fallback cannot

<Badge type="info" text="DESIGN" /> The fallback is a normal load: the web view loads the URL itself (`LoadUrl`, FSM-06). The table compares a stream of F before B1 to B3 with that load. It assumes that H1 to H6 ran before the first byte (option (b)).

| Item | Normal load | Streamed F, late check fails |
|---|---|---|
| Cache write | None | None, if the write stays after `decide` |
| Base URL, origin | The real final URL | The session URL = the final URL (H5) |
| Encoding | Byte order mark, else `Content-Type` | UTF-8 only with rule b1 (note 6) |
| Response fields (CSP) | All fields | None today (F-1) |
| Cookies | The web view stores them | The adapter copies them at the head |
| Page scripts | Run once | Run, then run again after the reload |
| Server | One GET | Two GETs |
| Client state | Of one page | Of the partial page too |
| History | One entry | One entry only if the reload replaces it |
| What the user sees | The page | Partial page or error page, then the page |
| Web SDK state | Its own `hello` | A `hello` before `decide`; see rule b6 |
| Other account (B5) | Loads in the new partition | Old bytes stay until the reload (note 7) |

Notes:

1. <Badge type="tip" text="FACT" /> **Same bytes.** A server that follows RQP sends the same F for every request, also without RQP fields (H-51, RQP-20). So for a conforming server, a normal load shows the same bytes as the stream. The late checks B1 to B3 protect the snapshot and the base of the next patch (§1.8 "Item 5 has two reasons"), not the display: the protocol shows an F with an invalid manifest as a normal page (§1.8; DL-252 changes the text to a normal load by the web view).
2. <Badge type="info" text="DESIGN" /> **Malicious or compromised upstream** ([threat model](/engineering/security/threat-model) §2). It controls F. It can send the same bytes to a normal load. It can also make a page that passes every check. A stream gives it no new display power. It does not reach the cache, because the write stays after `decide` (FSM-07).
3. <Badge type="info" text="DESIGN" /> **Tampering intermediary** (a CDN that gives F of another path, T-05). H3 and H5 pass (the URL is the request URL). M2 (`origin`, `path`) or B2 fails late. A normal load through the same intermediary gets the same wrong bytes. The cache stays clean in every option.
4. <Badge type="info" text="DESIGN" /> **Network attacker** (no TLS break). It can cut the body or slow it (T-07). A cut gives the CAP-A-08 behavior; a normal load also keeps a partial page after its own cut (CAP-A-08 partial set: the fallback load "also commits and then keeps a partial page"). A stream must keep the body deadline E2. The legacy stream has none today; DL-254 adds a progress deadline.
5. <Badge type="info" text="DESIGN" /> **Redirect target, open redirect** (T-17). Only H3 and H5 stop it. If a byte went before H5, a page of another URL would run under the session URL as its base URL (origin spoofing, INV-10). This is why every option streams only after H1 to H6.
6. <Badge type="info" text="DESIGN" /> **Encoding** (T-16). Without H6 before the first byte, the adapter would give a page with another charset to the web view as UTF-8 (H-66). H6 is not enough: with a UTF-8 charset it lets a body that starts with `FE FF` or `FF FE` through, and the web view then decodes UTF-16 (Context, note 2). The buffered path stops such a body with B2, which comes too late for a stream. So option (b) needs rule b1: only a valid UTF-8 prefix reaches the web view, and a UTF-16 byte order mark gives `LoadUrl` before the first byte, as the legacy session does (CL-16; only the valid prefix is streamed).
7. <Badge type="info" text="DESIGN" /> **Second user** (B5, INV-15). Today a partition change before the body end shows nothing (`Session::stop`). With a stream, bytes of the old account can be on screen when the change comes. After the commit the partial page stays until the reload (CAP-A-08). INV-15 says: data of one account never appears in a session of another account, "not even for one frame". So after the commit, option (b) breaks INV-15 by design, unless rule b5 clears the view before the reload. Without the clear, option (b) needs a security exception from the human. A normal load that the app started before the change is not a Rivqen acceleration, so it is no argument for this window. <Badge type="warning" text="RESEARCH" /> How long the window is, and how fast a clear reaches the screen: NOT FOUND.
8. <Badge type="info" text="DESIGN" /> **Effects of the partial page.** A late failure after the commit gives a partial page, then `LoadUrl`. Today a late failure gives only the normal load. The costs:
   - **Scripts run twice.** The scripts of the partial page already ran; the reload runs them again. Side effects of the first run (an analytics beacon, a `fetch` on load) stay.
   - **Second GET.** The server gets the request of the page twice (the session fetch, then the load of the web view). A buffered late failure has the same cost today, and DL-252 names it for `MANIFEST_INVALID`; with a stream, the second GET comes after a page that already ran.
   - **Lasting client state.** State that the partial page made stays after the reload: a service worker registration, storage, `document.cookie`.
   - **History.** The partial page has a history entry, and can have a back-forward cache entry. The reload must replace that entry, not add one. <Badge type="warning" text="RESEARCH" /> A public Android API that reloads in place of the entry of a partial page: NOT FOUND.

   This is a correctness cost for the site, not an attacker gain.
9. <Badge type="tip" text="FACT" /> **Response fields (F-1).** A shown RQP F has no response fields today (`LoadDocument`, empty `fields`), so it has no `Content-Security-Policy` field; a normal load has it. This breaks INV-03 (acceleration never disables CSP) and rule 3 of the Accepted ADR-003. It applies to a buffered F too, so a stream does not make it worse and does not fix it. Options (b) to (d) depend on the fix of F-1: a stream must not widen a path that breaks an invariant. Fixed by T-08 (H-169): the shown and stored RQP documents carry the filtered page fields.

## Options

<Badge type="info" text="DESIGN" />

| Option | Bytes before `decide` | Main cost |
|---|---|---|
| (a) Legacy only | None for RQP | No progressive RQP page |
| (b) F after head checks | F after H1 to H6 | Late failure: partial page, scripts twice; F-1 fix first |
| (c) F after the manifest | F after H1 to H6, M1, M2 | (b) plus a wait for the manifest end |
| (d) (b) per origin | As (b), only where the app turns it on | A new setting (API) |

### Option (a): stream only legacy; RQP stays buffered

The legacy session streams as CL-20 says. The RQP session keeps the buffer and gives `Show` after `decide`. The byte channel of ADR-009 still carries the complete F, P or S to the web view.

- Pros: no new failure path; the tests and the 151 RQP fixture runs stay as they are; no new rule for the web SDK; INV-15 window as today.
- Cons: on Android, the web view parses an RQP F only after the whole body. On WebView 91 a page below 64 KiB is not progressive anyway (ADR-009 consequence 1). iOS has no difference (ADR-003).
- Cost: none in WP-09 code. A later change to (b) needs a new decision.

### Option (b): stream F after the head checks

The stream starts after H1 to H6. The rules:

1. **b1, head first, UTF-8 only.** No byte before H1 to H6 pass on the head and, for H6, the first 3 bytes. A head that fails gives `LoadUrl`, as today. A body that starts with `FE FF` or `FF FE` gives `LoadUrl` and no byte, also when the charset is a UTF-8 label (note 6). The stream gives only the valid UTF-8 prefix of the body: an incomplete sequence at the end waits for the next bytes, and an invalid sequence is a late failure (b3). This is the legacy rule (CL-16; test `legacy_engine_classify_failed_body_streams_only_the_valid_prefix`). The prefix rule alone already stops both marks (`FE` and `FF` never occur in UTF-8); the explicit check names the reason.
2. **b2, end after `decide`.** The stream ends (`END`) only after `decide` gives `Stored` with `next: show`. The last partial block waits for the end (CAP-A-01), so this costs only the time of `decide`.
3. **b3, a late failure is an error.** B1 to B3, `MANIFEST_INVALID`, a transport failure, E2, or a body over the F limit: the stream fails (never `END`; ADR-009 rule 5), then `LoadUrl`, also after the commit (CAP-A-08). For `MANIFEST_INVALID` this is the rule of DL-252. The reload replaces the history entry of the partial page (note 8).
4. **b4, cache after the checks.** The write comes only from the decision, as today (FSM-07; ADR-009 verification 2).
5. **b5, partition change.** It fails the stream at once and gives `LoadUrl`, also when bytes were shown. Before the reload, the adapter clears the view, so that no byte of the old account stays on screen while the new load runs (INV-15, note 7). Today `Session::stop` gives `LoadUrl` only when nothing was shown; that rule changes for a streamed F. Without the clear, option (b) needs a security exception from the human.
6. **b6, bridge after `decide`.** Native answers `rivqen.hello` with `rivqen.session` only after `decide` passed. A page that the session replaces gets no answer. The web SDK never trusts the manifest element in the DOM: it takes `navigation_id`, `page_revision` and `mode` only from `rivqen.session`. Reason: before `decide`, the manifest in the DOM passed no check (M2, B1), and a page script can change it.
7. **b7, bounds (amends ADR-009 rule 6 for RQP).** The session keeps the whole body for `decide` (up to the F limit, DL-253), so it does not stop the network read when the reader is slow: `decide` needs every byte. So the bytes that the web view did not read yet can be up to the F limit, not `prefixBufferBytes + maxChunkBytes`. For a streamed F, this rule replaces the backpressure of ADR-009 rule 6, and ADR-009 verification 3 applies to legacy only; the bound of a streamed F is the F limit plus the stream buffers ("Cost" below). E2 then measures the network, not the reader. A bound for a reader that stops reading after the body ended: not decided (DL-254 is for the legacy body).
8. **b8, deadline.** The body deadline E2 stays for a streamed F (the legacy stream gets the progress deadline of DL-254).
9. **b9, cookies.** The adapter copies the cookies of the head before the first byte reaches the web view.

- Pros: the web view on Android can parse F before the body ends. The display has the same base URL as the normal load (H5) and is UTF-8 (H6 and b1).
- Cons: a late failure gives a partial or an error page, then a reload: the page scripts run twice, the server gets a second GET, and the state of the partial page stays (note 8). After the commit, INV-15 holds only with the clear of b5. The fix of F-1 must come first. More states and tests in the RQP engine (a `Streaming` state that today is "Not in S4").
- Cost: memory per session up to the F limit plus 576 KiB with the default limits (`prefixBufferBytes` 512 KiB, `maxChunkBytes` 64 KiB). One more copy per byte inside Rust (body and stream), unless the stream reads from the body buffer; ADR-002 counts only copies across the boundary. Code in the RQP engine, the facade (`StreamToken`) and the Android adapter. No gain on iOS.

**`MANIFEST_INVALID` in (b).** Rule b3 fails the stream and reloads, as the engine does today with `LoadUrl` (DL-252). The first draft also had a sub-choice "(b-ii)": end the stream normally and keep the page. The security review removed it: that page would stay without response fields (F-1), and DL-252 keeps `LoadUrl`. A page that stays without a reload needs the fix of F-1 and a new decision that replaces DL-252.

### Option (c): stream F only after the manifest element passed

As (b), but the first byte waits for M1 and M2. If the manifest end is not inside the first `prefixBufferBytes`, the session does not stream and works as in (a) for that response.

- Pros: an F that is not RQP at the manifest level (no manifest, a wrong position, a wrong `origin` or `path`) never streams. This finds the tampering intermediary of note 3 before the display when it gives F of another path.
- Cons: B1, B2 and B3 still come late, so rules b2 to b9 still apply. The display gets no other protection: M1 and M2 change only the snapshot, and the protocol shows such an F as a normal page. The locator takes the whole F (`locate_manifest` checks the size of `full` first), so (c) needs a prefix form of it.
- Cost: (b) plus a wait for the bytes to the manifest end (normally the bytes before the head start tag plus at most 4 876 bytes for a compact manifest; NOT FOUND for real pages) and a new locator path with its own tests and fuzz target.

### Option (d): option (b) or (c) per origin

The app turns the stream on per origin; the default is off, which is (a).

- Pros: a site that knows its page scripts are safe to run twice can take the gain.
- Cons: a new configuration item. This is an API decision for the human.

## Recommendation

<Badge type="info" text="DESIGN" /> **Option (a) for WP-09.** Keep RQP buffered and stream legacy as CL-20 says. Keep the byte channel of ADR-009 able to carry a streamed F later, so that a change to (b) needs no ABI change (Q-A).

Why:

1. INV-08: "No optimization is accepted without a correctness test and a measurement." The gain of a streamed F is NOT FOUND, and only Android can have it (ADR-003). On WebView 91 a page below 64 KiB gets no gain (CAP-A-01).
2. Option (b) gives an attacker no new display power when b1 to b9 hold (notes 1 to 6). But it adds failure paths that today do not exist: a partial page that stays after the commit, page scripts that run twice, a second GET, state of the partial page that stays, and a break of INV-15 after the commit unless b5 clears the view (notes 7 and 8, CAP-A-08). Each needs a rule in a component that is not built yet (the web SDK, rule b6; the Android adapter, rules b5 and b9).
3. Options (b) to (d) depend on the fix of F-1 (note 9). The human decided the fix on 2026-11-30 (H-169): the RQP session keeps the filtered response fields; WP-09 S1 task T-08 builds it.
4. Option (c) costs more than (b) and protects the display no better.

The security review of the draft (2026-11-30) keeps option (a) as the recommendation.

Cost of the recommendation: no progressive RQP page in WP-09. A later move to (b) needs a measurement (for example a first-paint benchmark of F on WebView 145 with 2048-byte blocks, WP-19) and a decision of the human.

## Decision

<Badge type="info" text="DESIGN" /> **Accepted (H-170, human, 2026-12-01): option (a).** Only legacy streams the intercept answer before the end of its checks (CL-20). The RQP full document F stays buffered until `decide` ends, until a measurement shows a gain in the first paint. The byte channel can carry a streamed F later without an ABI change. The security review of the draft (2026-11-30) agreed. Options (b) to (d) stay recorded with their rules for a later decision.

## Consequences

<Badge type="info" text="DESIGN" />

| Option | Then |
|---|---|
| (a) | S2 streams only legacy; FSM §6.1 keeps `Streaming` unused for RQP |
| (b) | S2 adds `Streaming` to the RQP engine (b1 to b9); FSM §6.3 changes |
| (c) | As (b), plus a prefix locator and its fuzz target |
| (d) | As (b) or (c), plus a configuration item (API, Q-A) |

For (a), [Streaming](/engineering/core/streaming) states the RQP rule. For (b), (c) and (d): the fix of F-1 comes first; the stop rule of a streamed F changes (rule b5); ADR-009 rule 6 and verification 3 change for RQP (rule b7); WP-12 gets rule b6; WP-10 gets the clear of rule b5 and rule b9.

<Badge type="info" text="DESIGN" /> In every option: the cache write stays after `decide` (FSM-07); H1 to H6 come before the first byte of an RQP document; legacy keeps CL-20 and CL-33 (INV-01); iOS does not stream an `https` page (ADR-003).

### Not decided by this record

- The ABI of the byte channel: the status codes, the "no bytes yet" code, the sequence number (Q-A; ADR-009 items 3 and 7).
- The fix of F-1: a shown or stored RQP document has no response fields (note 9). This is not an open question: today it breaks INV-03 and rule 3 of the Accepted ADR-003, with or without a stream. The human decided the fix on 2026-11-30 (H-169, task T-08 of WP-09 S1); options (b) to (d) depend on it. T-08 built the fix (H-169).
- Legacy behavior (INV-01) and the iOS load paths (ADR-003).

Decided elsewhere (security review, 2026-11-30):

- DL-252: the engine keeps `LoadUrl` for `MANIFEST_INVALID`; the protocol text follows.
- DL-253: the body limit of the RQP engine becomes the F limit of H-158.
- DL-254: a progress deadline for the streamed legacy body.

## Verification

<Badge type="danger" text="GATE" /> For option (a), WP-09 S2 proves:

1. No `rivqen-stream` write for an RQP session before `Show` (a test of the RQP engine and the facade).
2. The RQP tests of FSM §6.4 and the 151 fixture runs pass unchanged.

<Badge type="danger" text="GATE" /> For option (b) or (c), WP-09 S2 proves, with tests of the RQP engine and the facade (names are proposals):

1. No stream byte before H1 to H6 pass; a head that fails H3, H5 or H6 gives `LoadUrl` and no byte (`rqp_engine_stream_no_byte_before_the_head_checks`).
2. A body that starts with `FE FF` or `FF FE` under a UTF-8 charset gives `LoadUrl` and no byte; the stream never gives a byte after the valid UTF-8 prefix (`rqp_engine_stream_utf8_*`).
3. Each late failure (B1, B2, B3, `MANIFEST_INVALID`, transport, E2, the F limit) ends the stream with an error, never `END`, gives no `Cache` effect and gives `LoadUrl` (`rqp_engine_stream_late_failure_*`).
4. `END` comes only after `Show` of the decision (`rqp_engine_stream_end_after_decide`).
5. A partition change while bytes stream fails the stream and gives `LoadUrl` (`rqp_engine_stream_partition_change_*`).
6. A property test: for any split of the body, the stream bytes equal the body, and a stream that ends without an error has a decision `Stored` (`rqp_engine_stream_prop_*`).
7. A memory test: with a reader that does not read, the session keeps at most the F limit plus the stream buffers ("Cost" of option (b)), and E2 still ends the body (rule b7).
8. WP-10, on the device matrix: a late failure after the commit ends in a normal load that replaces the history entry of the partial page (CAP-A-08); a partition change clears the view before the reload; first paint of F against a buffered F, measured.

## Security review

<Badge type="tip" text="FACT" /> The security reviewer read the draft on 2026-11-30 ([WP-09 S1](/engineering/plan/sprints/WP-09-S1), log). Verdict: option (a) stays the recommendation.

| ID | Finding | Went to |
|---|---|---|
| F-1 | High: a shown or stored RQP document has no response fields, so no CSP (INV-03, ADR-003 rule 3) | The human: H-169 (2026-11-30), the full fix in WP-09 S1 T-08; note 9 |
| F-2 | `MANIFEST_INVALID`: the engine gives `LoadUrl`, the protocol says "show" | DL-252 |
| F-3 | A streamed legacy body has no deadline | DL-254 |
| F-4 | The RQP body limit is below the F limit of H-158 | DL-253 |

<Badge type="info" text="DESIGN" /> The review also gave eight corrections of the draft. This revision applies them:

1. H6 accepts a UTF-16 byte order mark under a UTF-8 charset: Context note 2, note 6, rule b1.
2. Rule b7 amends ADR-009 rule 6 for RQP; E2 measures the network.
3. INV-15 after the commit: note 7, rule b5 (clear the view, or a security exception).
4. iOS: the IOS-P2 snapshot through `loadSimulatedRequest` has no CSP either ("Evidence: iOS").
5. Note 8: the second GET, the state of the partial page, the history entry.
6. Rule b6: the web SDK never trusts the manifest element in the DOM.
7. Sub-choice (b-ii) removed (F-1, DL-252).
8. Note 9 and "Not decided": F-1 breaks INV-03 and ADR-003 rule 3.

## Related

- [Session state machine](/engineering/core/session-fsm), [Streaming](/engineering/core/streaming), [Core API](/engineering/core/api), [Data model](/engineering/core/data-model), [Resource limits](/engineering/core/resource-limits)
- [Negotiation](/engineering/protocol/negotiation), [Manifest and patch](/engineering/protocol/manifest-patch), [Legacy client](/engineering/protocol/legacy-client)
- [Android SDK](/engineering/platforms/android), [Android matrix](/engineering/platforms/android-matrix), [iOS SDK](/engineering/platforms/ios), [JS bridge](/engineering/platforms/js-bridge)
- [Threat model](/engineering/security/threat-model), [Invariants](/engineering/architecture/invariants)
- [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology), [ADR-003](/engineering/architecture/adr/ADR-003-ios-navigation), [ADR-009](/engineering/architecture/adr/ADR-009-streaming-abi), [ADR register](/engineering/architecture/adr/)
- [WP-09 S1](/engineering/plan/sprints/WP-09-S1) (Q-A, Q-B), [Decision log](/engineering/plan/decision-log) (DL-234, DL-236, DL-238, DL-252, DL-253, DL-254)
