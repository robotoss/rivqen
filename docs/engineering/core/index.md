# Rust core: crate map

The Rust core is the single implementation of Rivqen's logic for Android and iOS. This page lists the crates, their responsibilities and their dependency order.

**Status:** <Badge type="info" text="DESIGN" /> Crate names are working names. <Badge type="tip" text="FACT" /> WP-05 S1 created the root workspace (`Cargo.toml`, `crates/`) with `rivqen-model`, `rivqen-integrity` (SHA-256 part), `rivqen-proto` (codecs without the markup analysis, DL-145) and `rivqen-testkit` (DL-142, DL-143); every crate has `#![forbid(unsafe_code)]`. WP-05 S2 added the `rivqen-core` facade skeleton (configuration, events, actions). WP-06 added `rivqen-template` and the SHA-1 part of `rivqen-integrity` (Cargo feature `legacy`). WP-07 S1 added `rivqen-cache` (the cache key, the partition rules, the parsers of the cache fields, the freshness and store policy, transactions, quotas, the storage driver trait; no storage code) and the check `tools/rust-core/check-sansio.sh` (DL-180). WP-07 S2 added `rivqen-store` (modules `crypto`, `meta`, `driver`; it does file I/O and is not a core crate). The other crates come with their work packages.

[[toc]]

## 1. Why Rust, and why only logic

| Question | Answer |
|---|---|
| Why one core? | Upstream VasSonic implements the same protocol separately in Java (Android) and Objective-C (iOS). Two implementations drift. One core gives one behavior. |
| Why Rust? | Memory safety without a garbage collector, predictable performance, mature cross-compilation to Android and iOS, and strong testing tools (property tests, fuzzing, Miri). |
| Why not a Rust WebView? | The core moves only **deterministic Rivqen logic** into Rust. Blink and WebKit stay the platform engines. The core never calls private APIs and never owns the UI lifecycle. |
| Why not Rust HTTP? | The WebView and the HTTP request must share cookies and authentication. The platform HTTP stack keeps them consistent. See [ADR-001](/engineering/architecture/adr/#adr-001). |

## 2. Crates

| Crate | Responsibility | Depends on | Upstream equivalent (for orientation) |
|---|---|---|---|
| `rivqen-core` | Public facade: `Engine`, `Session`, configuration, event loop | all below | `SonicEngine` |
| `rivqen-session` | Session state machine, deadlines, generations, cancellation, race handling | `proto-*`, `cache`, `stream`, `diff` | `SonicSession`, `QuickSonicSession`, `StandardSonicSession` |
| `rivqen-proto-legacy` | Legacy protocol headers, normalization, decision tree, response parsing. <Badge type="tip" text="FACT" /> WP-08 S1: the request fields, the response head, the data body, the page fields and the page message of the client ([legacy client](/engineering/protocol/legacy-client) §9.13); the decision tree is session work | `template`, `integrity` | Header handling in client and servers |
| `rivqen-proto` | Rivqen protocol typed messages, capability negotiation, schemas | `integrity`, `model` | — (new) |
| `rivqen-template` | Strict, bounded parser for data-block markers; template/data split; serializer; RQP markup analysis, manifest locator, build of the patched document and patch content rule (H-142) | `proto`, `integrity`, `model` | Marker regex code in clients and servers |
| `rivqen-diff` | Data diff, patch validation, base-revision check, atomic apply plan. <Badge type="tip" text="FACT" /> WP-08 S1: `legacy::{diff_v1, Rebuilt}` and `rqp::{validate, ValidatedPatch}` ([diff engine](/engineering/core/diff-engine)); the cache transaction of the apply plan is session work | `template`, `integrity` | Data-diff code in clients |
| `rivqen-cache` | Cache keys, partitions, policy (RFC 9111 + legacy), snapshots, transactions, quotas | `integrity` | `SonicCacheInterceptor`, `SonicDataHelper` |
| `rivqen-store` | <Badge type="tip" text="FACT" /> Reference storage driver (WP-07 S2): sealed entry files and SQLite metadata, atomic commit, recovery, encryption at rest with a key port (H-146, H-147, H-151; ADR-004, ADR-011). Not a core crate: it does I/O and is outside the graph of section 3 (DL-180) | `cache`, `model`, `proto`, `integrity` | `SonicFileUtils`, `SonicDataHelper` |
| `rivqen-url` | <Badge type="tip" text="FACT" /> URL parser (WP-08, H-156, DL-218): the canonical URL of the cache key and the URL U of the delta binding, on the crate `url` with ASCII hosts only and no host label `xn--` (DL-225). The only crate with that dependency | — | — |
| `rivqen-stream` | Bounded chunk buffers, backpressure, split of cached prefix + network rest | — | `SonicSessionStream` |
| `rivqen-integrity` | SHA-1 (legacy compatibility only), SHA-256 (RQP), revision identifiers | — | SHA-1 helpers |
| `rivqen-model` | Identifiers, secret-safe wrappers, the error catalog, safe error context, resource limits, the clock contract (DL-143) | — | — |
| `rivqen-ffi` | Stable, minimal ABI for Kotlin and Swift; handle lifetimes | `core` | — |
| `rivqen-telemetry` | Typed metrics and spans with privacy redaction | — | Statistics callbacks |
| `rivqen-testkit` | Fixtures loader, fake clock, fake transport, property-test generators | all (dev) | — |

## 3. Dependency graph

The graph shows compile-time dependencies. Arrows point from a crate to the crates it uses. There are no cycles.

```mermaid
flowchart TD
  ffi[rivqen-ffi] --> core[rivqen-core]
  core --> session[rivqen-session]
  core --> tele[rivqen-telemetry]
  session --> p1[rivqen-proto-legacy]
  session --> p2[rivqen-proto]
  session --> cache[rivqen-cache]
  session --> stream[rivqen-stream]
  session --> diff[rivqen-diff]
  session --> url[rivqen-url]
  p1 --> tpl[rivqen-template]
  p1 --> integ[rivqen-integrity]
  p2 --> integ
  diff --> tpl
  tpl --> p2
  tpl --> integ
  tpl --> model
  diff --> integ
  cache --> integ
  p2 --> model[rivqen-model]
  core --> model
```

## 4. Core rules

| ID | Rule |
|---|---|
| `R-CORE-01` | No WebView class, UIKit, Android `Context`, JS runtime or UI thread enters the core. |
| `R-CORE-02` | The core receives a `RequestContext` with a normalized URL, partition, policy, and explicit HTTP and cache events. |
| `R-CORE-03` | No hidden global singletons. Engine and session creation and shutdown are deterministic. |
| `R-CORE-04` | `SessionId` is unique. Every event carries `generation` and `request_id`. |
| `R-CORE-05` | An invalid diff is **never** applied. Validate first, then commit. |
| `R-CORE-06` | Every async operation is cancelled when the WebView closes or the account changes. No completion touches a destroyed UI. |
| `R-CORE-07` | Errors are typed. See [Errors](/engineering/core/errors). |
| `R-CORE-08` | The API returns `Result<Outcome, RivqenError>` with a `fallback_hint`. Errors never contain secrets. |
| `R-CORE-09` | All parsers support property-based tests and fuzzing, and have formal size limits. |
| `R-CORE-10` | `unsafe` code is forbidden by default (`#![forbid(unsafe_code)]`), except in `rivqen-ffi`. Every `unsafe` block there has a `// SAFETY:` comment, an ADR, Miri or sanitizer coverage where possible, and a security review. |
| `R-CORE-11` | The core does not panic across the FFI boundary. Panics are caught at the boundary and converted to an error. |
| `R-CORE-12` | The core does not start threads on its own. The adapter provides the executor or calls the core synchronously. |

## Cargo features

<Badge type="tip" text="FACT" /> Source: the `[features]` table of each `Cargo.toml` in `crates/`. The crates `rivqen-model`, `rivqen-proto`, `rivqen-proto-legacy` and `rivqen-url` have no feature. The feature `legacy` holds the legacy protocol (DL-164, DL-222); WP-23 removes it. A "Turns on" entry is a feature of a dependency.

| Crate | Feature | Default | What it adds | Turns on |
|---|---|---|---|---|
| `rivqen-integrity` | `legacy` | on | Module `legacy`: SHA-1 as lower-case hex (`sha1_hex`, `Sha1Hex`, `SHA1_HEX_CHARS`) | the optional dependency `sha1` |
| `rivqen-template` | `legacy` | on | The legacy marker split, the rebuild and the SHA-1 values | `rivqen-integrity/legacy` |
| `rivqen-diff` | `legacy` | on | The legacy data diff and the checked rebuild | `rivqen-integrity/legacy`, `rivqen-template/legacy` |
| `rivqen-cache` | `legacy` | on | The legacy `cache-offline` policy (R-CACHE-08) | nothing |
| `rivqen-session` | `legacy` | on | The legacy session (`rivqen_session::legacy`) | `rivqen-proto-legacy` (optional dependency), `rivqen-cache/legacy`, `rivqen-diff/legacy`, `rivqen-integrity/legacy`, `rivqen-template/legacy` |
| `rivqen-core` | `legacy` | on | `ProtocolConfig::legacy_origins` and `legacy`, `LegacyOptions`, `Presentation`, the legacy events and actions, `OriginList::LegacyOrigins`, the legacy engine in `Engine` | `rivqen-proto-legacy` (optional dependency), `rivqen-session/legacy`, `rivqen-cache/legacy`, `rivqen-template/legacy` |
| `rivqen-testkit` | `legacy` | off | The runner of the canonical legacy client fixtures. `tools/fulltest.sh` turns it on for the workspace tests (`--features rivqen-testkit/legacy`) | `rivqen-session` and `rivqen-proto-legacy` and `rivqen-template` (optional dependencies), `rivqen-session/legacy`, `rivqen-template/legacy`, `rivqen-integrity/legacy` |
| `rivqen-store` | `test-support` | off | The fault points of `FileStore` (`stop_after`, `fail_at`, `restart`) and the test key provider `HostKeys` | nothing |

The chain of `rivqen-core/legacy` is `core` → `session` → (`proto-legacy`, `cache`, `diff`, `integrity`, `template`); `diff` → (`integrity`, `template`); `template` → `integrity`. The crate `rivqen-proto-legacy` has no feature of its own: it always depends on `rivqen-integrity` and `rivqen-template` with their `legacy` feature on, so a build of it turns on SHA-1 and the legacy split.

<Badge type="tip" text="FACT" /> A release build must not turn on `rivqen-store/test-support` (H-154, [WP-07 S2](/engineering/plan/sprints/WP-07-S2) decision table; DL-212; the FFI build of WP-09 must keep it off). Only the tests of `rivqen-store` turn it on (its own `[dev-dependencies]`). A build without it has neither the fault points nor `HostKeys`.

<Badge type="tip" text="FACT" /> The check `core-no-legacy` of `tools/fulltest.sh` runs the crates `rivqen-integrity`, `-template`, `-cache`, `-diff`, `-url`, `-session` and `-core` with `--no-default-features`. This keeps the core free of the legacy code (WP-23 goal).

## 5. Pages in this section

| Page | Content |
|---|---|
| [Data model](/engineering/core/data-model) | Core types: identifiers, context, snapshots, manifests, patches |
| [Core API](/engineering/core/api) | Events in, actions out; the event loop contract |
| [Session state machine](/engineering/core/session-fsm) | States, transitions, Quick and Standard compatibility modes |
| [Template engine](/engineering/core/template-engine) | Marker parsing, template/data split, hashing |
| [Diff engine](/engineering/core/diff-engine) | Data diff, patch validation, atomic apply |
| [Streaming](/engineering/core/streaming) | Chunk buffers, backpressure, cached prefix + network rest |
| [FFI boundary](/engineering/core/ffi) | Ownership, threading, panics, ABI versioning |
| [Errors](/engineering/core/errors) | Error taxonomy and fallback hints |
| [Resource limits](/engineering/core/resource-limits) | Budgets for memory, size, time, concurrency |
| [Dependencies](/engineering/core/dependencies) | Candidate crates and their licenses |
