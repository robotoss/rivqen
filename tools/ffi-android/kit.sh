#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Builds the Android device kit of WP-09 S3 (T-02, T-03; DL-248, DL-275, H-165,
# H-183): a self-contained directory that tools/ffi-android/device.sh pushes to
# a device. It needs no device. It runs in the sandbox and on the Mac.
#
# Usage: sh tools/ffi-android/kit.sh [--out DIR]
#
# Kit layout (default DIR: out/ffi-android-kit; git must ignore it):
#   lib/<abi>/librivqen_ffi.so    the stripped legacy build of build.sh (features legacy,jni)
#   lib/<abi>/libjnidispatch.so   JNA 5.19.1, from the Maven Central AAR (SHA-256 pinned)
#   lib/<abi>/libffi_bench.so     the ffi-bench library (release, stripped)
#   tests/<abi>/<name>            cargo test --no-run binaries (stripped); tests/<abi>/list.txt
#   tests.json                    the test manifest: binaries and the tests that need the host
#   smoke.dex, page.html, page.sha256   the smoke test of DL-248 and its served page
#   bench.dex                     the ffi-bench JVM harness for ART
#   kit.json                      commit, tools, sizes and the SHA-256 of every file
#
# Environment:
#   RQ_KIT_ABIS          default "arm64-v8a x86_64"
#   RQ_KIT_BUILD_DIR     work directory, default <repository>/target/ffi-android-kit
#   RQ_D8_JAR            d8.jar; default the newest $ANDROID_HOME/build-tools/*/lib/d8.jar,
#                        else $HOME/.local/android/android-16/lib/d8.jar (the sandbox)
#   RQ_ANDROID_JAR       android.jar; default the newest $ANDROID_HOME/platforms/*/android.jar,
#                        else $HOME/.local/android/android-36.1/android.jar (the sandbox)
#   RQ_JNA_AAR           a local jna-5.19.1.aar (checked like a download)
#   KOTLIN_STDLIB        kotlin-stdlib.jar; default lib/kotlin-stdlib*.jar of the kotlinc
#                        distribution on PATH
#   RQ_ANDROID_CLANG_DIR, ANDROID_NDK_HOME, RQ_ANDROID_LLVM_DIR   as for build.sh
# Exit code: 0 when the kit is complete, 1 on any error, 2 for a usage error.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
. "$here/lib/toolchain.sh"
RQ_GIT_WHO=ffi-android-kit
. "$here/lib/git.sh"

jna_version=5.19.1
# The AAR of JNA 5.19.1 on Maven Central. The SHA-256 is the value of
# tools/platform-spikes/ffi-bench/jvm/gradle/verification-metadata.xml; the
# SHA-1 is the published jna-5.19.1.aar.sha1 (checked on 2026-12-18).
jna_aar_sha256=b57125cb7d16253f0d65a80f7d3a4c3664effa711b8bdbb7f87fb572ce1624ed
jna_aar_sha1=af25a9b1e286a62e2786388671c703b9a1f75a65
jna_aar_url="https://repo1.maven.org/maven2/net/java/dev/jna/jna/$jna_version/jna-$jna_version.aar"
smoke_page="$repo/fixtures/legacy/pages/a.html"
# Reference.reachabilityFence (dev.rivqen.NativeStream) needs API 28.
smoke_min_sdk=28

fail() {
    echo "ffi-android kit: $*" >&2
    exit 1
}
usage() {
    echo "usage: sh tools/ffi-android/kit.sh [--out DIR]" >&2
    exit 2
}
say() {
    echo "ffi-android kit: $*"
}

out=$repo/out/ffi-android-kit
while [ $# -gt 0 ]; do
    case "$1" in
        --out)
            [ $# -ge 2 ] || usage
            out=$2
            shift 2
            ;;
        *) usage ;;
    esac
done

abis=${RQ_KIT_ABIS:-arm64-v8a x86_64}
[ -n "$abis" ] || fail "RQ_KIT_ABIS is empty"
for abi in $abis; do
    case "$abi" in
        arm64-v8a | x86_64) ;;
        *) fail "unknown ABI '$abi' (arm64-v8a or x86_64; DL-276)" ;;
    esac
done

# --- tools ----------------------------------------------------------------
for tool in cargo rustc java kotlinc unzip git; do
    command -v "$tool" >/dev/null 2>&1 || fail "missing tool: $tool"
done
if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
    sha1() { sha1sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
    sha1() { shasum -a 1 "$1" | cut -d ' ' -f 1; }
else
    fail "missing tool: sha256sum or shasum"
fi
objcopy=$(rq_find_llvm llvm-objcopy)
objdump=$(rq_find_llvm llvm-objdump)
[ -n "$objcopy" ] || fail "missing tool: llvm-objcopy (set RQ_ANDROID_LLVM_DIR)"
[ -n "$objdump" ] || fail "missing tool: llvm-objdump (set RQ_ANDROID_LLVM_DIR)"
clang_dir=$(rq_clang_dir)
[ -n "$clang_dir" ] && [ -d "$clang_dir" ] ||
    fail "no Android compiler: set RQ_ANDROID_CLANG_DIR, or ANDROID_NDK_HOME (see README)"
api=${RQ_ANDROID_API:-26}

newest() { # newest <dir> <path below each child>: the path in the child with the highest version
    [ -d "$1" ] || return 0
    for child in $(ls "$1" | sort -V -r); do
        if [ -f "$1/$child/$2" ]; then
            echo "$1/$child/$2"
            return 0
        fi
    done
}
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
d8_jar=${RQ_D8_JAR:-}
[ -n "$d8_jar" ] || [ -z "$sdk" ] || d8_jar=$(newest "$sdk/build-tools" lib/d8.jar)
[ -n "$d8_jar" ] || d8_jar=$HOME/.local/android/android-16/lib/d8.jar
[ -f "$d8_jar" ] || fail "no d8.jar ($d8_jar): set RQ_D8_JAR or ANDROID_HOME"
android_jar=${RQ_ANDROID_JAR:-}
[ -n "$android_jar" ] || [ -z "$sdk" ] || android_jar=$(newest "$sdk/platforms" android.jar)
[ -n "$android_jar" ] || android_jar=$HOME/.local/android/android-36.1/android.jar
[ -f "$android_jar" ] || fail "no android.jar ($android_jar): set RQ_ANDROID_JAR or ANDROID_HOME"
if [ -z "${KOTLIN_STDLIB:-}" ]; then
    kotlinc_real=$(readlink -f "$(command -v kotlinc)" 2>/dev/null || command -v kotlinc)
    for f in "$(dirname "$kotlinc_real")"/../lib/kotlin-stdlib.jar "$(dirname "$kotlinc_real")"/../lib/kotlin-stdlib-[0-9]*.jar; do
        if [ -f "$f" ]; then
            KOTLIN_STDLIB=$f
            break
        fi
    done
fi
[ -f "${KOTLIN_STDLIB:-}" ] || fail "no Kotlin standard library: set KOTLIN_STDLIB to kotlin-stdlib.jar"

d8() {
    java -cp "$d8_jar" com.android.tools.r8.D8 "$@"
}

# --- directories --------------------------------------------------------------
build=${RQ_KIT_BUILD_DIR:-$repo/target/ffi-android-kit}
absolute() { # absolute <path>: the path from /, without making it
    if [ -d "$1" ]; then
        (cd "$1" && pwd)
    elif [ -d "$(dirname "$1")" ]; then
        echo "$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
    else
        case "$1" in /*) echo "$1" ;; *) echo "$PWD/$1" ;; esac
    fi
}
build=$(absolute "$build")
out=$(absolute "$out")
# The commit of the build, read before any build: a repository that git
# refuses (for example "dubious ownership") stops the script here.
commit=$(rq_git "$repo" rev-parse --short HEAD) || fail "cannot read the commit with git"
porcelain=$(rq_git "$repo" status --porcelain) || fail "cannot read the commit with git"
if [ -n "$porcelain" ]; then
    commit="$commit-dirty"
fi

inside_repo() {
    case "$1/" in "$repo"/*) return 0 ;; *) return 1 ;; esac
}
for dir in "$build" "$out"; do
    if inside_repo "$dir"; then
        # rq_git stops with the message of git when git fails; 1 is "not ignored".
        rq_git "$repo" check-ignore -q "$dir" ||
            fail "$dir is in the repository and git does not ignore it"
    fi
done
[ "$out" != "$repo" ] || fail "the kit directory cannot be the repository"
mkdir -p "$build" "$out"
# A kit directory is replaced only when it is empty or an older kit.
if [ -n "$(ls -A "$out")" ]; then
    [ -f "$out/.rivqen-kit" ] || fail "$out is not empty and is not a kit; give another --out"
    rm -rf "$out"
    mkdir -p "$out"
fi
: >"$out/.rivqen-kit"

# --- 1. JNA 5.19.1 AAR (SHA-256 and SHA-1 pinned) ----------------------------
mkdir -p "$build/downloads"
aar=${RQ_JNA_AAR:-$build/downloads/jna-$jna_version.aar}
if [ ! -f "$aar" ]; then
    [ -z "${RQ_JNA_AAR:-}" ] || fail "RQ_JNA_AAR is not a file: $aar"
    command -v curl >/dev/null 2>&1 || fail "missing curl; set RQ_JNA_AAR to jna-$jna_version.aar"
    say "download $jna_aar_url"
    curl -fsSL -o "$aar.part" "$jna_aar_url" || fail "cannot download $jna_aar_url"
    published=$(curl -fsSL "$jna_aar_url.sha1" | cut -c 1-40) || fail "cannot download $jna_aar_url.sha1"
    [ "$published" = "$jna_aar_sha1" ] ||
        fail "the published SHA-1 of the JNA AAR is '$published', not the pinned $jna_aar_sha1"
    mv "$aar.part" "$aar"
fi
[ "$(sha256 "$aar")" = "$jna_aar_sha256" ] || fail "the SHA-256 of $aar is not $jna_aar_sha256"
[ "$(sha1 "$aar")" = "$jna_aar_sha1" ] || fail "the SHA-1 of $aar is not $jna_aar_sha1"
rm -rf "$build/jna"
mkdir -p "$build/jna"
unzip -q -o "$aar" classes.jar 'jni/*' -d "$build/jna"
jna_classes=$build/jna/classes.jar

check_align() { # check_align <so>: every LOAD segment aligned to 16 KiB or more
    aligns=$("$objdump" -p "$1" | awk '$1 == "LOAD" { for (i = 1; i <= NF; i++) if ($i == "align") print $(i + 1) }' | sort -u)
    [ -n "$aligns" ] || fail "no LOAD segment in $1"
    for a in $aligns; do
        case "$a" in
            "2**14" | "2**15" | "2**16") ;;
            *) fail "a LOAD segment of $1 is aligned to $a, not 16 KiB" ;;
        esac
    done
}

triple_of() {
    case "$1" in
        arm64-v8a) echo aarch64-linux-android ;;
        x86_64) echo x86_64-linux-android ;;
        # Invariant: the ABI list was checked above; this arm is never reached.
        *) fail "unknown ABI '$1'" ;;
    esac
}

# The linker and C compiler of an Android target, as build.sh sets them, and
# 16 KiB pages for every binary of the target (test binaries included).
use_target() { # use_target <abi>
    triple=$(triple_of "$1")
    cc=$(rq_find_clang "$clang_dir" "$triple" "$api")
    [ -n "$cc" ] || fail "missing tool: $clang_dir/$triple$api-clang or $clang_dir/$triple-clang"
    ar=$(rq_find_llvm llvm-ar)
    [ -n "$ar" ] || fail "missing tool: llvm-ar (set RQ_ANDROID_LLVM_DIR)"
    upper=$(echo "$triple" | tr 'a-z-' 'A-Z_')
    lower=$(echo "$triple" | tr '-' '_')
    export "CARGO_TARGET_${upper}_LINKER=$cc"
    export "CARGO_TARGET_${upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"
    export "CC_${lower}=$cc"
    export "AR_${lower}=$ar"
    export RQ_ANDROID_API="$api"
}

# --- 2. the library (build.sh, variant legacy) -------------------------------
say "build librivqen_ffi.so (tools/ffi-android/build.sh, variant legacy)"
# build.sh uses its own build directory (RQ_ANDROID_BUILD_DIR, default target/ffi-android).
android_build=${RQ_ANDROID_BUILD_DIR:-$repo/target/ffi-android}
RQ_ANDROID_ABIS="$abis" RQ_ANDROID_VARIANTS=legacy RQ_ANDROID_BUILD_DIR="$android_build" \
    sh "$here/build.sh" || fail "build.sh failed"
compiler=$(sed -n 's/^  "compiler": "\(.*\)",$/\1/p' "$android_build/sizes.json")
for abi in $abis; do
    mkdir -p "$out/lib/$abi"
    cp "$android_build/jniLibs/legacy/$abi/librivqen_ffi.so" "$out/lib/$abi/"
    [ -f "$build/jna/jni/$abi/libjnidispatch.so" ] || fail "the JNA AAR has no jni/$abi/libjnidispatch.so"
    cp "$build/jna/jni/$abi/libjnidispatch.so" "$out/lib/$abi/"
    check_align "$out/lib/$abi/libjnidispatch.so"
done

# --- 3. the ffi-bench library for each ABI and its host bindings -------------
bench_src=$repo/tools/platform-spikes/ffi-bench
unset CARGO_TARGET_DIR
for abi in $abis; do
    say "build libffi_bench.so for $abi"
    (
        use_target "$abi"
        cd "$bench_src"
        CARGO_TARGET_DIR="$build/bench-cargo" cargo build --locked --release --lib --target "$triple" -q
    ) || fail "the ffi-bench build for $abi failed"
    triple=$(triple_of "$abi")
    "$objcopy" --strip-all "$build/bench-cargo/$triple/release/libffi_bench.so" "$out/lib/$abi/libffi_bench.so" ||
        fail "llvm-objcopy failed for libffi_bench.so ($abi)"
    check_align "$out/lib/$abi/libffi_bench.so"
done
say "ffi-bench host library and Kotlin bindings"
(
    cd "$bench_src"
    export CARGO_TARGET_DIR="$build/bench-host"
    cargo build --locked --release --features bindgen --bin uniffi-bindgen -q
    cargo build --locked --release --lib -q
) || fail "the ffi-bench host build failed"
case "$(uname -s)" in
    Darwin) bench_host_lib=$build/bench-host/release/libffi_bench.dylib ;;
    *) bench_host_lib=$build/bench-host/release/libffi_bench.so ;;
esac
rm -rf "$build/bench-gen"
"$build/bench-host/release/uniffi-bindgen" generate --language kotlin --no-format \
    --metadata-no-deps --out-dir "$build/bench-gen" "$bench_host_lib" >/dev/null ||
    fail "uniffi-bindgen of ffi-bench failed"

# --- 4. the rivqen-ffi Kotlin bindings (tools/ffi-bindgen) -------------------
say "rivqen-ffi Kotlin bindings (tools/ffi-bindgen, features legacy,jni)"
(cd "$repo/tools/ffi-bindgen" && cargo build --locked -q) || fail "cannot build tools/ffi-bindgen"
rm -rf "$build/bindings"
"$repo/tools/ffi-bindgen/target/debug/ffi-bindgen" --repo "$repo" --out "$build/bindings" \
    --features legacy,jni >/dev/null || fail "ffi-bindgen failed"
bindings=$build/bindings/kotlin/uniffi/rivqen_ffi/rivqen_ffi.kt

# --- 5. test binaries --------------------------------------------------------
# A test that reads a file of the host at run time cannot run on the device.
# Only the tests below do; a new one stops the kit until the manifest names it.
known_host_tests="crates/rivqen-ffi/tests/ffi_jni_host.rs"
found=$(cd "$repo" && grep -r -l -E 'CARGO_MANIFEST_DIR|env::var|Command::new' \
    crates/rivqen-ffi/src crates/rivqen-ffi/tests crates/rivqen-stream/src crates/rivqen-stream/tests | sort)
for f in $found; do
    case " $known_host_tests " in
        *" $f "*) ;;
        *) fail "$f reads the environment or starts a process: add it to the test manifest of kit.sh" ;;
    esac
done

test_configs="ffi-legacy ffi-default stream"
test_args() {
    case "$1" in
        ffi-legacy) echo "-p rivqen-ffi --features legacy,jni" ;;
        ffi-default) echo "-p rivqen-ffi --features jni" ;;
        stream) echo "-p rivqen-stream" ;;
        # Invariant: the list above is fixed; this arm is never reached.
        *) fail "unknown test configuration '$1'" ;;
    esac
}
for abi in $abis; do
    mkdir -p "$out/tests/$abi"
    : >"$out/tests/$abi/list.txt"
    for config in $test_configs; do
        say "test binaries $config for $abi"
        # shellcheck disable=SC2046 # the arguments are words
        (
            use_target "$abi"
            cd "$repo"
            # No debug information: smaller binaries, same tests.
            CARGO_PROFILE_DEV_DEBUG=false CARGO_PROFILE_TEST_DEBUG=false \
                CARGO_TARGET_DIR="$build/test-cargo" \
                cargo test --locked --no-run --target "$triple" $(test_args "$config") \
                --message-format=json-render-diagnostics -q >"$build/tests-$config-$abi.json"
        ) || fail "cargo test --no-run failed for $config $abi"
        grep '"reason":"compiler-artifact"' "$build/tests-$config-$abi.json" |
            grep '"executable":"' >"$build/tests-$config-$abi.exe" || true
        [ -s "$build/tests-$config-$abi.exe" ] || fail "cargo gave no test binary for $config $abi"
        while IFS= read -r line; do
            exe=$(printf '%s\n' "$line" | sed 's/.*"executable":"\([^"]*\)".*/\1/')
            target=$(printf '%s\n' "$line" | sed 's/.*"target":{[^}]*"name":"\([^"]*\)".*/\1/')
            case "$line" in
                *'"kind":["lib"]'*) target=lib ;;
            esac
            name=$config-$target
            "$objcopy" --strip-all "$exe" "$out/tests/$abi/$name" || fail "llvm-objcopy failed for $exe"
            chmod 755 "$out/tests/$abi/$name"
            echo "$name" >>"$out/tests/$abi/list.txt"
        done <"$build/tests-$config-$abi.exe"
    done
done
first_abi=${abis%% *}
{
    echo "{"
    echo '  "schema": "rivqen-ffi-android-tests/1",'
    echo '  "run": "each binary with TMPDIR=<run directory>/tmp, working directory <run directory>/work, no arguments",'
    echo '  "configurations": {'
    echo '    "ffi-legacy": "cargo test -p rivqen-ffi --features legacy,jni",'
    echo '    "ffi-default": "cargo test -p rivqen-ffi --features jni",'
    echo '    "stream": "cargo test -p rivqen-stream"'
    echo '  },'
    echo '  "host_files": "none at run time: the fixtures of ffi_header, ffi_lifecycle_store and ffi_lifecycle_legacy are compiled in (include_bytes!, include_str!); the stores use TMPDIR",'
    echo '  "skipped": ['
    echo '    {"binary": "ffi-legacy-ffi_jni_host, ffi-default-ffi_jni_host", "test": "ffi_jni_host", "reason": "needs a JDK 21 and RQ_JNI_FIXTURE on the host; #[ignore] in the crate, so libtest does not run it"}'
    echo '  ],'
    printf '  "binaries": ['
    sep=""
    while IFS= read -r name; do
        printf '%s"%s"' "$sep" "$name"
        sep=", "
    done <"$out/tests/$first_abi/list.txt"
    echo ']'
    echo "}"
} >"$out/tests.json"

# --- 6. smoke.dex and bench.dex ----------------------------------------------
dex() { # dex <name> <classes jar>...: one classes.dex as <out>/<name>
    name=$1
    shift
    rm -rf "$build/dex-$name"
    mkdir -p "$build/dex-$name"
    d8 --release --min-api "$api" --lib "$android_jar" --output "$build/dex-$name" "$@" \
        >"$build/d8-$name.log" 2>&1 || { cat "$build/d8-$name.log" >&2; fail "d8 failed for $name"; }
    [ ! -f "$build/dex-$name/classes2.dex" ] || fail "$name needs more than one DEX file"
    cp "$build/dex-$name/classes.dex" "$out/$name"
}
# The sources compile against android.jar (no JDK), so an API that ART does not
# have fails here and not on the device.
kotlin_android() { # kotlin_android <jar> <sources>...
    jar=$1
    shift
    kotlinc -no-jdk -cp "$android_jar:$jna_classes" "$@" -d "$jar" >"$jar.log" 2>&1 ||
        { cat "$jar.log" >&2; fail "kotlinc failed for $jar"; }
}
say "smoke.dex"
kotlin_android "$build/smoke.jar" "$bindings" "$repo/tools/ffi-host/kotlin/NativeStream.kt" "$here"/smoke/*.kt
dex smoke.dex "$build/smoke.jar" "$KOTLIN_STDLIB" "$jna_classes"
cp "$smoke_page" "$out/page.html"
page_sha=$(sha256 "$out/page.html")
echo "$page_sha" >"$out/page.sha256"
say "bench.dex"
# The harness compiles against the JDK, as its Gradle build does: with
# android.jar, ByteBuffer.flip() gives a Buffer and Main.kt does not compile.
# The harness is not changed here (T-03 non-goal).
kotlinc -cp "$jna_classes" "$build/bench-gen/uniffi/ffi_bench/ffi_bench.kt" \
    "$bench_src"/jvm/src/main/kotlin/dev/rivqen/spikes/ffi/*.kt -d "$build/bench.jar" >"$build/bench.jar.log" 2>&1 ||
    { cat "$build/bench.jar.log" >&2; fail "kotlinc failed for $build/bench.jar"; }
dex bench.dex "$build/bench.jar" "$KOTLIN_STDLIB" "$jna_classes"

# --- 7. kit.json -------------------------------------------------------------
json_str() {
    printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g' | tr -d '\n\r')"
}
size_of() {
    wc -c <"$1" | tr -d ' '
}
ndk="NOT FOUND"
if [ -n "${ANDROID_NDK_HOME:-}" ] && [ -f "$ANDROID_NDK_HOME/source.properties" ]; then
    ndk=$(sed -n 's/^Pkg.Revision *= *//p' "$ANDROID_NDK_HOME/source.properties")
fi
kotlin_version=$(kotlinc -version 2>&1 | sed -n 's/.*kotlinc-jvm \([^ ]*\).*/\1/p' | head -n 1)
d8_version=$(d8 --version 2>/dev/null | head -n 1)
rustc_version=$(cd "$repo" && rustc --version)
{
    echo "{"
    echo '  "schema": "rivqen-ffi-android-kit/1",'
    echo "  \"commit\": $(json_str "$commit"),"
    echo "  \"built_at\": $(json_str "$(date -u +%Y-%m-%dT%H:%M:%SZ)"),"
    echo "  \"build_host\": $(json_str "$(uname -s) $(uname -r) $(uname -m)"),"
    echo "  \"rustc\": $(json_str "$rustc_version"),"
    echo "  \"compiler\": $(json_str "$compiler"),"
    echo "  \"ndk\": $(json_str "$ndk"),"
    echo "  \"api\": $api,"
    echo "  \"kotlin\": $(json_str "$kotlin_version"),"
    echo "  \"d8\": $(json_str "$d8_version"),"
    echo "  \"android_jar\": $(json_str "$android_jar"),"
    echo "  \"jna\": {\"version\": \"$jna_version\", \"aar_sha256\": \"$jna_aar_sha256\", \"aar_sha1\": \"$jna_aar_sha1\"},"
    printf '  "abis": ['
    sep=""
    for abi in $abis; do
        printf '%s"%s"' "$sep" "$abi"
        sep=", "
    done
    echo '],'
    echo '  "variant": "legacy",'
    echo "  \"smoke\": {\"dex\": \"smoke.dex\", \"main\": \"SmokeKt\", \"page\": \"page.html\", \"page_source\": \"fixtures/legacy/pages/a.html\", \"page_sha256\": \"$page_sha\", \"min_sdk\": $smoke_min_sdk},"
    echo '  "bench": {"dex": "bench.dex", "main": "dev.rivqen.spikes.ffi.MainKt", "library": "libffi_bench.so"},'
    echo '  "files": ['
    sep=""
    for f in $(cd "$out" && find . -type f ! -name kit.json ! -name .rivqen-kit | sed 's|^\./||' | LC_ALL=C sort); do
        printf '%s    {"path": "%s", "size": %s, "sha256": "%s"}' "$sep" "$f" "$(size_of "$out/$f")" "$(sha256 "$out/$f")"
        sep=",
"
    done
    echo
    echo "  ]"
    echo "}"
} >"$out/kit.json"

files=$(cd "$out" && find . -type f | wc -l | tr -d ' ')
total=$(du -sk "$out" | cut -f 1)
say "kit ready: $out ($files files, $total KiB)"
