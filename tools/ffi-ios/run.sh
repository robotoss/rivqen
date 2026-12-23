#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# The iOS and Mac checks of the FFI library in one command (WP-09 S3 T-07;
# H-186, DL-248, DL-276, H-165, H-181, H-182, H-183). macOS only.
#
# Usage: sh tools/ffi-ios/run.sh [--only <step>]... [--skip <step>]... [--sim-os <version>]
# Steps, in this order:
#   toolchain    the tools of all steps (one line per missing tool), Xcode, the
#                iOS simulator runtime, the Rust targets (a missing target is
#                added with rustup after a message) and cargo fetch --locked
#   xcframework  its own Rust check (targets, cargo fetch --locked; it does not
#                need the step toolchain), then the static library (feature legacy) for aarch64-apple-ios and
#                aarch64-apple-ios-sim (and x86_64-apple-ios on an Intel Mac),
#                the UniFFI Swift bindings and headers, the XCFramework, the
#                symbol check, the sizes and the size budget (H-190: the
#                linked_delta of each slice at most its budget in
#                tools/ffi-mobile/size-budget.json; no entry also fails)
#   macos-host   tools/ffi-host/run.sh (Swift and Kotlin host suites) and the
#                H-181/H-182 text form cases of the Swift suite on macOS
#   ios-smoke    the Swift smoke test (tools/ffi-ios/smoke) as an app on a
#                temporary simulator rivqen-p2-ffi3-<os>
#   ios-bench    tools/platform-spikes/ffi-bench/run.sh ios-sim (H-165); ffi-bench
#                makes, boots and deletes its own simulator rivqen-p2-ffi-<os>
#                (LAB_SIM_TAG=ffi), not the one of ios-smoke
#   android-r30  the Android Rust targets, then tools/ffi-android/build.sh with
#                NDK r30 30.0.16138531 (R-17)
# Each step checks only the tools that it needs: a missing kotlinc fails
# toolchain and macos-host, not the other steps.
#
# Environment:
#   RQ_BENCH_QUICK=1    a short benchmark (5 warm-up and 20 measured documents)
#   RQ_IOS_SIM_OS       the simulator iOS version (--sim-os wins). Default: the
#                       newest available iOS runtime of `xcrun simctl list runtimes`
#   RQ_IOS_SIM_DEVICE_TYPE  the simulator device type of ios-smoke and ios-bench.
#                       Default: the newest iPhone of the runtime (supportedDeviceTypes
#                       of `xcrun simctl list runtimes --json`)
#   RQ_IOS_BUILD_DIR    the build directory (default $LAB_HOME/ffi-ios-build when
#                       the volume of LAB_HOME is mounted, else <repository>/out/ffi-ios-build)
#   RQ_REPORT_ROOT      where the report directory goes (default <repository>/out)
#                       A build or report directory in the repository must be
#                       below out/ (the root .gitignore has /out/). run.sh never
#                       calls git (H-187).
#   RQ_IOS_NO_INSTALL=1 never add a Rust target (the step fails instead)
#   RQ_IOS_HOST_ONLY    swift or kotlin: run one host language (FFI_HOST_ONLY)
#   RQ_IOS_SMOKE_TIMEOUT  seconds to wait for the smoke app (default 300)
#   RQ_SIZE_BUDGET      the size budget file (default tools/ffi-mobile/size-budget.json;
#                       a test seam)
#
# Report: <RQ_REPORT_ROOT>/ffi-ios-report-<YYYYMMDD-HHMM>/report.json, summary.txt
# and one log per step. The simulator of ios-smoke is created by the run and
# deleted at the end, also after a failure or Ctrl-C. No other simulator is
# booted, changed or deleted (ffi-bench manages rivqen-p2-ffi-<os> itself).
# Two runs at the same time on one Mac are not supported: both use the names
# rivqen-p2-ffi3-<os> and rivqen-p2-ffi-<os>, and a run deletes an old
# rivqen-p2-ffi3-<os> before it makes its own.
# Signing is ad hoc (no identity). Nothing is
# downloaded except a missing Rust target (rustup), the crates of Cargo.lock
# (cargo fetch --locked, checksums pinned) and what the called scripts fetch
# when their cache is empty (tools/ffi-host/run.sh: the JNA jar, SHA-256
# checked; ffi-bench: the crates of its own Cargo.lock).
# Exit code: 0 when every selected step passed, 1 when a step failed, 2 for a
# usage error, another OS, or a build or report directory in the repository but
# not below out/.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
RQ_WHO=ffi-ios
. "$repo/tools/ffi-android/lib/repo.sh"
. "$repo/tools/ffi-mobile/lib/budget.sh"
budget=${RQ_SIZE_BUDGET:-$repo/tools/ffi-mobile/size-budget.json}

STEPS="toolchain xcframework macos-host ios-smoke ios-bench android-r30"
NDK_R30=30.0.16138531
DEPLOYMENT=18.0
SIM_TAG=ffi3
BUNDLE=dev.rivqen.ffi.smoke
# Test seams (tools/ffi-ios/lib/test.sh): the commands of the other scripts.
# Without a seam, the script of the repository runs as sh "<repository>/<path>",
# so a repository path with a space stays one argument.
BINDGEN=${RQ_IOS_BINDGEN:-$repo/tools/ffi-bindgen/target/debug/ffi-bindgen}
# seam <seam command or ""> <path in the repository> [args...]
seam() {
    seam_cmd=$1 seam_path=$2
    shift 2
    if [ -n "$seam_cmd" ]; then
        # shellcheck disable=SC2086 # a test seam is a command with arguments
        $seam_cmd "$@"
    else
        sh "$repo/$seam_path" "$@"
    fi
}

usage() {
    echo "usage: sh tools/ffi-ios/run.sh [--only <step>]... [--skip <step>]... [--sim-os <version>]" >&2
    echo "steps: $STEPS" >&2
    exit 2
}
is_step() {
    for s in $STEPS; do
        [ "$s" != "$1" ] || return 0
    done
    return 1
}

only=""
skip=""
sim_os=${RQ_IOS_SIM_OS:-}
while [ $# -gt 0 ]; do
    case "$1" in
        --only | --skip)
            [ $# -ge 2 ] || usage
            is_step "$2" || { echo "ffi-ios: unknown step '$2'" >&2; usage; }
            if [ "$1" = --only ]; then only="$only $2"; else skip="$skip $2"; fi
            shift 2
            ;;
        --sim-os)
            [ $# -ge 2 ] || usage
            sim_os=$2
            shift 2
            ;;
        -h | --help) usage ;;
        *) echo "ffi-ios: unknown argument '$1'" >&2; usage ;;
    esac
done
# version_ok <text>: a version such as 27.1 (the simulator name rule).
version_ok() {
    case "$1" in
        [0-9]*.[0-9]*) case "$1" in *[!0-9.]*) return 1 ;; esac ;;
        *) return 1 ;;
    esac
}
if [ -n "$sim_os" ] && ! version_ok "$sim_os"; then
    echo "ffi-ios: --sim-os must be a version such as 27.0" >&2
    exit 2
fi

os=$(uname -s)
if [ "$os" != Darwin ]; then
    echo "ffi-ios: run.sh runs only on macOS (this host is $os). On Linux, run the Swift smoke logic with: sh tools/ffi-ios/lib/host-smoke.sh" >&2
    exit 2
fi
arch=$(uname -m)

# --- the iOS simulator version ---------------------------------------------------
# Without --sim-os and RQ_IOS_SIM_OS: the newest available iOS runtime. With
# no such runtime, sim_os stays empty and every step that needs a simulator
# fails with sim_os_error.
sim_os_error=""
if [ -z "$sim_os" ]; then
    sim_os=$(xcrun simctl list runtimes 2>/dev/null |
        awk '/^iOS [0-9]+\.[0-9]+(\.[0-9]+)? / && !/unavailable/ { print $2 }' |
        sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1)
    if [ -n "$sim_os" ] && version_ok "$sim_os"; then
        echo "ffi-ios: iOS simulator $sim_os: the newest available runtime (choose another with --sim-os or RQ_IOS_SIM_OS)"
    else
        sim_os=""
        sim_os_error="no available iOS simulator runtime in 'xcrun simctl list runtimes': install one in Xcode (Settings, Components), or give --sim-os"
        echo "ffi-ios: $sim_os_error" >&2
    fi
fi

# --- directories -----------------------------------------------------------------
# The lab environment is read in a subshell: sourcing it here would move
# CARGO_TARGET_DIR and TMPDIR of every step.
lab_value() {
    (. "$repo/tools/platform-spikes/lab-env.sh" >/dev/null 2>&1 && eval "printf '%s' \"\${$1:-}\"")
}
lab_home=$(lab_value LAB_HOME)
if [ -n "${RQ_IOS_BUILD_DIR:-}" ]; then
    build=$RQ_IOS_BUILD_DIR
elif [ -n "$lab_home" ] && [ -d "$(dirname "$lab_home")" ]; then
    build=$lab_home/ffi-ios-build
else
    build=$repo/out/ffi-ios-build
fi
mkdir -p "$build" || { echo "ffi-ios: cannot make $build" >&2; exit 1; }
build=$(cd "$build" && pwd)
# No git (H-187): a directory in the repository must be below out/.
rq_dir_allowed "$repo" "$build" ||
    { echo "ffi-ios: the build directory $build is in the repository but not below $repo/out: use a directory below out/ or outside the repository" >&2; exit 2; }
stamp=$(date +%Y%m%d-%H%M)
report=${RQ_REPORT_ROOT:-$repo/out}/ffi-ios-report-$stamp
[ ! -e "$report" ] || report=$report-$$
mkdir -p "$report/data" || { echo "ffi-ios: cannot make $report" >&2; exit 1; }
report=$(cd "$report" && pwd)
rq_dir_allowed "$repo" "$report" || {
    rmdir "$report/data" "$report" 2>/dev/null
    echo "ffi-ios: the report directory $report is in the repository but not below $repo/out: set RQ_REPORT_ROOT to a directory below out/ or outside the repository" >&2
    exit 2
}
started=$(date -u +%Y-%m-%dT%H:%M:%SZ)
: >"$report/steps.tsv"

# Messages to the terminal (descriptor 3) and to the log of the current step.
exec 3>&1
say() {
    echo "ffi-ios: $*" >&3
}
tell() {
    echo "ffi-ios: $*"
    echo "ffi-ios: $*" >&3
}
# why <text>: the reason of a failed or skipped step (the last call wins).
reason=""
why() {
    reason=$*
    echo "ffi-ios: $*"
}
json_str() {
    printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g; s/	/\\t/g' | tr -d '\n\r')"
}
size_of() {
    wc -c <"$1" | tr -d ' '
}

# --- the simulator of ios-smoke ---------------------------------------------------
sim_name=rivqen-p2-$SIM_TAG-$sim_os
sim_created=0
# The name rule: this script acts only on rivqen-p2-ffi3-<version>.
own_sim() {
    case "$1" in
        rivqen-p2-"$SIM_TAG"-[0-9]*.[0-9]*) case "${1#rivqen-p2-"$SIM_TAG"-}" in *[!0-9.]*) return 1 ;; esac ;;
        *) return 1 ;;
    esac
}
sim() {
    LAB_SIM_TAG=$SIM_TAG LAB_SIM_DEVICE_TYPE=${sim_device_type:-${LAB_SIM_DEVICE_TYPE:-}} \
        seam "${RQ_IOS_SIM:-}" tools/platform-spikes/lab/sim.sh "$@"
}
sim_udid() {
    sim list | awk -v n="$sim_name" '$2 == n { print $1; exit }'
}
sim_cleanup() {
    [ "$sim_created" = 1 ] || return 0
    sim_created=0
    if sim delete "$sim_os"; then
        say "deleted the simulator $sim_name"
    else
        say "could not delete $sim_name; delete it: LAB_SIM_TAG=$SIM_TAG sh tools/platform-spikes/lab/sim.sh delete $sim_os"
    fi
}

# --- report ----------------------------------------------------------------------
result=pass
current=""
written=0
write_report() {
    written=1
    finished=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    xcode_line=$(cat "$report/data/xcode.txt" 2>/dev/null || true)
    {
        echo "{"
        echo '  "schema": "rivqen-ffi-ios-report/1",'
        echo "  \"result\": \"$result\","
        echo "  \"started\": \"$started\","
        echo "  \"finished\": \"$finished\","
        echo "  \"host\": {\"os\": $(json_str "macOS $(sw_vers -productVersion 2>/dev/null)"), \"arch\": \"$arch\", \"xcode\": $(json_str "$xcode_line")},"
        echo "  \"simulator\": {\"name\": \"$sim_name\", \"os\": \"$sim_os\"},"
        echo "  \"bench_quick\": $([ "${RQ_BENCH_QUICK:-0}" = 1 ] && echo true || echo false),"
        echo "  \"build_dir\": $(json_str "$build"),"
        echo '  "steps": ['
        sep=""
        while IFS='	' read -r name status seconds text; do
            data=null
            [ ! -s "$report/data/$name.json" ] || data=$(sed '1!s/^/      /' "$report/data/$name.json")
            printf '%s    {"name": "%s", "status": "%s", "seconds": %s, "reason": %s, "log": %s, "data": %s}' \
                "$sep" "$name" "$status" "$seconds" "$(json_str "$text")" "$(json_str "$name.log")" "$data"
            sep=",
"
        done <"$report/steps.tsv"
        echo ""
        echo "  ]"
        echo "}"
    } >"$report/report.json"
    {
        while IFS='	' read -r name status seconds text; do
            printf '%-12s %-8s %s\n' "$name" "$status" "$text"
        done <"$report/steps.tsv"
        echo "result $result"
    } >"$report/summary.txt"
}
record() { # record <step> <status> <seconds> <reason>
    printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$(printf '%s' "$4" | tr '\t\n' '  ')" >>"$report/steps.tsv"
    case "$2" in
        pass | skipped) ;;
        *) result=fail ;;
    esac
}

stopped=""
on_exit() {
    sim_cleanup
    if [ -n "$current" ]; then
        record "$current" fail 0 "${stopped:-stopped} during the step"
        current=""
    fi
    if [ "$written" = 0 ]; then
        result=fail
        write_report
        say "stopped; report so far: $report"
    fi
}
trap on_exit EXIT
trap 'stopped=interrupted; exit 130' INT
trap 'stopped=terminated; exit 143' TERM
trap 'stopped="hang-up"; exit 129' HUP

# --- steps -----------------------------------------------------------------------
# Each step function writes to its log, sets the reason with `why` and returns
# 0 (pass) or 1 (fail).

rust_targets() {
    t="aarch64-apple-ios aarch64-apple-ios-sim"
    [ "$arch" != x86_64 ] || t="$t x86_64-apple-ios"
    echo "$t"
}

# tool_problem <tool>: one line for a missing or unfit tool, else nothing.
tool_problem() {
    case "$1" in
        java)
            command -v java >/dev/null 2>&1 || { echo "missing tool: java (install a JDK 21)"; return 0; }
            # macOS has a /usr/bin/java stub without a JDK: -version fails.
            java_version=$(java -version 2>&1 | sed -n 's/.*version "\([^"]*\)".*/\1/p' | head -n 1)
            java_major=${java_version%%[!0-9]*}
            [ "$java_major" != 1 ] || { java_major=${java_version#1.}; java_major=${java_major%%[!0-9]*}; }
            if [ -z "$java_major" ]; then
                echo "missing tool: java 21 ('java -version' gives no version: install a JDK 21)"
            elif [ "$java_major" -lt 21 ]; then
                echo "missing tool: java 21 (found java $java_version: install a JDK 21)"
            fi
            ;;
        cargo | rustup | rustc)
            command -v "$1" >/dev/null 2>&1 && return 0
            if [ -x "$HOME/.cargo/bin/$1" ]; then
                echo "missing tool: $1 (it is in $HOME/.cargo/bin, which is not on PATH: run . \"\$HOME/.cargo/env\" in this shell, then run again)"
            else
                echo "missing tool: $1 (install Rust with rustup)"
            fi
            ;;
        kotlinc) command -v kotlinc >/dev/null 2>&1 || echo "missing tool: kotlinc (install Kotlin 2.4)" ;;
        swiftc) command -v swiftc >/dev/null 2>&1 || echo "missing tool: swiftc (install Xcode, or the Xcode command line tools)" ;;
        *) command -v "$1" >/dev/null 2>&1 || echo "missing tool: $1" ;;
    esac
}
# host_tools: the tools of tools/ffi-host/run.sh (RQ_IOS_HOST_ONLY selects one language).
host_tools() {
    case "${RQ_IOS_HOST_ONLY:-}" in
        swift) echo "cargo swiftc" ;;
        kotlin) echo "cargo java kotlinc" ;;
        *) echo "cargo java kotlinc swiftc" ;;
    esac
}
# need_tools <tool>...: one line per problem in the log (and on the terminal
# in the step toolchain), the reason, then 1. A later step calls it first, so
# a missing tool stops the step before "command not found".
need_tools() {
    problems=""
    names=""
    for tool in "$@"; do
        line=$(tool_problem "$tool")
        [ -n "$line" ] || continue
        if [ "$current" = toolchain ]; then tell "$line"; else echo "ffi-ios: $line"; fi
        problems=$line
        names="$names${names:+, }$tool"
    done
    [ -n "$names" ] || return 0
    case "$names" in
        *,*) why "missing tools: $names (one line each in $current.log)" ;;
        *) why "$problems" ;;
    esac
    return 1
}

# rust_prepare <target>...: the pinned toolchain (rustc in the repository, so
# rust-toolchain.toml applies), the given Rust targets (a missing one is added
# with rustup after a message, unless RQ_IOS_NO_INSTALL=1) and, one time in a
# run, `cargo fetch --locked`, so that the --offline builds find the crates.
# Each step that builds with cargo calls it: a step does not depend on the
# step toolchain.
rust_fetched=no
rust_added=""
rust_prepare() {
    rustc_version=$(cd "$repo" && rustc --version) || { why "rustc --version failed"; return 1; }
    installed=$(cd "$repo" && rustup target list --installed) || { why "rustup target list failed"; return 1; }
    missing=""
    for t in "$@"; do
        printf '%s\n' "$installed" | grep -qx "$t" || missing="$missing $t"
    done
    if [ -n "$missing" ]; then
        if [ "${RQ_IOS_NO_INSTALL:-0}" = 1 ]; then
            why "missing Rust targets:$missing (RQ_IOS_NO_INSTALL=1); run: rustup target add$missing"
            return 1
        fi
        tell "the pinned toolchain ($rustc_version) has no target:$missing. Adding it now with: rustup target add$missing"
        # shellcheck disable=SC2086
        (cd "$repo" && rustup target add $missing) || { why "rustup target add$missing failed"; return 1; }
        rust_added="$rust_added$missing"
    fi
    [ "$rust_fetched" = no ] || return 0
    echo "cargo fetch --locked (the crates of Cargo.lock, checksums pinned)"
    (cd "$repo" && cargo fetch --locked) || { why "cargo fetch --locked failed"; return 1; }
    rust_fetched=yes
}
android_targets="aarch64-linux-android x86_64-linux-android"

# xcf_libraries <xcframework>: one line "<identifier> <library path> <variant>"
# for each library of Info.plist (variant: simulator, or "device"). The paths
# come from Info.plist, not from the directory names.
xcf_libraries() {
    i=0
    while id=$(plutil -extract "AvailableLibraries.$i.LibraryIdentifier" raw -o - "$1/Info.plist" 2>/dev/null); do
        path=$(plutil -extract "AvailableLibraries.$i.LibraryPath" raw -o - "$1/Info.plist") || return 1
        variant=$(plutil -extract "AvailableLibraries.$i.SupportedPlatformVariant" raw -o - "$1/Info.plist" 2>/dev/null) ||
            variant=device
        echo "$id $path $variant"
        i=$((i + 1))
    done
}

# sim_device_type <os>: the simulator device type for that iOS runtime:
# RQ_IOS_SIM_DEVICE_TYPE when set, else the newest iPhone in the
# supportedDeviceTypes of the runtime (`xcrun simctl list runtimes --json`;
# simctl lists the types from the oldest to the newest, so the last iPhone).
# Sets sim_device_type, or why with the reason and returns 1.
sim_device_type=""
sim_device_type() {
    [ -z "$sim_device_type" ] || return 0
    if [ -n "${RQ_IOS_SIM_DEVICE_TYPE:-}" ]; then
        sim_device_type=$RQ_IOS_SIM_DEVICE_TYPE
        tell "simulator device type $sim_device_type (RQ_IOS_SIM_DEVICE_TYPE)"
        return 0
    fi
    json=$report/data/runtimes.json
    xcrun simctl list runtimes --json >"$json" 2>/dev/null || { why "xcrun simctl list runtimes --json failed"; return 1; }
    i=0
    rt=""
    while v=$(plutil -extract "runtimes.$i.version" raw -o - "$json" 2>/dev/null); do
        p=$(plutil -extract "runtimes.$i.platform" raw -o - "$json" 2>/dev/null || true)
        ok=$(plutil -extract "runtimes.$i.isAvailable" raw -o - "$json" 2>/dev/null || true)
        if [ "$v" = "$1" ] && [ "$p" = iOS ] && [ "$ok" = true ]; then
            rt=$i
            break
        fi
        i=$((i + 1))
    done
    [ -n "$rt" ] || { why "no available iOS $1 runtime in xcrun simctl list runtimes --json"; return 1; }
    j=0
    while t=$(plutil -extract "runtimes.$rt.supportedDeviceTypes.$j.identifier" raw -o - "$json" 2>/dev/null); do
        family=$(plutil -extract "runtimes.$rt.supportedDeviceTypes.$j.productFamily" raw -o - "$json" 2>/dev/null || true)
        [ "$family" != iPhone ] || sim_device_type=$t
        j=$((j + 1))
    done
    [ -n "$sim_device_type" ] ||
        { why "the iOS $1 runtime supports no iPhone device type: set RQ_IOS_SIM_DEVICE_TYPE"; return 1; }
    tell "simulator device type $sim_device_type (the newest iPhone of the iOS $1 runtime; RQ_IOS_SIM_DEVICE_TYPE chooses another)"
}

step_toolchain() {
    # Every tool of the later steps, one line for each problem. A missing tool
    # fails this step at the end; the other checks still run, and each later
    # step checks only its own tools.
    tools_reason=""
    # shellcheck disable=SC2046
    need_tools rustup cargo rustc node $(host_tools | tr ' ' '\n' | grep -vx cargo) || tools_reason=$reason
    [ -n "$sim_os" ] || { why "$sim_os_error"; return 1; }
    xcode_dir=$(xcode-select -p) || { why "xcode-select -p failed: install Xcode"; return 1; }
    echo "xcode-select: $xcode_dir"
    xcodebuild -version >"$report/data/xcodebuild.txt" 2>&1 || { why "xcodebuild -version failed"; return 1; }
    cat "$report/data/xcodebuild.txt"
    head -n 1 "$report/data/xcodebuild.txt" | tr -d '\n' >"$report/data/xcode.txt"
    sdk_version=$(xcrun --sdk iphonesimulator --show-sdk-version 2>/dev/null) ||
        { why "no iphonesimulator SDK (xcrun --sdk iphonesimulator)"; return 1; }
    xcrun simctl list runtimes >"$report/data/runtimes.txt" 2>&1 || { why "xcrun simctl list runtimes failed"; return 1; }
    cat "$report/data/runtimes.txt"
    grep -q "^iOS $sim_os " "$report/data/runtimes.txt" ||
        { why "no iOS $sim_os simulator runtime: install it in Xcode (Settings, Components), or give --sim-os"; return 1; }
    rustc_version=""
    if [ -z "$(tool_problem rustup)$(tool_problem cargo)$(tool_problem rustc)" ]; then
        # shellcheck disable=SC2046
        rust_prepare $(rust_targets) $android_targets || return 1
    fi
    swift_version=$(xcrun swiftc --version 2>&1 | head -n 1)
    {
        echo "{"
        echo "  \"xcode_select\": $(json_str "$xcode_dir"),"
        echo "  \"xcode\": $(json_str "$(tr '\n' ' ' <"$report/data/xcodebuild.txt")"),"
        echo "  \"iphonesimulator_sdk\": $(json_str "$sdk_version"),"
        echo "  \"rustc\": $(json_str "$rustc_version"),"
        echo "  \"swift\": $(json_str "$swift_version"),"
        echo "  \"rust_targets_added\": $(json_str "${rust_added# }"),"
        echo "  \"ios_runtimes\": $(json_str "$(grep '^iOS ' "$report/data/runtimes.txt" | tr '\n' ';')")"
        echo "}"
    } >"$report/data/toolchain.json"
    if [ -n "$tools_reason" ]; then
        why "$tools_reason"
        return 1
    fi
    why "Xcode $(head -n 1 "$report/data/xcodebuild.txt" | awk '{ print $2 }'), iOS $sim_os runtime, $rustc_version"
}

# app_build <swift target> <sdk> <static library or ""> <output>: the smoke app
# binary, or with no library a probe that prints one line (the size baseline).
app_build() {
    sdk_path=$(xcrun --sdk "$2" --show-sdk-path) || return 1
    if [ -n "$3" ]; then
        # shellcheck disable=SC2046,SC2086 # the native libraries are words
        xcrun --sdk "$2" swiftc -O -swift-version 6 -module-name RivqenSmoke -target "$1" -sdk "$sdk_path" \
            -I "$build/headers" -import-objc-header "$build/headers/rivqen_stream.h" \
            -module-cache-path "$build/module-cache" \
            "$build/bindings/swift/rivqen_ffi.swift" "$repo/crates/rivqen-ffi/bindings/swift/RivqenStream.swift" \
            "$repo/tools/ffi-ios/smoke/Smoke.swift" "$repo/tools/ffi-ios/smoke/main.swift" \
            "$3" $(cat "$build/native-libs.txt" 2>/dev/null) -Xlinker -dead_strip -o "$4"
    else
        mkdir -p "$build/probe"
        echo 'print("rivqen size probe")' >"$build/probe/main.swift"
        xcrun --sdk "$2" swiftc -O -swift-version 6 -module-name RivqenProbe -target "$1" -sdk "$sdk_path" \
            -module-cache-path "$build/module-cache" "$build/probe/main.swift" -Xlinker -dead_strip -o "$4"
    fi
}

step_xcframework() {
    # First, before any check: a failed step leaves no XCFramework or bindings
    # of an earlier run that ios-smoke could use.
    rm -rf "$build/RivqenFFI.xcframework" "$build/bindings" "$build/headers"
    need_tools rustup cargo rustc || return 1
    # shellcheck disable=SC2046
    rust_prepare $(rust_targets) || return 1
    header=$repo/crates/rivqen-ffi/include/rivqen_stream.h
    export CARGO_TARGET_DIR="$build/cargo"
    rm -f "$build/native-libs.txt"
    for t in $(rust_targets); do
        echo "== cargo rustc --target $t (staticlib, feature legacy, IPHONEOS_DEPLOYMENT_TARGET=$DEPLOYMENT)"
        (cd "$repo" && IPHONEOS_DEPLOYMENT_TARGET=$DEPLOYMENT cargo rustc --locked --offline --release \
            -p rivqen-ffi --features legacy --crate-type staticlib --target "$t" -- \
            --print native-static-libs) >"$build/cargo-$t.log" 2>&1
        code=$?
        cat "$build/cargo-$t.log"
        [ "$code" = 0 ] || { why "cargo rustc failed for $t"; return 1; }
        [ -f "$CARGO_TARGET_DIR/$t/release/librivqen_ffi.a" ] || { why "cargo gave no librivqen_ffi.a for $t"; return 1; }
        mkdir -p "$build/lib/$t"
        cp "$CARGO_TARGET_DIR/$t/release/librivqen_ffi.a" "$build/lib/$t/"
        # The libraries that a program that links the archive needs (rustc note).
        if [ ! -s "$build/native-libs.txt" ]; then
            sed -n 's/.*native-static-libs: //p' "$build/cargo-$t.log" | head -n 1 >"$build/native-libs.txt"
        fi
    done
    unset CARGO_TARGET_DIR
    echo "native libraries: $(cat "$build/native-libs.txt")"

    echo "== bindings (tools/ffi-bindgen, feature legacy)"
    (cd "$repo/tools/ffi-bindgen" && cargo build --locked -q) || { why "cannot build tools/ffi-bindgen"; return 1; }
    rm -rf "$build/bindings" "$build/headers"
    "$BINDGEN" --repo "$repo" --out "$build/bindings" --features legacy ||
        { why "ffi-bindgen failed"; return 1; }
    mkdir -p "$build/headers"
    cp "$build/bindings/swift/rivqen_ffiFFI.h" "$header" "$build/headers/"
    # The UniFFI module; rivqen_stream.h is a plain header (the Swift wrapper
    # RivqenStream.swift imports it in the bridging header).
    printf 'module rivqen_ffiFFI {\n    header "rivqen_ffiFFI.h"\n    export *\n}\n' >"$build/headers/module.modulemap"

    device_lib=$build/lib/aarch64-apple-ios/librivqen_ffi.a
    sim_lib=$build/lib/aarch64-apple-ios-sim/librivqen_ffi.a
    if [ "$arch" = x86_64 ]; then
        mkdir -p "$build/lib/ios-simulator"
        xcrun lipo -create "$sim_lib" "$build/lib/x86_64-apple-ios/librivqen_ffi.a" \
            -output "$build/lib/ios-simulator/librivqen_ffi.a" || { why "lipo failed"; return 1; }
        sim_lib=$build/lib/ios-simulator/librivqen_ffi.a
    fi
    xcf=$build/RivqenFFI.xcframework
    rm -rf "$xcf"
    xcodebuild -create-xcframework -library "$device_lib" -headers "$build/headers" \
        -library "$sim_lib" -headers "$build/headers" -output "$xcf" || { why "xcodebuild -create-xcframework failed"; return 1; }
    [ -f "$xcf/Info.plist" ] || { why "no $xcf/Info.plist"; return 1; }

    echo "== symbols and sizes"
    entries=""
    sep=""
    measured=""
    xcf_libraries "$xcf" >"$build/xcframework-libraries.txt" || { why "cannot read $xcf/Info.plist"; return 1; }
    cat "$build/xcframework-libraries.txt"
    # Descriptor 4: the commands in the loop (xcrun) do not read the list.
    while read -r sname path variant <&4; do
        slice=$xcf/$sname
        lib=$slice/$path
        [ -f "$lib" ] || { why "no $path in $sname (Info.plist)"; return 1; }
        [ -f "$slice/Headers/module.modulemap" ] || { why "no module map in $sname"; return 1; }
        # --no-llvm-bc: the Rust objects carry LLVM bitcode of a newer LLVM
        # than the nm of Xcode reads ("Unknown attribute kind"); the symbol
        # table of the Mach-O object is enough.
        xcrun nm -gU --no-llvm-bc "$lib" >"$build/nm-$sname.txt" 2>"$build/nm-$sname.err"
        code=$?
        if [ "$code" != 0 ]; then
            echo "xcrun nm -gU --no-llvm-bc $lib: exit $code"
            sed 's/^/    /' "$build/nm-$sname.err" | head -n 20
            why "nm failed for $sname (exit $code): $(grep -v '^[[:space:]]*$' "$build/nm-$sname.err" | head -n 1)"
            return 1
        fi
        check=$(sh "$here/lib/check-archive.sh" "$build/nm-$sname.txt" "$header" 2>&1) ||
            { echo "$check"; why "symbol check failed for $sname"; return 1; }
        echo "$sname: $check"
        xcrun strip -S -o "$build/stripped-$sname.a" "$lib" || { why "strip -S failed for $sname"; return 1; }
        case "$variant" in
            # The simulator slice holds the architecture of this Mac (uname -m: arm64 or x86_64).
            simulator)
                swift_target=$arch-apple-ios$DEPLOYMENT-simulator
                sdk=iphonesimulator
                ;;
            *)
                swift_target=arm64-apple-ios$DEPLOYMENT
                sdk=iphoneos
                ;;
        esac
        app_build "$swift_target" "$sdk" "$lib" "$build/size-with-$sname" >"$build/size-with-$sname.log" 2>&1 ||
            { cat "$build/size-with-$sname.log"; why "the size probe with the library does not link ($sname)"; return 1; }
        app_build "$swift_target" "$sdk" "" "$build/size-without-$sname" >"$build/size-without-$sname.log" 2>&1 ||
            { cat "$build/size-without-$sname.log"; why "the size probe without the library does not link ($sname)"; return 1; }
        raw=$(size_of "$lib")
        stripped=$(size_of "$build/stripped-$sname.a")
        gz=$(gzip -9 -n -c "$build/stripped-$sname.a" | wc -c | tr -d ' ')
        with=$(size_of "$build/size-with-$sname")
        without=$(size_of "$build/size-without-$sname")
        set -- $(xcrun size "$build/size-with-$sname" | awk 'NR == 2 { print $1, $2 }') 0 0
        echo "$sname: raw $raw, stripped $stripped, gzip $gz, app $with - $without = $((with - without)) (__TEXT $1, __DATA $2)"
        entries="$entries$sep    {\"slice\": \"$sname\", \"target\": \"$swift_target\", \"raw\": $raw, \"stripped_debug\": $stripped, \"gzip_stripped\": $gz, \"app_with_library\": $with, \"app_without_library\": $without, \"linked_delta\": $((with - without)), \"app_text\": $1, \"app_data\": $2, \"symbols\": $(json_str "$check")}"
        sep=",
"
        measured="$measured $sname:$((with - without))"
    done 4<"$build/xcframework-libraries.txt"
    [ -n "$entries" ] || { why "the XCFramework has no slice"; return 1; }
    {
        echo "{"
        echo "  \"xcframework\": $(json_str "$xcf"),"
        echo '  "features": "legacy",'
        echo "  \"deployment_target\": \"$DEPLOYMENT\","
        echo "  \"native_libs\": $(json_str "$(cat "$build/native-libs.txt")"),"
        echo '  "note": "linked_delta: the smoke app (bindings, RivqenStream.swift, smoke code, library; -dead_strip) minus a one-line app with the same flags",'
        echo '  "slices": ['
        echo "$entries"
        echo "  ]"
        echo "}"
    } >"$report/data/xcframework.json"
    cp "$report/data/xcframework.json" "$build/sizes.json"
    # The size budget (H-190), after the sizes are written: a failed step keeps them.
    echo "== size budget ($budget)"
    over=""
    for m in $measured; do
        if line=$(rq_size_check "$budget" ios "${m%%:*}" "${m##*:}"); then
            echo "${m%%:*}: linked_delta ${m##*:} bytes is within the budget"
        else
            tell "$line"
            [ -n "$over" ] || over=$line
        fi
    done
    [ -z "$over" ] || { why "$over"; return 1; }
    why "XCFramework $xcf"
}

step_macos_host() {
    # shellcheck disable=SC2046
    need_tools $(host_tools) || return 1
    FFI_HOST_ONLY=${RQ_IOS_HOST_ONLY:-} seam "${RQ_IOS_HOST:-}" tools/ffi-host/run.sh
    code=$?
    [ "$code" = 0 ] || { why "tools/ffi-host/run.sh failed (exit $code)"; return 1; }
    [ "${RQ_IOS_HOST_ONLY:-}" != kotlin ] || { why "Kotlin only (RQ_IOS_HOST_ONLY=kotlin): the H-181 Swift cases did not run"; return 1; }
    # H-181/H-182: the text forms of the Swift records on Apple Foundation.
    # The redacted forms hold no marker; dump() and Mirror show the stored
    # fields (the SDK rule "no dump() of an FFI type" covers it).
    cases="marker_scan_finds_a_planted_marker marker_scan_records_and_enums marker_scan_engine_output redacted_text_is_exact dump_shows_the_fields"
    list=""
    sep=""
    for c in $cases; do
        grep -q "^PASS swift default $c\$" "$report/macos-host.log" || { why "the Swift case $c did not pass on macOS"; return 1; }
        list="$list$sep\"$c\""
        sep=", "
    done
    printf '{"swift_text_form_cases_passed": [%s], "only": %s}\n' "$list" "$(json_str "${RQ_IOS_HOST_ONLY:-}")" \
        >"$report/data/macos-host.json"
    why "host suites pass; H-181 text form cases pass on macOS"
}

step_ios_smoke() {
    [ -n "$sim_os" ] || { why "$sim_os_error"; return 1; }
    # Invariant: sim_os is checked at the start (version_ok, also the version
    # from simctl) and is not empty here, so the name always passes; the check
    # guards a later change of SIM_TAG or of the name form.
    own_sim "$sim_name" || { why "refusing the simulator name $sim_name (only rivqen-p2-$SIM_TAG-<version>)"; return 1; }
    # The XCFramework of this run only: when the step xcframework ran and
    # failed, an XCFramework of an earlier run is not used. When the step was
    # not selected (--only ios-smoke, --skip xcframework), the one in the build
    # directory is used with a warning and the report says so.
    case "$xcf_state" in
        pass) xcf_earlier=false ;;
        "")
            xcf_earlier=true
            ;;
        *)
            why "the step xcframework failed in this run: ios-smoke does not use an XCFramework of an earlier run"
            return 1
            ;;
    esac
    sim_lib=""
    if [ -f "$build/RivqenFFI.xcframework/Info.plist" ]; then
        while read -r id path variant; do
            [ "$variant" != simulator ] || sim_lib=$build/RivqenFFI.xcframework/$id/$path
        done <<EOF
$(xcf_libraries "$build/RivqenFFI.xcframework")
EOF
    fi
    if [ -z "$sim_lib" ] || [ ! -f "$build/bindings/swift/rivqen_ffi.swift" ]; then
        why "no XCFramework in $build: run the step xcframework first"
        return 1
    fi
    [ "$xcf_earlier" = false ] ||
        tell "warning: the step xcframework did not run: the XCFramework and the bindings in $build come from an earlier run"
    app=$build/ios-smoke/RivqenSmoke.app
    rm -rf "$app"
    mkdir -p "$app"
    app_build "$arch-apple-ios$DEPLOYMENT-simulator" iphonesimulator "$sim_lib" "$app/RivqenSmoke" ||
        { why "the smoke app does not compile"; return 1; }
    cp "$here/smoke/Info.plist" "$app/Info.plist"
    plutil -lint "$app/Info.plist" || { why "Info.plist is not valid"; return 1; }
    page=$repo/fixtures/legacy/pages/a.html
    cp "$page" "$app/page.html"
    shasum -a 256 "$page" | cut -d ' ' -f 1 >"$app/page.sha256"
    # Ad-hoc signature: simulator only, no identity, no entitlement.
    codesign --force --sign - --timestamp=none "$app" || { why "codesign (ad hoc) failed"; return 1; }

    if [ -n "$(sim_udid)" ]; then
        # A device of an earlier run of this script (the tag is ours): start clean.
        echo "a simulator $sim_name of an earlier run exists: delete it first"
        sim delete "$sim_os" || { why "cannot delete the old $sim_name"; return 1; }
    fi
    sim_created=1
    sim_device_type "$sim_os" || return 1
    sim create "$sim_os" || { why "sim.sh create $sim_os failed (device type $sim_device_type)"; return 1; }
    sim boot "$sim_os" || { why "sim.sh boot $sim_os failed"; return 1; }
    udid=$(sim_udid)
    [ -n "$udid" ] || { why "no device $sim_name after create"; return 1; }
    echo "device $sim_name $udid"
    xcrun simctl install "$udid" "$app" || { why "simctl install failed"; return 1; }
    data=$(xcrun simctl get_app_container "$udid" "$BUNDLE" data) || { why "simctl get_app_container failed"; return 1; }
    [ -n "$data" ] && [ -d "$data" ] || { why "no data container of $BUNDLE"; return 1; }
    mkdir -p "$data/Documents"
    rm -f "$data/Documents/status.txt" "$data/Documents/smoke.jsonl"
    # simctl launch gives no exit code of the app: the app writes the status
    # file last; the console output is a second copy of the lines.
    xcrun simctl launch --console-pty --terminate-running-process "$udid" "$BUNDLE" \
        --work "smoke-work-$$" --out smoke.jsonl --status status.txt >"$report/ios-smoke-console.log" 2>&1 &
    launcher=$!
    limit=${RQ_IOS_SMOKE_TIMEOUT:-300}
    i=0
    while [ ! -s "$data/Documents/status.txt" ] && [ "$i" -lt "$limit" ]; do
        sleep 1
        i=$((i + 1))
    done
    if [ ! -s "$data/Documents/status.txt" ]; then
        xcrun simctl terminate "$udid" "$BUNDLE" || true
    fi
    kill "$launcher" 2>/dev/null || true
    wait "$launcher" 2>/dev/null || true
    [ -s "$data/Documents/status.txt" ] || { why "no status from the smoke app in $limit s (console: ios-smoke-console.log)"; return 1; }
    status=$(cat "$data/Documents/status.txt")
    grep '^{"check":' "$data/Documents/smoke.jsonl" 2>/dev/null | tr -d '\r' >"$report/ios-smoke.jsonl"
    passed=$(grep -v '"check":"summary"' "$report/ios-smoke.jsonl" | grep -c '"ok":true' || true)
    failed=$(grep -v '"check":"summary"' "$report/ios-smoke.jsonl" | grep -c '"ok":false' || true)
    runtime=$(xcrun simctl list runtimes | grep "^iOS $sim_os " | head -n 1)
    # The type that the simulator was made with (sim_device_type above), not
    # the default of lab-env.sh.
    device_type=$sim_device_type
    {
        echo "{"
        echo "  \"device\": {\"name\": \"$sim_name\", \"type\": $(json_str "${device_type##*.}"), \"runtime\": $(json_str "$runtime")},"
        echo "  \"xcframework_from_earlier_run\": $xcf_earlier,"
        echo "  \"status\": $(json_str "$status"), \"passed\": $passed, \"failed\": $failed,"
        echo '  "checks": ['
        sed 's/^/    /' "$report/ios-smoke.jsonl" | sed '$!s/$/,/'
        echo "  ]"
        echo "}"
    } >"$report/data/ios-smoke.json"
    sim_cleanup
    if [ "$status" = ok ] && [ "$failed" = 0 ] && grep -q '"check":"summary","ok":true' "$report/ios-smoke.jsonl"; then
        why "$passed checks passed on $sim_name"
        return 0
    fi
    why "smoke: $status ($failed checks failed)"
    return 1
}

step_ios_bench() {
    [ -n "$sim_os" ] || { why "$sim_os_error"; return 1; }
    need_tools cargo || return 1
    lab_dir=$(dirname "$lab_home")
    if [ ! -d "$lab_dir" ]; then
        if [ -n "${LAB_HOME:-}" ]; then
            from="LAB_HOME=$lab_home from the environment"
        else
            from="LAB_HOME=$lab_home, the default of tools/platform-spikes/lab-env.sh: LAB_HOME is not set in this shell"
        fi
        why "the volume of LAB_HOME is not mounted ($from). Mount it, or run 'export LAB_HOME=/Volumes/<disk>/<dir>' in the same shell, then run again"
        return 1
    fi
    if [ "${RQ_BENCH_QUICK:-0}" = 1 ]; then
        warmup=5
        docs=20
    else
        warmup=200
        docs=1000
    fi
    # shellcheck disable=SC2086
    sim_device_type "$sim_os" || return 1
    LAB_SIM_TAG=ffi LAB_SIM_DEVICE_TYPE=$sim_device_type RQ_FFI_WARMUP=$warmup RQ_FFI_DOCS=$docs \
        seam "${RQ_IOS_BENCH:-}" tools/platform-spikes/ffi-bench/run.sh ios-sim "$sim_os"
    code=$?
    [ "$code" = 0 ] || { why "ffi-bench run.sh ios-sim failed (exit $code)"; return 1; }
    dir=$(sed -n 's/^== done: //p' "$report/ios-bench.log" | tail -n 1)
    file=$dir/ios-sim-$sim_os.json
    [ -f "$file" ] || { why "no result file $file"; return 1; }
    cp "$file" "$report/data/ios-bench.json"
    why "result $file ($warmup warm-up, $docs measured documents)"
}

step_android_r30() {
    need_tools rustup cargo rustc || return 1
    # shellcheck disable=SC2086
    rust_prepare $android_targets || return 1
    ndk=""
    main_sdk=$(lab_value MAIN_SDK)
    for sdk in "${ANDROID_HOME:-}" "$main_sdk"; do
        [ -n "$sdk" ] || continue
        if [ -f "$sdk/ndk/$NDK_R30/source.properties" ]; then
            ndk=$sdk/ndk/$NDK_R30
            break
        fi
    done
    [ -n "$ndk" ] || { why "no NDK $NDK_R30 in ANDROID_HOME (${ANDROID_HOME:-unset}) or $main_sdk: install it with sdkmanager \"ndk;$NDK_R30\""; return 1; }
    echo "NDK $ndk"
    out=$build/android-r30
    # shellcheck disable=SC2086
    (unset RQ_ANDROID_CLANG_DIR RQ_ANDROID_LLVM_DIR CARGO_TARGET_DIR
        ANDROID_NDK_HOME=$ndk RQ_ANDROID_BUILD_DIR=$out seam "${RQ_IOS_ANDROID_BUILD:-}" tools/ffi-android/build.sh)
    code=$?
    [ "$code" = 0 ] || { why "tools/ffi-android/build.sh failed with NDK r30 (exit $code)"; return 1; }
    [ -f "$out/sizes.json" ] || { why "no $out/sizes.json"; return 1; }
    {
        echo "{"
        echo "  \"ndk\": $(json_str "$ndk"),"
        echo "  \"r30\": $(sed '1!s/^/  /' "$out/sizes.json"),"
        echo "  \"sandbox\": $(sed '1!s/^/  /' "$here/lib/sandbox-android-sizes.json")"
        echo "}"
    } >"$report/data/android-r30.json"
    why "sizes $out/sizes.json"
}

# --- run ---------------------------------------------------------------------------
selected() {
    if [ -n "$only" ]; then
        case " $only " in *" $1 "*) ;; *) return 1 ;; esac
    fi
    case " $skip " in *" $1 "*) return 1 ;; esac
    return 0
}

say "report: $report"
say "build $build"
# The status of the step xcframework in this run: "" (not selected), pass or fail.
xcf_state=""
xcf_earlier=false
for step in $STEPS; do
    if ! selected "$step"; then
        record "$step" skipped 0 "not selected (--only/--skip)"
        say "$step: skipped (not selected)"
        continue
    fi
    say "$step: running (log $report/$step.log)"
    current=$step
    reason=""
    t0=$(date +%s)
    fn=step_$(echo "$step" | tr - _)
    if $fn >"$report/$step.log" 2>&1; then status=pass; else status=fail; fi
    # A failed ios-smoke can leave its simulator: delete it before the next step.
    sim_cleanup >>"$report/$step.log" 2>&1
    current=""
    record "$step" "$status" $(($(date +%s) - t0)) "$reason"
    [ "$step" != xcframework ] || xcf_state=$status
    say "$step: $status${reason:+ ($reason)}"
done

write_report
say "$(echo "$result" | tr a-z A-Z): summary $report/summary.txt"
say "report: $report"
[ "$result" = pass ]
