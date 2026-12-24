# ADR-019: The ABI of rivqen-ffi

- Status: **Accepted** (human, 2026-12-01, H-171, H-172, H-173)
- Date: 2026-11-30
- Owner: WP-09 (S1 writes the draft; S2 builds the decision)
- Reviewers: architecture lead, security reviewer, Android SDK owner (WP-10), iOS SDK owner (WP-11)

This record answers question Q-A of [WP-09 S1](/engineering/plan/sprints/WP-09-S1): the application binary interface (ABI) between the Rust core and the Kotlin and Swift adapters. It covers the control plane in UniFFI, the handles, the C ABI byte channel, the write direction, panics and errors, the log sink, the key port and the facade additions. It also proposes the decision of [ADR-009](/engineering/architecture/adr/ADR-009-streaming-abi). It decides nothing: API and ABI are decisions of the human.

**Status:** <Badge type="info" text="DESIGN" /> for the options, the recommendations and the S2 plans. <Badge type="tip" text="FACT" /> for the statements with a path, a test name or a decision id. <Badge type="warning" text="RESEARCH" /> for the facts that S2 must check first. NOT FOUND where the repository has no evidence.

[[toc]]

## Context

<Badge type="tip" text="FACT" /> [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology) is Accepted (H-135): UniFFI carries the control plane, a narrow C ABI byte channel carries document bytes in both directions, and each document byte crosses with at most one copy per direction. The product crate uses `uniffi` =0.32.2 (H-164). ADR-009 is Proposed (H-127) and waits for this record.

<Badge type="tip" text="FACT" /> What exists on `wp/WP-09` after S1:

| Part | Path | State |
|---|---|---|
| Facade `rivqen_core::Engine` | `crates/rivqen-core/src/{config.rs,session.rs}` | `open`, `handle`, `cancel`, `on_partition_changed`, `on_memory_pressure`; `&mut self` (H-161); `Now` in every call (H-162) |
| Events, actions | `crates/rivqen-core/src/{event.rs,action.rs}` | `#[non_exhaustive]` enums; legacy variants behind the feature `legacy` (DL-234 (g)) |
| Handle table | `crates/rivqen-ffi/src/handle.rs` | 64-bit handles, 24/39/1 bits ([FFI boundary](/engineering/core/ffi) §7, DL-250) |
| Byte channel | `crates/rivqen-ffi/src/abi/`, `include/rivqen_stream.h` | Four C exports, seven status values ([FFI boundary](/engineering/core/ffi) §8) |
| Error catalog | `crates/rivqen-model/src/{error.rs,context.rs}` | 20 codes; `RivqenError { code, context, source }` |
| Key port | `crates/rivqen-store/src/crypto.rs` | Trait `KeyProvider`: `data_key`, `delete_key`, `random` |
| Write numbers | `evidence/spikes/wp-09/ffi/` | Host only, indicative ([FFI boundary](/engineering/core/ffi) §6.4) |

<Badge type="tip" text="FACT" /> `rivqen-ffi` depends today only on `rivqen-model` and `rivqen-stream` (`crates/rivqen-ffi/Cargo.toml`). It has no control plane, no `uniffi`, no `jni` crate and no ABI version number (no match for an ABI version in `crates/`).

### Rules that bind every option

<Badge type="tip" text="FACT" /> Sources: [FFI boundary](/engineering/core/ffi) §2, [invariants](/engineering/architecture/invariants), the [decision log](/engineering/plan/decision-log).

1. FFI-01 to FFI-08: opaque handles, one owner per buffer, UTF-8 with a length, no panic across the boundary, no callback for the main flow, a minimal symbol list, an ABI version check at engine creation.
2. DL-234 (c): only `Engine::new` returns `Result`. Every session call returns actions; every failure is a normal load (INV-05).
3. DL-243: one `Mutex` around the engine inside `rivqen-ffi`. No foreign call and no callback runs while the lock is held. A poisoned lock closes the engine.
4. DL-244: `panic = "unwind"`; `catch_unwind` on every C and JNI export; UniFFI catches in its own scaffolding; after a caught panic the engine is closed.
5. INV-11: the core has no global mutable state. INV-12: every event carries a generation and a request id. INV-18: no cookie, token, page HTML or personal data in logs.
6. H-146: the cache driver is a Rust driver with bundled SQLite (`rivqen-store`). Not chosen by the human: platform drivers in Kotlin and Swift.
7. H-154: an FFI build must not turn on `rivqen-store/test-support`.
8. DL-247: the generated Kotlin and Swift bindings are build output, not committed.
9. [ADR-018](/engineering/architecture/adr/ADR-018-streamed-delivery) (Proposed, Q-B) recommends option (a): S2 streams only legacy; the RQP document stays buffered. The byte channel must carry a streamed RQP document later without an ABI change.

### Evidence: what the control-plane types hold

<Badge type="tip" text="FACT" /> The payloads that cannot cross as small UniFFI values:

| Field | Source | Kind |
|---|---|---|
| `Document::body` (`LoadDocument`) | `action.rs`, `PageBytes` | Document bytes, up to the body limit of the session |
| `InterceptAnswer::Chunk::bytes` (legacy) | `action.rs`, `PageBytes` | Document bytes |
| `BodyChunk::bytes` (`HttpBodyChunk`) | `event.rs`, `Vec<u8>` | Network body bytes |
| `Snapshot` (`CacheResult`) | `event.rs`, `Box<StoredEntry>` | A stored entry with its page |
| `CacheTxn` (`CommitCache`) | `action.rs`, `Box<CacheTransaction>` | A store change, can hold a page |
| `OpenRequest::vary_key` | `session.rs`, `Secret<[u8; 32]>` | A key |
| `Event::Cookie` (legacy) | `event.rs`, `Option<Secret<String>>` | A cookie |
| `Action::StoreCookies` (legacy) | `action.rs`, `Vec<Secret<String>>` | Cookies |
| `RequestSpec::fields`, `ResponseMeta::fields` | `FieldLine` lists | Header fields (can hold cookies) |
| `StreamToken` (`StreamDocument`) | `action.rs` | A placeholder; WP-09 defines it |

<Badge type="tip" text="FACT" /> Other facts of the facade (`crates/rivqen-core/src/session.rs`):

- `SessionHandle` is `{ id: u64, generation: u32 }`. Ids come from a checked counter and are never used again (`Sessions::allocate`). The id 0 names no session. Every handle has the first generation, because there is no reload yet.
- `on_partition_changed` returns `Vec<(SessionHandle, Vec<Action>)>`. The first group has the id 0 and the revoke of the partition.
- `on_memory_pressure` returns `Vec<Action>` and gives no action today.
- The facade keeps its sessions in its own map (`Sessions`), not in the `HandleTable` of `rivqen-ffi`.

### Evidence: cost

<Badge type="tip" text="FACT" /> From [FFI boundary](/engineering/core/ffi) §6 and §6.4 and [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology) (indicative, H-129; the write numbers are Mac host only):

| Path | Read 16 KiB chunks | Write 16 KiB chunks |
|---|---|---|
| UniFFI Kotlin | 3 copies, 834–2,370 µs | 1 copy, 360.9 µs |
| C ABI from Kotlin (JNI) | 1 copy, 21–31 µs | 1 copy, 21.3–34.5 µs |
| UniFFI Swift | 4 copies, 496–982 µs | 1 copy, 16.7 µs |
| C ABI from Swift | 1 copy, 10.7–12.2 µs | 1 copy, 10.5 µs |

Times are the median for one 1 MiB document. The UniFFI Kotlin write grew the peak RSS by about 507 MiB at 16 KiB (`-Xmx512m`). UniFFI 0.32.2 takes a Kotlin `&[u8]` only as a direct `ByteBuffer` and reads from the start of its memory, not from its position (§6.4 item 4). The published cost of an empty UniFFI call: Kotlin 2.89 µs, Swift 165 ns (ADR-002, "Not measured").

<Badge type="tip" text="FACT" /> Size: the stripped benchmark library (UniFFI, `jni`, the registry) is 653,672 bytes for `arm64-v8a` ([WP-09 S1](/engineering/plan/sprints/WP-09-S1) §1). Bundled SQLite adds about 1.2 MB per Android ABI ([WP-07 S1](/engineering/plan/sprints/WP-07-S1) R-5, H-146).

### Not measured

| Item | State |
|---|---|
| UniFFI 0.32.2 records, enums, error types, callback interfaces | NOT FOUND in the repository: the benchmark uses only objects, functions, `u32`, `u64`, `bool`, `Option<Vec<u8>>` and `&[u8]` (`tools/platform-spikes/ffi-bench/src/api.rs`). RESEARCH, first task of S2 |
| UniFFI with a `#[non_exhaustive]` Rust enum | NOT FOUND |
| The text form (`toString`, `description`) of generated records | NOT FOUND. A record that prints its fields would print a key or a cookie |
| A raw pointer type in UniFFI | NOT FOUND |
| The contract or checksum check of the UniFFI bindings at load | NOT FOUND |
| Generation check and use after free of a UniFFI object | NOT FOUND ([WP-09 S1](/engineering/plan/sprints/WP-09-S1) §1) |
| Cost of control-plane calls with real records; the largest control record | NOT FOUND (R-5 of WP-09 S1) |
| Size of the product library per ABI | NOT FOUND (Q-D) |
| Size of `RivqenError` in bytes | NOT FOUND ("it is large", ADR-017) |
| How Kotlin and Swift keep the engine object alive during a C call | NOT FOUND. RESEARCH for S2 |
| Emulator and simulator numbers of the write direction | The quiet run of S3 (H-165) |

## Overview of the recommendation

<Badge type="info" text="DESIGN" /> The diagram shows the objects of the recommended ABI and the calls between them.

```mermaid
flowchart TD
  P[Kotlin or Swift SDK] -->|UniFFI calls| E[Engine object]
  E --> C[rivqen_core Engine]
  E --> R[Stream registry]
  P -->|C ABI bytes| R
  P -->|UniFFI calls| S[Store object]
  S --> F[rivqen-store FileStore]
  F -->|key port| K[Platform key store]
```

<Badge type="info" text="DESIGN" /> The engine object owns the core engine and one stream registry. Document bytes cross only through the registry. The store object owns the cache driver; page bytes of the cache never cross. Names in this record (`Engine object`, `Store object`, the record names) are proposals; S2 fixes them in its contracts.

## 1. The control-plane shape

<Badge type="tip" text="FACT" /> The facade has five session calls and `Engine::new` (above). Its enums are `#[non_exhaustive]`, and the legacy variants exist only with the feature `legacy`.

<Badge type="info" text="DESIGN" /> Options:

- **(a) A mapping layer in `rivqen-ffi` (recommended).** `rivqen-ffi` defines its own UniFFI records and closed enums that mirror the core types, and maps them both ways. One UniFFI object holds `Mutex<Option<rivqen_core::Engine>>` (DL-243; `None` after `close` or a panic). Cost: one mirror type per core type and a map with tests; every core change needs a map change. Risk: a new core variant that the map does not know.
- **(b) UniFFI derives on the core types.** Cost: `uniffi` becomes a dependency of `rivqen-core`, `rivqen-model` and `rivqen-cache`, against the dependency list of [ADR-001](/engineering/architecture/adr/ADR-001-core-boundaries). Risk: the `#[non_exhaustive]` enums, `Secret` and `PageBytes` need UniFFI support (NOT FOUND).
- **(c) One serialized message.** Events and actions as one byte buffer with a codec in Rust, Kotlin and Swift. Cost: a hand-written codec in three languages, which is option 2 of ADR-002 in another form. Risk: three parsers of the same format.

<Badge type="info" text="DESIGN" /> **Recommendation: (a).** The rules of the map:

1. **Methods.** `new(config, abi)`, `open(now, request)`, `handle(now, session, event)`, `cancel(now, session)`, `reload(now, session)` (§8), `on_partition_changed(now, partition)`, `on_memory_pressure(now, level)` (§8), `close()`, `stream_channel()` (§3), `take_log(max)` (§6). `Now` is a record `{ mono_ms: u64, wall_s: u64 }` (`Instant(u64)`, `UnixTime(u64)` of `rivqen-model`).
2. **Results.** `open` gives a record with the session and the actions. The calls that stop many sessions give a list of `{ session, actions }` groups, as `on_partition_changed` does today.
3. **Closed enums.** The FFI enums are closed. The map from a core enum has a wildcard arm, because the core enum is `#[non_exhaustive]`. The wildcard arm fails closed, as the facade does for an unknown effect: `LoadNormally`, a `Result` with `INTERNAL_ERROR`, `SessionClosed`, and the session is destroyed. A test maps every variant that exists today.
4. **Secrets.** `vary_key` crosses as 32 bytes and the cookies as strings in their own fields. `rivqen-ffi` wraps them in `Secret` at once; a `vary_key` that is not 32 bytes gives a normal load. The generated records are internal to the SDK (ADR-002 "Consequences"). The public types of WP-10 and WP-11 print no secret. S2 checks the text form of the generated records with a marker scan (RESEARCH, above).
5. **Large byte fields never use UniFFI `Vec<u8>`** (ADR-002 limit 1, R-5 of WP-09 S1):

| Field | Crosses as |
|---|---|
| `Document::body` | A read handle of the byte channel with the length (§3) |
| `InterceptAnswer::Chunk` (legacy) | No record: Rust writes the bytes into the stream of the intercept |
| `BodyChunk::bytes` | The C ABI write (§4) |
| `Snapshot`, `CacheTxn` | A token; the bytes stay in Rust (§7) |
| `StreamToken` | The stream handle, `u64` |
| `PageMessage::text` (legacy) | A UniFFI string; its cost is NOT FOUND |

6. **Legacy in the FFI build.** `rivqen-ffi` gets a feature `legacy` that turns on `rivqen-core/legacy`. The WP-09 builds and suites have it on, because ADR-018 option (a) streams only legacy. A `fulltest` step builds `rivqen-ffi` without it. The ABI version (§8) has a bit for the feature, because the generated bindings differ.

<Badge type="info" text="DESIGN" /> Cost of the recommendation: the mirror types and their map; the size of the scaffolding (NOT FOUND). Risk of (b): a core dependency on an MPL-2.0 crate and an open support question. Risk of (c): three codecs to fuzz.

<Badge type="info" text="DESIGN" /> **S2 builds:** the dependencies `uniffi` and the `jni` crate (shared files); the engine object; the records and enums with the map and a test per variant; the feature `legacy` and the no-legacy step; the marker scan of the generated records.

## 2. Handles and generations

<Badge type="tip" text="FACT" /> Two handle forms exist. The session handle of the facade is `{ id: u64, generation: u32 }`; the facade checks the generation and ignores an old one (core API §2 rule 4). The stream handle is the `u64` of the handle table: slot bits 0 to 23, generation bits 24 to 62, bit 63 always 0 ([FFI boundary](/engineering/core/ffi) §7.1). A handle of one table names a value of another table when the raw values are equal (§7.2, §8.4 rule 8; accepted for S1 in DL-250).

<Badge type="info" text="DESIGN" /> Options:

- **(a) Two forms, one owner (recommended).** The session handle crosses by value as a UniFFI record. The stream handle crosses as a `u64` in the action records and in the C calls. One engine object owns its sessions and its registry. A handle of another engine object is not detected (Q-A/8).
- **(b) A UniFFI object per session.** Cost: an object with a reference to its engine for each navigation; a second lifetime to manage (FFI-01). Risk: the generation and use-after-free behavior of UniFFI objects is NOT FOUND.
- **(c) An engine tag in every handle.** The platform gives each engine a random 32-bit tag at creation, and every handle carries it. Cost: a new stream handle layout (fewer generation bits) and a new session handle field. A wrong engine is then detected with a probability of 1 − 2<sup>−32</sup>.

<Badge type="info" text="DESIGN" /> **Recommendation: (a).** The ADR-002 note "one handle table per engine" reads as "one registry per engine object, no process table" (INV-11). Why not (c) now: the handles never reach the app. The SDK wrappers of WP-10 and WP-11 keep the raw values inside the wrapper of their engine. A mix-up is an SDK defect, not an input of an attacker. The ABI is internal and versioned (FFI-08), so (c) stays possible later at the cost of one ABI version.

<Badge type="info" text="DESIGN" /> Risk of (a): an SDK defect that gives the handle of engine A to engine B sends an event to another navigation, possibly of another account (INV-15). The lifecycle suite has a case with two engine objects in one process.

<Badge type="info" text="DESIGN" /> **S2 builds:** the session record; the stream handle in the action records; the rule "a session handle with the id 0 or another generation gives an empty list" in the lifecycle suite; the two-engine case.

## 3. The byte channel ABI

<Badge type="tip" text="FACT" /> T-06 built a proposal: four exports, seven status values, catalog numbers in the out value, a registry pointer ([FFI boundary](/engineering/core/ffi) §8; `crates/rivqen-ffi/src/abi/status.rs`; the header test `ffi_header_*`). T-06 gave eight ABI questions (Q-A/1 to Q-A/8) to this record ([WP-09 S1](/engineering/plan/sprints/WP-09-S1) §3, log of 2026-11-30).

<Badge type="info" text="DESIGN" /> The decision: accept the T-06 channel as the ABI of ADR-009 option 1, with the answers of this table.

| Item | T-06 proposal | Recommendation |
|---|---|---|
| Status values | OK 0, END 1, PENDING 2, CLOSED −1, FAILED −2, INVALID_ARGUMENT −3, PANIC −4 | Keep |
| "No bytes yet" (ADR-009 rule 3) | `PENDING` | Keep |
| Q-A/1: failure code | The catalog number in the out value | Keep; no fifth export, no extra parameter |
| Q-A/2: numbers | 1 to 20 in the order of `ErrorCode::ALL` | Keep; the same numbers at every boundary |
| Q-A/3: FFI-02 says `Cancelled` | `CLOSED` | Change the FFI-02 text |
| Q-A/4: caller memory | Writable for `read` | H-174 permits fresh storage through `read_uninit`. For reads and writes, `buf` does not point into the registry or into the buffer of a stream. |
| Q-A/5: registry form | A pointer that lives as long as the engine object | H-183 shares ownership with the channel. The address crosses as `u64` |
| Q-A/6: broken registry | Keeps its streams until drop | Keep |
| Q-A/7: panic location | None until a log sink | Keep; see §5 |
| Q-A/8: other registry | Names a stream of this one | Accept; see §2 |
| Sequence number (ADR-009 rule 7) | None | Drop it from the ABI |

<Badge type="info" text="DESIGN" /> Reasons, item by item:

1. **Q-A/1.** The out pointer is already there, and the export always writes it ([FFI boundary](/engineering/core/ffi) §8.3). A fifth export costs a second lock and a second call. An extra parameter changes three signatures.
2. **Q-A/2.** One numbering for the C channel and the UniFFI error record (§5) gives one code table to keep stable. The numbers live in `rivqen_ffi::abi::status::error_number`. [Errors](/engineering/core/errors) §2 gets a column "FFI number" in S2. A code unknown to the table reads as 18 (`INTERNAL_ERROR`); the test `ffi_stream_error_numbers_cover_the_catalog` fails first.
3. **Q-A/3.** <Badge type="tip" text="FACT" /> No catalog code has the category `Cancelled` (`ErrorCode::category`). The facade gives an empty list for a closed session (core API §2 rule 5). Proposed FFI-02 text: "A handle is valid until `close`. A call on a closed handle gives a defined result: `CLOSED` in the byte channel, an empty action list in the control plane. It never crashes."
4. **Q-A/4.** H-174 permits a caller to pass fresh storage from `malloc` or `UnsafeMutableRawBufferPointer.allocate` to `rq_stream_read`. Only `OK` makes the first `out_len` bytes ready to read. A write still requires initialized input data.
5. **Q-A/5.** H-183 shares an `Arc<StreamRegistry>` between the engine and the `FfiStreamChannel` from `stream_channel()`. The channel supplies `address()` as a `u64`. Keep the channel alive through each native call with Kotlin `Reference.reachabilityFence` or Swift `withExtendedLifetime`. After engine shutdown or release the registry remains valid and stream calls give `CLOSED`. The JNI layer turns the `u64` back into a pointer; Miri does not run that code (R-4 of WP-09 S1). Not chosen: a process table of registries (INV-11, a global lock); the UniFFI object handle as the C argument (UniFFI internals).
6. **Q-A/6.** The memory of a broken registry is bounded by its capacity and the bound of each stream. A clear at the panic would touch a poisoned lock. The engine object closes with the registry (§5); the SDK drops it.
7. **Sequence number.** <Badge type="tip" text="FACT" /> A stream has one reader, and the bytes come out in the order of the calls ([Streaming](/engineering/core/streaming) §3, row "Order"). <Badge type="info" text="DESIGN" /> A number adds a field and detects no failure that the lock and the order do not prevent.

<Badge type="info" text="DESIGN" /> Two additions for S2:

1. **A read handle of a complete document.** `LoadDocument` gives a document that is complete in Rust and can be above the bound of a `DocumentStream` (`prefixBufferBytes + maxChunkBytes`). The registry gets a second kind of value: the complete `PageBytes`, read from an offset, with no second copy in Rust. The same four exports apply: `read` gives bytes then `END`; `write` gives `END`. The action record carries the length, so the iOS adapter can make one `Data` for `loadSimulatedRequest` (CAP-I-07). The S2 plan places it (in `rivqen-stream` or in `rivqen-ffi`).
2. **Capacity and memory.** The capacity of the registry follows the session bounds of the facade. The pending bytes of all streams are at most capacity × (`prefixBufferBytes` + `maxChunkBytes`). S2 sets the capacity, or adds a total byte budget, so that this product stays inside the memory budget ([resource limits](/engineering/core/resource-limits)).

<Badge type="info" text="DESIGN" /> Cost of the recommendation: none for S1 code; the FFI-02 text and the errors table change. Risk of the other choices: a process table breaks INV-11; a fifth export doubles the lock work per failure.

<Badge type="info" text="DESIGN" /> **S2 builds:** the registry in the engine object; `stream_channel()`; the read handle of a complete document with tests and fuzz steps; the capacity rule; the JNI functions over the four exports (as in the benchmark, with the L-1 refusal of a read-only direct buffer); the Swift wrapper over the header.

## 4. The write direction

<Badge type="tip" text="FACT" /> Host numbers of T-04 are in "Evidence: cost" above. Every write path copies each byte once. UniFFI Kotlin costs about 5 µs per call and 507 MiB of peak RSS at 16 KiB; its `&[u8]` reads from the start of a direct buffer, not from its position.

<Badge type="info" text="DESIGN" /> Options:

- **(a) C ABI write on both platforms (recommended by the benchmark lane).** Cost: the JNI write functions and the Swift pointer code. The Swift read path already needs the same pointer code. Risk: more `unsafe` glue (reviewed under SEC-22).
- **(b) UniFFI `&[u8]` on iOS only, C ABI on Android.** Saves the Swift write glue: UniFFI Swift is 1.6 to 1.9 times the C ABI time, one copy. Cost: two mechanisms for one function, two code paths in the lifecycle suite.
- **(c) UniFFI `&[u8]` on both.** Fails on the JVM cost (5 to 17 times the C ABI, the RSS growth) and on the direct-buffer position defect, which needs a `slice()` on every call.

<Badge type="info" text="DESIGN" /> **Recommendation: (a).** Where the bytes go:

1. Each `SendHttpRequest` record carries an input stream handle for its body.
2. The adapter writes each network chunk with `rq_stream_write`. `PENDING` means "full": the adapter stops the network read (backpressure, ADR-009 rule 6).
3. After a write, the adapter sends the event "body bytes available" with the request id. Under the engine lock, the FFI layer reads the input stream and gives the bytes to the facade as `HttpBodyChunk`. The facade API does not change.
4. Lock order: engine lock, then registry lock. The C exports take only the registry lock. So no call waits for two locks in the other order.
5. A legacy session that streams (CL-20) writes into its output stream in Rust. The FFI layer reads at most the free room of the output stream from the input stream, so the bytes stay in the input stream when the web view reads slowly. S2 proves the bound with a test.
6. The metric `ffi_copy_bytes` counts the bytes that the exports copy. `DocumentStream::copied_bytes` counts both sides of a stream ([Streaming](/engineering/core/streaming) §3); the Rust side is not a boundary copy.

<Badge type="info" text="DESIGN" /> Cost of the recommendation: one copy inside Rust per body byte (the drain into `HttpBodyChunk`), next to the one boundary copy. Risk of (b): two paths to test and to keep equal. Risk of (c): memory growth on the JVM and wrong bytes from a buffer with a position.

<Badge type="info" text="DESIGN" /> **S2 builds:** the input stream per request; the event "body bytes available"; the drain with the lock order; the JNI `writeDirect` and `writeArray` functions; the Swift write wrapper; the memory test with a slow reader (ADR-009 verification 3).

## 5. Panics and errors at the boundary

<Badge type="tip" text="FACT" /> DL-244: `catch_unwind` on every C and JNI export; UniFFI catches a panic in its scaffolding and the binding throws an internal error ([WP-09 S1](/engineering/plan/sprints/WP-09-S1) §1, researcher facts). A caught panic in the byte channel sets the broken flag of the registry (`crates/rivqen-ffi/src/abi/c.rs`, `guard`). [Error handling and logging](/engineering/architecture/errors-logging) §2.3 asks for `INTERNAL_ERROR` with the panic location (file and line) and a panic hook. `RivqenError` holds a code, a `Context` and a boxed cause; `Display` writes the code and the operation only ([Errors](/engineering/core/errors) §4). The context is not boxed (DL-239 (a)).

<Badge type="info" text="DESIGN" /> Options:

- **(a) One fail-closed engine (recommended).** Each UniFFI method of the engine object runs its body in its own `catch_unwind` too. A panic in any export or method sets one broken flag that the engine object and its registry share. The method gives a fixed result: no session, and one action "engine failed" with `INTERNAL_ERROR`. The SDK then loads each open navigation normally (it knows each URL) and drops the engine object. Every later call gives the same result; the byte channel gives `PANIC`. No panic location until a log sink exists (Q-A/7). Cost: a guard per method; one shared flag.
- **(b) The UniFFI catch only.** The binding throws an internal error. Cost: none in Rust. Risk: the type of the thrown error is NOT FOUND; each SDK call site must catch it; the registry stays usable after a control-plane panic.
- **(c) A panic hook for the location.** `std::panic` hooks are per process: the hook replaces the hook of the app or of another Rust library. Risk: global state (INV-11) and a change outside Rivqen.

<Badge type="info" text="DESIGN" /> **Recommendation: (a).** The error record for `Engine::new`, the store calls (§7) and the "engine failed" action:

| Field | Content |
|---|---|
| `number` | The catalog number (§3, Q-A/2) |
| `code` | The code text, for example `CONFIG_INVALID` |
| `category`, `fallback` | Closed enums of the catalog |
| `op` | The static operation name |
| `message` | The `Display` text: code and operation |
| `detail` | Optional safe names: the limit, the origin list and the index (DL-042) |

The cause (`Error::source`) never crosses (ADR-017). `RivqenError` boxes its context in S2 (DL-239 (a)); the record copies fields, so the box does not change the ABI.

<Badge type="info" text="DESIGN" /> Change of [Error handling and logging](/engineering/architecture/errors-logging) §2.3 (proposed text): "A caught panic becomes `INTERNAL_ERROR` with the name of the export or method. The location is recorded only through the log sink, and only when the human allows a panic hook." Cost of the recommendation: less data for a crash report. Risk of (b): an SDK that does not catch the internal error crashes the app (ERR-07). Risk of (c): a library that changes the panic behavior of the whole app.

<Badge type="info" text="DESIGN" /> **S2 builds:** the guard per method; the shared flag; the "engine failed" action; the error record; the box of the context; a panic-injection test for each export and each method (L-4).

## 6. The log sink

<Badge type="tip" text="FACT" /> The core writes no log today (DL-239 (a)). A sink must not walk `Error::source` (ADR-017). FFI-06: no callback into Kotlin or Swift for the main flow. DL-243: no callback while the engine lock is held. Errors-logging §2.4 asks for "origin + path template"; §4 says `SafeUrl` prints origin and path; DL-152 S-4 found that a path can hold a user id. A source of path templates: NOT FOUND.

<Badge type="info" text="DESIGN" /> Options:

- **(a) Pull: the SDK takes the log records (recommended).** The engine object keeps a bounded queue (proposal: 64 records and a counter of dropped records, ERR-09). The method `take_log(max)` gives them. Producers in S2: the FFI layer (a caught panic with the export name, a map defect, a full registry, a refused handle, a broken registry). Each record has the code, the operation, the session id, the generation, the request id and counts. Cost: a queue and a record type. No callback.
- **(b) A UniFFI callback interface only for logs.** The records still wait until the lock is released (DL-243), so (b) is (a) plus a callback. Risk: a sink that calls the engine from the callback (re-entry); the support of callback interfaces in 0.32.2 is NOT FOUND in the repository.
- **(c) No log in S2.** The SDK logs the codes of the `Result` and `EmitMetric` actions and the byte channel statuses. Cost: none now; a second ABI change when the sink comes (DL-246: one ABI change is cheaper than two).

<Badge type="info" text="DESIGN" /> **Recommendation: (a), with the URL form "origin only".** A log record has no path and no query; the session id and the request id tell two navigations of one origin apart (INV-18, DL-152 S-4). A keyed hash of the path is a crypto decision and needs a key; it is not proposed here. Log records of the core sessions (which check failed) need a new effect of the session engines; that is a later decision.

<Badge type="info" text="DESIGN" /> Cost of the recommendation: a small queue; less detail than a path. Risk of (b): re-entry and an unverified UniFFI feature. Risk of (c): a later ABI change and no record of FFI-level faults.

<Badge type="info" text="DESIGN" /> **S2 builds:** the record, the queue, `take_log`, the producers above, a marker test with planted URLs, cookies and page bytes.

## 7. The key port and the store

<Badge type="tip" text="FACT" /> The key port is the trait `rivqen_store::crypto::KeyProvider` with `data_key(partition)`, `delete_key(partition)` and `random(buf)`; every error is `STORAGE_UNAVAILABLE` (`crates/rivqen-store/src/crypto.rs`, [ADR-011](/engineering/architecture/adr/ADR-011-cache-encryption) §2). The driver is `FileStore<P: KeyProvider>` (`crates/rivqen-store/src/driver.rs`) behind the trait `StorageDriver` of `rivqen-cache`. A revoke deletes the key first, then commits (ADR-011 §4; tests `driver_revoke_shreds`, `driver_commit_revoke_with_a_failing_key_port_still_revokes`). The human chose a Rust driver with bundled SQLite (H-146). DL-248 asks the smoke test to run "one stored navigation".

<Badge type="info" text="DESIGN" /> Options:

- **(a) The store in the library, the key port as a UniFFI callback interface (recommended).** A store object, apart from the engine object, wraps `FileStore`. `CacheLookup` and `CommitCache` give a token; the SDK calls the store object with the token on its I/O thread; the result goes to the engine as a token event. Entry bytes never cross. The platform implements `data_key`, `delete_key` and `random` with the Android Keystore or the iOS Keychain (WP-10, WP-11). Cost: +1.2 MB per ABI for SQLite (H-146), the callback interface, more S2 scope. Risk: a callback under the lock of the store (an exception to FFI-06 for the key port only; the rule "the key port calls no Rivqen function"); callback interface support is NOT FOUND in the repository.
- **(b) The store in the library, keys pushed per call.** The SDK gives the keys of the partitions of a call and enough random bytes with each store call, and deletes the key itself before a revoke. No callback. Cost: the SDK must know which keys and how many random bytes a call needs. Risk: the revoke order of ADR-011 §4 moves out of the tested driver into two SDKs.
- **(c) No store in WP-09.** The SDK answers each lookup with "no entry" and drops each commit. Cost: a second ABI change in WP-10 or WP-11; the smoke test has no stored navigation. Risk: the token form is not tested before the SDKs need it.
- **(d) Platform drivers in Kotlin and Swift.** Not chosen by the human (H-146). Listed for completeness.

<Badge type="info" text="DESIGN" /> **Recommendation: (a).** It keeps the order of ADR-011 §4 inside the tested driver, keeps the page bytes of the cache in Rust (no copy, no `Vec<u8>` record), and fixes the form once. The store object has its own lock, so disk I/O never holds the engine lock or blocks the engine thread. Lock order: no lock of the engine and the store at the same time; both may take the lock of the shared table of pending tokens.

<Badge type="info" text="DESIGN" /> Cost of the recommendation: the SQLite size (+1.2 MB per ABI; Q-D), one callback interface, a larger S2. Risk of (b): two SDKs implement a security order. Risk of (c): a second ABI change and a smoke test without the cache.

<Badge type="info" text="DESIGN" /> **S2 builds:** the store object with `recover` at open; the tokens of lookup and commit; the key port interface with a host implementation in the Kotlin and Swift tests; the `fulltest` step for H-154 (R-7); the size per ABI for RSK-10.

## 8. Facade additions that cross the ABI

<Badge type="tip" text="FACT" /> DL-246 puts into WP-09 the reload call (CR-5), the memory-pressure action and the ABI version check (FFI-08). The bridge patch waits for Q-C (the human). Today `on_memory_pressure` returns `Vec<Action>` with no session handle, and no ABI version exists in code.

<Badge type="info" text="DESIGN" /> Options:

- **(a) The S2 set (recommended).**
  1. `reload(now, session)`: the same id with the next generation (FSM-01); the legacy refresh; an old handle then gives an empty list.
  2. `on_memory_pressure` returns `{ session, actions }` groups, as `on_partition_changed` does. It fails the sessions that buffer a body (`MEMORY_BUDGET_EXCEEDED`, a normal load; DL-238 L-3).
  3. No FFI variant for `ApplyDataPatch` until Q-C. The map fails closed on it (§1 rule 3).
  4. An ABI version: one `u32` in the header (`RQ_ABI_VERSION`) and in a UniFFI function, with a bit for the feature `legacy`. `new` compares it with the value of the SDK. A mismatch gives `CONFIG_INVALID` with a cause that names the two numbers: no engine, normal loads.
- **(b) Only the ABI version now.** Cost: reload and the memory action come with a second ABI version.
- **(c) The S2 set and the bridge patch.** Depends on Q-C; the consumer is the JS bridge of WP-12 and WP-13.

<Badge type="info" text="DESIGN" /> **Recommendation: (a).** Why `CONFIG_INVALID`: [Errors](/engineering/core/errors) §2 already says "no engine; load pages normally" for a bug of the host app, and a mixed build is one. Its text then names the ABI mismatch. Cost: a facade signature change (`on_memory_pressure`) and two new calls. Risk of (b): two ABI changes in one work package. Risk of (c): a variant with no consumer.

<Badge type="info" text="DESIGN" /> **S2 builds:** `Engine::reload` and the new `on_memory_pressure` in `rivqen-core` with property tests; the map in `rivqen-ffi`; the ABI version in the header, the UniFFI function and the header test.

## Proposed decision of ADR-009

<Badge type="info" text="DESIGN" /> This record proposes that the human accepts ADR-009 **option 1 (pull into a buffer of the caller)** with these answers to its open items:

| ADR-009 item | Proposed answer |
|---|---|
| Rule 3, the "no bytes yet" code | `PENDING` (2) |
| Rule 5, errors | `FAILED` (−2) with the catalog number in the out value; never `END` |
| Rule 7, the sequence number | No sequence number in the ABI |
| The write call | `rq_stream_write` on both platforms (§4) |
| Consequence "WP-09 measures the direction into the core" | Done on the host (T-04); the emulator and simulator run is S3 (H-165) |

## Summary

<Badge type="info" text="DESIGN" />

| Point | Recommended option |
|---|---|
| 1 Control plane | A mapping layer and one engine object |
| 2 Handles | Session record, `u64` stream handle, one owner |
| 3 Byte channel | The T-06 channel with the table of §3 |
| 4 Write direction | C ABI on both platforms |
| 5 Panics, errors | One fail-closed engine; the error record |
| 6 Log sink | Pull; origin only |
| 7 Key port, store | Store in the library; key port callback |
| 8 Facade additions | Reload, grouped memory action, ABI version |

## Decision

<Badge type="info" text="DESIGN" /> **Accepted (2026-12-01, the human), with the recommended option of every point:**

- **H-171**, points 1 to 6 as one package: own closed UniFFI records and one engine object with a `Mutex`; `Now` as a record; the session handle as a record `{ id, generation }` and the stream handle as `u64`; the T-06 byte channel as the ABI of ADR-009 (with ADR-009 Accepted); the C ABI write on both platforms; a caught panic closes the engine with `INTERNAL_ERROR`, no panic hook; the log queue `take_log` with no callback and the origin only in log records.
- **H-172**, point 7: `rivqen-store` is in the FFI library in WP-09, behind its own store object and lock; the key port `KeyProvider` is a callback interface of the platform, the one exception to FFI-06, and it calls no Rivqen function.
- **H-173**, point 8: `reload`, the grouped `on_memory_pressure` that fails the buffering sessions, and the ABI version check of FFI-08 in S2; the bridge patch (Q-C) moves to WP-12, and the FFI map fails closed on `ApplyDataPatch`.

## Consequences

<Badge type="info" text="DESIGN" /> The human took every recommendation (H-171 to H-173):

- Easier: document and cache bytes never use UniFFI; one numbering of errors; one fail-closed path after a panic; the SDK gets one engine object, one store object and four C functions.
- Harder: S2 grows (mirror types, the store object, the key port, the drain of the input streams). The SDK wrappers of WP-10 and WP-11 must keep the engine object alive during C calls and keep handles inside their engine.
- Pages that change in S2: [FFI boundary](/engineering/core/ffi) §1 (its recommendation is older than ADR-002), §2 (FFI-02, FFI-06 exception for the key port), §4 (the error record); [Errors](/engineering/core/errors) §2 (the FFI numbers, the `CONFIG_INVALID` text); [Error handling and logging](/engineering/architecture/errors-logging) §2.3 and §2.4; [Core API](/engineering/core/api) §1; [Data model](/engineering/core/data-model) §5; [Streaming](/engineering/core/streaming) §2.
- Dependencies: `uniffi` =0.32.2 and the `jni` crate in `rivqen-ffi` (H-164); `rivqen-core` and `rivqen-store` as dependencies of `rivqen-ffi`; SQLite in the mobile library (H-146).

### Not decided by this record

- Which RQP bytes may reach the web view before the checks end (Q-B, [ADR-018](/engineering/architecture/adr/ADR-018-streamed-delivery)). The ABI of §3 carries a streamed RQP document without a change.
- The bridge patch to a page that shows S (Q-C).
- A size budget of the native library per ABI (Q-D).
- How the SDK packages take the generated bindings (WP-10, WP-11; DL-247), and one artifact or two for legacy (ADR-016, WP-21).
- The key wrap on the platforms (ADR-011, WP-10, WP-11).
- A keyed hash of the URL path in logs.

## Verification

<Badge type="danger" text="GATE" /> WP-09 proves the decision before the close (DL-248, H-166):

1. **Lifecycle suite** in three layers (Rust `crates/rivqen-ffi/tests/ffi_lifecycle_*.rs`, Kotlin on the host JVM, Swift on the Mac host): open → events → close; cancel; reload and an old generation; a second close; every call on a closed handle and on a closed engine object; a stream read after the end, after an error and after close; an error is never `END`; a panic in each export and each UniFFI method (L-4); two threads (the engine dispatcher and a web view reader); two engine objects in one process; no handle leak (a counter per handle type).
2. **Miri** with `-Zmiri-strict-provenance` on the handle table, the byte channel, the read handle of a complete document and the Rust-only parts of the engine object (`fulltest` group `miri`).
3. **Header test** `ffi_header_*`: every status, catalog number, export, pointer contract and the ABI version constants (`RQ_ABI_VERSION_BASE`, `RQ_ABI_LEGACY_BIT`) equal in Rust and in `rivqen_stream.h`.
4. **Fuzz:** `ffi_byte_channel` with steps for the read handle of a complete document and the drain of an input stream; `session_events` unchanged; 10 minutes per target at the sprint close, 1 hour at the acceptance (H-144).
5. **Map tests:** every core variant of today maps; an unknown variant fails closed; a marker scan of the generated Kotlin and Swift records and of the log records.
6. **Memory:** with a reader that does not read, the pending bytes of the input and output streams stay inside the bound (ADR-009 verification 3).
7. **Measurements:** the copy count per direction and the quiet emulator and simulator run (H-165); the stripped size per ABI (RSK-10, Q-D).

## Related

- [ADR-002](/engineering/architecture/adr/ADR-002-ffi-technology), [ADR-009](/engineering/architecture/adr/ADR-009-streaming-abi), [ADR-018](/engineering/architecture/adr/ADR-018-streamed-delivery), [ADR-011](/engineering/architecture/adr/ADR-011-cache-encryption), [ADR-017](/engineering/architecture/adr/ADR-017-errors-logging), [ADR-001](/engineering/architecture/adr/ADR-001-core-boundaries), [ADR register](/engineering/architecture/adr/)
- [FFI boundary](/engineering/core/ffi), [Core API](/engineering/core/api), [Data model](/engineering/core/data-model), [Errors](/engineering/core/errors), [Streaming](/engineering/core/streaming), [Resource limits](/engineering/core/resource-limits)
- [Error handling and logging](/engineering/architecture/errors-logging), [Invariants](/engineering/architecture/invariants), [Storage and memory](/engineering/cache/storage)
- [WP-09 S1](/engineering/plan/sprints/WP-09-S1) (Q-A to Q-D), [WP-08 S4](/engineering/plan/sprints/WP-08-S4) (H-161, H-162), [WP-07 S1](/engineering/plan/sprints/WP-07-S1) (H-146, R-5), [Decision log](/engineering/plan/decision-log) (DL-234, DL-239, DL-242 to DL-250)
