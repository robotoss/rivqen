#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
set -eu
unset CARGO_TARGET_DIR
cd "$(dirname "$0")"

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

case ${1:-host} in
    host)
        missing=""
        for tool in java javac kotlinc swiftc; do
            command -v "$tool" >/dev/null || missing="$missing $tool"
        done
        if [ -n "$missing" ]; then
            echo "Missing host tools:$missing. Run on Linux or macOS with a JDK, Kotlin and Swift." >&2
            exit 1
        fi
        test -f "${JNA_JAR:-}" || { echo "Set JNA_JAR to the JNA 5.19.1 jar." >&2; exit 1; }
        [ "$(sha256 "$JNA_JAR")" = "4fb141dd8ef6b0585ffceea4bc49602fbc6312fa977e2c488794ea3e6aafecae" ] ||
            { echo "JNA 5.19.1 SHA-256 mismatch." >&2; exit 1; }
        if [ -n "${KOTLIN_STDLIB:-}" ] && [ ! -f "$KOTLIN_STDLIB" ]; then
            echo "KOTLIN_STDLIB must point to the Kotlin standard library jar." >&2
            exit 1
        fi
        ;;
    generate) ;;
    *) echo "Usage: ./run.sh [host|generate]" >&2; exit 2 ;;
esac

out="$PWD/target"
bin="$out/debug"
lib="$bin/libffi_probe.so"
if [ "$(uname -s)" = Darwin ]; then lib="$bin/libffi_probe.dylib"; fi
cargo test --locked
cargo test --locked --features extra-variant
cargo build --locked --features generator --bin generate
for feature in bad-close bad-message default; do
    if [ "$feature" = default ]; then
        cargo build --locked --lib
    else
        cargo build --locked --lib --features "$feature"
    fi
    "$bin/generate" generate --language kotlin --language swift --no-format \
        --metadata-no-deps --out-dir "$out/$feature" "$lib"
done
if [ "${1:-host}" = generate ]; then exit 0; fi

gen="$out/default"
cp "$gen/ffi_probeFFI.modulemap" "$gen/module.modulemap"
swiftc -swift-version 6 -I "$gen" "$gen/ffi_probe.swift" main.swift \
    -L "$bin" -lffi_probe -Xlinker -rpath -Xlinker "$bin" -o "$out/swift-test"
"$out/swift-test"
ulimit -c 0
status=0
"$out/swift-test" crash >"$out/crash.log" 2>&1 || status=$?
if [ "$status" -le 128 ] || ! grep -q 'probe panic' "$out/crash.log"; then
    cat "$out/crash.log" >&2
    echo "Expected a fatal Swift panic." >&2
    exit 1
fi

kt=uniffi/ffi_probe/ffi_probe.kt
classpath="$JNA_JAR"
set -- -include-runtime
if [ -n "${KOTLIN_STDLIB:-}" ]; then
    # The standalone compiler wrapper has no runtime to bundle.
    classpath="$classpath:$KOTLIN_STDLIB"
    set --
fi
kotlinc -cp "$classpath" "$gen/$kt" Probe.kt "$@" -d "$out/test.jar"
for name in close message; do
    log="$out/$name.log"
    if kotlinc -cp "$classpath" "$out/bad-$name/$kt" -d "$out/bad-$name.jar" >"$log" 2>&1; then
        echo "Unexpected Kotlin success for $name." >&2
        exit 1
    fi
    if ! grep -Eiq 'error:.*(conflict|hides|overrid|clash)' "$log" ||
        ! grep -Eiq "(fun|val|var) .?$name" "$log"; then
        cat "$log" >&2
        exit 1
    fi
done
java -Djna.library.path="$bin" -cp "$out/test.jar:$classpath" ProbeKt
