#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Builds the Android library of rivqen-ffi for each ABI and variant, and checks
# it (WP-09 S3 T-01, DL-276). For each build:
#   cargo rustc --release -p rivqen-ffi --features <features> --crate-type cdylib
#       --target <triple>
# then strips it, checks the export list (lib/check-exports.sh), the LOAD
# alignment and NEEDED (lib/check-elf.sh), and writes the sizes as JSON.
#
# Usage: sh tools/ffi-android/build.sh [--probe]
#   --probe  print the compiler directory and exit 0 when an Android compiler
#            is found; exit 1 with a reason when none is found. Builds nothing.
#
# Environment:
#   RQ_ANDROID_CLANG_DIR   directory with <triple>-clang or <triple><api>-clang;
#                          default: $ANDROID_NDK_HOME/toolchains/llvm/prebuilt/<host>/bin
#   ANDROID_NDK_HOME       the NDK (used when RQ_ANDROID_CLANG_DIR is not set)
#   RQ_ANDROID_LLVM_DIR    directory with llvm-nm, llvm-objcopy, llvm-objdump and
#                          llvm-ar (default: the NDK, RQ_ANDROID_CLANG_DIR, then PATH)
#   RQ_ANDROID_API         the Android API level (default 26)
#   RQ_ANDROID_ABIS        default "arm64-v8a x86_64"
#   RQ_ANDROID_VARIANTS    default "legacy default" (legacy: features legacy,jni;
#                          default: feature jni)
#   RQ_ANDROID_BUILD_DIR   default <repository>/target/ffi-android (git ignores it)
#
# Output in RQ_ANDROID_BUILD_DIR: cargo/ (the cargo target dir),
# unstripped/<variant>/<abi>/librivqen_ffi.so, jniLibs/<variant>/<abi>/librivqen_ffi.so
# (stripped) and sizes.json.
# Exit code: 0 when every build passes every check, 1 otherwise.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
. "$here/lib/toolchain.sh"
RQ_GIT_WHO=ffi-android
. "$here/lib/git.sh"

fail() {
    echo "ffi-android: $*" >&2
    exit 1
}

probe=no
case "${1:-}" in
    "") ;;
    --probe) probe=yes ;;
    *) fail "unknown argument '$1'. Usage: build.sh [--probe]" ;;
esac
[ $# -le 1 ] || fail "too many arguments. Usage: build.sh [--probe]"

api=${RQ_ANDROID_API:-26}
case "$api" in
    "" | *[!0-9]*) fail "RQ_ANDROID_API must be a number, not '$api'" ;;
esac
abis=${RQ_ANDROID_ABIS:-arm64-v8a x86_64}
variants=${RQ_ANDROID_VARIANTS:-legacy default}
[ -n "$abis" ] || fail "RQ_ANDROID_ABIS is empty"
[ -n "$variants" ] || fail "RQ_ANDROID_VARIANTS is empty"
for abi in $abis; do
    case "$abi" in
        arm64-v8a | x86_64) ;;
        *) fail "unknown ABI '$abi' (arm64-v8a or x86_64; DL-276 builds no 32-bit ABI)" ;;
    esac
done
for variant in $variants; do
    case "$variant" in
        legacy | default) ;;
        *) fail "unknown variant '$variant' (legacy or default)" ;;
    esac
done

clang_dir=$(rq_clang_dir)
if [ -z "$clang_dir" ] || [ ! -d "$clang_dir" ]; then
    reason="no Android compiler: set RQ_ANDROID_CLANG_DIR, or ANDROID_NDK_HOME to an NDK with toolchains/llvm/prebuilt/<host>/bin"
    [ -z "$clang_dir" ] || reason="$reason (not a directory: $clang_dir)"
    fail "$reason"
fi
if [ "$probe" = yes ]; then
    echo "ffi-android: compiler directory $clang_dir"
    exit 0
fi

# The commit of the build, read before any build: a repository that git
# refuses (for example "dubious ownership") stops the script here.
commit=$(rq_git "$repo" rev-parse --short HEAD) || fail "cannot read the commit with git"
porcelain=$(rq_git "$repo" status --porcelain) || fail "cannot read the commit with git"
if [ -n "$porcelain" ]; then
    commit="$commit-dirty"
fi

# --- tools (fail on any missing tool; nothing is downloaded) ----------------
command -v cargo >/dev/null 2>&1 || fail "missing tool: cargo"
command -v rustc >/dev/null 2>&1 || fail "missing tool: rustc"
command -v gzip >/dev/null 2>&1 || fail "missing tool: gzip"
nm=$(rq_find_llvm llvm-nm)
objcopy=$(rq_find_llvm llvm-objcopy)
objdump=$(rq_find_llvm llvm-objdump)
ar=$(rq_find_llvm llvm-ar)
[ -n "$nm" ] || fail "missing tool: llvm-nm (set RQ_ANDROID_LLVM_DIR)"
[ -n "$objcopy" ] || fail "missing tool: llvm-objcopy (set RQ_ANDROID_LLVM_DIR)"
[ -n "$objdump" ] || fail "missing tool: llvm-objdump (set RQ_ANDROID_LLVM_DIR)"
[ -n "$ar" ] || fail "missing tool: llvm-ar (set RQ_ANDROID_LLVM_DIR)"

# --- build directory: out of the source tree --------------------------------
build=${RQ_ANDROID_BUILD_DIR:-$repo/target/ffi-android}
mkdir -p "$build"
build=$(cd "$build" && pwd)
case "$build/" in
    "$repo"/*)
        # rq_git stops with the message of git when git fails (also when git is
        # missing); a return of 1 is the answer "not ignored".
        rq_git "$repo" check-ignore -q "$build" ||
            fail "the build directory $build is in the repository and git does not ignore it"
        ;;
esac

header="$repo/crates/rivqen-ffi/include/rivqen_stream.h"
jnirs="$repo/crates/rivqen-ffi/src/abi/jni.rs"

# The cargo target dir is in the build directory; an outer CARGO_TARGET_DIR
# does not apply.
unset CARGO_TARGET_DIR
export CARGO_TARGET_DIR="$build/cargo"
# The wrappers of RQ_ANDROID_CLANG_DIR read the API level from here.
export RQ_ANDROID_API="$api"
cd "$repo"
sysroot=$(rustc --print sysroot) || fail "rustc --print sysroot failed"
rustc_version=$(rustc --version) || fail "rustc --version failed"

json_str() {
    printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"
}

size_of() {
    wc -c <"$1" | tr -d ' '
}

entries=""
table=""
compiler_version=""
for abi in $abis; do
    case "$abi" in
        arm64-v8a) triple=aarch64-linux-android ;;
        x86_64) triple=x86_64-linux-android ;;
        # Invariant: the list was checked above; this arm is never reached.
        *) fail "unknown ABI '$abi'" ;;
    esac
    [ -d "$sysroot/lib/rustlib/$triple" ] ||
        fail "the Rust target $triple is not installed for $rustc_version (rustup target add $triple)"
    cc=$(rq_find_clang "$clang_dir" "$triple" "$api")
    [ -n "$cc" ] || fail "missing tool: $clang_dir/$triple$api-clang or $clang_dir/$triple-clang"
    cc_out=$("$cc" --version 2>&1) || fail "the compiler $cc does not run: $(printf '%s\n' "$cc_out" | tail -n 1)"
    version=$(printf '%s\n' "$cc_out" | head -n 1)
    compiler_version=$version
    upper=$(echo "$triple" | tr 'a-z-' 'A-Z_')
    lower=$(echo "$triple" | tr '-' '_')
    # The linker of the final cdylib and the C compiler of build scripts (cc-rs).
    export "CARGO_TARGET_${upper}_LINKER=$cc"
    export "CC_${lower}=$cc"
    export "AR_${lower}=$ar"

    for variant in $variants; do
        case "$variant" in
            legacy) features=legacy,jni ;;
            default) features=jni ;;
            # Invariant: the list was checked above; this arm is never reached.
            *) fail "unknown variant '$variant'" ;;
        esac
        echo "ffi-android: build $abi ($triple, API $api) $variant (features $features)"
        # --offline: the script downloads nothing (run `cargo fetch --locked` first).
        cargo rustc --locked --offline --release -p rivqen-ffi --features "$features" \
            --crate-type cdylib --target "$triple" -q -- \
            -C link-arg=-Wl,-z,max-page-size=16384 ||
            fail "cargo rustc failed for $abi $variant"
        out="$CARGO_TARGET_DIR/$triple/release/librivqen_ffi.so"
        [ -f "$out" ] || fail "cargo gave no $out"

        unstripped="$build/unstripped/$variant/$abi/librivqen_ffi.so"
        stripped="$build/jniLibs/$variant/$abi/librivqen_ffi.so"
        mkdir -p "$(dirname "$unstripped")" "$(dirname "$stripped")"
        cp "$out" "$unstripped"
        "$objcopy" --strip-all "$unstripped" "$stripped" || fail "llvm-objcopy --strip-all failed for $abi $variant"

        "$nm" -D --defined-only "$stripped" >"$build/exports-$variant-$abi.txt" ||
            fail "llvm-nm failed for $abi $variant"
        "$objdump" -p "$stripped" >"$build/objdump-$variant-$abi.txt" ||
            fail "llvm-objdump failed for $abi $variant"
        sh "$here/lib/check-exports.sh" "$build/exports-$variant-$abi.txt" "$header" "$jnirs" yes ||
            fail "export check failed for $abi $variant (list: $build/exports-$variant-$abi.txt)"
        sh "$here/lib/check-elf.sh" "$build/objdump-$variant-$abi.txt" ||
            fail "ELF check failed for $abi $variant (headers: $build/objdump-$variant-$abi.txt)"

        size_u=$(size_of "$unstripped")
        size_s=$(size_of "$stripped")
        size_g=$(gzip -9 -n -c "$stripped" | wc -c | tr -d ' ')
        exports=$(grep -c . "$build/exports-$variant-$abi.txt")
        entry=$(printf '    {"abi": "%s", "target": "%s", "variant": "%s", "features": "%s", "unstripped": %s, "stripped": %s, "gzip_stripped": %s, "exports": %s}' \
            "$abi" "$triple" "$variant" "$features" "$size_u" "$size_s" "$size_g" "$exports")
        if [ -z "$entries" ]; then entries=$entry; else entries="$entries,
$entry"; fi
        table="$table$(printf '%-10s %-8s %11s %11s %11s' "$abi" "$variant" "$size_u" "$size_s" "$size_g")
"
    done
done

{
    echo "{"
    echo '  "schema": "rivqen-ffi-android-sizes/1",'
    echo '  "crate": "rivqen-ffi",'
    echo "  \"commit\": $(json_str "$commit"),"
    echo "  \"rustc\": $(json_str "$rustc_version"),"
    echo "  \"compiler\": $(json_str "$compiler_version"),"
    echo "  \"api\": $api,"
    echo '  "gzip": "gzip -9 -n",'
    echo '  "builds": ['
    echo "$entries"
    echo "  ]"
    echo "}"
} >"$build/sizes.json"

printf '%-10s %-8s %11s %11s %11s\n' ABI variant unstripped stripped gzip
printf '%s' "$table"
echo "ffi-android: all checks pass; sizes in $build/sizes.json"
