#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# The host lifecycle suites of the FFI library (WP-09 S2 T-08; DL-247,
# H-181, H-182). One entry: generate the bindings, compile and run the
# Kotlin suite on the host JVM and the Swift suite, once for each build of
# the library (default: feature `jni`; legacy: features `legacy,jni`).
#
# Environment:
#   JNA_JAR        the JNA 5.19.1 jar; default: download it into build/
#                  from Maven Central and check its SHA-256
#   KOTLIN_STDLIB  the Kotlin standard library jar; default: lib/kotlin-stdlib.jar
#                  of the kotlinc distribution on PATH
#   FFI_HOST_ONLY  kotlin or swift: run one language only
set -eu
unset CARGO_TARGET_DIR
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
build="$here/build"
jna_version=5.19.1
jna_sha256=4fb141dd8ef6b0585ffceea4bc49602fbc6312fa977e2c488794ea3e6aafecae
jna_url="https://repo1.maven.org/maven2/net/java/dev/jna/jna/$jna_version/jna-$jna_version.jar"

fail() {
    echo "ffi-host: $*" >&2
    exit 1
}

only=${FFI_HOST_ONLY:-}
case "$only" in
    "" | kotlin | swift) ;;
    *) fail "FFI_HOST_ONLY must be kotlin or swift, not '$only'." ;;
esac

case "$(uname -s)" in
    Linux) libfile=librivqen_ffi.so ;;
    Darwin) libfile=librivqen_ffi.dylib ;;
    *) fail "run on Linux or macOS (H-182)." ;;
esac

tools="cargo"
[ "$only" = swift ] || tools="$tools java kotlinc"
[ "$only" = kotlin ] || tools="$tools swiftc"
missing=""
for tool in $tools; do
    command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
done
[ -z "$missing" ] || fail "missing tools:$missing. Install a JDK (21), kotlinc (2.4) and Swift 6, or set FFI_HOST_ONLY."

mkdir -p "$build"

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

if [ "$only" != swift ]; then
    if [ -z "${JNA_JAR:-}" ]; then
        JNA_JAR="$build/jna-$jna_version.jar"
        if [ ! -f "$JNA_JAR" ]; then
            command -v curl >/dev/null 2>&1 || fail "missing curl; set JNA_JAR to the JNA $jna_version jar."
            curl -fsSL -o "$JNA_JAR.part" "$jna_url" || fail "cannot download $jna_url; set JNA_JAR."
            mv "$JNA_JAR.part" "$JNA_JAR"
        fi
    fi
    [ -f "$JNA_JAR" ] || fail "JNA_JAR is not a file: $JNA_JAR"
    [ "$(sha256 "$JNA_JAR")" = "$jna_sha256" ] || fail "the SHA-256 of $JNA_JAR is not $jna_sha256 (JNA $jna_version)."
    if [ -z "${KOTLIN_STDLIB:-}" ]; then
        # The layout of the kotlinc distribution: bin/kotlinc and lib/kotlin-stdlib.jar.
        kotlinc_bin=$(command -v kotlinc)
        kotlinc_real=$(readlink -f "$kotlinc_bin" 2>/dev/null || echo "$kotlinc_bin")
        KOTLIN_STDLIB="$(dirname "$kotlinc_real")/../lib/kotlin-stdlib.jar"
    fi
    [ -f "$KOTLIN_STDLIB" ] ||
        fail "no Kotlin standard library at $KOTLIN_STDLIB; set KOTLIN_STDLIB to kotlin-stdlib.jar."
fi

# 1. The generator, then the two builds of the library and their bindings.
(cd "$repo/tools/ffi-bindgen" && cargo build --locked -q) || fail "cannot build tools/ffi-bindgen."
gen="$repo/tools/ffi-bindgen/target/debug/ffi-bindgen"
"$gen" --repo "$repo" --out "$build/default" --features jni
"$gen" --repo "$repo" --out "$build/legacy" --features legacy,jni
# The bindings are the same for both builds: one form of every record (FFI §10).
for f in kotlin/uniffi/rivqen_ffi/rivqen_ffi.kt swift/rivqen_ffi.swift swift/rivqen_ffiFFI.h; do
    cmp -s "$build/default/$f" "$build/legacy/$f" || fail "the bindings of the two builds differ: $f"
done

status=0

# 2. Kotlin on the host JVM.
if [ "$only" != swift ]; then
    classpath="$JNA_JAR:$KOTLIN_STDLIB"
    kotlinc -cp "$classpath" "$build/default/kotlin/uniffi/rivqen_ffi/rivqen_ffi.kt" \
        "$here"/kotlin/*.kt -d "$build/kotlin-suite.jar" 2>"$build/kotlinc.log" ||
        { cat "$build/kotlinc.log" >&2; fail "the Kotlin suite does not compile."; }
    for variant in default legacy; do
        lib="$build/$variant/lib"
        java -Xcheck:jni -Djna.library.path="$lib" -Drivqen.lib="$lib/$libfile" \
            -cp "$build/kotlin-suite.jar:$classpath" MainKt "$variant" || status=1
    done
fi

# 3. Swift (Swift for Linux in the sandbox; macOS points are RESEARCH, H-182).
if [ "$only" != kotlin ]; then
    for variant in default legacy; do
        out="$build/$variant"
        cp "$out/swift/rivqen_ffiFFI.modulemap" "$out/swift/module.modulemap"
        swiftc -swift-version 6 -I "$out/swift" \
            -import-objc-header "$repo/crates/rivqen-ffi/include/rivqen_stream.h" \
            "$out/swift/rivqen_ffi.swift" "$repo/crates/rivqen-ffi/bindings/swift/RivqenStream.swift" \
            "$here"/swift/*.swift \
            -L "$out/lib" -lrivqen_ffi -Xlinker -rpath -Xlinker "$out/lib" \
            -o "$out/swift-suite" 2>"$out/swiftc.log" ||
            { cat "$out/swiftc.log" >&2; fail "the Swift suite does not compile ($variant)."; }
        "$out/swift-suite" "$variant" || status=1
    done
fi

[ "$status" = 0 ] || fail "a case failed (see the FAIL lines)."
echo "ffi-host: all cases passed."
