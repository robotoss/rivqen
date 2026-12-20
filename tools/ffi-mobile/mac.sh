#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Every mobile check of the FFI library on the Mac, in one command (WP-09 S3
# T-07; H-186):
#   1. android-device  sh tools/ffi-android/device.sh, when an Android device is
#                      attached (a phone or emulator-5600; never emulator-5554);
#                      else skipped with the reason
#   2. ios             sh tools/ffi-ios/run.sh (every iOS and Mac step)
# Then it writes <RQ_REPORT_ROOT>/ffi-mobile-summary-<YYYYMMDD-HHMM>.txt: one
# line per step and the report paths.
#
# Usage: sh tools/ffi-mobile/mac.sh
# Environment: RQ_BENCH_QUICK=1 (a short benchmark on both platforms),
#   RQ_ADB (default: adb on PATH, else the platform-tools of ANDROID_HOME or of
#   $HOME/Library/Android/sdk), RQ_ANDROID_SERIAL (when several devices are
#   attached), RQ_REPORT_ROOT (default <repository>/out).
# Exit code: 0 when every step that ran passed, 1 otherwise, 2 for a usage error.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
# Test seams (tools/ffi-ios/lib/test.sh).
DEVICE=${RQ_MOBILE_DEVICE:-sh $repo/tools/ffi-android/device.sh}
IOS=${RQ_MOBILE_IOS:-sh $repo/tools/ffi-ios/run.sh}

say() {
    echo "ffi-mobile: $*"
}
case "${1:-}" in
    "") ;;
    *) echo "usage: sh tools/ffi-mobile/mac.sh (no arguments; see the file header for the environment)" >&2; exit 2 ;;
esac

root=${RQ_REPORT_ROOT:-$repo/out}
mkdir -p "$root" || { echo "ffi-mobile: cannot make $root" >&2; exit 1; }
root=$(cd "$root" && pwd)
export RQ_REPORT_ROOT="$root"
stamp=$(date +%Y%m%d-%H%M)
summary=$root/ffi-mobile-summary-$stamp.txt
[ ! -e "$summary" ] || summary=$root/ffi-mobile-summary-$stamp-$$.txt
logs=$root/ffi-mobile-$stamp-$$
mkdir -p "$logs"
lines=""
result=pass
add() { # add <step> <status> <text>
    lines="$lines$(printf '%-15s %-8s %s' "$1" "$2" "$3")
"
    [ "$2" != fail ] || result=fail
}
# The report directory that a runner prints as "report: <dir>" (last one).
report_of() {
    sed -n 's/.*report: \(.*\)$/\1/p' "$1" | tail -n 1
}

# --- 1. Android device ---------------------------------------------------------
adb_cmd=${RQ_ADB:-}
if [ -z "$adb_cmd" ]; then
    if command -v adb >/dev/null 2>&1; then
        adb_cmd=adb
    else
        for sdk in "${ANDROID_HOME:-}" "$HOME/Library/Android/sdk"; do
            if [ -n "$sdk" ] && [ -x "$sdk/platform-tools/adb" ]; then
                adb_cmd=$sdk/platform-tools/adb
                break
            fi
        done
    fi
fi
android_reason=""
if [ -z "$adb_cmd" ]; then
    android_reason="no adb (install the Android platform-tools or set RQ_ADB)"
else
    # shellcheck disable=SC2086 # RQ_ADB is a command with arguments
    online=$($adb_cmd devices </dev/null 2>/dev/null | awk 'NR > 1 && $2 == "device" && $1 != "emulator-5554" { print $1 }')
    [ -n "$online" ] || android_reason="no Android device: connect a phone on USB or start emulator-5600 (emulator-5554 is never used)"
fi
if [ -n "$android_reason" ]; then
    add android-device skipped "$android_reason"
    say "android-device: skipped ($android_reason)"
else
    say "android-device: sh tools/ffi-android/device.sh (log $logs/android-device.log)"
    # shellcheck disable=SC2086
    RQ_ADB=$adb_cmd $DEVICE </dev/null 2>&1 | tee "$logs/android-device.log"
    # The status of device.sh, not of tee: device.sh prints PASS or FAIL last.
    if grep -q '^ffi-android device: PASS' "$logs/android-device.log"; then st=pass; else st=fail; fi
    path=$(report_of "$logs/android-device.log")
    add android-device "$st" "${path:-no report; log $logs/android-device.log}"
fi

# --- 2. iOS and the Mac steps --------------------------------------------------
say "ios: sh tools/ffi-ios/run.sh (log $logs/ios.log)"
# shellcheck disable=SC2086
$IOS </dev/null >"$logs/ios.log" 2>&1
code=$?
cat "$logs/ios.log"
path=$(report_of "$logs/ios.log")
if [ -n "$path" ] && [ -f "$path/summary.txt" ]; then
    # One line per iOS step from the summary of run.sh.
    while read -r name status text; do
        [ "$name" != result ] || continue
        add "ios/$name" "$status" "$text"
    done <"$path/summary.txt"
    # Invariant: run.sh exits 0 only when its summary has no failed step;
    # a non-zero exit without such a line still fails the run.
    [ "$code" = 0 ] || [ "$result" = fail ] || add ios fail "run.sh exit $code"
    add ios-report - "$path"
else
    add ios fail "no report (exit $code); log $logs/ios.log"
fi

{
    echo "Rivqen FFI mobile checks, $(date -u +%Y-%m-%dT%H:%M:%SZ), commit $(git -C "$repo" rev-parse --short HEAD 2>/dev/null || echo unknown)"
    printf '%s' "$lines"
    echo "result $result"
    echo "logs $logs"
} >"$summary"
say "summary $summary"
cat "$summary"
[ "$result" = pass ]
