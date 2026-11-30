# Test strategy

Rivqen proves behavior with tests at four levels. Functional correctness is a hard gate. A green unit-test run alone never closes a task that needs a device test.

**Status:** <Badge type="info" text="DESIGN" />

[[toc]]

## 1. Test pyramid

```mermaid
flowchart TD
  U[Unit, property, fuzz: Rust core] --> C[Golden contract: legacy and RQP]
  C --> I[Integration: bindings, WebView, servers]
  I --> E[E2E: real devices, servers, CDN]
```

| Level | Runs | Speed | Purpose |
|---|---|---|---|
| Unit / property / fuzz | Every PR, host machine | Seconds–minutes | Invariants of parser, FSM, cache, diff |
| Golden contract | Every PR | Minutes | Same decisions for all implementations |
| Integration | Every PR (emulators/simulators) | 10–30 min | Bindings, WebView behavior, servers |
| E2E on devices | Nightly + release | Hours | Real WebViews, networks, memory |

## 2. Test suites

| Suite | Scope | Pass criterion |
|---|---|---|
| `legacy-android` | Upstream Android behavior, Quick and Standard | Matches golden traces captured from upstream |
| `legacy-ios` | Upstream iOS behavior where it still runs | Observable parity; differences documented |
| `server-cross-language` | Java / Node.js / PHP / Rust oracle | Same decisions and payloads for each fixture |
| `rust-core-unit` | FSM, validators, cache, parser, diff | All invariants; ≥ 90 % line coverage for critical crates (guideline, not a goal by itself) |
| `fuzz-protocol` | Markers, JSON, frames, compression | No panic, no UB, no unbounded allocation, no infinite loop |
| `ffi-lifecycle` | Close, cancel, re-entrancy, threads | No use-after-free, no leak, no deadlock |
| `android-e2e` | WebView versions and API levels | First render, navigation, cookies, offline correct |
| `ios-e2e` | Supported iOS versions | Correct; limitations explicit |
| `react-ssr` | Hydration, streaming SSR, re-render | No double insertion, no mismatch, no unsafe HTML |
| `transport-chaos` | H1/H2/H3, disconnect, captive portal, WS/WT fallback | Deterministic safe retry; HTTPS resync |
| `security` | XSS, SSRF, cache poisoning, bridge isolation | No unresolved critical/high finding |
| `cache-faults` | kill -9, disk full, corruption, logout, account change | No cross-account mixing; atomic consistency |
| `performance` | Cold, warm, delta, full, offline | Positive or neutral vs agreed baselines |

## 3. Property-based invariants

| # | Invariant |
|---|---|
| 1 | `decode(encode(template, data)) == (template, data)` for the valid subset |
| 2 | `render(template, extract(html)) == html` for HTML accepted by the grammar |
| 3 | `apply(rev_n, patch(n → n+1)) == rev_(n+1)` |
| 4 | A patch with `base ≠ current` changes no byte of the committed snapshot |
| 5 | A commit interrupted at any point leaves old-valid **or** new-valid, never a hybrid |
| 6 | Concurrent sessions in different partitions never share private payloads |
| 7 | After `cancel(session)`, every later UI action is a no-op |
| 8 | Bounded input → bounded RAM and CPU; violations end safely |

Tools: `proptest` (Rust), `cargo-fuzz` (libFuzzer), Miri for `unsafe` code, Kotest property tests (Kotlin), Swift Testing parameterized tests, `fast-check` (TypeScript).

<Badge type="tip" text="FACT" /> **Fuzz targets of the Rust core.** `fuzz/` is its own `cargo-fuzz` workspace on `nightly-2026-11-01` (DL-154). It has 16 targets in `fuzz/fuzz_targets`. The full list of invariants is in `fuzz/README.md`. The table gives the short form. There is no CI fuzz job before WP-20 (DL-148).

| Target | Crate and input | Invariant (short) | Added by | Seed source |
|---|---|---|---|---|
| `sf_fields` | `rivqen-proto`: three Structured Fields parsers on one text | A parsed value serializes and parses again to the same value | WP-05 | `fixtures/malformed/seeds/fields` |
| `json_reader` | `rivqen-proto`: the strict JSON pull reader | An error repeats; events are not more than input bytes | WP-05 | Manifest and patch examples of `spec/rqp/examples`, `response.body` of `fixtures/rqp/protocol` |
| `manifest` | `rivqen-proto`: `parse_manifest` | No panic | WP-05 | `spec/rqp/examples` (manifest) |
| `envelope` | `rivqen-proto`: `parse_envelope` | `TooLarge` if and only if the body is over the envelope limit | WP-05 | Patch examples, `response.body` of `fixtures/rqp/protocol` |
| `split_v1` | `rivqen-template`: legacy split, then rebuild | The rebuild equals the input when each key stands once (P-TPL-1) | WP-06 | Legacy, malformed and markup pages |
| `render_v1` | `rivqen-template`: legacy rebuild from a template and data | An `Ok` page is within `max_document_bytes` | WP-06 | Same as `split_v1` |
| `split_rqp` | `rivqen-template`: RQP markup analysis | Blocks in order, in bounds, at most 256; the parts give the input back | WP-06 | Same as `split_v1` |
| `patch_content` | `rivqen-template`: the new content of one block of a protocol page | The rule is stable; no forbidden tag and no `on*` attribute passes | WP-06 | Delta contents and block contents of the protocol fixtures |
| `cache_control` | `rivqen-cache`: `Cache-Control`, `Age`, `Vary`, `cache-offline` | Numbers are at most 2^31; the result serializes and parses again; line order does not matter | WP-07 | `cache-*` and `vary-*` field seeds, RFC 5861 and RFC 9111 examples |
| `http_date` | `rivqen-cache`: `parse_http_date` | A date is at most 9999-12-31T23:59:59Z; the three formats of one date give the same second | WP-07 | RFC 9110 section 5.6.7 examples and edge dates |
| `store_file_decode` | `rivqen-store`: plain text of an entry file | Decode then encode gives the same bytes; small limits imply default limits | WP-07 | Plain texts written by `seed.sh` |
| `store_row_decode` | `rivqen-store`: plain text of the `sealed` column | Same, and the field, header and host limits hold | WP-07 | Plain texts written by `seed.sh` |
| `legacy_response` | `rivqen-proto-legacy`: head lines and body of a legacy response | A head that passes CL-14 is well formed; a read body is within limits; a message is one JSON object | WP-08 | Four responses written by `seed.sh` |
| `diff_v1` | `rivqen-diff` and `rivqen-template`: template and two data lists | The diff holds exactly the changed server entries; applied to the stored data it gives the server data (P-DIFF-5) | WP-08 | Legacy and malformed pages, one diff input written by `seed.sh` |
| `url_canonical` | `rivqen-url`: `parse`, then `cache_url` | `TooLong` if and only if over `MAX_URL_BYTES`; the result parses to itself | WP-08 | `tools/platform-spikes/url-interop/urls.json`, one known answer |
| `session_events` | `rivqen-core`: `Engine` with arbitrary steps (RQP, legacy, no session) | No action after `SessionClosed`; one delivery for each navigation; a partition change stops only its sessions (DL-238) | WP-08 (S4) | `fuzz/seeds/session_events/` |

Commands (the toolchain and `cargo-fuzz` 0.13.2 are named in `fuzz/README.md`):

```sh
cd fuzz && sh seed.sh                                   # make the seed corpora (not committed)
cargo fuzz run <target> -- -runs=0                      # run the seeds once
cargo fuzz run <target> -- -max_total_time=<seconds>    # fuzz one target; one target at a time
```

Results of the 1 hour runs: WP-06 ran `split_v1`, `render_v1`, `split_rqp` and `patch_content` for 1 hour each without a crash at its acceptance (H-144, [WP-06 S2](/engineering/plan/sprints/WP-06-S2) §4). WP-08 ran `legacy_response`, `diff_v1`, `url_canonical` and `session_events` for 1 hour each, one at a time, at its close. The results are in [WP-08 S4](/engineering/plan/sprints/WP-08-S4) §4.

<Badge type="tip" text="FACT" /> **Fault model and driver contract suite of the cache (WP-07 S1, DL-181, DL-200).** `rivqen_testkit::store::FakeStore` is a storage driver in memory with a durable layer and a live layer. It runs each cache transaction in the five steps of [storage](/engineering/cache/storage) §2 (`WriteTemp`, `SyncTemp`, `Promote`, `CommitMeta`, `RemoveOld`). A test can stop it after any step (power loss: writes that are not synced are lost; process kill: file writes stay) or make any step fail (a full disk). After a restart, `recover` deletes temporary files and files without metadata. `rivqen_testkit::store::contract` is the driver contract suite. It is generic over a driver factory and uses only the traits `StorageDriver` and `FaultInjection` (stop, fail, restart, damage), so the reference driver `FileStore` of sprint S2 runs the same checks. After each transaction it compares the driver with a model: every entry of two scoped partitions and of `public`, the disabled keys, the epochs and `list`. The table test `old_or_new` covers every transaction kind and every step: before `CommitMeta` the store has the old state, from `CommitMeta` on the new state, never a mix (INV-14). Property tests run random scripts with stops, failures, old epochs and damaged files; a read in one partition never returns an entry of another (RSK-06). Defects that the fake can turn on (delete before the commit, a rename that is not synced, no precondition check, a read by the key only) each make the suite fail. Limit: a host test cannot cut the power; the power loss is a model.

<Badge type="tip" text="FACT" /> **Contract changes of DL-205 and the reference driver (WP-07 S2).** `Preconditions` carries the partition of the request and its epoch (`request: Option<(PartitionId, Epoch)>`). A keyed kind checks, at the commit point and in this order: the epoch of the request partition, the epoch of the target partition, the site epoch, the host (`Replace` only, `rivqen_cache::partition::valid_host`), the entry. A session whose partition was revoked commits nothing, also not into `public`. `StorageDriver::recover(now)` removes the disabled-key records whose time is before `now`. The suite checks each rule (`refused_request_partition_revoked`, `refusal_order`, `refused_invalid_host`, `recover_removes_expired_disabled_keys`), and three more defects of the fake (no request check, any host, expired records kept) each make it fail. The same suite runs on `rivqen_store::driver::FileStore` (`crates/rivqen-store/tests/driver_contract.rs`) with real files and SQLite. `driver_kill.rs` adds the process kill: for 10 transaction kinds and each of the 5 steps a child process stops after the step, the parent ends it with `SIGKILL`, opens the store, recovers and finds exactly the old or the new state. Limit: a missing sync is not found by a kill; the syncs are checked by review against ADR-004 §2.

## 4. Golden fixtures

Golden fixtures are the shared truth for every implementation. See [Golden fixtures](/engineering/protocol/fixtures).

## 5. Test environments

| Environment | Use |
|---|---|
| Lab HTML server + network shaper | Control RTT, loss, bandwidth, disconnects, H3→H2 downgrade |
| Android emulators (several API levels) | Integration in CI |
| iOS simulators | Integration in CI |
| Device farm (low, mid, high-end) | E2E, performance, memory (nightly) |
| CDN / proxy lab (Nginx, Envoy, one CDN) | Server conformance through intermediaries |

::: warning Simulators are not enough
Simulators do not show real performance, memory or streaming behavior. Release decisions need device results.
:::

## 6. Tests in the sprint cycle

| When | What runs | Scope |
|---|---|---|
| Each small step of a task | The new test and its neighbors | The unit under work |
| End of a task (lane) | Package tests + mutation check | Package; mutation on the task diff |
| Integration of a lane | Fast checks of the affected packages | Affected packages |
| Sprint close | **All** tests, all linters, mutation check, `/code-review` | Whole repository; mutation on the sprint diff |
| Phase gate | All suites of this page that exist, device E2E | Whole product |

See [Sprint workflow](/engineering/ai/sprint) and [Mutation testing](/engineering/quality/mutation).

## 7. What a good test is

1. It checks one **behavior** that a user, a caller or an invariant needs, not an implementation detail.
2. It fails when the behavior breaks. Mutation testing checks this.
3. It is deterministic: fake clock, fake transport, fixed seeds. No sleeps, no real network in unit tests.
4. Its name says the behavior: `patch_with_stale_base_is_rejected`.
5. It is small. Shared setup lives in one helper, not copied.

Do not write:

- Tests for trivial getters, generated code or third-party code.
- Snapshot tests of large outputs when a few assertions say the same.
- Several tests for the same behavior with different names.
- Tests whose only purpose is to raise coverage or kill an unimportant mutant.

## 8. Rules for AI and humans

- Do not change a legacy fixture to make new code pass.
- Do not mark a task done because the code compiles.
- Do not count unit tests as a substitute for a required device test.
- Do not skip, disable or quarantine a failing test to get green. Fix the cause or record a blocker.

## Related

- [Mutation testing](/engineering/quality/mutation)
- [Benchmarks](/engineering/quality/benchmarks)
- [Golden fixtures](/engineering/protocol/fixtures)
