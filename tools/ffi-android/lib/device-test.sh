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
if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
else
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
fi
# kit_json <kit>: kit.json with the file list in the form of kit.sh.
kit_json() {
    {
        echo '{'
        echo '  "schema": "rivqen-ffi-android-kit/1",'
        echo '  "commit": "test",'
        echo '  "files": ['
        sep=""
        for f in $(cd "$1" && find . -type f ! -name kit.json ! -name .rivqen-kit | sed 's|^\./||' | LC_ALL=C sort); do
            printf '%s    {"path": "%s", "size": %s, "sha256": "%s"}' "$sep" "$f" "$(wc -c <"$1/$f" | tr -d ' ')" "$(sha256 "$1/$f")"
            sep=",
"
        done
        echo
        echo '  ]'
        echo '}'
    } >"$1/kit.json"
}
kit=$tmp/kit
mkdir -p "$kit/lib/arm64-v8a" "$kit/tests/arm64-v8a"
: >"$kit/.rivqen-kit"
echo lib >"$kit/lib/arm64-v8a/librivqen_ffi.so"
printf 'ffi-legacy-lib\nffi-default-lib\nstream-stream_rules\n' >"$kit/tests/arm64-v8a/list.txt"
echo a >"$kit/tests/arm64-v8a/ffi-legacy-lib"
echo b >"$kit/tests/arm64-v8a/ffi-default-lib"
echo c >"$kit/tests/arm64-v8a/stream-stream_rules"
echo smoke >"$kit/smoke.dex"
echo bench >"$kit/bench.dex"
echo '<html></html>' >"$kit/page.html"
sha256 "$kit/page.html" >"$kit/page.sha256"
kit_json "$kit"
# variant <name>: a copy of the kit to change for one case
variant() {
    rm -rf "$tmp/$1"
    cp -R "$kit" "$tmp/$1"
    echo "$tmp/$1"
}

# --- the fake adb -------------------------------------------------------------
# FAKE_DEVICES       serials in "adb devices"
# FAKE_ABIS          ro.product.cpu.abilist (default arm64-v8a)
# FAKE_FAIL_TEST     a test binary that fails
# FAKE_SMOKE_FAIL=1  one smoke check gives ok false
# FAKE_SDK           ro.build.version.sdk (default 36)
# FAKE_DIR_EXISTS=1  the run directory exists on the device (mkdir fails)
# FAKE_LOST=<step>   test, smoke or bench: the device is gone from that step on
# FAKE_MODEL         ro.product.model (default "Fake Phone 9")
# FAKE_TRAILING=<step>  test, smoke or bench: a line after the RQ_EXIT line
#                    (the status line is not the last line)
# A push fails unless every source file exists; its arguments go one per line
# to $FAKE_LOG.push.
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
        shift
        while [ $# -gt 1 ]; do
            echo "$1" >>"$FAKE_LOG.push"
            [ -f "$1" ] || { echo "fake adb: no file $1" >&2; exit 1; }
            shift
        done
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
    "getprop ro.product.model") printf '%s\n' "${FAKE_MODEL:-Fake Phone 9}" ;;
    "getprop ro.build.version.release") echo "16" ;;
    "getprop ro.build.version.sdk") echo "${FAKE_SDK:-36}" ;;
    "getprop ro.product.cpu.abilist") echo "${FAKE_ABIS:-arm64-v8a}" ;;
    "getconf _NPROCESSORS_ONLN") echo 8 ;;
    "cat /proc/loadavg") echo "0.25 0.50 0.75 1/300 4242" ;;
    "rm -rf "*) ;;
    "mkdir /data/local/tmp/rivqen-"*)
        # run_device appends "; echo RQ_EXIT=$?": the command is the part before ';'.
        first=${cmd%%;*}
        # One directory (the run directory itself), not the subdirectories.
        case "${first#mkdir }" in *" "*) single=0 ;; *) single=1 ;; esac
        if [ "${FAKE_DIR_EXISTS:-0}" = 1 ] && [ "$single" = 1 ]; then
            echo "mkdir: '${cmd%%;*}': File exists"
            echo "RQ_EXIT=1"
        else
            echo "RQ_EXIT=0"
        fi
        ;;
    "chmod 755 "*) echo "RQ_EXIT=0" ;;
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
if [ -n "$step" ] && [ "${FAKE_TRAILING:-}" = "$step" ]; then
    echo "error: closed"
fi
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
    grep -q 'shell mkdir /data/local/tmp/rivqen-' "$log" &&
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
if expect 0 "device R5CT…2345"; then
    grep -q -- '-s R5CT12345 shell getprop' "$log" && ok || bad "no call with -s R5CT12345"
fi

FAKE_DEVICES="emulator-5600 R5CT12345" run serial_environment_selects_a_device RQ_ANDROID_SERIAL=emulator-5600 -- check
expect 0 "device emul…5600" && ok

FAKE_DEVICES="emulator-5554 emulator-5600" run emulator_5554_is_refused -- --serial emulator-5554 all
if expect 1 "emulator-5554 is never used"; then
    grep -q -- '-s emulator-5554' "$log" && bad "a call reached emulator-5554" || ok
fi

FAKE_DEVICES="emulator-5554" run emulator_5554_as_the_only_device_is_refused -- all
if expect 1 "emulator-5554 is never used"; then
    grep -q -- '-s emulator-5554' "$log" && bad "a call reached emulator-5554" || ok
fi

FAKE_DEVICES="emulator-5554 emulator-5600" run emulator_5554_beside_another_device_selects_the_other -- check
if expect 0 "selected Fake Phone 9 (emul…5600): the only online device other than emulator-5554"; then
    grep -q -- '-s emulator-5554' "$log" && bad "a call reached emulator-5554" ||
        { grep -q -- '-s emulator-5600 shell getprop' "$log" && ok || bad "no call with -s emulator-5600"; }
fi

FAKE_DEVICES="emulator-5554 emulator-5600 R5CT12345" run emulator_5554_beside_two_devices_needs_a_serial -- check
if expect 1 "several devices (emulator-5600 R5CT12345)"; then
    case "$out" in *"several devices (emulator-5554"*) bad "emulator-5554 listed as a choice" ;; *) ok ;; esac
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
if expect 1 "the connection to emul…5600 was lost"; then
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

# --- review of the human (2026-12-20) ---------------------------------------------
pushed_any() { grep -q ' push ' "$log"; }

# 1. Each kit file has the SHA-256 of kit.json; else the run stops before the push.
k=$(variant changed)
echo changed >"$k/smoke.dex"
run changed_kit_file_stops_before_the_push -- --kit "$k" all
if expect 1 "the SHA-256 of kit file smoke.dex differs from kit.json"; then
    if pushed_any || grep -q 'shell mkdir' "$log"; then bad "the run reached the device"; else ok; fi
fi

k=$(variant extra)
echo extra >"$k/lib/arm64-v8a/libextra.so"
run file_not_in_kit_json_is_not_pushed -- --kit "$k" all
if expect 1 "kit file lib/arm64-v8a/libextra.so is not listed in kit.json"; then
    pushed_any && bad "the run pushed files" || ok
fi

k=$(variant missing)
rm "$k/bench.dex"
run missing_kit_file_stops_before_the_push -- --kit "$k" all
if expect 1 "kit file bench.dex is missing"; then
    pushed_any && bad "the run pushed files" || ok
fi

# 2. Only names of [A-Za-z0-9._-]+ reach a device command; checked before any adb call.
k=$(variant badname)
printf 'ffi-legacy-lib\nx;reboot\n' >"$k/tests/arm64-v8a/list.txt"
kit_json "$k"
run unsafe_test_name_is_refused_before_adb -- --kit "$k" test
if expect 1 "refused test binary name 'x;reboot'"; then
    [ -s "$log" ] && bad "adb was called: $(cat "$log")" || ok
fi

k=$(variant badpath)
echo x >"$k/lib/arm64-v8a/lib\$(id).so"
kit_json "$k"
run unsafe_kit_path_is_refused_before_adb -- --kit "$k" all
if expect 1 "refused kit path"; then
    [ -s "$log" ] && bad "adb was called: $(cat "$log")" || ok
fi

# 3. API level and ABI before the push: smoke needs API 28; mode test may go on.
run api_27_stops_all_before_the_push FAKE_SDK=27 -- all
if expect 1 "the device has API 27 and the smoke test needs API 28 or later"; then
    if pushed_any || grep -q '/tests/' "$log"; then bad "the run reached the push or the tests"; else ok; fi
fi

run api_27_still_runs_the_tests FAKE_SDK=27 -- test
expect 0 "PASS tests 3/3 binaries" && ok

# 4. mkdir without -p: an existing run directory stops the run and stays.
run existing_run_directory_stops_and_stays FAKE_DIR_EXISTS=1 -- all
if expect 1 "or it exists"; then
    if pushed_any; then
        bad "the run pushed files"
    elif grep -q 'rm -rf' "$log"; then
        bad "the existing directory was removed"
    elif grep -q 'mkdir -p' "$log"; then
        bad "mkdir -p was used"
    else
        ok
    fi
fi

# 5. The serial is masked in the terminal and is not in the report.
FAKE_DEVICES=R5CT1234567 run serial_is_masked RQ_BENCH_QUICK=1 -- all
if expect 0 "device R5CT…4567"; then
    r=$(report)
    case "$out" in
        *R5CT1234567*) bad "the full serial is in the output" ;;
        *)
            if grep -q R5CT1234567 "$(dirname "$r")"/*.json "$(dirname "$r")"/*.log 2>/dev/null; then
                bad "the full serial is in the report"
            else
                ok
            fi
            ;;
    esac
fi

# 6. Auto-selection names the model and the masked serial before the push.
run auto_selection_is_shown_before_the_push -- test
if expect 0 "selected Fake Phone 9 (emul…5600): the only online device; give --serial to select a device"; then
    sel=$(printf '%s\n' "$out" | grep -n 'selected Fake Phone 9' | cut -d : -f 1)
    push=$(printf '%s\n' "$out" | grep -n 'push the kit' | cut -d : -f 1)
    [ -n "$push" ] && [ "$sel" -lt "$push" ] && ok || bad "the selection line is not before the push"
fi

FAKE_DEVICES="emulator-5600 R5CT12345" run explicit_serial_has_no_auto_line -- --serial R5CT12345 check
if expect 0 "device R5CT…2345"; then
    case "$out" in *"the only online device"*) bad "an explicit serial was shown as auto-selected" ;; *) ok ;; esac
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

# --- security review of the sprint close (L-2, L-3, I-1 to I-5) ------------------
# I-1: ".", ".." and a name with a leading "-" are refused before any adb call.
for bad_name in . .. -rf; do
    k=$(variant "name$bad_name")
    printf 'ffi-legacy-lib\n%s\n' "$bad_name" >"$k/tests/arm64-v8a/list.txt"
    kit_json "$k"
    run "test_name_${bad_name}_is_refused_before_adb" -- --kit "$k" test
    if expect 1 "refused test binary name '$bad_name'"; then
        [ -s "$log" ] && bad "adb was called: $(cat "$log")" || ok
    fi
done
k=$(variant dashfile)
echo x >"$k/lib/arm64-v8a/-x.so"
kit_json "$k"
run kit_file_with_a_leading_dash_is_refused -- --kit "$k" check
if expect 1 "refused kit path: $k/lib/arm64-v8a/-x.so"; then
    [ -s "$log" ] && bad "adb was called: $(cat "$log")" || ok
fi

# I-2: the serial is a fixed string, not a pattern ("." does not match "-").
run serial_is_not_a_pattern -- --serial 'emulator.5600' check
if expect 1 "the device emulator.5600 is not online"; then
    grep -q -- '-s emulator' "$log" && bad "a device call ran" || ok
fi

# I-3: a kit path with a space; each pushed file is one argument.
mkdir -p "$tmp/with space"
rm -rf "$tmp/with space/kit"
cp -R "$kit" "$tmp/with space/kit"
k="$tmp/with space/kit"
run kit_path_with_a_space_works RQ_BENCH_QUICK=1 -- --kit "$k" all
if expect 0 "PASS tests 3/3"; then
    grep -qxF "$k/lib/arm64-v8a/librivqen_ffi.so" "$log.push" &&
        grep -qxF "$k/tests/arm64-v8a/stream-stream_rules" "$log.push" &&
        grep -qxF "$k/page.html" "$log.push" && ok || bad "push arguments: $(cat "$log.push")"
fi

# L-3: the merge command keeps device text as text when it is pasted.
mkdir -p "$tmp/fake-node"
printf '#!/bin/sh\nfor a in "$@"; do printf "%%s\\n" "$a"; done >"$FAKE_ARGS"\n' >"$tmp/fake-node/node"
chmod 755 "$tmp/fake-node/node"
# Without quoting, the pasted line would run: node ... 'Phone'; touch PWNED; echo '' ...
evil="Phone'; touch $tmp/PWNED; echo '"
FAKE_MODEL=$evil run merge_command_quotes_device_text RQ_BENCH_QUICK=1 -- bench
if expect 0 "bench pass"; then
    r=$(report)
    m=$(dirname "$r")/bench/merge-command.txt
    rm -f "$tmp/PWNED" "$tmp/args"
    (cd "$tmp" && PATH="$tmp/fake-node:$PATH" FAKE_ARGS="$tmp/args" sh "$m")
    if [ -e "$tmp/PWNED" ]; then
        bad "the pasted command ran device text"
    elif [ "$(sed -n '/^--machine$/{n;p;}' "$tmp/args")" != "$evil" ]; then
        bad "--machine is not the model: $(cat "$tmp/args")"
    elif [ "$(sed -n '/^--load-start$/{n;p;}' "$tmp/args")" != "0.25 0.50 0.75" ]; then
        bad "--load-start: $(cat "$tmp/args")"
    elif [ "$(grep -c '/bench/[a-z]*-[a-z-]*-[0-9]*\.json$' "$tmp/args")" != 12 ]; then
        bad "the case files: $(cat "$tmp/args")"
    else
        ok
    fi
fi

# I-4: control characters of device text do not reach the terminal or the report.
esc=$(printf '\033')
bel=$(printf '\007')
FAKE_MODEL="Bad${esc}[2JPhone${bel}" run device_text_without_control_characters -- smoke
if expect 0 "device emul…5600: Bad[2JPhone, Android 16"; then
    r=$(report)
    case "$out" in
        *"$esc"* | *"$bel"*) bad "a control character in the output" ;;
        *) [ "$(field "$r" 'r["device"]["model"]')" = "Bad[2JPhone" ] && ok || bad "report model: $(field "$r" 'r["device"]["model"]')" ;;
    esac
fi

# I-5: the status line must be the last line, else the connection counts as lost.
FAKE_TRAILING=smoke run status_line_not_last_is_a_lost_connection -- smoke
if expect 1 "the connection to emul…5600 was lost"; then
    r=$(report)
    [ "$(field "$r" 'r["connection_lost"]')" = True ] && ok || bad "connection_lost is not true"
fi

# L-2: no temporary file in TMPDIR.
mkdir -p "$tmp/own-tmp"
TMPDIR=$tmp/own-tmp run no_temporary_file -- check
if expect 0 "check passed"; then
    [ -z "$(ls -A "$tmp/own-tmp")" ] && ! grep -q 'rq-kit-sums' "$device" && ok || bad "files in TMPDIR: $(ls -A "$tmp/own-tmp")"
fi

echo "device-test: $passed passed, $failed failed"
[ "$failed" = 0 ]
