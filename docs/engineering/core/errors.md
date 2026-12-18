# Errors

Rivqen errors are typed. Each error has a category, a stable code, and a **fallback hint** that tells the adapter what to do. Errors never contain secrets.

**Status:** <Badge type="info" text="DESIGN" /> RQP codes `MANIFEST_INVALID`, `PATCH_INVALID` and `PATCH_CONTENT_REJECTED`: decided by the human (H-50, [WP-17 S2](/engineering/plan/sprints/WP-17-S2)). `CONFIG_INVALID`: decided by the human (H-141, [WP-05 S2](/engineering/plan/sprints/WP-05-S2)). `STORAGE_UNAVAILABLE`: decided by the human (H-148, [WP-07 S1](/engineering/plan/sprints/WP-07-S1)); in the code since the contracts of WP-07 S1.

## 1. Categories

| Category | Meaning | Default behavior |
|---|---|---|
| `Network` | Connection, DNS, timeout, reset | Fallback to normal HTTPS load (if the network is back) or show cached page if policy allows |
| `Protocol` | Malformed header, body, marker or JSON | Fallback; invalidate the entry if the cache is the cause |
| `CacheCorruption` | Integrity or schema check failed on a cache entry | Delete the entry; fetch over HTTPS |
| `AuthChanged` | Partition changed during the session | Stop the session; drop access to the old snapshot |
| `UnsupportedCapability` | The platform or the server lacks a needed feature | Disable that optimization only |
| `Cancelled` | The user or app cancelled | No action |
| `SecurityViolation` | Origin, partition, TLS or content-policy check failed | Stop; never show the content; log a safe code |
| `Timeout` | A deadline passed | Fallback |
| `PlatformConstraint` | The OS refused an operation (background, memory) | Degrade; retry later |
| `ResourceLimit` | A size, memory or time budget was exceeded | Abort the operation; fallback |
| `Internal` | A bug: broken invariant or caught panic | Fallback; report |

## 2. Error codes

| Code | Category | Adapter behavior | FFI number |
|---|---|---|---|
| `PROTOCOL_UNSUPPORTED` | UnsupportedCapability | Try the allowed downgrade, else normal HTTPS | 1 |
| `MANIFEST_INVALID` | Protocol | The RQP page manifest failed a client check ([manifest and patch §1.8](/engineering/protocol/manifest-patch#_1-8-client-checks-of-the-manifest)): no or two manifest elements, size, JSON, schema, URL, or the markup analysis of the original document. Show the document as a normal page; store no snapshot. Hint: `NormalLoad` | 2 |
| `PATCH_INVALID` | Protocol | An RQP delta is malformed or unsolicited: JSON rules, schema (also an unknown operation), operation rules, a final URL with another cache key (H-58), or a delta for a request that did not offer one ([negotiation §6.3](/engineering/protocol/negotiation#_6-3-response)). Reject the patch; one fallback load of the full document. Hint: `NormalLoad` | 3 |
| `PATCH_BASE_MISMATCH` | Protocol | Not produced by `rqp/1` since H-104; reserved, not reused. A delta for another base gives `INTEGRITY_ERROR`: the base revision is an input of the envelope member `binding`, and the client puts the page revision of its own snapshot there (H-107; [manifest and patch §2.4](/engineering/protocol/manifest-patch#_2-4-client-verification-and-apply), step 7) | — |
| `TEMPLATE_MISMATCH` | Protocol | Not produced by `rqp/1` since H-104; reserved, not reused. A delta for another template gives `INTEGRITY_ERROR` (step 7) | — |
| `INTEGRITY_ERROR` | Protocol | Reject; full reload. For an RQP delta: the envelope member `binding` is not the binding that the client computes from the final URL, its snapshot revision, the nonce that its request sent and the next page revision R′ (H-107, H-108; also a delta for another template, another or an earlier base, another URL, another request (another nonce), content that the server did not hash, a changed `policy` or `limits`, and an input of the binding that the client cannot compute), or the patched document does not have R′ ([manifest and patch §2.4](/engineering/protocol/manifest-patch#_2-4-client-verification-and-apply), steps 7 and 8). Log the code, never the `binding` value (it hashes the URL with the query) | 4 |
| `PATCH_CONTENT_REJECTED` | SecurityViolation | The patched content failed the content rules ([manifest and patch §4](/engineering/protocol/manifest-patch#_4-content-rules)). Show nothing of the patch; one fallback load of the full document from the network; count the metric (rule 3). Hint: `NormalLoad` | 5 |
| `RQP_MARKUP_LIMIT` | Protocol | The RQP markup analysis of a document stopped at a limit: the input size, the block count, the block size or the depth counter D ([markup](/engineering/protocol/markup) M-01, M-26; [resource limits](/engineering/core/resource-limits) `maxOpenElements`). Normal HTML without RQP | 6 |
| `CACHE_CORRUPTED` | CacheCorruption | Delete the entry; fetch over HTTPS | 7 |
| `AUTH_PARTITION_CHANGED` | AuthChanged | Stop the session; clear access to the old snapshot | 8 |
| `TLS_ERROR` | SecurityViolation | **Do not bypass.** Return the error to the UI. Do not show sensitive stale HTML unless policy allows it. | 9 |
| `ORIGIN_NOT_ALLOWED` | SecurityViolation | Do not load through Rivqen; normal load if allowed by the app | 10 |
| `WEBVIEW_CAPABILITY_MISSING` | UnsupportedCapability | Disable that optimization, not the whole navigation | 11 |
| `TRANSPORT_DISCONNECTED` | Network | HTTP revalidation with backoff; resync | 12 |
| `MEMORY_BUDGET_EXCEEDED` | ResourceLimit | Free L1 cache, stop prefetch, fallback | 13 |
| `STORAGE_UNAVAILABLE` | PlatformConstraint | The storage driver could not read or write: the disk is full, an I/O error, or the key of the partition is not available (H-148). A failed write stores nothing; a failed read counts as no entry. Load the page normally. Not for a damaged entry: that is `CACHE_CORRUPTED`. Hint: `NormalLoad` | 20 |
| `PATCH_TOO_LARGE` / `DOCUMENT_TOO_LARGE` | ResourceLimit | Fallback. `DOCUMENT_TOO_LARGE` also when the response head is over `maxHeaderBytes` (DL-153): the core reads no field of that response | 14 / 15 |
| `TIMEOUT_FIRST_BYTE` / `TIMEOUT_TOTAL` | Timeout | Fallback | 16 / 17 |
| `INTERNAL_ERROR` | Internal | A broken invariant or a caught panic. Fallback; report with location and build id. | 18 |
| `CONFIG_INVALID` | Internal | `Engine::new` got a configuration outside the [safe ranges](/engineering/core/resource-limits#_1-1-safe-ranges) (H-141, DL-158): a bug of the host app. No engine; load pages normally. The cause names the limit and the rule, never the value. Hint: `NormalLoad` | 19 |
| `LEGACY_MODE_USED` | Notice | Not an error: the deprecated legacy module served this session. One warning per origin per app start. | — |
| `SERVER_PASSTHROUGH` | Server | Server SDK error: the original response is sent unchanged, without its `Rq-*` fields (DL-030). | — |

### 2.1 FFI numbers

<Badge type="tip" text="FACT" /> The column **FFI number** gives the number of the code at the FFI boundary. The source is `rivqen_ffi::abi::status::error_number` (`crates/rivqen-ffi/src/abi/status.rs`). The C header has each number as `RQ_STREAM_ERROR_<code>` (`crates/rivqen-ffi/include/rivqen_stream.h`). The byte channel gives the number in the out value of `FAILED` ([FFI boundary](/engineering/core/ffi) §8.3).

<Badge type="tip" text="FACT" /> The UniFFI errors have the same number in their field `number` ([ADR-019](/engineering/architecture/adr/ADR-019-ffi-abi) §3 Q-A/2 and §5, H-171): the variants of `FfiEngineError` (`crates/rivqen-ffi/src/control/types.rs`) and `FfiStoreError::Failed` (`crates/rivqen-ffi/src/store/object.rs`), built in WP-09 S2 ([FFI boundary](/engineering/core/ffi) §9, §10).

Rules:

1. The numbers are 1 to 20, in the order of `ErrorCode::ALL` when they were set.
2. A number never changes its code. A number is never used again.
3. A new code gets the next free number (21, then 22). Add the number to `error_number`, to the header and to this table in the same change.
4. A code that the table of `error_number` does not know reads as 18 (`INTERNAL_ERROR`): a failure, never an end. The test `ffi_stream_error_numbers_cover_the_catalog` fails first.
5. A reserved code or a notice code has no number (`—`): no boundary sends it.

The test `model_error_catalog_matches_errors_md` (`crates/rivqen-model/tests/model_error.rs`) reads the four columns of this table by position. It compares the FFI number of each code with the `RQ_STREAM_ERROR_<code>` line of the header, and it requires `—` for a code that is not in `ErrorCode`.

## 3. Rules

1. Every error maps to exactly one fallback hint: `None`, `RetryLater`, `NormalLoad`, `ShowCachedIfAllowed`, `Stop`.
2. Error messages are for developers. They contain a code, a category and safe context (session id, state, byte counts). They never contain URLs with query strings, headers, cookies, tokens or HTML.
3. A `SecurityViolation` is always reported as a metric, even when telemetry export is off (local counter only).
4. The adapter behavior of a code has priority over the default of its category. Example: `PATCH_CONTENT_REJECTED` is a `SecurityViolation`, but the rejected content is never shown, so a normal load of the page from the network is safe (H-50).
5. RQP has no generic `PROTOCOL_ERROR` code. A delta that the client did not ask for is an invalid patch (`PATCH_INVALID`).

## 4. Implementation (`rivqen-model`)

<Badge type="tip" text="FACT" /> `ErrorCode` (20 codes), `Category` and `FallbackHint` are in `rivqen_model::error`. `RivqenError { code, context, source }` and `Context` are in `rivqen_model::context`.

- `Context` has only safe fields: `op`, `session`, `generation`, `request`, `bytes`, `state`.
- `Display` writes the code and `op` only (`MANIFEST_INVALID in split_template`). `Debug` writes the code, the context and whether a cause exists. The cause (`Box<dyn Error + Send + Sync>`) is never printed; it is reachable through `Error::source`.
- A test formats every public type with `{:?}` and `{}` with planted markers.
- Reserved and notice codes (`PATCH_BASE_MISMATCH`, `TEMPLATE_MISMATCH`, `LEGACY_MODE_USED`, `SERVER_PASSTHROUGH`) are not in the enum.

<Badge type="tip" text="FACT" /> The accessors and builders (`crates/rivqen-model/src/context.rs`):

| Name in the code | Type | What it does |
|---|---|---|
| `RivqenError::new(code, context)` | function | An error with no cause |
| `RivqenError::with_source(cause)` | builder | The same error with a boxed cause (`Error + Send + Sync + 'static`) |
| `RivqenError::code()` | accessor | The catalog `ErrorCode` |
| `RivqenError::category()` | accessor | The `Category` of the code |
| `RivqenError::fallback()` | accessor | The `FallbackHint` of the code |
| `RivqenError::context()` | accessor | The safe `Context` |
| `Context::new(op)` | function | A context with the operation name only |
| `Context::with_session(id)` | builder | Sets the `SessionId` |
| `Context::with_generation(g)` | builder | Sets the `Generation` |
| `Context::with_request(id)` | builder | Sets the `RequestId` |
| `Context::with_bytes(n)` | builder | Sets a byte count that explains the error |
| `Context::with_state(name)` | builder | Sets the state name (a `&'static str`) |

The cause of a `RivqenError` is not an accessor: read it with `Error::source` and `downcast_ref` ([§5](#_5-core-configuration-errors)). `with_source` is a method of `RivqenError`, not of `Context`.

Code to hint table (checked by `model_error_catalog_matches_errors_md`):

| Hint | Codes |
|---|---|
| `Stop` | `AUTH_PARTITION_CHANGED`, `TLS_ERROR` |
| `RetryLater` | `TRANSPORT_DISCONNECTED` |
| `NormalLoad` | all other 17 codes |

## 5. Core configuration errors

<Badge type="tip" text="FACT" /> `Engine::new` returns `CONFIG_INVALID` for a bad configuration. The operation name is the constant `rivqen_core::config::CONFIG_OP`, which is `"engine_new"`. The cause is one of two types (`crates/rivqen-core/src/config.rs`). Both map to `CONFIG_INVALID` through `HasErrorCode`. Neither holds a limit value or an origin text (DL-042). Read the cause with `ConfigError::of(&error)` or `OriginError::of(&error)`; each returns `Option<&Self>`.

| Type | Accessors | Meaning |
|---|---|---|
| `ConfigError` | `limit() -> Limit`, `violation() -> Violation`, `of(&RivqenError)` | A limit outside its safe range. The check runs first |
| `OriginError` | `list() -> OriginList`, `index() -> usize` (from 0), `reason() -> OriginReason`, `of(&RivqenError)` | An origin entry that is not its own serialized origin ([negotiation §6.1](/engineering/protocol/negotiation)). It runs after the limit check |

`Violation` (`#[non_exhaustive]`):

| Variant | Meaning |
|---|---|
| `BelowMin` | The value is below the minimum of the range |
| `AboveMax` | The value is above the maximum of the range |
| `Above(Limit)` | The value is above the value of the named limit (a pair of `Limit::NOT_ABOVE`) |
| `TargetSize` | The value does not fit the `usize` of this target |

`OriginList` (`#[non_exhaustive]`; `name()` gives the field name):

| Variant | `name()` | List |
|---|---|---|
| `RqpAllowlist` | `rqp_allowlist` | `ProtocolConfig::rqp_allowlist` |
| `PublicOrigins` | `public_origins` | `ProtocolConfig::public_origins` |
| `LegacyOrigins` (legacy) | `legacy_origins` | `ProtocolConfig::legacy_origins` |

`OriginReason` (`#[non_exhaustive]`):

| Variant | The entry is refused because |
|---|---|
| `Wildcard` | It holds `*` (H-70) |
| `NotUrl` | `rivqen_url::parse` refuses it (not an absolute URL, over the size limit) |
| `Scheme` | The scheme is not `https` or `http` (DL-041) |
| `UserInfo` | It has a user name or a password (H-68) |
| `Host` | The host is absent, not ASCII, or has a punycode label (DL-225) |
| `NotOrigin` | It is not equal to its own serialized origin: upper case, a default port, a path, a trailing `/` (H-69) |

The core API page shows the configuration fields: [core API §1.1](/engineering/core/api#_1-1-configuration-and-open-request).

## Related

- [Core API outcomes](/engineering/core/api#_3-outcomes)
- [Troubleshooting](/guide/troubleshooting)
- [Error handling and logging rules](/engineering/architecture/errors-logging)
