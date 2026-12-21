#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# The host variant of the device kit (WP-09 S3 T-02, T-03): runs the sources
# of smoke.dex and bench.dex on the host JVM with the host builds of the
# libraries, so a logic error shows before the device run. Run kit.sh first:
# this script uses the bindings and host libraries in its work directory.
#
# Usage: sh tools/ffi-android/lib/host-smoke.sh
# Environment: RQ_KIT_BUILD_DIR (as kit.sh), KOTLIN_STDLIB (as kit.sh),
#   JNA_JAR (the JNA 5.19.1 jar; default: download it, SHA-256 checked).
# Exit code: 0 when the smoke test and the bench self-check and quick cases pass.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
build=${RQ_KIT_BUILD_DIR:-$repo/out/ffi-android-kit-build}
jna_sha256=4fb141dd8ef6b0585ffceea4bc49602fbc6312fa977e2c488794ea3e6aafecae
jna_url=https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.19.1/jna-5.19.1.jar

fail() {
    echo "host-smoke: $*" >&2
    exit 1
}
if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
else
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
fi
case "$(uname -s)" in
    Darwin) ext=dylib ;;
    *) ext=so ;;
esac
bindings=$build/bindings/kotlin/uniffi/rivqen_ffi/rivqen_ffi.kt
lib=$build/bindings/lib/librivqen_ffi.$ext
bench_lib=$build/bench-host/release/libffi_bench.$ext
for f in "$bindings" "$lib" "$bench_lib" "$build/bench-gen/uniffi/ffi_bench/ffi_bench.kt"; do
    [ -f "$f" ] || fail "missing $f: run sh tools/ffi-android/kit.sh first"
done
if [ -z "${KOTLIN_STDLIB:-}" ]; then
    kotlinc_real=$(readlink -f "$(command -v kotlinc)" 2>/dev/null || command -v kotlinc)
    for f in "$(dirname "$kotlinc_real")"/../lib/kotlin-stdlib.jar "$(dirname "$kotlinc_real")"/../lib/kotlin-stdlib-[0-9]*.jar; do
        if [ -f "$f" ]; then
            KOTLIN_STDLIB=$f
            break
        fi
    done
fi
[ -f "${KOTLIN_STDLIB:-}" ] || fail "no Kotlin standard library: set KOTLIN_STDLIB"
if [ -z "${JNA_JAR:-}" ]; then
    JNA_JAR=$build/downloads/jna-5.19.1.jar
    if [ ! -f "$JNA_JAR" ]; then
        mkdir -p "$build/downloads"
        curl -fsSL -o "$JNA_JAR.part" "$jna_url" || fail "cannot download $jna_url; set JNA_JAR"
        mv "$JNA_JAR.part" "$JNA_JAR"
    fi
fi
[ "$(sha256 "$JNA_JAR")" = "$jna_sha256" ] || fail "the SHA-256 of $JNA_JAR is not $jna_sha256"
cp=$JNA_JAR:$KOTLIN_STDLIB
host=$build/host
rm -rf "$host"
mkdir -p "$host/work"

echo "host-smoke: compile the smoke sources for the host JVM"
kotlinc -cp "$JNA_JAR" "$bindings" "$repo/tools/ffi-host/kotlin/NativeStream.kt" "$repo"/tools/ffi-android/smoke/*.kt \
    -d "$host/smoke.jar" >"$host/smoke-kotlinc.log" 2>&1 || { cat "$host/smoke-kotlinc.log" >&2; fail "kotlinc failed"; }
page=$repo/fixtures/legacy/pages/a.html
status=0
java -cp "$host/smoke.jar:$cp" SmokeKt --lib "$lib" --work "$host/work" --page "$page" \
    --sha256 "$(sha256 "$page")" >"$host/smoke.log" 2>&1 || status=1
grep '^{' "$host/smoke.log" || true
[ "$status" = 0 ] || { echo "host-smoke: the smoke test failed (log $host/smoke.log)" >&2; }

echo "host-smoke: compile the bench harness for the host JVM"
kotlinc -cp "$JNA_JAR" "$build/bench-gen/uniffi/ffi_bench/ffi_bench.kt" \
    "$repo"/tools/platform-spikes/ffi-bench/jvm/src/main/kotlin/dev/rivqen/spikes/ffi/*.kt \
    -d "$host/bench.jar" >"$host/bench-kotlinc.log" 2>&1 || { cat "$host/bench-kotlinc.log" >&2; fail "kotlinc failed"; }
bench() {
    java -cp "$host/bench.jar:$cp" dev.rivqen.spikes.ffi.MainKt --lib "$bench_lib" "$@"
}
bench --selfcheck || status=1
for direction in read write; do
    for path in uniffi-kotlin jni-direct jni-bytearray; do
        bench --path "$path" --direction "$direction" --size 1048576 --chunk 16384 --warmup 2 --docs 5 \
            --out "$host/case-$direction-$path.json" || status=1
    done
done
[ "$status" = 0 ] || fail "a host check failed"
echo "host-smoke: smoke test and bench harness pass on the host JVM"
