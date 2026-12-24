# Work packages

This is the development plan of Rivqen, split into **work packages (WP)**. A work package is a unit of work with one owner role, clear inputs, deliverables and acceptance criteria. Each WP is one stream of work. Issues are created inside a WP with the [task template](https://github.com/robotoss/rivqen/blob/main/.github/ISSUE_TEMPLATE/task.yml).

**Status:** <Badge type="info" text="DESIGN" /> Sizes are relative (S < M < L < XL), not calendar estimates.

[[toc]]

## 1. Overview

| WP | Name | Phase | Owner role | Depends on | Size | State |
|---|---|---|---|---|---|---|
| [WP-00](#wp-00) | Documentation and governance | P0 | Integrator | — | M | **Done** |
| [WP-01](#wp-01) | Upstream evidence | P0–P1 | Source archaeologist | WP-00 | L | **Done (merged 2026-11-08, #8)** — P0 part done; client part (H-110): [S1](/engineering/plan/sprints/WP-01-S1) closed and merged (2026-11-06, #7: client traces, Q-02, D-20…D-52); [S2](/engineering/plan/sprints/WP-01-S2) closed and merged (2026-11-08, #8: client part of the fixtures, 104 canonical client fixtures, 60 Android overrides, function fixtures) |
| [WP-02](#wp-02) | Golden fixtures and conformance runner | P1 | Protocol designer | WP-01 | L | **Done (merged 2026-10-31, #5)** ([S1](/engineering/plan/sprints/WP-02-S1), [S2](/engineering/plan/sprints/WP-02-S2) closed) |
| [WP-03](#wp-03) | Rust reference server (oracle) | P1 | Backend engineer | WP-02 | M | **Done (merged 2026-11-04, #6)** ([S1](/engineering/plan/sprints/WP-03-S1), [S2](/engineering/plan/sprints/WP-03-S2) closed; gate G1 passed) |
| [WP-04](#wp-04) | Platform feasibility spikes | P2 | Android + iOS engineers | WP-01 | L | **Done (merged 2026-11-09, #9)** — [S1](/engineering/plan/sprints/WP-04-S1), [S2](/engineering/plan/sprints/WP-04-S2), [S3](/engineering/plan/sprints/WP-04-S3) closed (2026-11-09); gate **G2** passed (H-137); ADR-002 and ADR-003 accepted (H-135, H-136) |
| [WP-05](#wp-05) | Core workspace, data model, errors, testkit | P3 | Rust core engineer | WP-02 | M | **Done (merged 2026-11-12, #10)** — [S1](/engineering/plan/sprints/WP-05-S1), [S2](/engineering/plan/sprints/WP-05-S2) closed (2026-11-11); ADR-001 and ADR-017 accepted (H-139, H-140); error code `CONFIG_INVALID` (H-141) |
| [WP-06](#wp-06) | Template engine | P3 | Rust core engineer | WP-05 | M | **Done (merged 2026-11-15, #11)** — [S1](/engineering/plan/sprints/WP-06-S1) closed (2026-11-12), [S2](/engineering/plan/sprints/WP-06-S2) closed (2026-11-14); H-142…H-144 |
| [WP-07](#wp-07) | Cache engine | P3 | Rust core engineer | WP-05 | L | **Done** (merged 2026-11-23, #13) — [S1](/engineering/plan/sprints/WP-07-S1) closed 2026-11-18 (pure logic); [S2](/engineering/plan/sprints/WP-07-S2) closed 2026-11-22 (reference driver, encryption); H-146…H-148, H-150…H-155; ADR-004 and ADR-011 Accepted; `main` with the dependency updates is merged in (H-155) |
| [WP-08](#wp-08) | Session state machine and diff | P3 | Rust core engineer | WP-06, WP-07 | L | **Done** (merged 2026-11-30, #14) — [S1](/engineering/plan/sprints/WP-08-S1) closed 2026-11-24 (legacy wire codec, diff, URL parser, fixture exchanges); [S2](/engineering/plan/sprints/WP-08-S2) closed 2026-11-24 (the legacy session; all 106 canonical legacy client fixtures pass); [S3](/engineering/plan/sprints/WP-08-S3) closed 2026-11-29 (the RQP navigation; 152 of 153 RQP client fixture results, H-159 the one exception); [S4](/engineering/plan/sprints/WP-08-S4) closed 2026-11-30 (the RQP event loop, the deadlines, the facade `rivqen_core::Engine`, the FSM property tests, the 1 h fuzz runs, the full documentation check); H-156…H-162 |
| [WP-09](#wp-09) | Streaming and FFI | P3 | Rust core engineer | WP-04, WP-08 | L | **Done, MR open** — kickoff 2026-11-30, [S1](/engineering/plan/sprints/WP-09-S1) closed 2026-12-01 (the document stream `rivqen-stream`, the handle table and the C ABI byte channel of `rivqen-ffi` under Miri, the stop calls, the RQP page fields of H-169; ADR-009, ADR-018 and ADR-019 Accepted); [S2](/engineering/plan/sprints/WP-09-S2) closed 2026-12-17 (the control plane `FfiEngine`, the store `FfiStore`, `reload` and `CacheFailed`, the stream channel, the host suites); [S3](/engineering/plan/sprints/WP-09-S3) closed 2026-12-23 (Android `.so` and iOS XCFramework builds with a size budget, the lifecycle cases and the smoke test on an Android emulator and an iOS simulator, 1 h fuzz runs, the `unsafe` review, the canonical store root); H-164…H-190 |
| [WP-10](#wp-10) | Android SDK | P5 | Android engineer | WP-09 | XL | Planned |
| [WP-11](#wp-11) | iOS SDK | P5 | iOS engineer | WP-09 | XL | Planned |
| [WP-12](#wp-12) | Web core, React adapter, JS bridge | P6 | Web engineer | WP-09, WP-13 | L | Planned |
| [WP-13](#wp-13) | Node.js server SDK | P4 | Backend engineer | WP-02 | M | Planned |
| [WP-14](#wp-13) | Java server SDK | P4 | Backend engineer | WP-02 | M | Planned |
| [WP-15](#wp-13) | PHP server SDK | P4 | Backend engineer | WP-02 | M | Planned |
| [WP-16](#wp-16) | Transport extensions (realtime, dictionary compression) | P8 | Protocol designer | WP-10, WP-11 | L | Planned |
| [WP-17](#wp-17) | Rivqen protocol (RQP) specification | P1 | Protocol designer | WP-00 | L | **Done (merged 2026-10-20, #3)** ([S1](/engineering/plan/sprints/WP-17-S1)…[S6](/engineering/plan/sprints/WP-17-S6) closed) |
| [WP-18](#wp-18) | Security engineering | P0–P7 | Security engineer | — (continuous) | L | Planned |
| [WP-19](#wp-19) | Test infrastructure, benchmarks, observability | P1–P7 | Performance engineer | WP-02 | L | Planned |
| [WP-20](#wp-20) | CI/CD and supply chain | P1–P7 | Integrator | WP-05 | M | Planned |
| [WP-21](#wp-21) | Release, packaging, legal and brand | P7 | Release owner | WP-20 | M | Planned |
| [WP-22](#wp-22) | Demos and examples | P1–P6 | Platform engineers | WP-17 (server demo), WP-10…12 | M | **Server demo started** |
| [WP-23](#wp-23) | Legacy modules, migration tool, end of life | P3–P9 | Protocol designer | WP-02, WP-05 | M | Planned |
| [WP-24](#wp-24) | AI development foundation | P0 → P1 bridge | Architect | WP-00 | S | **Done** |

## 2. Dependency map

The diagram shows the main dependencies between work packages. Continuous WPs (WP-18, WP-19, WP-20) are not shown.

```mermaid
flowchart TD
  W01[WP-01 Evidence] --> W02[WP-02 Fixtures]
  W01 --> W04[WP-04 Spikes]
  W02 --> W03[WP-03 Oracle]
  W02 --> W05[WP-05 Core base]
  W02 --> W13[WP-13..15 Servers]
  W05 --> W06[WP-06 Template]
  W05 --> W07[WP-07 Cache]
  W06 --> W08[WP-08 FSM + diff]
  W07 --> W08
  W08 --> W09[WP-09 Stream + FFI]
  W04 --> W09
  W09 --> W10[WP-10 Android]
  W09 --> W11[WP-11 iOS]
  W09 --> W12[WP-12 Web + React]
  W13 --> W12
  W17[WP-17 RQP spec] --> W02
```

## 3. Work package details

### WP-00 — Documentation and governance {#wp-00}

| Field | Content |
|---|---|
| Goal | One source of truth for design, plan and decisions. |
| Deliverables | This site; style guide; ADR register; work-package plan; risk register; open questions; contribution and security policies. |
| Acceptance | Site builds and deploys; every page has status labels; diagrams readable at 375 px; reviewed by the architecture lead. |
| Status | **Done.** Site published from `main`; all acceptance items met. Later pages are maintained by the WP that owns the topic. |

### WP-01 — Upstream evidence {#wp-01}

| Field | Content |
|---|---|
| Goal | Describe legacy protocol as observable behavior, with evidence, before any code. |
| Inputs | Upstream at the pinned SHA; upstream wiki. |
| Tasks | 1. Write `evidence/source-manifest.lock` (SHA, file hashes, licenses). 2. Finish the behavioral audit per module (started in M1). 3. Build and run upstream server samples in an isolated lab. 4. Capture HTTP traces for the four outcomes in Quick and Standard modes on an old Android emulator. 5. List divergences between implementations. |
| Deliverables | Evidence tables in [Protocol](/engineering/protocol/) pages; captured traces; divergence list; questions for the architecture lead. |
| Acceptance | Every header, `cache-offline` value, marker rule, hash rule and result code has a source reference or is marked NOT FOUND. |
| Rules | Clean-room: no upstream code copied. |

### WP-02 — Golden fixtures and conformance runner {#wp-02}

| Field | Content |
|---|---|
| Goal | Machine-checkable truth for every implementation. |
| Deliverables | `fixtures/legacy/*` (≥ 17 fixtures, see [Golden fixtures](/engineering/protocol/fixtures)); `fixtures/malformed/*`; `server/conformance` runner (language-neutral, HTTP-level). |
| Acceptance | Each fixture records upstream SHA and source references; the runner tests a server by URL; ADR-005 accepted. |

### WP-03 — Rust reference server {#wp-03}

| Field | Content |
|---|---|
| Goal | An oracle server that passes all fixtures and serves the conformance lab. |
| Deliverables | `server/rust-reference` binary (own HTTP/1.1 reader on `std`, H-113; conformance mode and a static site mode, H-114) and container image (`scratch`, static musl binary, pinned by digest, H-115). |
| Acceptance | 100 % of legacy fixtures pass; all divergence profiles selectable by configuration; for G1 also all RQP `P` cases and the malformed suite, by URL through `server/conformance`. |
| Status | **Done (merged 2026-11-04, #6).** [S1](/engineering/plan/sprints/WP-03-S1): the reference server passes RQP, the four legacy profiles and the malformed suite by URL (gate G1 passed, H-116). [S2](/engineering/plan/sprints/WP-03-S2): container image (H-115), site mode (H-114), hardening, control token (H-117), 29 RQP cases for the open inputs. Page: [Reference server](/engineering/server/reference). |

### WP-04 — Platform feasibility spikes {#wp-04}

| Field | Content |
|---|---|
| Goal | Prove what each platform can do with public APIs. |
| Tasks | 1. Android: `shouldInterceptRequest` + bridge stream; early fetch; redirect, SSL, cookie and partial-response behavior. 2. iOS: prototypes IOS-P1, P2, P3 (+ `loadSimulatedRequest`); cookies, origin, CSP, Service Worker, history, first render. 3. FFI microbenchmark: UniFFI vs C ABI for 1 MiB in 16 KiB chunks. 4. Cookie sync tests for `HttpOnly`, `Secure`, `SameSite`. |
| Deliverables | Prototype apps; `ios-parity-matrix.md`; benchmark report; ADR-002, ADR-003, ADR-009, ADR-014. |
| Acceptance | Each capability marked supported / conditional / impossible with public APIs, with screen recordings and traces. |

### WP-05 — Core workspace, data model, errors, testkit {#wp-05}

| Field | Content |
|---|---|
| Goal | The base of the Rust core. |
| Deliverables | Cargo workspace; `rivqen-core` facade skeleton; data model types; error types; `rivqen-testkit` with fixture loader, fake clock and fake transport; `rivqen-proto` crate (RQP types, manifest, patch and header parsing, checked against `fixtures/rqp/protocol`; moved from WP-17); CI for Rust. |
| Acceptance | `cargo test` runs fixtures as data; `#![forbid(unsafe_code)]` in all crates except `rivqen-ffi`. |
| Note | The root workspace excludes `server/rust-reference` and `tools/rqp-markup/rust`: both keep their own workspace (DL-084). |
| Status | **Done (merged 2026-11-12, #10).** [S1](/engineering/plan/sprints/WP-05-S1) and [S2](/engineering/plan/sprints/WP-05-S2) closed (2026-11-11): workspace of five crates, data model and error catalog (19 codes), RQP codecs and delta checks, test kit, `rivqen-core` facade skeleton, four fuzz targets; 330 tests. ADR-001 and ADR-017 accepted (H-139, H-140). |

### WP-06 — Template engine {#wp-06}

| Field | Content |
|---|---|
| Goal | Exact legacy marker parsing and template/data split, bounded and fuzzed. |
| Deliverables | `rivqen-template`, `rivqen-integrity` (SHA-1 for legacy, SHA-256). |
| Acceptance | All marker fixtures pass; round-trip property holds; fuzz target clean for the agreed time; limits enforced. |
| Scope note | H-142: also the document part of the 104 RQP client fixtures of the ledger (manifest locator and head walk, `split_rqp` of the full and the patched document, patch content and attribute rule); the end-to-end outcome is WP-08. Canonical legacy profile only (DL-159); `diff_v1` goes to WP-08 (DL-160). "Agreed time" of the fuzz item: 1 h per target, one target at a time (H-144). |
| Status | **Done (merged 2026-11-15, #11).** [S1](/engineering/plan/sprints/WP-06-S1) closed (2026-11-12): canonical legacy split and rebuild with SHA-1, port of the RQP markup analysis, legacy golden tests, three fuzz targets. [S2](/engineering/plan/sprints/WP-06-S2) closed (2026-11-14): manifest locator and full document checks, build and check of the patched document, patch content and attribute rule; the document part of the 104 ledger fixtures passes; four fuzz targets ran 1 h each without a crash (H-144). Acceptance evidence: [S2](/engineering/plan/sprints/WP-06-S2) §4. Open for the human: the size rule of the full document F ([S2](/engineering/plan/sprints/WP-06-S2) §5). |

### WP-07 — Cache engine {#wp-07}

| Field | Content |
|---|---|
| Goal | Partitioned, atomic, quota-bound cache with RFC 9111 and legacy policy. |
| Deliverables | `rivqen-cache`; storage driver interface; reference file + SQLite driver; ADR-004, ADR-011. |
| Acceptance | Fault-injection tests (kill at every step) pass; multi-partition tests pass; policy matrix tests pass. |
| Scope note | The driver is the crate `rivqen-store`, outside the dependency graph of `rivqen-core` (DL-180), with bundled SQLite (H-146). "Kill at every step": a fault model on a fake store, and real stops (in-process and `SIGKILL`) on the driver (DL-181). The policy matrix is a data file with the source of each expected value (DL-182). Encryption on the host with XChaCha20-Poly1305 and a test key provider (H-147); the platform key wrap is WP-10 and WP-11. The session use of the cache, the URL parser and the end-to-end run of the legacy and ledger client fixtures are WP-08 (DL-187). |
| Status | **Done (merged into `main` 2026-11-23, #13).** [S1](/engineering/plan/sprints/WP-07-S1) closed 2026-11-18: `rivqen-cache` (key, partition rules, field parsers, freshness and store policy with a policy matrix, transactions, quotas), the driver interface and the fake store with the fault model. [S2](/engineering/plan/sprints/WP-07-S2) closed 2026-11-22: the reference driver `rivqen-store` (sealed entry files, SQLite metadata, recovery, XChaCha20-Poly1305 with a key port), the driver contract suite and the `SIGKILL` table on the driver, the consent rule of H-150. ADR-004 and ADR-011 are Accepted (H-152, H-153). The test API of `rivqen-store` is the feature `test-support` (H-154). `main` with the dependency updates of `chore/deps-2026-11` is merged in, and the full repository run passed on it (H-155). Follow-ups for WP-08, WP-09, WP-10, WP-11, WP-18 and WP-19: [S2 record](/engineering/plan/sprints/WP-07-S2) §5 and DL-214. |

### WP-08 — Session state machine and diff {#wp-08}

| Field | Content |
|---|---|
| Goal | The deterministic session FSM for legacy Quick and Standard behavior, plus the diff engine. |
| Deliverables | `rivqen-session`, `rivqen-proto-legacy`, `rivqen-diff`; also `rivqen-url` (H-156, DL-218) and the facade `rivqen_core::Engine` over both sessions (H-161, H-162). |
| Acceptance | Every canonical legacy client fixture (`case.json` and `expected.json`, DL-110) gives its expected result; FSM property tests (cancel, stale generation, interleavings) pass. |
| Scope note | DL-215: the 104 canonical legacy client fixtures, `result` of the 153 RQP client fixtures of the ledger (H-142) and the legacy function fixtures; the 60 `legacy-android` overrides are not run. A new crate `rivqen-url` on the crate `url` (H-156, DL-218). Three sprints: foundations, the legacy session, the RQP session and the close. Not in WP-08: streaming and the FFI form (WP-09), cookies and the WebView (WP-10, WP-11), push and the order of patches (WP-16, RSK-04). |
| Status | **Done (merged into `main` 2026-11-30, #14).** [S1](/engineering/plan/sprints/WP-08-S1) closed 2026-11-24: `rivqen-proto-legacy`, `rivqen-diff`, `rivqen-url`, the stored exchanges of the client fixtures, the size rule of F (H-158). [S2](/engineering/plan/sprints/WP-08-S2) closed 2026-11-24: the legacy session in `rivqen-session` (Quick and Standard, H-160); all 106 canonical legacy client fixtures pass. [S3](/engineering/plan/sprints/WP-08-S3) closed 2026-11-29: the RQP navigation and the cache record of an RQP snapshot; 152 of 153 RQP client fixture results, 0 differences (H-159). [S4](/engineering/plan/sprints/WP-08-S4) closed 2026-11-30: the event loop of the RQP session, the deadlines of both sessions, the facade `rivqen_core::Engine` over both protocols (H-161, H-162), the FSM property tests, the fuzz target `session_events`, 1 h fuzz runs of the four WP-08 targets with no crash, 2119 core tests, mutation 97.7 % on the S4 diff (every non-equivalent mutant killed), the full documentation check (H-145); DL-234…DL-238. Acceptance evidence: [S4](/engineering/plan/sprints/WP-08-S4) §4 |
| Inputs from WP-06 | [WP-06 S2](/engineering/plan/sprints/WP-06-S2) §5: `diff_v1` and the function fixtures `diff` and `etag` (DL-160); a `Rebuilt` type for `render_v1` (S1-5, DL-169); the end-to-end outcome of the 104 RQP client fixtures (H-142); the session builds `TemplateLimits` from the checked `EngineConfig` (DL-163); the UTF-8 check of manifest and patch §1.7 item 6 before `read_full_document`, as an exit criterion (S2-3, DL-177); the ledger test helpers move to `rivqen-testkit`; the size rule of F ([Q-25](/engineering/plan/open-questions)); the test `model_error_catalog_matches_errors_md` reads the code table of [errors](/engineering/core/errors) §2 (DL-179). |
| Inputs from WP-07 | [WP-07 S2](/engineering/plan/sprints/WP-07-S2) §5, DL-214: every session write sets `Preconditions::request` (`Some`), with a test; an early read of the epochs before a `Replace`; batched or limited `touch` calls; a revoke or a clear of all sites that gives `STORAGE_UNAVAILABLE` runs again; the quota plan (`plan_eviction`) with `list`; a credentialed delta result uses `store_decision` with `Protocol::Rqp` (DL-199, DL-207); item-count limits when a real page reaches the 1 MiB row limit (DL-211); the order of the size checks against the epoch checks of a `Replace` (DL-214 a); Q-26 and Q-28 at the kickoff; [WP-07 S1](/engineering/plan/sprints/WP-07-S1) §5 |

### WP-09 — Streaming and FFI {#wp-09}

| Field | Content |
|---|---|
| Goal | Bounded document streaming and the stable ABI for Kotlin and Swift. |
| Deliverables | `rivqen-stream`, `rivqen-ffi`; generated bindings; Android `.so` and iOS XCFramework builds, run on the development host with `tools/fulltest.sh` (H-166; the CI jobs are WP-19 and WP-20). |
| Acceptance | FFI lifecycle suite passes; Miri passes on handle code; smoke test runs on an Android emulator and an iOS simulator. |
| Scope note | The human decided at the kickoff (2026-11-30): `uniffi` =0.32.2 in the product crate with the license exceptions (H-164); a quiet run on the emulator and the simulator closes the check of ADR-002, device numbers are a benchmark item of WP-19 (H-165); the builds, Miri and the smoke test run on the development host, not in CI (H-166). The lifecycle suite and the smoke test are defined in DL-248. Three sprints (DL-241). Open for the human: the ABI record with ADR-009 (Q-A), streaming against the RQP checks (Q-B), the bridge patch (Q-C), a size budget (Q-D): [S1](/engineering/plan/sprints/WP-09-S1) §1 |
| Status | **Done, MR open.** Kickoff 2026-11-30 on `wp/WP-09`; [S1](/engineering/plan/sprints/WP-09-S1) closed 2026-12-01: `rivqen-stream`, the handle table and the C ABI byte channel of `rivqen-ffi` (Miri, fuzz), the public stop calls, the RQP page fields (H-169), 2314 core tests, mutation 97.5 % on the sprint diff. The human decided the ABI (ADR-019, H-171 to H-173) and streamed delivery (ADR-018, H-170). [S2](/engineering/plan/sprints/WP-09-S2) closed 2026-12-17: the UniFFI control plane `FfiEngine`, the store object `FfiStore` with the key port, `reload`, memory pressure and `CacheFailed` in the core, one page field filter, the byte channel with `read_uninit`, the input drain and the shared `FfiStreamChannel` (H-183), the bindings and the lifecycle suites on the host JVM and Swift on Linux; 2475 tests, mutation 86.6 % on the sprint diff and every survivor of the critical modules killed or explained; review findings fixed (H-183 to H-185, DL-273, DL-274). [S3](/engineering/plan/sprints/WP-09-S3) closed 2026-12-23: the Android `.so` (arm64-v8a, x86_64) and the iOS XCFramework builds with a size budget (H-190); on the Mac, the lifecycle tests (390) and the smoke test pass on an Android emulator (API 37) and the smoke test (11 checks) on an iOS 27.1 simulator; the quiet benchmark (indicative); three fuzz targets 1 h each without a crash; the `unsafe` review (DL-278); the store opens under a linked app directory (H-188, DL-279). The acceptance is met (S3 §4). The release build with NDK r30 moves to the release WP (H-189). Next: the human merges the MR |
| Inputs from WP-07 | [WP-07 S2](/engineering/plan/sprints/WP-07-S2) §5, DL-212 (f), H-154: the test API of `rivqen-store` is the feature `test-support` (H-154): an FFI build must not turn it on; the platform form of the key port (`KeyProvider`) |
| Inputs from WP-08 | [WP-08 S4](/engineering/plan/sprints/WP-08-S4) §5, DL-238, DL-234: the outcome `TemplateChanged` only for a usable S (CR-3, a flag in the RQP result effect); a reload call of the facade (CR-5: the FSM-01 generation, the legacy refresh); the action at memory pressure (fail the sessions that buffer a body); public `stop` calls of the two session engines; streaming of the document replaces the buffered body (`max_document_bytes`); the bridge patch to a page that shows S (DL-234); the documentation check again for the pages that WP-09 changes (H-145); the structured log sink, the URL form in logs (DL-152 S-4) and the box for the context of `RivqenError` (ADR-017 follow-up, DL-239) |

### WP-10 — Android SDK {#wp-10}

| Field | Content |
|---|---|
| Goal | Kotlin SDK with WebView integration. |
| Deliverables | `sdk/android`: engine, session factory, WebView controller, request interceptor, bridge (WebMessageListener), cache directory, metrics; consumer R8 rules. |
| Acceptance | Requirements `A-01`…`A-10` pass; Android E2E suite passes on the device matrix. |
| Inputs from WP-07 | [WP-07 S2](/engineering/plan/sprints/WP-07-S2) §5, DL-214 (h): the root directory of the store is used by the store only; the key port wraps the data keys with the Android Keystore and the iOS Keychain (ADR-011 §2; WP-11 the same); a locked key store gives `STORAGE_UNAVAILABLE` |

### WP-11 — iOS SDK {#wp-11}

| Field | Content |
|---|---|
| Goal | Swift SDK with WKWebView integration using the strategy chosen in ADR-003. |
| Deliverables | `sdk/ios`: engine actor, session, WebView controller, message handlers, Keychain integration, privacy manifest. |
| Acceptance | iOS requirements pass; iOS E2E suite passes; limits documented in the support matrix. |
| Inputs from WP-07 | [WP-07 S2](/engineering/plan/sprints/WP-07-S2) §5, DL-214 (h): the same as WP-10: a root directory that only the store uses; the key port wraps the data keys with the iOS Keychain (`ThisDeviceOnly`, ADR-011 §2); a locked key store gives `STORAGE_UNAVAILABLE`, and a revoke runs again when the key store opens |

### WP-12 — Web core, React adapter, JS bridge {#wp-12}

| Field | Content |
|---|---|
| Goal | Safe in-page updates and React integration. |
| Deliverables | `@rivqen/web-core`, `@rivqen/react`, `@rivqen/ssr`, `@rivqen/next`; bridge schema; SSR demo. |
| Acceptance | React SSR suite passes; bridge security tests pass; works under a strict CSP. |

### WP-13 / WP-14 / WP-15 — Server SDKs {#wp-13}

| Field | Content |
|---|---|
| Goal | Native-language server middleware for Node.js, Java and PHP. |
| Order | Node.js first (closest to the React demo), then Java, then PHP. |
| Deliverables | Packages with framework adapters (see [Server SDKs](/engineering/server/)); docs; examples. |
| Acceptance | Full conformance suite passes, directly and through the proxy lab. |

<span id="wp-14"></span><span id="wp-15"></span>

### WP-16 — Transport and realtime {#wp-16}

| Field | Content |
|---|---|
| Goal | HTTP/3 measurements, WebSocket push, WebTransport experiment, dictionary compression (ADR-013). |
| Deliverables | Realtime channel protocol; client and server support; chaos suite; ADR-007. |
| Acceptance | No functional loss when channels fail; device capability matrix published. |

### WP-17 — Rivqen protocol {#wp-17}

| Field | Content |
|---|---|
| Goal | The default, versioned, typed protocol of Rivqen: `data-rq-block` markup, manifest, `Rq-*` headers, patches. |
| Deliverables | RQP specification ([markup](/engineering/protocol/markup), [negotiation](/engineering/protocol/negotiation), [manifest and patch](/engineering/protocol/manifest-patch)); JSON Schemas; fixtures `fixtures/rqp`; ADR-006 accepted. The `rivqen-proto` crate moved to [WP-05](#wp-05) (P3; human, 2026-10-18). |
| Acceptance | Specification reviewed; fixtures exist before SDK code; parsers in Rust, Node.js, Java and PHP agree on all markup fixtures. |

### WP-18 — Security engineering {#wp-18}

| Field | Content |
|---|---|
| Goal | The controls in [Security controls](/engineering/security/controls) are implemented and proven. |
| Deliverables | Threat model updates per phase; security test suites; crypto ADR; release audit; pentest report. |
| Acceptance | Gate `SECURITY-001`. |
| Inputs from WP-07 | [WP-07 S2](/engineering/plan/sprints/WP-07-S2) §5, DL-214 (f, g): ADR-011 against the threat model; `version` and `last_used_at` are not authenticated and an older sealed row of the same entry version opens; the hardening list (memory per read, one-time keys of the cipher crate, `O_NOFOLLOW` for the entry read, files that stay after a failed unlink) |

### WP-19 — Test infrastructure, benchmarks, observability {#wp-19}

| Field | Content |
|---|---|
| Goal | Reproducible measurement of correctness and performance. |
| Deliverables | Network lab; device farm setup; benchmark harness; B0/B1 baselines; metric schema. |
| Acceptance | Benchmark reports with method, raw data and confidence intervals. |
| Inputs from WP-07 | [WP-07 S2](/engineering/plan/sprints/WP-07-S2) §4: the cost of a commit with `fullfsync` on devices (DL-209: 1.9 ms for the metadata and 10 ms for a `Replace` of 100 KiB on the host); the time of the driver contract tests in CI; a fault layer under the file system, so that tests can make the I/O errors that the mutation run of WP-07 could not reach |

### WP-20 — CI/CD and supply chain {#wp-20}

| Field | Content |
|---|---|
| Goal | Every change is built, tested, scanned and traceable. |
| Deliverables | Workflows per ecosystem; `deny.toml`; SBOM; provenance; DCO check; REUSE compliance. |
| Acceptance | All checks in [CI/CD](/engineering/delivery/ci-cd) active and required. |
| Inputs from WP-06 | Fuzz in CI (DL-148, DL-165): eight targets in `fuzz/`; longer runs of `patch_content` and `split_rqp`, which still found new inputs after 1 hour ([WP-06 S2](/engineering/plan/sprints/WP-06-S2) §4, §5). |

### WP-21 — Release, packaging, legal and brand {#wp-21}

| Field | Content |
|---|---|
| Goal | Signed, documented, legally clean releases. |
| Deliverables | Release workflows per registry; trademark clearance record; final package names; `LEGAL-001` checklist. |
| Acceptance | Gates G5 and G6. |

### WP-22 — Demos and examples {#wp-22}

| Field | Content |
|---|---|
| Goal | Show every outcome on every platform. |
| Deliverables | Android and iOS demos with five screens (Cold, Warm, Live diff, Template changed, Offline) and controls (disable Rivqen, slow network, clear cache, logout); React SSR demo; server demo. |
| Acceptance | Demos show real metrics and revisions, never tokens. |
| Status | `examples/server-demo` (Node.js, RQP reference behavior) exists; see [Examples](/guide/examples/). |

### WP-23 — Legacy modules, migration tool, end of life {#wp-23}

| Field | Content |
|---|---|
| Goal | Temporary compatibility with the VasSonic legacy protocol, and a clean exit from it. |
| Deliverables | `legacy` Cargo feature + `rivqen-proto-legacy`; Android, iOS, web and server legacy modules; `rivqen-migrate` tool (converts `sonicdiff` comment markers to `data-rq-block`); deprecation warnings; end-of-life releases (1.4.x final, 1.5 removal). |
| Acceptance | Legacy fixtures pass in every legacy module; the core builds and passes all tests without the legacy feature; migration tool round-trips all legacy fixtures. |
| Policy | [Modes and legacy deprecation](/engineering/protocol/versioning) |

### WP-24 — AI development foundation {#wp-24}

| Field | Content |
|---|---|
| Goal | A repeatable way for an AI architect and AI executors to build Rivqen: roles, sprints, parallel work without conflicts, decisions, tests, docs. |
| Deliverables | `AGENTS.md`, `CLAUDE.md`; `.claude/agents/` (junior, middle, senior, researcher, docs steward, security reviewer); `.claude/skills/` (wp-start, sprint-plan, dispatch, decide, doc-sync, mutation-check, sprint-close); `.claude/rules/`; `.claude/settings.json`; [AI development](/engineering/ai/); [Coding standards](/engineering/standards/); [Mutation testing](/engineering/quality/mutation); sprint record template; decision log. |
| Acceptance | Every WP from P1 on can start with `/wp-start` and close with `/sprint-close`; rules exist for each language in the plan; docs build. |
| Status | **Done.** |

## 4. Rules for every work package

1. Spec and tests come **before** code.
2. Each task has a brief: goal, source of truth, owned paths, contracts, acceptance, tests, checks, docs, non-goals, security ([Sprint workflow](/engineering/ai/sprint#_3-task-brief)).
3. A WP is done only when its acceptance criteria are met **with evidence** (test results, reports, recordings).
4. A WP that finds a platform limit writes an ADR with `PARITY-CONDITIONAL` or `PLATFORM-UNSUPPORTED`. It is never closed silently.

## Related

- [Roadmap and phases](/engineering/plan/roadmap)
- [Gates and Definition of Done](/engineering/plan/gates)
- [AI development](/engineering/ai/)
