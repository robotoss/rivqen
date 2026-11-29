# CI/CD

This page defines the build, test and release pipeline. Two workflows exist today: the documentation workflow (`.github/workflows/docs.yml`) and the fast checks (`.github/workflows/checks.yml`).

**Status:** <Badge type="info" text="DESIGN" /> for code pipelines. <Badge type="tip" text="FACT" /> for the docs workflow (it exists in the repository).

[[toc]]

## 1. Pipeline

The diagram shows the stages that every code change passes.

```mermaid
flowchart TD
  PR[Pull request] --> L[Format, lint, license, DCO]
  L --> U[Rust unit + Miri + fuzz smoke]
  U --> C[Golden conformance]
  C --> B[Android, iOS, Web, server builds]
  B --> E[Emulator and simulator tests]
  E --> D[Device farm nightly]
  D --> S[Security gate]
  S --> R[Signed release]
```

## 2. Checks per ecosystem

| Ecosystem | Checks |
|---|---|
| Rust | `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace --features rivqen-testkit/legacy` (unit, integration and doc tests; `RUST_TEST_THREADS=4`; `.github/workflows/checks.yml` runs it through `sh tools/fulltest.sh core`), `cargo deny check` (licenses, bans, advisories, sources), Miri on `rivqen-ffi`, fuzz smoke (60 s per target), coverage |
| Kotlin | ktlint/detekt, Android Lint, unit tests, instrumented WebView tests, Gradle dependency verification |
| Swift | SwiftLint, XCTest / Swift Testing, build for device and simulator |
| TypeScript | `tsc --noEmit`, ESLint, Vitest, Playwright tests |
| Java | Build + tests on supported JDKs |
| PHP | PHPStan, PHPUnit on supported PHP versions |
| All | DCO check, license header check (REUSE), secret scanning, SBOM generation, mutation check on the PR diff ([Mutation testing](/engineering/quality/mutation)) |

## 3. Supply chain

| Practice | Tool / standard |
|---|---|
| Lockfiles committed | `Cargo.lock`, `package-lock.json`, Gradle lockfiles, `Package.resolved`, `composer.lock` |
| License policy | `cargo-deny`, license checker per ecosystem; allowlist in [Third-party dependencies](/legal/third-party) |
| Vulnerability scanning | RustSec, GitHub Dependabot alerts, OSV-Scanner |
| SBOM | CycloneDX or SPDX per artifact |
| Provenance | SLSA build provenance via GitHub artifact attestations |
| Signing | Sigstore for npm/Rust; GPG for Maven Central; Apple code signing for XCFramework |
| Pinned actions | Third-party actions pinned by commit SHA in release workflows |
| Least privilege | `permissions:` set per job; no long-lived secrets where OIDC works |

## 4. Documentation workflow (exists)

| Trigger | Result |
|---|---|
| Pull request touching `docs/` | Build only; the PR shows a failure if the site does not build or a link is dead |
| Push to `main` | Build and deploy to GitHub Pages |
| Manual run | Same as push |

## 5. Checks workflow (exists)

| Job step | What it checks |
|---|---|
| Server demo tests | `examples/server-demo`: `npm ci && npm test` |
| Mutation helper tests | `tools/mutation`: `node --test` |
| AI rules point to existing pages | Every `docs/…md` path in `.claude/rules/*.md` exists |

Runs on every pull request, on push to `main`, and manually. Each WP that adds a language package adds its checks here (the tool versions are on the [standards](/engineering/standards/) pages).

## 6. Local commands

<Badge type="tip" text="FACT" /> `tools/fulltest.sh` is the one script for the local run and for CI. The jobs of [section 5](#_5-checks-workflow-exists) call its groups. The command table of the repository is in [AGENTS.md](https://github.com/robotoss/rivqen/blob/main/AGENTS.md#commands). This section does not copy it. It lists the groups, the steps of the group `core`, and the commands that have no other page.

Run `sh tools/fulltest.sh [group ...]`. With no group the script runs all groups. A failed step prints the last 40 lines of its log. The exit code is 0 when all steps pass.

### 6.1 Groups of `tools/fulltest.sh`

| Group | What it runs | What it needs |
|---|---|---|
| `node` | Tests and checks of the Node.js tools: `rqp-protocol` (with `gen.mjs --check` and `check.mjs`), `server-demo` (and its fixtures), `rqp-schema`, the Node.js markup candidate, the parse5 cross-check, corpus and study tools, `webview-lab`, the mutation helper, `legacy-fixtures` (with `gen.mjs --check`, also for `fixtures/malformed/legacy`), the conformance runner and its runs over HTTP (`e2e/run.mjs`), the upstream lab unit tests and the platform spikes (host, check, join, matrix) | Node.js 22 or later (CI: 24); `npm ci --ignore-scripts` in the packages the script header lists |
| `python` | `tools/rqp-markup/gen.py --check` and its unit test | Python 3 |
| `core` | The Rust core workspace in `crates/`; the steps are in [6.2](#_6-2-steps-of-the-group-core) | The toolchain of `rust-toolchain.toml`, `cargo-deny` |
| `rust` | The Rust markup candidate (`fmt`, `clippy`, tests), the rule probe, the Rust reference server (`fmt`, `clippy`, tests, the linear-time test, release build) and the runner against its release binary | `cargo` with `rustfmt` and `clippy`; Node.js |
| `java` | The Java markup candidate: `gradle --quiet spotlessCheck build installDist` | JDK 21 and `gradle` on `PATH` |
| `php` | The PHP markup candidate: PHPUnit and PHPStan | PHP 8.3 or later; `composer install` in `tools/rqp-markup/php` |
| `diff` | The unit tests of the differential runner and `node tools/rqp-markup/diff.mjs` (all four parsers agree on every markup fixture) | The groups `rust`, `java`, `php` and `node` ready (Node.js candidate, JDK 21 with Gradle, PHP with Composer, Rust) |
| `lab` | Client lab checks of the Android and iOS labs and the platform spikes. Not in CI | macOS with `xcrun`; the JDK 21 that `tools/upstream-lab/android/lab-env.sh` names |
| `docs` | `npm run docs:build` (fails on a dead link) | `npm ci` in the repository root |

The nightly toolchain is not part of any group. Only the fuzz targets need it ([Testing](/engineering/quality/testing), fuzz section).

Source: `tools/fulltest.sh`, `.github/workflows/checks.yml`.

### 6.2 Steps of the group `core`

| Step | Command (from the repository root) | What it checks |
|---|---|---|
| `core-unsafe` | `sh tools/rust-core/check-unsafe.sh` | Every crate in `crates/` except `rivqen-ffi` has `#![forbid(unsafe_code)]` in `src/lib.rs` or `src/main.rs` and uses the workspace lints |
| `core-sansio` | `sh tools/rust-core/check-sansio.sh` | No I/O or system time in `src/` of the core crates (ADR-001, DL-180). The crates `rivqen-testkit`, `rivqen-store` and `rivqen-ffi` are exempt |
| `core-fmt` | `cargo fmt --all -- --check` | Format |
| `core-clippy` | `cargo clippy --workspace --all-targets --all-features -q -- -D warnings` | Lints, no warning |
| `core-test` | `RUST_TEST_THREADS=4 cargo test --workspace --features rivqen-testkit/legacy -q` | All tests of the workspace |
| `core-no-legacy` | `cargo clippy` and `cargo test` of the seven core crates with `--no-default-features` | The core builds and passes without the `legacy` feature (WP-23 goal, DL-164) |
| `store-no-test-api` | `cargo clippy -p rivqen-store --lib` and `cargo doc -p rivqen-store --no-deps` with `-D warnings` | The storage driver builds without its feature `test-support` (H-154) |
| `core-timing` | `cargo test -p rivqen-template --release -q --test legacy_timing -- --ignored` | Linear time of the legacy split and rebuild (C-16, DL-077) |
| `core-deny` | `cargo deny check` | Advisories, bans, licenses, sources |

Source: `tools/fulltest.sh` (`group_core`), `tools/rust-core/check-unsafe.sh`, `tools/rust-core/check-sansio.sh`.

### 6.3 Commands that run outside `fulltest.sh`

| Command | What it does | Needs |
|---|---|---|
| `npm run docs:dev` | Docs dev server (do not expose it to a network, H-14) | `npm ci` in the repository root |
| `npm run docs:build` | Docs build; fails on a dead link | Same |
| `cd examples/server-demo && npm test` | The tests of the demo server | Node.js; `npm ci --ignore-scripts` there |
| `cd examples/server-demo && npm start`, then `npm run measure` | Start the demo and measure the response bytes (`scripts/measure.js`) | Same |
| `node tools/rqp-markup/diff.mjs` | The four markup parsers agree on all fixtures | The four candidates built (see `diff` above) |
| `node tools/rqp-protocol/gen.mjs --check` | The protocol fixtures are current | Node.js |
| `node tools/rqp-protocol/check.mjs [--server <module>]` | The protocol fixtures pass against the reference (or the given server module) | Node.js |
| `node tools/legacy-fixtures/gen.mjs --check [--dir <dir>]` | The legacy fixtures are current (malformed: `--dir fixtures/malformed/legacy`) | Node.js |
| `UPSTREAM=<VasSonic checkout> sh tools/upstream-lab/start.sh` | Start the three upstream servers in containers. `UPSTREAM` is a checkout at commit `59936bef` | Docker, `curl`, `npm` |
| `sh tools/upstream-lab/conformance.sh` | Run the conformance runner against the three lab servers and write `evidence/conformance/upstream-lab-<date>.json`. Variables: `DATE`, `OUT_DIR`. Exit code: the largest runner exit code | The lab started with `start.sh` |
| `node server/conformance/e2e/run.mjs` | Start the harness around a server and run the conformance runner against its URL (DL-090) | Node.js |

Flags of `server/conformance/e2e/run.mjs`:

| Flag | Meaning |
|---|---|
| `--module <path>` | A `handle()` module to serve |
| `--command <program>` with `--arg <value>` (repeatable) | A server program that prints `listening <port>` first. Use it instead of `--module` |
| `--suite rqp\|legacy` | The suite to run |
| `--profile <name>` | A profile of the suite (legacy: `legacy-canonical`, `legacy-java`, `legacy-node`, `legacy-php`) |
| `--expect fail` | Exit 0 only when the runner reports a MUST failure. For servers that fail on purpose |
| `--start-timeout-ms <n>` | Wait time for the `listening` line. Default 30000 |
| `-- <options>` | Everything after `--` goes to the runner (for example `--fixtures fixtures/malformed/legacy`) |

Source: `package.json`, `examples/server-demo/package.json`, `server/conformance/e2e/run.mjs`, `tools/upstream-lab/start.sh`, `tools/upstream-lab/conformance.sh`.

## Related

- [Release and packaging](/engineering/delivery/release)
- [Documentation site](/engineering/delivery/docs-site)
