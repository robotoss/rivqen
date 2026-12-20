#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Full repository run: every test and check of the code packages.
# CI (.github/workflows/checks.yml) runs the same groups.
#
# Usage: sh tools/fulltest.sh [group ...]
#   Groups: node python core rust java php diff lab docs miri ffi-host ffi-android
#   ffi-ios. No group: all groups except miri (WP-09, H-166: run it on the development
#   host at a sprint close), ffi-host (WP-09 S2 T-08, H-182: the host toolchains are not
#   in CI), ffi-android (WP-09 S3 T-01: the Android compiler is not in CI) and ffi-ios
#   (WP-09 S3 T-07: Swift is not in CI; the Mac part runs with tools/ffi-mobile/mac.sh).
#
# Requirements per group (install the dependencies first, see each package README):
#   node    Node.js 22 or later; `npm ci --ignore-scripts` in tools/rqp-protocol,
#           tools/rqp-schema, tools/rqp-markup/node, tools/rqp-markup/crosscheck,
#           tools/webview-lab and examples/server-demo
#   python  Python 3
#   core    the Rust core workspace (crates/, DL-147): the toolchain of rust-toolchain.toml
#           and cargo-deny
#   rust    cargo with rustfmt and clippy; Node.js 22 or later (the runner against the
#           reference server, DL-090)
#   java    JDK 21 and `gradle` on PATH (optional: ORG_GRADLE_PROJECT_rqpMavenMirror)
#   php     PHP 8.3 or later; `composer install` in tools/rqp-markup/php
#   diff    all four markup candidates (rust, java, php, node groups)
#   lab     macOS with xcrun and the JDK 21 that tools/upstream-lab/android/lab-env.sh names
#           (client lab checks that need no UPSTREAM and no emulator; not in CI)
#   docs    `npm ci` in the repository root
#   miri    the toolchain nightly-2026-11-01 with the components miri and rust-src (the
#           pin of fuzz/, DL-242); runs the tests of rivqen-ffi under Miri
#   ffi-host Linux or macOS with JDK 21, kotlinc 2.4 and Swift 6; JNA 5.19.1 (JNA_JAR, or
#           the download of tools/ffi-host/run.sh); KOTLIN_STDLIB for a compiler without
#           a bundled runtime (tools/ffi-host/README.md)
#   ffi-android the Rust targets aarch64-linux-android and x86_64-linux-android, the
#           crates fetched (`cargo fetch --locked`), and ANDROID_NDK_HOME or
#           RQ_ANDROID_CLANG_DIR (tools/ffi-android/README.md); without a compiler the
#           build step is skipped with a "skip" line
#   ffi-ios python3 (the fake-tool tests of tools/ffi-ios/run.sh and tools/ffi-mobile/mac.sh);
#           Swift 6 for the host run of the Swift smoke test, else that step is skipped
#           with a "skip" line (tools/ffi-ios/README.md)
#
# Exit code: 0 when every step passes, 1 otherwise. The log of a failed step is printed.

set -u

ROOT=$(cd "$(dirname "$0")/.." && pwd)
LOGS=$(mktemp -d "${TMPDIR:-/tmp}/rivqen-fulltest.XXXXXX")
trap 'rm -rf "$LOGS"' EXIT
FAILED=0

# step <name> <command>: run the command (in a subshell, from ROOT) and report the result.
step() {
  name=$1
  shift
  if (cd "$ROOT" && eval "$*") >"$LOGS/$name.log" 2>&1; then
    echo "ok    $name"
  else
    echo "FAIL  $name"
    tail -n 40 "$LOGS/$name.log" | sed 's/^/      /'
    FAILED=1
  fi
}

group_node() {
  step rqp-protocol 'cd tools/rqp-protocol && npm test'
  step rqp-protocol-gen 'node tools/rqp-protocol/gen.mjs --check'
  step rqp-protocol-check 'node tools/rqp-protocol/check.mjs'
  step server-demo 'cd examples/server-demo && npm test'
  step server-demo-fixtures 'node tools/rqp-protocol/check.mjs --server examples/server-demo/src/rqp.js'
  step rqp-schema 'cd tools/rqp-schema && npm test'
  step markup-node 'cd tools/rqp-markup/node && npm test'
  step crosscheck 'cd tools/rqp-markup/crosscheck && npm test'
  step corpus 'node --test "tools/rqp-markup/corpus/test/*.test.mjs"'
  step study 'node --test "tools/rqp-markup/study/relax/test/*.test.mjs" "tools/rqp-markup/study/noscript/test/*.test.mjs" "tools/rqp-markup/study/s4/test/*.test.mjs" "tools/rqp-markup/study/s5/test/*.test.mjs"'
  step bytes-study 'node --test "tools/rqp-protocol/study/bytes/test/*.test.mjs"'
  step webview-lab 'cd tools/webview-lab && npm test'
  step webview-lab-cases 'node tools/webview-lab/host/build-cases.mjs --check'
  step mutation-helper 'node --test "tools/mutation/test/*.test.mjs"'
  step legacy-fixtures 'cd tools/legacy-fixtures && npm test'
  step legacy-gen 'node tools/legacy-fixtures/gen.mjs --check'
  step conformance 'cd server/conformance && npm test'
  step conformance-rqp-http 'node server/conformance/e2e/run.mjs --module tools/rqp-protocol/src/server.mjs --suite rqp'
  step conformance-demo-http 'node server/conformance/e2e/run.mjs --module examples/server-demo/src/rqp.js --suite rqp'
  step conformance-legacy-http 'for p in legacy-canonical legacy-java legacy-node legacy-php; do node server/conformance/e2e/run.mjs --module tools/legacy-fixtures/src/server.mjs --suite legacy --profile "$p" || exit 1; done'
  step conformance-fails-http 'for m in broken app-only; do node server/conformance/e2e/run.mjs --module "tools/rqp-protocol/test/fixtures/$m-server.mjs" --suite rqp --expect fail || exit 1; done'
  step malformed-gen 'node tools/legacy-fixtures/gen.mjs --check --dir fixtures/malformed/legacy'
  step malformed-http 'node server/conformance/e2e/run.mjs --module tools/legacy-fixtures/src/server.mjs --suite legacy -- --fixtures fixtures/malformed/legacy'
  step upstream-lab-unit 'node --check tools/upstream-lab/node/app.js && node --test tools/upstream-lab/node/control.test.cjs'
  step upstream-lab-client 'node --test "tools/upstream-lab/client/test/*.test.mjs"'
  step client-evidence 'node tools/upstream-lab/client/check.mjs evidence/traces/client --require-functions'
  step spike-host 'cd tools/platform-spikes/host && npm test'
  step spike-check-tests 'node --test "tools/platform-spikes/check/test/*.test.mjs"'
  step ios-spike-join 'node --test "tools/platform-spikes/ios/test/*.test.mjs"'
  step android-spike-runlog 'node --test "tools/platform-spikes/android/test/*.test.mjs"'
  step url-interop 'node --test "tools/platform-spikes/url-interop/test/*.test.mjs"'
  step ffi-merge 'cd tools/platform-spikes/ffi-bench && node --test merge.test.mjs'
  step matrix-tests 'node --test "tools/platform-spikes/matrix/test/*.test.mjs"'
  step matrix-gen 'node tools/platform-spikes/matrix/gen.mjs --check'
  step spike-evidence 'node tools/platform-spikes/check/check.mjs'
}

group_python() {
  step markup-gen 'python3 tools/rqp-markup/gen.py --check'
  step markup-gen-unit 'python3 -m unittest tools/rqp-markup/test_gen.py'
}

group_core() {
  step core-unsafe 'sh tools/rust-core/check-unsafe.sh'
  # No I/O in the core crates (ADR-001, DL-180).
  step core-sansio 'sh tools/rust-core/check-sansio.sh'
  step core-fmt 'cargo fmt --all -- --check'
  step core-clippy 'cargo clippy --workspace --all-targets --all-features -q -- -D warnings'
  step core-test 'RUST_TEST_THREADS=4 cargo test --workspace --features rivqen-testkit/legacy -q'
  # The core without the legacy feature (WP-23 goal; DL-164).
  step core-no-legacy 'cargo clippy -p rivqen-integrity -p rivqen-template -p rivqen-cache -p rivqen-diff -p rivqen-url -p rivqen-session -p rivqen-core --all-targets --no-default-features -q -- -D warnings && RUST_TEST_THREADS=4 cargo test -p rivqen-integrity -p rivqen-template -p rivqen-cache -p rivqen-diff -p rivqen-url -p rivqen-session -p rivqen-core --no-default-features -q'
  # The storage driver without its test API (H-154): the library must build
  # and pass the lints when the feature `test-support` is off.
  step store-no-test-api 'cargo clippy -p rivqen-store --lib -q -- -D warnings && RUSTDOCFLAGS="-D warnings" cargo doc -p rivqen-store --no-deps -q'
  # H-154. Check normal and build edges for every platform. Propagate cargo errors.
  step ffi-no-test-api 'tree=$(cargo tree -p rivqen-ffi --all-features -e normal,build,features --target all) && if printf "%s\n" "$tree" | grep -F "rivqen-store feature \"test-support\""; then false; else test "$?" -eq 1; fi'
  # rivqen-ffi with and without the feature legacy (ADR-019 section 1 rule 6). A
  # workspace run with --features rivqen-testkit/legacy does not turn on
  # rivqen-ffi/legacy.
  step ffi-legacy 'RUST_TEST_THREADS=4 cargo test -p rivqen-ffi --features legacy -q'
  # The JNI functions of the byte channel (DL-271).
  step ffi-jni 'cargo clippy -p rivqen-ffi --all-targets --features jni -q -- -D warnings && RUST_TEST_THREADS=4 cargo test -p rivqen-ffi --features jni -q'
  step ffi-no-legacy 'cargo clippy -p rivqen-ffi --all-targets -q -- -D warnings && RUST_TEST_THREADS=4 cargo test -p rivqen-ffi -q'
  # Linear time of the legacy split and rebuild (C-16, DL-077), release build.
  step core-timing 'cargo test -p rivqen-template --release -q --test legacy_timing -- --ignored'
  step core-deny 'cargo deny check'
}

group_rust() {
  step rust 'cd tools/rqp-markup/rust && cargo fmt --check && cargo clippy --all-targets -q -- -D warnings && RUST_TEST_THREADS=4 cargo test -q'
  step rule-probe 'cd tools/rqp-markup/corpus/rule-probe && cargo build -q'
  step rust-reference 'cd server/rust-reference && cargo fmt --check && cargo clippy --all-targets -q -- -D warnings && RUST_TEST_THREADS=4 cargo test -q && cargo test -q --release --test legacy_rules legacy_linear_time -- --ignored && cargo build -q --release'
  # The runner by URL against the release binary (gate G1; DL-090).
  # The first start of a freshly linked binary is slow on macOS (a system check of the
  # new file), so start it once with --help before the runs.
  step rust-reference-http 'b=server/rust-reference/target/release/rivqen-reference; "$b" --help >/dev/null && e() { node server/conformance/e2e/run.mjs --command "$b" --arg --conformance --arg --port --arg 0 "$@"; }; e --suite rqp && for p in legacy-canonical legacy-java legacy-node legacy-php; do e --suite legacy --profile "$p" || exit 1; done && e --suite legacy -- --fixtures fixtures/malformed/legacy'
}

group_java() {
  step java 'cd tools/rqp-markup/java && gradle --quiet spotlessCheck build installDist'
}

group_php() {
  step php 'cd tools/rqp-markup/php && vendor/bin/phpunit && vendor/bin/phpstan analyse --no-progress'
}

group_diff() {
  step markup-runner-unit 'node --test "tools/rqp-markup/test/*.test.mjs"'
  step markup-diff 'node tools/rqp-markup/diff.mjs'
}

group_lab() {
  step android-lab-check 'sh tools/upstream-lab/android/check.sh'
  step ios-lab-check 'sh tools/upstream-lab/ios/check.sh'
  step spike-android-check 'sh tools/platform-spikes/android/check.sh'
  step ios-spike-core '. tools/platform-spikes/lab-env.sh && mkdir -p "$LAB_HOME/tmp" && cd tools/platform-spikes/ios/SpikeCore && swift test --scratch-path "$LAB_DERIVED/spikecore-build"'
  step ffi-bench-test '. tools/platform-spikes/lab-env.sh && mkdir -p "$LAB_HOME/tmp" && cd tools/platform-spikes/ffi-bench && cargo test --quiet'
}

group_miri() {
  # The handle table and the byte channel of the FFI under Miri (DL-242). The
  # exports are called from Rust; no foreign code runs.
  step miri-ffi 'MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-01 miri test -p rivqen-ffi -q'
  # The control plane with the legacy session (unit tests; no store, no file).
  step miri-ffi-legacy 'MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-01 miri test -p rivqen-ffi --features legacy --lib -q'
}

group_ffi_host() {
  # The binding generator and the host lifecycle suites of the FFI library (DL-247, H-181).
  step ffi-bindgen 'cd tools/ffi-bindgen && cargo fmt --check && cargo clippy --locked --all-targets -q -- -D warnings && cargo test --locked -q && cargo deny --config ../../deny.toml check licenses bans sources'
  step ffi-host 'sh tools/ffi-host/run.sh'
}

group_ffi_android() {
  # The Android library of rivqen-ffi: checker tests, then the builds and checks (DL-276).
  step ffi-android-lib 'sh tools/ffi-android/lib/test.sh'
  step ffi-android-device-test 'sh tools/ffi-android/lib/device-test.sh'
  if reason=$(cd "$ROOT" && sh tools/ffi-android/build.sh --probe 2>&1); then
    step ffi-android 'sh tools/ffi-android/build.sh'
  else
    echo "skip  ffi-android (${reason#ffi-android: })"
  fi
}

group_ffi_ios() {
  # The iOS runner and mac.sh with fake tools, then the Swift smoke test on the host (DL-248).
  step ffi-ios-test 'sh tools/ffi-ios/lib/test.sh'
  if command -v swiftc >/dev/null 2>&1; then
    step ffi-ios-host-smoke 'sh tools/ffi-ios/lib/host-smoke.sh'
  else
    echo "skip  ffi-ios-host-smoke (no swiftc on PATH)"
  fi
}

group_docs() {
  step docs 'npm run docs:build'
}

[ $# -eq 0 ] && set -- node python core rust java php diff lab docs
for g in "$@"; do
  case $g in
    node | python | core | rust | java | php | diff | lab | docs | miri) "group_$g" ;;
    ffi-host) group_ffi_host ;;
    ffi-android) group_ffi_android ;;
    ffi-ios) group_ffi_ios ;;
    *)
      echo "fulltest: unknown group '$g'" >&2
      exit 2
      ;;
  esac
done
exit $FAILED
