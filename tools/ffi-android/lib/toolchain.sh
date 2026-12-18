# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Tool lookup of tools/ffi-android/build.sh (WP-09 S3 T-01). Sourced, not run.
# Nothing here downloads or installs a tool: a tool that is not found is an
# error for the caller.

# rq_ndk_bin: print the bin directory of the NDK LLVM toolchain for this host,
# or nothing when ANDROID_NDK_HOME is not set or has no such directory.
rq_ndk_bin() {
    [ -n "${ANDROID_NDK_HOME:-}" ] || return 0
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) tags="linux-x86_64" ;;
        Linux-aarch64 | Linux-arm64) tags="linux-arm64 linux-aarch64" ;;
        # The macOS NDK has one universal directory with the name darwin-x86_64.
        Darwin-*) tags="darwin-x86_64 darwin-arm64" ;;
        *) tags="" ;;
    esac
    for tag in $tags; do
        dir="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$tag/bin"
        if [ -d "$dir" ]; then
            echo "$dir"
            return 0
        fi
    done
}

# rq_clang_dir: print the directory of the Android compiler: RQ_ANDROID_CLANG_DIR
# when it is set, else the NDK bin directory. Nothing when neither is found.
rq_clang_dir() {
    if [ -n "${RQ_ANDROID_CLANG_DIR:-}" ]; then
        echo "$RQ_ANDROID_CLANG_DIR"
    else
        rq_ndk_bin
    fi
}

# rq_find_clang <dir> <triple> <api>: print the compiler driver for the triple:
# <triple><api>-clang (the NDK name), else <triple>-clang (a wrapper that reads
# RQ_ANDROID_API). Nothing when the directory has neither.
rq_find_clang() {
    for name in "$2$3-clang" "$2-clang"; do
        if [ -x "$1/$name" ]; then
            echo "$1/$name"
            return 0
        fi
    done
}

# rq_find_llvm <tool>: print the first <tool> that runs `<tool> --version`, from
# RQ_ANDROID_LLVM_DIR, the NDK bin directory, RQ_ANDROID_CLANG_DIR, then PATH.
# A tool that is present but does not run is skipped (the NDK r31 beta tools
# abort on hosts with 16 KiB pages).
rq_find_llvm() {
    for dir in "${RQ_ANDROID_LLVM_DIR:-}" "$(rq_ndk_bin)" "${RQ_ANDROID_CLANG_DIR:-}"; do
        [ -n "$dir" ] || continue
        if [ -x "$dir/$1" ] && "$dir/$1" --version >/dev/null 2>&1; then
            echo "$dir/$1"
            return 0
        fi
    done
    found=$(command -v "$1" 2>/dev/null) || return 0
    if "$found" --version >/dev/null 2>&1; then
        echo "$found"
    fi
}
