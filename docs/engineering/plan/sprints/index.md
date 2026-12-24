# Sprint records

Each sprint has one record. The record is the shared memory of the work: the plan, the progress and the results. A new session reads it first and continues from it.

**Status:** <Badge type="info" text="DESIGN" />

## Records

| Sprint | WP | Goal | State |
|---|---|---|---|
| [WP-17-S1](/engineering/plan/sprints/WP-17-S1) | WP-17 | RQP markup rules, fixtures, four parser candidates | Closed |
| [WP-17-S2](/engineering/plan/sprints/WP-17-S2) | WP-17 | RQP negotiation, manifest and patch, JSON Schemas, protocol fixtures | Closed |
| [WP-17-S3](/engineering/plan/sprints/WP-17-S3) | WP-17 | `noscript` content model (H-71), manifest after the head start tag (H-72, a wire change), `svg`/`math` in blocks and `noscript` (H-73…H-75), SVG ids in patches (H-76) | Closed |
| [WP-17-S4](/engineering/plan/sprints/WP-17-S4) | WP-17 | Relax the over-tight rules from the WP-17 audit (H-77…H-86) | Closed |
| [WP-17-S5](/engineering/plan/sprints/WP-17-S5) | WP-17 | `template` and `noscript` in blocks, legacy bytes, WebView checks (H-90) | Closed |
| [WP-17-S6](/engineering/plan/sprints/WP-17-S6) | WP-17 | RQP byte overhead (H-101) | Closed |
| [WP-02-S1](/engineering/plan/sprints/WP-02-S1) | WP-02 | Legacy golden suite and HTTP conformance runner | Closed |
| [WP-02-S2](/engineering/plan/sprints/WP-02-S2) | WP-02 | Malformed suite and the live upstream check | Closed |
| [WP-03-S1](/engineering/plan/sprints/WP-03-S1) | WP-03 | Rust reference server passes the RQP, legacy and malformed suites by URL (gate G1) | Closed |
| [WP-03-S2](/engineering/plan/sprints/WP-03-S2) | WP-03 | Container image, site mode, hardening; JavaScript reference and fixtures for the open inputs | Closed |
| [WP-01-S1](/engineering/plan/sprints/WP-01-S1) | WP-01 | Legacy client evidence: Q-02, client divergences, Android traces in Quick and Standard mode, iOS function runs | Closed (merged #7) |
| [WP-01-S2](/engineering/plan/sprints/WP-01-S2) | WP-01 | Client part of the legacy fixtures: client model, profiles, catalog rows, function fixtures | Closed (merged #8) |
| [WP-04-S1](/engineering/plan/sprints/WP-04-S1) | WP-04 | Platform lab and first verdicts: spike host, evidence catalog, iOS IOS-P1/P2/P3, Android stream and early fetch, FFI benchmark on the host | Closed |
| [WP-04-S2](/engineering/plan/sprints/WP-04-S2) | WP-04 | All versions of H-128 and the remaining capabilities: redirect, TLS error, cookies, partial response, CSP, Service Worker, history; FFI on the emulator and the simulator (Q-06); URL serialization (Q-24) | Closed |
| [WP-04-S3](/engineering/plan/sprints/WP-04-S3) | WP-04 | ADRs, parity matrices, recordings, gate G2 | Closed (merged #9) |
| [WP-05-S1](/engineering/plan/sprints/WP-05-S1) | WP-05 | Core workspace, model and errors, protocol codecs, testkit | Closed (2026-11-11) |
| [WP-05-S2](/engineering/plan/sprints/WP-05-S2) | WP-05 | Delta checks, fixture checks, core facade, fuzz targets | Closed (merged #10) |
| [WP-06-S1](/engineering/plan/sprints/WP-06-S1) | WP-06 | Canonical legacy split and SHA-1, port of the RQP markup analysis, golden tests, three fuzz targets | Closed (2026-11-12) |
| [WP-06-S2](/engineering/plan/sprints/WP-06-S2) | WP-06 | Manifest locator and full document checks, build and check of the patched document, patch content rule, the 104 ledger fixtures, fuzz target `patch_content` | Closed (2026-11-14) |
| [WP-07-S1](/engineering/plan/sprints/WP-07-S1) | WP-07 | Cache key and partition rules, RFC 9111 and legacy policy with the policy matrix, transactions and quotas on a fake store with fault injection | Closed (2026-11-18) |
| [WP-07-S2](/engineering/plan/sprints/WP-07-S2) | WP-07 | The reference driver `rivqen-store`: sealed entry files, SQLite metadata, recovery, kill tests; ADR-004 and ADR-011 | Closed (merged 2026-11-23, #13) |
| [WP-08-S1](/engineering/plan/sprints/WP-08-S1) | WP-08 | Foundations of the session: legacy wire codec, legacy data diff and patch plan, URL parser, session contracts, client fixtures that run without Node.js | Closed (2026-11-24) |
| [WP-08-S2](/engineering/plan/sprints/WP-08-S2) | WP-08 | The legacy session (Quick and Standard) in `rivqen-session`, one cache entry per URL (H-160), the runner of the canonical legacy client fixtures | Closed (2026-11-24) |
| [WP-08-S3](/engineering/plan/sprints/WP-08-S3) | WP-08 | The RQP navigation (request and response decision), the cache record of an RQP snapshot, the 153 RQP client fixtures | Closed (2026-11-29) |
| [WP-08-S4](/engineering/plan/sprints/WP-08-S4) | WP-08 | The event loop of the RQP session, the deadlines, the facade of `rivqen-core` (H-161, H-162), the FSM property tests, the 1 h fuzz runs, the acceptance of WP-08 | Closed (2026-11-30) |
| [WP-09-S1](/engineering/plan/sprints/WP-09-S1) | WP-09 | Foundations of streaming and the FFI: `rivqen-stream`, the handle table and the C ABI byte channel of `rivqen-ffi` under Miri, the facade inputs of WP-08, the records for the ABI and for streaming against the RQP checks | Closed (2026-12-01) |
| [WP-09-S2](/engineering/plan/sprints/WP-09-S2) | WP-09 | The control plane `FfiEngine`, the store object `FfiStore` with the key port, `reload` and `CacheFailed` in the core, one page field filter, the byte channel with `read_uninit` and the input drain, the host lifecycle suites (restart after the loss of the disk) | Closed (2026-12-17) |
| [WP-09-S3](/engineering/plan/sprints/WP-09-S3) | WP-09 | Android and iOS builds, lifecycle cases and smoke test on an Android emulator and an iOS simulator, quiet benchmark, size budget; 1 h fuzz runs, the `unsafe` review, the canonical store root, S2 follow-ups, the documentation check, the acceptance | Closed (2026-12-23) |

## How to add a record

1. Copy the [template](/engineering/plan/sprints/template) to `<WP-ID>-S<n>.md` in this folder.
2. Fill in the kickoff (first sprint only) and the plan.
3. Add a row to the table above.
4. Add the page to the sidebar in `docs/.vitepress/config.mts`.

## Related

- [Sprint workflow](/engineering/ai/sprint)
