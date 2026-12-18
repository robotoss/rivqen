#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Tests of tools/ffi-android/device.sh without a device (WP-09 S3 T-02): a fake
# adb records every call and gives canned output. Cases: argument handling,
# device selection, the emulator-5554 refusal, the report form, cleanup after a
# failure, after a lost connection and after Ctrl-C.
#
# Usage: sh tools/ffi-android/lib/device-test.sh
# Needs sh, awk and python3 (the JSON check of report.json). Exit 0 when every
# case passes.
set -u
here=$(cd "$(dirname "$0")" && pwd)
device="$here/../device.sh"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/rq-device-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
failed=0
passed=0

# --- the fake kit -----------------------------------------------------------
kit=$tmp/kit
mkdir -p "$kit/lib/arm64-v8a" "$kit/tests/arm64-v8a"
echo '{"schema": "rivqen-ffi-android-kit/1", "commit": "test"}' >"$kit/kit.json"
: >"$kit/.rivqen-kit"
: >"$kit/lib/arm64-v8a/librivqen_ffi.so"
printf 'ffi-legacy-lib\nffi-default-lib\nstream-stream_rules\n' >"$kit/tests/arm64-v8a/list.txt"
: >"$kit/tests/arm64-v8a/ffi-legacy-lib"
: >"$kit/tests/arm64-v8a/ffi-default-lib"
: >"$kit/tests/arm64-v8a/stream-stream_rules"
: >"$kit/smoke.dex"
: >"$kit/bench.dex"
: >"$kit/page.html"
echo 0123abcd >"$kit/page.sha256"

# --- the fake adb -------------------------------------------------------------
# FAKE_DEVICES       serials in "adb devices"
# FAKE_ABIS          ro.product.cpu.abilist (default arm64-v8a)
# FAKE_FAIL_TEST     a test binary that fails
# FAKE_SMOKE_FAIL=1  one smoke check gives ok false
# FAKE_LOST=<step>   test, smoke or bench: the device is gone from that step on
# FAKE_INT_ON_PUSH=1 the first push sends SIGTERM to the pid in FAKE_PIDFILE (a
#                    background job of a non-interactive shell ignores SIGINT,
#                    so the test sends the other signal that the script traps)
cat >"$tmp/adb" <<'EOF'
#!/bin/sh
echo "$*" >>"$FAKE_LOG"
if [ "$1" = devices ]; then
    echo "List of devices attached"
    for d in $FAKE_DEVICES; do printf '%s\tdevice\n' "$d"; done
    exit 0
fi
if [ "$1" = -s ]; then shift 2; fi
lost() { echo "error: device offline"; exit 1; }
if [ -n "${FAKE_LOST:-}" ] && [ -f "$FAKE_LOG.lost" ]; then lost; fi
case "$1" in
    push)
        if [ "${FAKE_INT_ON_PUSH:-0}" = 1 ] && [ ! -f "$FAKE_LOG.int" ]; then
            : >"$FAKE_LOG.int"
            n=0
            while [ ! -s "$FAKE_PIDFILE" ] && [ $n -lt 50 ]; do sleep 0.1; n=$((n + 1)); done
            kill -TERM "$(cat "$FAKE_PIDFILE")"
        fi
        exit 0
        ;;
    shell)
        shift
        # A real `adb shell` without -n forwards its standard input to the
        # device and so reads it to the end; the fake does the same and logs it.
        if [ "${1:-}" = -n ]; then shift; elif [ ! -t 0 ]; then cat >>"$FAKE_LOG.stdin"; fi
        ;;
    *) echo "fake adb: unknown $*" >&2; exit 1 ;;
esac
cmd="$*"
step=""
case "$cmd" in
    *"/tests/"*) step=test ;;
    *SmokeKt*) step=smoke ;;
    *MainKt*) step=bench ;;
esac
if [ -n "$step" ] && [ "${FAKE_LOST:-}" = "$step" ]; then
    : >"$FAKE_LOG.lost"
    lost
fi
case "$cmd" in
    "getprop ro.product.model") echo "Fake Phone 9" ;;
    "getprop ro.build.version.release") echo "16" ;;
    "getprop ro.build.version.sdk") echo "36" ;;
    "getprop ro.product.cpu.abilist") echo "${FAKE_ABIS:-arm64-v8a}" ;;
    "getconf _NPROCESSORS_ONLN") echo 8 ;;
    "cat /proc/loadavg") echo "0.25 0.50 0.75 1/300 4242" ;;
    "mkdir -p "* | "rm -rf "*) ;;
    *"/tests/"*)
        name=${cmd##*/tests/}
        name=${name%%;*}
        echo "running 4 tests"
        if [ "$name" = "${FAKE_FAIL_TEST:-}" ]; then
            echo "test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out"
            echo "RQ_EXIT=101"
        else
            echo "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out"
            echo "RQ_EXIT=0"
        fi
        ;;
    *SmokeKt*)
        echo '{"check":"load_library","ok":true,"detail":"librivqen_ffi.so"}'
        if [ "${FAKE_SMOKE_FAIL:-0}" = 1 ]; then
            echo '{"check":"document_sha256_jni_direct","ok":false,"detail":"sha256 differs"}'
            echo '{"check":"summary","ok":false,"passed":1,"failed":1}'
            echo "RQ_EXIT=1"
        else
            echo '{"check":"document_sha256_jni_direct","ok":true,"detail":"296 bytes"}'
            echo '{"check":"summary","ok":true,"passed":2,"failed":0}'
            echo "RQ_EXIT=0"
        fi
        ;;
    *--selfcheck*) echo "self-check ok"; echo "RQ_EXIT=0" ;;
    *--versions*) echo '{"java":"0","jna":"5.19.1","kotlin":"2.4.20"}'; echo "RQ_EXIT=0" ;;
    *--path*)
        set -- $cmd
        while [ $# -gt 0 ]; do
            case "$1" in
                --path) p=$2 ;;
                --direction) d=$2 ;;
                --chunk) c=$2 ;;
                --docs) n=$2 ;;
            esac
            shift
        done
        echo "$p $d chunk $c: median 100 ns, p95 120 ns"
        echo "{\"chunk\":$c,\"chunk_median_ns\":10,\"copied_bytes\":1048576,\"direction\":\"$d\",\"docs\":$n,\"glue_copied_bytes\":0,\"median_ns\":100,\"p95_ns\":120,\"path\":\"$p\",\"rss_delta_kib\":0,\"rust_copied_bytes\":1048576,\"sha256_ok\":true,\"size\":1048576}"
        echo "RQ_EXIT=0"
        ;;
    *) echo "fake adb: unknown shell command: $cmd" >&2; echo "RQ_EXIT=127" ;;
esac
EOF
chmod 755 "$tmp/adb"

# --- runner -------------------------------------------------------------------
n=0
# run <case> [env...] -- [device.sh args]: sets $code, $out, $log, $root
run() {
    n=$((n + 1))
    name=$1
    shift
    root=$tmp/r$n
    log=$tmp/log$n
    mkdir -p "$root"
    : >"$log"
    envs=""
    while [ $# -gt 0 ] && [ "$1" != -- ]; do
        envs="$envs $1"
        shift
    done
    [ $# -eq 0 ] || shift
    out=$(env RQ_ADB="$tmp/adb" FAKE_LOG="$log" FAKE_DEVICES="${FAKE_DEVICES-emulator-5600}" \
        RQ_REPORT_ROOT="$root" RQ_ANDROID_SERIAL= $envs sh "$device" --kit "$kit" "$@" 2>&1)
    code=$?
}
ok() {
    passed=$((passed + 1))
    echo "PASS $name"
}
bad() {
    failed=$((failed + 1))
    echo "FAIL $name: $*"
    printf '%s\n' "$out" | sed 's/^/    /'
}
expect() { # expect <code> <text in the output>
    if [ "$code" != "$1" ]; then bad "exit $code, expected $1"; return 1; fi
    case "$out" in *"$2"*) ;; *) bad "no '$2' in the output"; return 1 ;; esac
    return 0
}
removed() { # the run directory was pushed and removed again
    grep -q 'shell mkdir -p /data/local/tmp/rivqen-' "$log" &&
        grep -q 'shell rm -rf /data/local/tmp/rivqen-' "$log"
}
report() { # the one report.json of this run
    ls "$root"/ffi-android-report-*/report.json 2>/dev/null | head -n 1
}
valid_json() {
    python3 -I -c 'import json, sys; json.load(open(sys.argv[1]))' "$1" 2>/dev/null
}
field() { # field <file> <python expression on r>
    python3 -I -c 'import json, sys; r = json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$1" "$2"
}

# --- cases --------------------------------------------------------------------
run unknown_argument_is_a_usage_error -- nonsense
expect 2 "usage:" && ok

run kit_without_value_is_a_usage_error -- --kit
expect 2 "usage:" && ok

run missing_kit_fails -- --kit "$tmp/none" check
expect 1 "no kit in" && ok

run check_picks_the_only_device -- check
if expect 0 "Fake Phone 9, Android 16 (API 36)" && expect 0 "ABI arm64-v8a"; then
    if grep -q push "$log"; then bad "check pushed files"; else ok; fi
fi

FAKE_DEVICES="" run no_device_fails -- check
expect 1 "no device" && ok

FAKE_DEVICES="emulator-5600 R5CT12345" run two_devices_need_a_serial -- check
expect 1 "several devices" && ok

FAKE_DEVICES="emulator-5600 R5CT12345" run serial_option_selects_a_device -- --serial R5CT12345 check
if expect 0 "device R5CT12345"; then
    grep -q -- '-s R5CT12345 shell getprop' "$log" && ok || bad "no call with -s R5CT12345"
fi

FAKE_DEVICES="emulator-5600 R5CT12345" run serial_environment_selects_a_device RQ_ANDROID_SERIAL=emulator-5600 -- check
expect 0 "device emulator-5600" && ok

FAKE_DEVICES="emulator-5554 emulator-5600" run emulator_5554_is_refused -- --serial emulator-5554 all
if expect 1 "emulator-5554 is never used"; then
    grep -q -- '-s emulator-5554' "$log" && bad "a call reached emulator-5554" || ok
fi

FAKE_DEVICES="emulator-5554" run emulator_5554_as_the_only_device_is_refused -- all
if expect 1 "emulator-5554 is never used"; then
    grep -q -- '-s emulator-5554' "$log" && bad "a call reached emulator-5554" || ok
fi

run serial_that_is_not_online_fails -- --serial R5CT99999 check
expect 1 "is not online" && ok

run device_abi_not_in_the_kit_fails FAKE_ABIS=x86_64 -- check
expect 1 "the kit has no ABI of the device" && ok

run full_run_passes_and_writes_the_report RQ_BENCH_QUICK=1 -- all
if expect 0 "PASS tests 3/3 binaries (9 passed, 0 failed, 3 ignored), smoke pass (2 passed, 0 failed), bench pass"; then
    r=$(report)
    if [ -z "$r" ] || ! valid_json "$r"; then
        bad "report.json missing or not JSON"
    elif [ "$(field "$r" 'r["result"], r["device"]["model"], r["device"]["kit_abi"], r["tests"]["binaries_passed"], r["tests"]["binaries_listed"], r["smoke"]["passed"], len(r["bench"]["cases"]), r["bench"]["load"]["start"], r["kit"]["commit"]')" != "('pass', 'Fake Phone 9', 'arm64-v8a', 3, 3, 2, 12, '0.25 0.50 0.75', 'test')" ]; then
        bad "report fields: $(field "$r" 'r')"
    elif ! removed; then
        bad "the run directory was not removed"
    elif ! grep -q 'warmup 5 --docs 20' "$log"; then
        bad "RQ_BENCH_QUICK=1 did not give a short run"
    elif command -v node >/dev/null 2>&1 && ! valid_json "$(dirname "$r")/bench/android-device.json"; then
        bad "no merged bench result"
    elif [ ! -f "$(dirname "$r")/tests/ffi-legacy-lib.log" ] || [ ! -f "$(dirname "$r")/smoke.log" ]; then
        bad "raw logs missing"
    elif grep -q logcat "$log"; then
        bad "logcat was read"
    else
        ok
    fi
fi

# Review of S3: `adb shell` reads standard input, so it must never get the
# list that the test loop reads. Each of the 3 listed binaries must run.
run every_listed_test_binary_runs -- test
if expect 0 "PASS tests 3/3 binaries"; then
    r=$(report)
    ran=$(grep -c 'shell cd .*/work.*/tests/' "$log")
    if [ "$ran" != 3 ]; then
        bad "$ran test binaries ran, the kit lists 3"
    elif [ -s "$log.stdin" ]; then
        bad "adb got standard input: $(cat "$log.stdin")"
    elif [ "$(field "$r" 'r["tests"]["binaries_listed"], r["tests"]["binaries"], [t["binary"] for t in r["tests"]["runs"]]')" != "(3, 3, ['ffi-legacy-lib', 'ffi-default-lib', 'stream-stream_rules'])" ]; then
        bad "report fields: $(field "$r" 'r["tests"]')"
    else
        ok
    fi
fi

run failing_test_binary_fails_and_cleans_up FAKE_FAIL_TEST=stream-stream_rules -- test
if expect 1 "FAIL stream-stream_rules (exit 101, 1 failed)"; then
    r=$(report)
    if ! removed; then
        bad "the run directory was not removed"
    elif [ "$(field "$r" '[t["result"] for t in r["tests"]["runs"]], r["result"], r["smoke"]["result"]')" != "(['pass', 'pass', 'fail'], 'fail', 'skipped')" ]; then
        bad "report fields: $(field "$r" 'r["tests"]')"
    else
        ok
    fi
fi

run failing_smoke_check_fails FAKE_SMOKE_FAIL=1 -- smoke
if expect 1 "smoke fail (1 passed, 1 failed)"; then
    removed && ok || bad "the run directory was not removed"
fi

run lost_connection_fails_clearly FAKE_LOST=smoke -- all
if expect 1 "the connection to emulator-5600 was lost"; then
    r=$(report)
    if [ -z "$r" ] || [ "$(field "$r" 'r["connection_lost"], r["result"]')" != "(True, 'fail')" ]; then
        bad "no report with connection_lost true"
    elif ! grep -q 'shell rm -rf /data/local/tmp/rivqen-' "$log"; then
        bad "no attempt to remove the run directory"
    else
        case "$out" in
            *"could not remove"*) ok ;;
            *) bad "no message about the run directory left on the device" ;;
        esac
    fi
fi

# A signal during the push: the script stops and removes the run directory.
n=$((n + 1))
name=signal_removes_the_run_directory
root=$tmp/r$n
log=$tmp/log$n
mkdir -p "$root"
: >"$log"
env RQ_ADB="$tmp/adb" FAKE_LOG="$log" FAKE_DEVICES=emulator-5600 RQ_REPORT_ROOT="$root" \
    RQ_ANDROID_SERIAL= FAKE_INT_ON_PUSH=1 FAKE_PIDFILE="$tmp/pid$n" \
    sh "$device" --kit "$kit" all >"$tmp/out$n" 2>&1 &
pid=$!
echo "$pid" >"$tmp/pid$n"
wait "$pid"
code=$?
out=$(cat "$tmp/out$n")
if expect 143 "terminated"; then
    if ! removed; then
        bad "the run directory was not removed"
    elif grep -q 'SmokeKt' "$log"; then
        bad "the script went on after the interrupt"
    else
        ok
    fi
fi

echo "device-test: $passed passed, $failed failed"
[ "$failed" = 0 ]
