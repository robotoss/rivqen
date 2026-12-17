# Data model

This page defines the main data structures of the Rust core. Adapters, fixtures and tests use the same names.

**Status:** <Badge type="info" text="DESIGN" /> Field names can change in WP-05. The meaning of each field is the contract.

[[toc]]

## 1. Identifiers

| Type | Format | Meaning | Rules |
|---|---|---|---|
| `SessionId` | 128-bit random, opaque | One navigation session | Never reused. Not derived from the URL. |
| `Generation` | `u64`, monotonic per session | Version of the session state | Only reload increments it (WP-09 S2, FSM-01: `cancel` and an account change end the session). Events with an old generation are ignored. |
| `RequestId` | `u64`, monotonic per engine | One HTTP request or channel message | Correlates actions and events. Never reused in one engine. |
| `NavigationId` | opaque string | One navigation as seen by the page | Sent to the web SDK in bridge messages. |
| `PartitionId` | 256-bit keyed hash | Account / tenant / environment scope | Computed by the adapter from non-secret IDs and a device key. Never a token. |
| `CacheKey` | 256-bit hash | One cache entry | See [Cache identity](/engineering/cache/identity). |
| `Revision` | string, ≤ 128 bytes | Version of a page or template | legacy: opaque, derived from `etag` / `template-tag`. RQP: content-derived `t1.…` / `r1.…`, 46 ASCII characters ([manifest and patch §1.3](/engineering/protocol/manifest-patch#_1-3-hashes-and-revisions)); compared byte for byte. |
| `V1SessionKey` | string | Upstream-compatible session/cache id derived from the URL | Only in legacy mode. See [legacy client behavior](/engineering/protocol/legacy-client). |

<Badge type="tip" text="FACT" /> The core API names a session by `SessionHandle` (`rivqen-core`): a `u64` engine id and a `u32` generation. A new handle has the generation 0; only `Engine::reload` gives the next one, with the same id (WP-09 S2, H-177; [core API §2](/engineering/core/api#_2-the-event-loop-contract) rule 4). An event, a `cancel` or a `reload` with another generation than the current one gives no action. The `SessionId` of `rivqen-session` is a `u64` engine id. It is not the 128-bit id of the first row.

### 1.1 Implemented names (`rivqen-model`)

<Badge type="tip" text="FACT" /> These types exist in `crates/rivqen-model` with unit and property tests. A constructor that refuses its input returns `ValueError { kind, reason }` (static texts, never the input).

| Type | Module | Constructor | `Debug` |
|---|---|---|---|
| `SessionId` | `ids` | `from_bytes([u8; 16])` (the core has no random source; the adapter draws the bytes) | `SessionId(` first 8 hex characters `)` |
| `Generation`, `RequestId` | `ids` | `new(u64)`, `FIRST`, `next() -> Option<Self>` (checked) | number |
| `PartitionId` | `ids` | `from_bytes([u8; 32])` | `PartitionId(` first 8 hex characters `)` |
| `CacheKey` | `ids` | `from_bytes([u8; 32])` (`rivqen-cache` computes the hash, DL-184; WP-07) | `CacheKey(` first 8 hex characters `)` |
| `UnixTime` | `time` | `UnixTime(u64)`: wall-clock seconds, an input of the cache policy (DL-183; WP-07); `since`, `plus` | number |
| `Revision` | `ids` | `new(&str) -> Result` | text (not secret) |
| `Secret<T>` | `safe` | `new(T)`, `expose()`, `into_inner()`; no `Display` | `Secret(<redacted>)` |
| `SafeUrl` | `safe` | `new(Scheme, host, port, path)`, `with_query(Secret<String>)` | `Display` and `Debug`: origin and path only |
| `PageBytes` | `safe` | `new(Vec<u8>)` | `PageBytes(len=N)` (no hash: the crate has no dependency) |
| `ResourceLimits` | `limits` | `Default`: the initial values of [resource limits §1](/engineering/core/resource-limits#_1-limits-table). `memoryL1Bytes` and `diskL2Bytes` use the lowest device class (8 MiB, 64 MiB). `Limit`, `LimitRange` and `get(limit)` give the safe ranges of §1.1 (DL-155); the limits fixed by `rqp/1` (`Rq-Have`, `Rq-Capabilities`, `Rq-Nonce`) are constants of `rivqen-proto`, not fields | fields |

<Badge type="tip" text="FACT" /> The facade of `rivqen-core` gives each `SendHttpRequest` a `RequestId` from one checked counter of the engine (starts at `FIRST`, then `next()`): two sessions never get the same id, and an id is never given twice. Each handle maps its ids to the requests of its session; an HTTP event with an id that its handle did not give gives no action. When the counter runs out, the session gets a normal load and closes (DL-238 M-2; tests `core_session_handle_request_ids_*`).

DESIGN: a `Revision` is 1 to 128 bytes of visible ASCII (0x21 to 0x7E: no space, no control byte). The RQP forms (`t1.…`, `r1.…`) and the legacy lowercase hex values fit. `SafeUrl` host is `[A-Za-z0-9.-]` (lowercased); the path starts with `/` and has no control byte, space, `?` or `#`; the query is kept as a `Secret`. `NavigationId` and `V1SessionKey` are not in the code.

## 2. Request context

<Badge type="tip" text="FACT" /> The input of `Engine::open` is `OpenRequest` (`crates/rivqen-core/src/session.rs`). Its fields and defaults are in [core API §1.1](/engineering/core/api#_1-1-configuration-and-open-request). The adapter builds it. The core never reads platform state directly.

| Field of `OpenRequest` | Type | Notes |
|---|---|---|
| `url` | `String` | The URL as the web view gives it. The engine parses it with `rivqen-url`. |
| `partition` | `PartitionId` | Required. There is no default partition for authenticated pages. |
| `anonymous` | `bool` | The account is the anonymous account (legacy CL-05). |
| `network_valid` | `bool` | The platform reports a network (legacy CL-10). |
| `platform_fields` | `Vec<FieldLine>` | The request field lines that the platform adds (the `Vary` values, H-160). |
| `vary_key` | `Secret<[u8; 32]>` | The key of the `Vary` digests (H-147). |
| `nonce` | `Option<[u8; 16]>` | A nonce from the platform CSPRNG for the first network attempt (DL-063). |

<Badge type="tip" text="FACT" /> The protocol settings (allow lists, build, legacy options) are `ProtocolConfig` in `EngineConfig::protocols` (`crates/rivqen-core/src/config.rs`). They belong to the engine, not to one session. The time is a `Now` value in each call of the engine (H-162). The core has no stored clock.

<Badge type="info" text="DESIGN" /> The old design had more parts: a request method, `SessionPolicy`, `TrustPolicy`, `PlatformCapabilities` and a `clock` handle. They are not in WP-08. No part of the plan names where they go: NOT FOUND.

## 3. Cache objects

```mermaid
flowchart TD
  Entry[CacheEntry] --> Meta[EntryMeta]
  Entry --> Snap[Snapshot]
  Snap --> Tpl[TemplateBody]
  Snap --> Data[DataBlocks]
  Snap --> Html[RenderedHtml optional]
  Meta --> Val[Validators]
  Meta --> Pol[Freshness policy]
```

| Type | Fields (main) | Notes |
|---|---|---|
| `CacheEntry` | `key`, `meta`, `snapshot_ref` | One logical page in one partition. |
| `EntryMeta` | `created_at`, `last_validated_at`, `expires_at`, `validators`, `policy`, `size`, `schema_version` | Stored in the metadata database. |
| `Validators` | `etag`, `template_tag`, `last_modified`, `rqp_page_revision`, `rqp_template_revision` | legacy and RQP fields are separate. `rqp_page_revision` comes from the manifest, not from the `ETag` header. `rqp_template_revision` is the value that the client computes (H-103). |
| `Snapshot` | `template`, `data`, `rendered_html?`, `integrity` | Immutable once committed. |
| `TemplateBody` | bytes + `template_revision` | Template with placeholders. |
| `DataBlocks` | ordered map `block_id → BlockValue` | Order is significant for re-rendering. |
| `BlockValue` | `Html(bytes)` or `Json(value)` | legacy supports `Html` only. |
| `CacheTransaction` | list of writes + new meta + old snapshot ref | Applied atomically by the adapter's storage driver. |

## 4. Protocol objects

### 4.1 legacy protocol

| Type | Fields | Notes |
|---|---|---|
| `V1Request` | `accept_diff`, `if_none_match`, `template_tag`, `sdk_marker?`, cookies (by adapter) | Headers exactly as specified in [legacy wire contract](/engineering/protocol/legacy-wire). |
| `V1ResponseHead` | `status`, `etag?`, `template_tag?`, `template_change?`, `cache_offline?`, `content_type`, `csp?` | Parsed, not trusted. |
| `V1DataResponse` | `data: map<key, html>`, `template_tag`, `html_sha1?`, `diff?` | Body of a data-only response. |

### 4.2 Rivqen protocol

| Type | Fields | Notes |
|---|---|---|
| `Capabilities` | set of tokens | Sent by the client in `Rq-Capabilities` as one Inner List of Tokens (H-53); `rqp/1` defines `block-patch`. The server does not announce capabilities ([negotiation §3.3](/engineering/protocol/negotiation#_3-3-rq-capabilities)). |
| `PageManifest` | `protocol`, `origin`, `path`, `page_revision`; optional `policy`, `limits` | No block list and no template revision (H-103): the client computes them. See [RQP manifest and patch](/engineering/protocol/manifest-patch). |
| `RqHave` | template revision (member `t`), `digest_prefixes` (member `b`; 8 bytes per block, document order) | Request field `Rq-Have` (H-44, H-106), at most 4096 bytes. Built from the snapshot, so the value is the same for every request from one snapshot (H-109: no nonce member). |
| `RqNonce` | `nonce` (16 bytes) | Request field `Rq-Nonce` (H-108, H-109): one field line, a Byte Sequence. Sent with every `RqHave`; new random bytes from a CSPRNG for each network attempt (a release build has no test input of N; DL-063); the server ignores a field over 128 bytes, never used again. The client keeps the nonce with the request until the response is handled. Not logged (RQP-17). |
| `BlockDescriptor` | `id`, `format` (`html`/`json`), `sha256` | Computed by the client, not sent in the manifest (H-103). SHA-256 (base64url) over the exact content bytes; no normalization (H-2, H-11). |
| `PatchEnvelope` | `binding`, `operations[]` | No `type`, `protocol`, base, template or page revision (H-104, H-107). `binding` is a SHA-256 value over the canonical final URL, the base page revision, the nonce of the request and the next page revision (H-108); the client computes all four and compares ([manifest and patch §2.2](/engineering/protocol/manifest-patch#_2-2-fields)). The new snapshot has the page revision that the client computed. Validated before apply ([diff engine §3](/engineering/core/diff-engine#_3-rqp-patch-validation)). No `page_id` and no `sequence` over HTTP (H-9). |
| `PatchOp` | `block_id`, `content` | The only operation of `rqp/1`: replace the content of a block (H-47). No `op`, `format` or `sha256` (H-104); the client computes the hash. The client rejects content with script or event handlers ([manifest and patch §4](/engineering/protocol/manifest-patch#_4-content-rules)). |

<Badge type="tip" text="FACT" /> Names in the code (`rivqen-proto`, WP-05): the rows `Capabilities`, `RqHave` and `RqNonce` describe the values of the request fields; they are not types. `fields::request_fields(RequestBasis)` builds the three field lines (`RequestBasis::FirstVisit`, or `RequestBasis::Snapshot` with the snapshot and the nonce), and the nonce type is `types::Nonce`.

**Computed values.** <Badge type="tip" text="FACT" /> The module `rivqen_proto::compute` (`crates/rivqen-proto/src/compute.rs`, WP-05 S1) computes these values. The tests compare them with the known answers of `spec/rqp/examples/kat/`, the 85 `full` manifests and the 24 `delta` bodies of the server fixtures, and the 77 client fixtures with a delta body that steps 3 to 7 decide.

| Function | Computes |
|---|---|
| `policy_line(policy, limits)` | The policy line `PL` of [manifest and patch §1.3](/engineering/protocol/manifest-patch#_1-3-hashes-and-revisions), step 4; no bytes without both members (H-55) |
| `page_revision(template, blocks, policy, limits)` | The page revision `r1.` of §1.3, steps 4 and 5 |
| `snapshot_page_revision(snapshot)` | The page revision from the values of a `SnapshotMeta`, for the check of §1.8, item 5 |
| `next_blocks(snapshot, operations, max_block_bytes)` | The list `L′` of [§2.4](/engineering/protocol/manifest-patch#_2-4-client-verification-and-apply), steps 3 to 5; `OperationError` (`PATCH_INVALID`, `PATCH_TOO_LARGE`) for an unknown block, a second operation for a block, another order, no operation or content over `max_block_bytes` (the only content size check, DL-156) |
| `next_page_revision(snapshot, operations, max_block_bytes)` | The next page revision `R′` of §2.4, step 6, with the policy line of the snapshot |
| `binding(url, base, nonce, next)` | The `d1.` binding of [§2.2](/engineering/protocol/manifest-patch#_2-2-fields) (H-107, H-108); `url` is the canonical final URL as text (`rivqen_url::ParsedUrl::binding_url` gives it; WP-08 S1) |
| `delta::verify_delta(body, max_patch_bytes, snapshot, final_url, nonce, max_block_bytes)` | Checks 4 to 6 and 9 to 11 of [diff engine §3](/engineering/core/diff-engine#_3-rqp-patch-validation) in that order (WP-05 S2): the envelope, `R′`, `L′` and the new block hashes, or the first failure (`PATCH_TOO_LARGE`, `PATCH_INVALID`, `INTEGRITY_ERROR`); no final URL or no nonce is a mismatch (DL-156) |

### 4.3 Parsers and errors in the code

<Badge type="tip" text="FACT" /> Source: `crates/rivqen-proto/src/`. Every error holds a static reason, an offset or an index, never input bytes. A row with no code is an error that no catalog code names: the caller wraps it.

| Item | Kind | What it does | Error code |
|---|---|---|---|
| `manifest::parse_manifest(text)` | function | Size, JSON rules and schema of the manifest text (§1.8, items 1 and 2) | `ManifestError` |
| `manifest::read_manifest(text, origin, path)` | function | `parse_manifest`, then `check_url` | `ManifestError` |
| `manifest::check_url(manifest, origin, path)` | function | `origin` and `path` equal those of the final URL, byte for byte | `ManifestError::UrlMismatch` |
| `manifest::ManifestError` | enum | `TooLarge`, `Json(JsonError)`, `Schema(SchemaViolation)`, `UrlMismatch` | `MANIFEST_INVALID` for every variant |
| `envelope::parse_envelope(body, max_patch_bytes, limits)` | function | Size limit, JSON rules and schema of the patch envelope (checks 4 to 6 of [diff engine §3](/engineering/core/diff-engine#_3-rqp-patch-validation)) | `EnvelopeError` |
| `envelope::envelope_limit(max_patch_bytes, limits)` | function | The size limit E: the smaller of the client limit and the manifest hint | none |
| `envelope::EnvelopeError` | enum | `TooLarge`, `Json(JsonError)`, `Schema(SchemaViolation)` | `PATCH_TOO_LARGE` for `TooLarge`; `PATCH_INVALID` for the other two |
| `json::JsonError` | struct | The broken rule (`rule()`) and the byte offset (`offset()`) | none: wrapped by `ManifestError` or `EnvelopeError` |
| `json::JsonRule` | enum | `Encoding`, `Bom`, `Syntax`, `Duplicate`, `Surrogate`, `Integer`, `Depth` (rules 1 to 5 of [manifest and patch §3.2](/engineering/protocol/manifest-patch#_3-2-json-text-of-the-manifest-and-the-envelope)); `as_str()` gives the short name | none |
| `json::SchemaViolation` | struct | The failed keyword (`keyword()`), the pointer template (`pointer()`), the operation index (`operation()`), `instance_path()` | none: wrapped as above |
| `json::SchemaKeyword` | enum | `Type`, `Const`, `Enum`, `Pattern`, `MinLength`, `MaxLength`, `Minimum`, `Maximum`, `MinItems`, `MaxItems`, `Required`, `AdditionalProperties` | none |
| `sf::ParseError` | struct | A Structured Field parse failure: `offset()` and `reason()`. The caller ignores the whole field (RFC 9651 §2.2) | none |
| `sf::SerializeError` | struct | A value with no serialization: `reason()` | none (`RequestFieldsError::Serialize` wraps it) |
| `sf::serialize_item`, `serialize_list`, `serialize_dictionary` | functions | Serialize to text; the parse functions are `parse_item`, `parse_list`, `parse_dictionary` | `SerializeError` |
| `sf::BareItem` | enum, `#[non_exhaustive]` | `Integer`, `Decimal`, `String`, `Token`, `ByteSequence`, `Boolean`, `Date`, `DisplayString` | none |
| `sf::InnerList` | struct | `items: Vec<Item>` and `params: Parameters` | none |
| `sf::Decimal` | struct | A Decimal kept as thousandths: `from_thousandths(i64) -> Option<Self>`, `thousandths()`, `MAX_THOUSANDTHS` | none |
| `delta::verify_delta(...)` | function | Checks 4 to 6 and 9 to 11 (see §4.2); gives a `VerifiedDelta` | `DeltaError` |
| `delta::DeltaError` | enum | `Envelope(EnvelopeError)`, `Operations(OperationError)`, `Integrity(IntegrityFailure)`; `check()` gives the check number | the code of the inner error; `INTEGRITY_ERROR` for `Integrity` |
| `delta::IntegrityFailure` | enum | `NoFinalUrl`, `NoNonce`, `BindingDiffers` | `INTEGRITY_ERROR` (through `DeltaError`) |
| `compute::PatchedBlock` | struct | `block: usize` (index in the snapshot) and `sha256`: the new hash of one patched block. `VerifiedDelta::patched()` returns it. It is in `compute`, not in `delta` | none |
| `fields::RequestFieldsError` | enum | `TooManyBlocks`, `RqHaveTooLong`, `Serialize(SerializeError)` | `INTERNAL_ERROR` |
| `fields::HeadLimitError` | enum | `LineTooLarge`, `TotalTooLarge` (the `maxHeaderBytes` check of `ResponseHead::check`) | `DOCUMENT_TOO_LARGE` |
| `fields::ContentTypeCharset` | enum | `Absent`, `Utf8`, `Other` (fail closed for more than one line or media type) | none |
| `ResponseHead::content_type_charset()`, `combined_value(name)`, `etag_matches_snapshot(revision)` | methods | The charset rule, the combined value of the lines of a field (RFC 9110 §5.3), the `ETag` check of a `304`. The free functions of the same names are private | none |
| `types::InvalidBlockId` | struct | `BlockId::parse` refuses a text that is not a block id (M-15) | none: the callers map it to their own code |

`DeltaError` also holds `OperationError` (`compute`): `PATCH_INVALID` for no operation, an unknown block, a second operation for a block or another order; `PATCH_TOO_LARGE` for content over `max_block_bytes`.

`rivqen_integrity` (`crates/rivqen-integrity/src/`):

| Name in the code | Kind | Value or meaning |
|---|---|---|
| `DIGEST_BYTES` | constant | 32: a SHA-256 digest |
| `DIGEST_B64U_CHARS` | constant | 43: its base64url text, no padding |
| `PREFIX_BYTES` | constant | 8: a digest prefix in `Rq-Have` |
| `IdError` | enum, `#[non_exhaustive]` | `Prefix`, `Length`, `Encoding`: why a text is not a digest or an identifier |
| `b64u_encode(bytes)` | function | Base64url without padding |
| `Sha256Digest::from_b64u(text)`, `to_b64u()` | methods | Canonical base64url text of a digest; `from_b64u` gives `IdError` |
| `TemplateRevision`, `PageRevision` and the other identifiers: `from_digest(digest)`, `parse(text)`, `PREFIX` | methods | The identifier of a digest; `parse` checks the prefix and the canonical digest |
| `SHA1_HEX_CHARS` (legacy) | constant | 40: the lower-case hex text of a SHA-1 digest |
| `sha1_hex(bytes)` (legacy) | function | SHA-1 as `Sha1Hex` (module `legacy`) |

Everything except the two rows marked "legacy" is always built. The two legacy rows are behind the feature `legacy` of `rivqen-integrity` ([Cargo features](/engineering/core/index#cargo-features)).

## 5. Events and actions

The core is an event-driven state machine. The adapter sends **events**. The core returns **actions**.

| Event | Sent when |
|---|---|
| `WebViewReady` | The WebView can accept a document. |
| `CacheResult(snapshot?)` | The storage driver finished a lookup. |
| `HttpResponseHead(meta)` | Status and headers arrived. |
| `HttpBodyChunk(chunk)` | A body chunk arrived (bounded size). |
| `HttpCompleted` / `HttpFailed(error)` | The body ended or failed. |
| `BridgeReady` | The web SDK in the page connected. |
| `PageRendered` | The page reported first useful render. |
| `NavigationCancelled` | The user or app left the page. |
| `PartitionChanged` | The account of this session changed (logout, switch): this session stops. The account change itself is `on_partition_changed`. |
| `MemoryPressure(level)` | The OS asked to reduce memory. <Badge type="tip" text="FACT" /> The event on one handle gives no session input; the adapter calls `Engine::on_memory_pressure`, which stops the sessions that buffer a body at `Critical` (WP-09 S2, DL-238 L-3). |
| `Tick(Instant)` | Timer event from the adapter's clock. |

| Action | The adapter must |
|---|---|
| `SendHttpRequest(spec)` | Send this request with the platform stack. |
| `ShowCachedDocument(ref)` | Load this cached document into the WebView. |
| `StreamDocument(token)` | Feed the document stream to the WebView. |
| `ApplyDataPatch(validated)` | Deliver this validated patch to the web SDK. |
| `CommitCache(txn)` | Execute this cache transaction atomically. |
| `InvalidateCache(key)` | Remove this entry. |
| `LoadNormally(url)` | Fall back to a normal WebView load. |
| `EmitMetric(metric)` | Record this metric locally. |
| `ScheduleTimer(deadline)` | Send a `Tick` at this time. |

<Badge type="tip" text="FACT" /> WP-07 defines these payloads in `rivqen-core`: `snapshot` is a stored entry, `level` is `Moderate` or `Critical`, `ref` is a key and an entry version, `txn` is a cache transaction, and `key` is a partition and a key hash. Their `Debug` shows no URL, host, field value or page byte.

### 5.1 The facade of WP-08

<Badge type="tip" text="FACT" /> WP-08 S4 (T-03, H-161, DL-234) gives the payloads their fields and adds variants. The variants marked "legacy" exist only with the feature `legacy` (DL-234 (g)); WP-23 removes them. The [core API](/engineering/core/api#_1-shape-of-the-api) gives the rules of the facade.

New events and changed payloads:

| Event | Payload |
|---|---|
| `CacheResult(LookupResult)` | The request entry and the `public` entry (`Snapshot`, optional), `disabled` (legacy CL-08), the epochs of the request partition, of `public` and of the site clear at the read (DL-220). Replaces `CacheResult(snapshot?)` |
| `CacheFailed` | No payload (WP-09 S2, H-179). The storage driver could not read the lookup (`LookupOutcome::Failed`). The session does not wait for the lookup deadline and allows only `Remove` and `DisableKey` until it ends (H-185). RQP: the request goes at once as a miss; a later `CacheResult` gives no action (DL-266). Legacy: a failed opening read works as a disabled key (CL-08); a failed refresh read (CL-35) works as a miss (DL-267). `Debug` text: `CacheFailed` |
| `HttpResponseHead(ResponseMeta)` | `request`, `status`, the field lines, the final URL, `redirected` (H-67), `fields_visible` (H-64), `credentials` (H-62). `new` fails closed: no redirect, fields not visible, credentials unknown |
| `HttpBodyChunk(BodyChunk)` | `request` and the decoded bytes |
| `HttpCompleted(RequestId)` | The request whose body ended (was a unit variant) |
| `HttpFailed(HttpFailure)` | `request` and the kind: `Refused`, `Connection`, `Tls`, `Read` |
| `Cookie(Option<Secret<String>>)` (legacy) | The answer to `ReadCookie` (CL-11) |
| `Intercept(InterceptId)` (legacy) | The web view asks for the main document (CL-20 item 4) |
| `PageMessageRequest` (legacy) | The page asks for its message (CL-23 item 2) |

`WebViewReady` is the legacy `bind_client` and `client_ready`; `PageRendered` is the legacy `page_finished` (CL-36). `BridgeReady`, `MemoryPressure` and `Tick` give no session input except `Tick` (FSM-05). `NavigationCancelled` ends the session as `cancel`. `PartitionChanged` stops the session of its handle as a partition change does: its result (RQP: `AUTH_PARTITION_CHANGED`), `LoadNormally` when nothing was delivered, `SessionClosed` (DL-238 L-1). It gives no revoke and stops no other session: the revoke of the partition and the stop of the other sessions come only from `Engine::on_partition_changed`. The HTTP events reach the session only with a `RequestId` that its handle gave (§1).

New actions and payloads:

| Action | Payload |
|---|---|
| `SendHttpRequest(RequestSpec)` | `request` (the id of the answers), the protocol field lines, `fallback` (the one RQP fallback load). The request goes to the URL of the session |
| `CacheLookup(LookupSpec)` | The key of the request partition and, for RQP with the setting on, the `public` key (DL-039) |
| `LoadDocument(Document)` | `status`, the page fields, the document bytes as `PageBytes`; the adapter gives them as `text/html`, `utf-8` (H-66). The page fields: legacy CL-21; RQP (WP-09 S1, H-169) the filter of CL-21 without `Content-Type`, the same lines that the cache entry stores ([session state machine §6.3](/engineering/core/session-fsm#_6-3-contract-readings)) |
| `LoadNormally(LoadUrl)` | `url`: the URL of the navigation as the adapter gave it |
| `EmitMetric(Metric)` | `code`: the catalog code for the per-origin kill switch |
| `Result(NavigationResult)` | `outcome`, `error`, `legacy` (the source and final codes) |
| `SessionClosed` | No payload: no later action names the session |
| `ReadCookie` (legacy) | Read the cookie of the session URL (CL-11 item 1) |
| `StoreCookies(Vec<Secret<String>>)` (legacy) | The `Set-Cookie` values in order (CL-11 item 2) |
| `Intercept(InterceptAnswer)` (legacy) | `Null(id)`, `Head { intercept, status, fields }`, `Chunk { intercept, bytes }`, `End { intercept, complete }` (CL-20) |
| `PageMessage(PageMessage)` (legacy) | The message text for the page callback (CL-23, CL-24) |

<Badge type="tip" text="FACT" /> Two payload types by their path:

| Name in the code | Kind | Content |
|---|---|---|
| `rivqen_core::event::HttpFailureKind` | enum, `#[non_exhaustive]` | `Refused` (connection refused), `Connection` (a connection error other than TLS), `Tls` (a TLS error), `Read` (a read error, before or after the head). `HttpFailure` is `{ request: RequestId, kind }`, made with `HttpFailure::new` |
| `rivqen_core::action::LegacyCodes` (legacy) | struct, `#[non_exhaustive]` | `src: i32` (the source code) and `final_code: i32` (the final code): the result codes of a legacy session, one of `-1`, `200`, `304`, `1000`, `2000` (CL-22). `NavigationResult::legacy` holds it |

`Outcome::Fallback(FallbackReason)` has `code`: the catalog code, or `None` for a normal page. `ShowCachedDocument`, `StreamDocument`, `ApplyDataPatch` and `InvalidateCache` have no source in WP-08; `StreamToken` (WP-09) and `ValidatedPatch` (the bridge patch) stay placeholders. Every `Debug` writes ids, codes, counts and lengths only: no URL, field value, nonce, cookie, key or page byte (tests `core_event_*`, `core_action_*`, `core_session_*`).

## 6. Serialization

| Data | Format | Canonical form |
|---|---|---|
| Fixtures | JSON + raw HTTP files | UTF-8, LF line ends, sorted keys in JSON |
| RQP manifest and patch | JSON | JSON Schemas `spec/rqp/schemas/` (WP-17) and the JSON rules of [manifest and patch §3.2](/engineering/protocol/manifest-patch#_3-2-json-text-of-the-manifest-and-the-envelope); hashes over the exact block bytes, not over JSON text |
| Cache metadata | SQLite rows | `schema_version` column; migrations are forward-only |
| FFI payloads | Generated bindings (UniFFI) or C structs | See [FFI boundary](/engineering/core/ffi) |

## Related

- [Core API](/engineering/core/api)
- [Session state machine](/engineering/core/session-fsm)
- [Cache identity](/engineering/cache/identity)
