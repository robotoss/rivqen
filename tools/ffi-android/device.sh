#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Runs the Android device kit of tools/ffi-android/kit.sh on a device (WP-09 S3
# T-02, T-03; DL-248, DL-275, H-165, H-183): the Rust test binaries, the smoke
# test and the quiet benchmark. Needs only sh and adb (node is optional: it
# merges the benchmark cases into the ffi-bench result form).
#
# Usage: sh tools/ffi-android/device.sh [--kit DIR] [--serial S] [check|test|smoke|bench|all]
#   check  print the device and the kit ABI; push nothing
#   test   the test binaries of tests/<abi>/list.txt
#   smoke  the smoke test (smoke.dex through app_process)
#   bench  the ffi-bench JVM harness on ART (self-check, then one process per case)
#   all    test, smoke and bench (default)
#
# Environment:
#   RQ_ADB              the adb command (default adb); the human runs this
#                       script on the Mac through tools/ffi-mobile/mac.sh
#   RQ_ANDROID_SERIAL   the device serial (--serial wins)
#   RQ_BENCH_QUICK=1    a short benchmark (5 warm-up and 20 measured documents)
#   RQ_REPORT_ROOT      where the report directory goes (default <repository>/out)
#
# The script never uses emulator-5554. All files go to
# /data/local/tmp/rivqen-<run id> and are removed at the end, also after a
# failure or Ctrl-C. It reads only the model, the Android version, the ABI and
# the load of the device. It reads no logcat.
# Exit code: 0 when every step passed, 1 when a step failed or the device was
# lost, 2 for a usage error.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)

ADB=${RQ_ADB:-adb}
kit=$repo/out/ffi-android-kit
serial=${RQ_ANDROID_SERIAL:-}
mode=all

say() {
    echo "ffi-android device: $*"
}
fail() {
    echo "ffi-android device: $*" >&2
    exit 1
}
usage() {
    echo "usage: sh tools/ffi-android/device.sh [--kit DIR] [--serial S] [check|test|smoke|bench|all]" >&2
    exit 2
}

while [ $# -gt 0 ]; do
    case "$1" in
        --kit)
            [ $# -ge 2 ] || usage
            kit=$2
            shift 2
            ;;
        --serial)
            [ $# -ge 2 ] || usage
            serial=$2
            shift 2
            ;;
        check | test | smoke | bench | all)
            mode=$1
            shift
            ;;
        *) usage ;;
    esac
done

[ -f "$kit/kit.json" ] && [ -f "$kit/.rivqen-kit" ] ||
    fail "no kit in $kit: build it with sh tools/ffi-android/kit.sh"
kit=$(cd "$kit" && pwd)
# shellcheck disable=SC2086 # RQ_ADB is a command with arguments
command -v ${ADB%% *} >/dev/null 2>&1 || fail "missing tool: ${ADB%% *} (set RQ_ADB)"
if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    fail "missing tool: sha256sum (Linux) or shasum (macOS)"
fi

# --- names in device commands (before any adb call) ------------------------------
# Every name that goes into a command on the device matches [A-Za-z0-9._-]+,
# is not "." or "..", and does not start with "-" (no option of a device command).
safe_name() {
    case "$1" in
        "" | . | .. | -* | *[!A-Za-z0-9._-]*) return 1 ;;
        *) return 0 ;;
    esac
}
for top in lib tests; do
    [ -d "$kit/$top" ] || fail "the kit has no $top/ directory"
    for abi_dir in "$kit/$top"/*; do
        [ -d "$abi_dir" ] || fail "the kit has a file where an ABI directory must be: $abi_dir"
        safe_name "$(basename "$abi_dir")" || fail "refused kit path: $abi_dir (names must match [A-Za-z0-9._-]+, not . or .., no leading -)"
        for f in "$abi_dir"/* "$abi_dir"/.[!.]*; do
            [ -e "$f" ] || continue
            [ -f "$f" ] && [ ! -L "$f" ] || fail "refused kit path: $f (only plain files)"
            safe_name "$(basename "$f")" || fail "refused kit path: $f (names must match [A-Za-z0-9._-]+, not . or .., no leading -)"
        done
    done
done
for list in "$kit"/tests/*/list.txt; do
    [ -f "$list" ] || continue
    while IFS= read -r name; do
        [ -n "$name" ] || continue
        safe_name "$name" || fail "refused test binary name '$name' in $list (names must match [A-Za-z0-9._-]+, not . or .., no leading -)"
        [ -f "$(dirname "$list")/$name" ] || fail "$list names $name, which is not in the kit"
    done <"$list"
done
page_sha=$(cat "$kit/page.sha256" 2>/dev/null)
case "$page_sha" in
    *[!0-9a-f]*) fail "page.sha256 of the kit is not a SHA-256" ;;
esac
[ "${#page_sha}" = 64 ] || fail "page.sha256 of the kit is not a SHA-256"

# A serial in the terminal: the first and the last 4 characters only. Error
# lines that tell which --serial to give show the full serial.
mask() {
    if [ "${#1}" -le 8 ]; then
        printf '%s…\n' "$(printf '%s' "$1" | cut -c 1-2)"
    else
        printf '%s…%s\n' "$(printf '%s' "$1" | cut -c 1-4)" "${1#"${1%????}"}"
    fi
}

# --- device selection ----------------------------------------------------------
# shellcheck disable=SC2086
devices=$($ADB devices </dev/null 2>&1) || fail "adb devices failed: $devices"
online=$(printf '%s\n' "$devices" | awk 'NR > 1 && $2 == "device" { print $1 }')
chosen=explicit
if [ -z "$serial" ]; then
    # The candidates: every online device except emulator-5554, which is never
    # used (DL-275) and may belong to another project.
    candidates=$(printf '%s\n' "$online" | grep -Fvx 'emulator-5554' || true)
    count=$(printf '%s' "$candidates" | grep -c . || true)
    case "$count" in
        0)
            if printf '%s\n' "$online" | grep -Fqx 'emulator-5554'; then
                fail "only emulator-5554 is online, and emulator-5554 is never used (DL-275): connect a phone on USB or start emulator-5600"
            fi
            fail "no device: connect a phone on USB or start emulator-5600, then run again"
            ;;
        1)
            serial=$candidates
            chosen=auto
            ;;
        *) fail "several devices ($(echo $candidates)): give --serial or RQ_ANDROID_SERIAL" ;;
    esac
fi
case "$serial" in
    emulator-5554) fail "emulator-5554 is never used (DL-275): give another device" ;;
esac
printf '%s\n' "$online" | grep -Fqx -- "$serial" || fail "the device $serial is not online (adb devices); give --serial with a serial that adb devices shows"
shown=$(mask "$serial")

# Every adb call reads /dev/null: `adb shell` forwards its standard input to
# the device and would otherwise take the rest of a list that a loop reads.
adb_s() {
    # shellcheck disable=SC2086
    $ADB -s "$serial" "$@" </dev/null
}
# Device text (properties, load) in the terminal, the report and the merge
# command: without control characters (an escape sequence of a device cannot
# reach the terminal). Newlines stay.
clean() {
    tr -d '\000-\011\013-\037\177'
}
# One shell command on the device. The last line of the output must be
# RQ_EXIT=<status>; any other last line (or none) means the connection was lost.
lost=0
run_device() { # run_device <log file> <command>: the exit status of the command, 255 when lost
    adb_s shell "$2; echo RQ_EXIT=\$?" >"$1" 2>&1
    last=$(tail -n 1 "$1" | tr -d '\r')
    case "$last" in
        RQ_EXIT=[0-9] | RQ_EXIT=[0-9][0-9] | RQ_EXIT=[0-9][0-9][0-9]) status=${last#RQ_EXIT=} ;;
        *)
            lost=1
            return 255
            ;;
    esac
    sed -i.bak '$d' "$1" && rm -f "$1.bak"
    return "$status"
}
prop() {
    adb_s shell getprop "$1" 2>/dev/null | tr -d '\r' | clean
}

model=$(prop ro.product.model)
release=$(prop ro.build.version.release)
sdk_level=$(prop ro.build.version.sdk)
abilist=$(prop ro.product.cpu.abilist)
[ -n "$model" ] && [ -n "$sdk_level" ] || fail "cannot read the device properties of $shown (connection lost?)"
case "$sdk_level" in
    *[!0-9]*) fail "the device gives a bad API level '$sdk_level'" ;;
esac
[ -n "$abilist" ] || abilist=$(prop ro.product.cpu.abi)
kit_abi=""
for abi in $(echo "$abilist" | tr ',' ' '); do
    # An ABI name of the device goes into device commands: only safe names.
    safe_name "$abi" || continue
    if [ -d "$kit/lib/$abi" ] && [ -d "$kit/tests/$abi" ]; then
        kit_abi=$abi
        break
    fi
done
say "device $shown: $model, Android $release (API $sdk_level), ABIs $abilist"
if [ "$chosen" = auto ]; then
    if printf '%s\n' "$online" | grep -Fqx 'emulator-5554'; then
        say "selected $model ($shown): the only online device other than emulator-5554 (never used); give --serial to select a device"
    else
        say "selected $model ($shown): the only online device; give --serial to select a device"
    fi
fi
[ -n "$kit_abi" ] || fail "the kit has no ABI of the device ($abilist); kit ABIs: $(ls "$kit/lib" | tr '\n' ' ')"
say "kit $kit, ABI $kit_abi"
# The smoke test needs API 28 (Reference.reachabilityFence): stop before the push.
if [ "$sdk_level" -lt 28 ] && { [ "$mode" = all ] || [ "$mode" = smoke ]; }; then
    fail "the device has API $sdk_level and the smoke test needs API 28 or later: run 'test' only, or use another device"
fi

# --- the files to push: each one listed in kit.json with its SHA-256 -------------
# kit.json has one line per file: {"path": "<path>", "size": <n>, "sha256": "<hex>"}
# No temporary file: the list goes into a variable.
sums=$(sed -n 's/^ *{"path": "\([^"]*\)", "size": [0-9]*, "sha256": "\([0-9a-f]*\)"}.*/\2 \1/p' "$kit/kit.json") ||
    fail "cannot read $kit/kit.json"
[ -n "$sums" ] || fail "kit.json lists no file"
push_lib=$(cd "$kit" && ls "lib/$kit_abi")
push_tests=""
if [ "$mode" = all ] || [ "$mode" = test ]; then
    push_tests=$(cd "$kit" && ls "tests/$kit_abi")
fi
verify() { # verify <path in the kit>: stop unless kit.json lists it with this SHA-256
    want=$(printf '%s\n' "$sums" | awk -v p="$1" '$2 == p { print $1 }')
    [ -n "$want" ] || fail "kit file $1 is not listed in kit.json; the run stops before the push"
    [ -f "$kit/$1" ] || fail "kit file $1 is missing; the run stops before the push"
    [ "$(sha256 "$kit/$1")" = "$want" ] || fail "the SHA-256 of kit file $1 differs from kit.json; the run stops before the push"
}
for f in $push_lib; do verify "lib/$kit_abi/$f"; done
for f in $push_tests; do verify "tests/$kit_abi/$f"; done
for f in smoke.dex bench.dex page.html page.sha256; do verify "$f"; done
# Every file that kit.json lists for this push is present.
for p in $(printf '%s\n' "$sums" | awk '{ print $2 }'); do
    case "$p" in
        "lib/$kit_abi/"* | smoke.dex | bench.dex | page.html | page.sha256) [ -f "$kit/$p" ] || fail "kit file $p is missing; the run stops before the push" ;;
        "tests/$kit_abi/"*) [ -z "$push_tests" ] || [ -f "$kit/$p" ] || fail "kit file $p is missing; the run stops before the push" ;;
    esac
done
say "kit files match kit.json (SHA-256)"
if [ "$mode" = check ]; then
    say "check passed (nothing pushed)"
    exit 0
fi

# --- run directory and report --------------------------------------------------
run_id=$(date -u +%Y%m%d%H%M%S)-$$
dir=/data/local/tmp/rivqen-$run_id
safe_model=$(printf '%s' "$model" | tr -c 'A-Za-z0-9._-' '_')
report=${RQ_REPORT_ROOT:-$repo/out}/ffi-android-report-$safe_model-$(date +%Y%m%d-%H%M)
[ ! -e "$report" ] || report=$report-$$
mkdir -p "$report/tests" "$report/bench" || fail "cannot make $report"
started=$(date -u +%Y-%m-%dT%H:%M:%SZ)

# The only directory that this script removes: /data/local/tmp/rivqen-<digits>-<digits>.
run_dir_ok() {
    case "$1" in
        /data/local/tmp/rivqen-*) ;;
        *) return 1 ;;
    esac
    id=${1#/data/local/tmp/rivqen-}
    case "$id" in
        "" | -* | *- | *[!0-9-]*) return 1 ;;
    esac
    return 0
}
# Invariant: run_id is two numbers joined by '-', so the check passes; it
# guards rm -rf against a later change of the name.
run_dir_ok "$dir" || fail "refused run directory $dir"

stopped=""
made=0
cleanup() {
    [ -z "$stopped" ] || echo "ffi-android device: $stopped; the run stops" >&2
    stopped=""
    if [ "$made" = 1 ]; then
        made=0
        if ! run_dir_ok "$dir"; then
            echo "ffi-android device: refused to remove $dir (not /data/local/tmp/rivqen-<id>)" >&2
        elif adb_s shell "rm -rf $dir" >/dev/null 2>&1; then
            say "removed $dir"
        else
            echo "ffi-android device: could not remove $dir on $shown; remove it with adb shell rm -rf $dir" >&2
        fi
    fi
}
trap cleanup EXIT
# A signal stops the run; the EXIT trap removes the run directory. The signal
# trap can run while a redirection of the interrupted command is still active,
# so the EXIT trap prints the message.
trap 'stopped=interrupted; exit 130' INT
trap 'stopped=terminated; exit 143' TERM
trap 'stopped="hang-up"; exit 129' HUP

need_online() {
    [ "$lost" = 1 ] || return 0
    result=fail
    write_report
    fail "the connection to $shown was lost; report so far: $report"
}

say "push the kit to $dir on $model ($shown)"
# mkdir without -p: an existing directory stops the run, and is not removed.
run_device "$report/mkdir.log" "mkdir $dir"
code=$?
[ "$lost" = 0 ] || fail "the connection to $shown was lost before the push"
[ "$code" = 0 ] || fail "cannot make $dir on $shown, or it exists (see $report/mkdir.log)"
made=1
mkdirs="$dir/tmp $dir/work $dir/lib"
[ -z "$push_tests" ] || mkdirs="$mkdirs $dir/tests"
run_device "$report/mkdir.log" "mkdir $mkdirs" || fail "cannot make the directories in $dir"
# Only the verified files, one list per directory (adb push of the files, not of a directory).
# The list is built as arguments, so a kit path with a space stays one argument
# (the names are safe_name names: the loop over $push_lib splits only there).
set --
for f in $push_lib; do set -- "$@" "$kit/lib/$kit_abi/$f"; done
adb_s push "$@" "$dir/lib/" >"$report/push.log" 2>&1 ||
    fail "adb push of lib failed (see $report/push.log)"
if [ -n "$push_tests" ]; then
    set --
    for f in $push_tests; do set -- "$@" "$kit/tests/$kit_abi/$f"; done
    adb_s push "$@" "$dir/tests/" >>"$report/push.log" 2>&1 ||
        fail "adb push of tests failed"
    run_device "$report/mkdir.log" "chmod 755 $dir/tests/*" || fail "cannot make the test binaries executable"
fi
adb_s push "$kit/smoke.dex" "$kit/bench.dex" "$kit/page.html" "$dir/" >>"$report/push.log" 2>&1 ||
    fail "adb push of the dex files failed"

# sq <text>: <text> as one shell word in single quotes (a ' becomes '\'').
sq() {
    printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}
json_str() {
    printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g' | tr -d '\n\r')"
}

# --- report.json ---------------------------------------------------------------
write_report() {
    finished=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    # shellcheck disable=SC2086
    set -- $test_counts
    case_list=""
    sep=""
    for f in $bench_cases; do
        case_list="$case_list$sep\"bench/$f.json\""
        sep=", "
    done
    {
        echo "{"
        echo '  "schema": "rivqen-ffi-android-report/1",'
        echo "  \"result\": \"$result\","
        echo "  \"connection_lost\": $([ "$lost" = 1 ] && echo true || echo false),"
        echo "  \"mode\": \"$mode\","
        echo "  \"run_id\": \"$run_id\","
        echo "  \"started\": \"$started\","
        echo "  \"finished\": \"$finished\","
        echo "  \"device\": {\"model\": $(json_str "$model"), \"android\": $(json_str "$release"), \"sdk\": $sdk_level, \"abis\": $(json_str "$abilist"), \"kit_abi\": \"$kit_abi\"},"
        echo "  \"kit\": $(sed '1!s/^/  /' "$kit/kit.json"),"
        echo "  \"tests\": {\"binaries_listed\": $expected, \"binaries\": $tests_total, \"binaries_passed\": $tests_ok, \"passed\": $1, \"failed\": $2, \"ignored\": $3, \"runs\": ["
        [ -z "$tests_json" ] || echo "$tests_json"
        echo "  ]},"
        echo "  \"smoke\": {\"result\": \"$smoke_state\", \"passed\": $smoke_passed, \"failed\": $smoke_failed, \"checks\": ["
        [ -z "$smoke_json" ] || echo "$smoke_json"
        echo "  ]},"
        echo "  \"bench\": {\"result\": \"$bench_state\", \"quick\": $([ "${RQ_BENCH_QUICK:-0}" = 1 ] && echo true || echo false), \"load\": {\"start\": $(json_str "$load_start"), \"end\": $(json_str "$load_end")}, \"cases\": [$case_list]}"
        echo "}"
    } >"$report/report.json"
}

result=pass
tests_json=""
tests_ok=0
tests_total=0
expected=0
test_counts="0 0 0"
smoke_state=skipped
smoke_passed=0
smoke_failed=0
smoke_json=""
bench_state=skipped
bench_cases=""
load_start=""
load_end=""
# --- tests ---------------------------------------------------------------------
if [ "$mode" = all ] || [ "$mode" = test ]; then
    passed_sum=0
    failed_sum=0
    ignored_sum=0
    sep=""
    # The list is read on descriptor 3, so no command in the loop can take it.
    expected=$(grep -c . "$kit/tests/$kit_abi/list.txt" || true)
    while IFS= read -r name <&3; do
        [ -n "$name" ] || continue
        tests_total=$((tests_total + 1))
        log=$report/tests/$name.log
        say "test $name"
        run_device "$log" "cd $dir/work && TMPDIR=$dir/tmp $dir/tests/$name"
        code=$?
        need_online
        # libtest: "test result: ok. 12 passed; 0 failed; 1 ignored; ..." (one line per binary)
        counts=$(sed -n 's/^test result: [A-Za-z]*\. \([0-9]*\) passed; \([0-9]*\) failed; \([0-9]*\) ignored.*/\1 \2 \3/p' "$log" | tail -n 1)
        [ -n "$counts" ] || counts="0 0 0"
        set -- $counts
        passed_sum=$((passed_sum + $1))
        failed_sum=$((failed_sum + $2))
        ignored_sum=$((ignored_sum + $3))
        if [ "$code" = 0 ] && [ "$2" = 0 ] && grep -q '^test result: ok' "$log"; then
            state=pass
            tests_ok=$((tests_ok + 1))
        else
            state=fail
            result=fail
            say "FAIL $name (exit $code, $2 failed); log $log"
        fi
        tests_json="$tests_json$sep    {\"binary\": $(json_str "$name"), \"result\": \"$state\", \"exit\": $code, \"passed\": $1, \"failed\": $2, \"ignored\": $3}"
        sep=",
"
    done 3<"$kit/tests/$kit_abi/list.txt"
    test_counts="$passed_sum $failed_sum $ignored_sum"
    [ "$tests_total" -gt 0 ] || { result=fail; say "FAIL no test binary in the kit"; }
    # Invariant: the loop reads the list on descriptor 3 and adb reads
    # /dev/null, so every listed binary runs. A shorter run would be a report
    # that hides skipped binaries: it fails.
    if [ "$tests_total" != "$expected" ]; then
        result=fail
        say "FAIL $tests_total test binaries ran, the kit lists $expected"
    fi
fi

# --- smoke ---------------------------------------------------------------------
if [ "$mode" = all ] || [ "$mode" = smoke ]; then
    smoke_state=fail
    if [ "$sdk_level" -lt 28 ]; then
        say "FAIL smoke: the device has API $sdk_level; the smoke test needs API 28 or later"
        result=fail
    else
        say "smoke test (app_process, smoke.dex)"
        run_device "$report/smoke.log" "cd $dir && mkdir -p $dir/smoke && CLASSPATH=$dir/smoke.dex app_process -Djava.library.path=$dir/lib -Djna.boot.library.path=$dir/lib -Djna.library.path=$dir/lib -Djna.nounpack=true -Djava.io.tmpdir=$dir/tmp /system/bin SmokeKt --lib $dir/lib/librivqen_ffi.so --work $dir/smoke --page $dir/page.html --sha256 $page_sha"
        code=$?
        need_online
        grep '^{"check":' "$report/smoke.log" | tr -d '\r' >"$report/smoke.jsonl"
        smoke_passed=$(grep -v '"check":"summary"' "$report/smoke.jsonl" | grep -c '"ok":true' || true)
        smoke_failed=$(grep -v '"check":"summary"' "$report/smoke.jsonl" | grep -c '"ok":false' || true)
        if [ "$code" = 0 ] && [ "$smoke_failed" = 0 ] && grep -q '"check":"summary","ok":true' "$report/smoke.jsonl"; then
            smoke_state=pass
        else
            result=fail
            say "FAIL smoke (exit $code, $smoke_failed checks failed); log $report/smoke.log"
        fi
        smoke_json=$(sed 's/^/      /' "$report/smoke.jsonl" | sed '$!s/$/,/')
    fi
fi

# --- bench ---------------------------------------------------------------------
if [ "$mode" = all ] || [ "$mode" = bench ]; then
    bench_state=fail
    if [ "${RQ_BENCH_QUICK:-0}" = 1 ]; then warmup=5 docs=20; else warmup=200 docs=1000; fi
    harness="cd $dir && CLASSPATH=$dir/bench.dex app_process -Djna.boot.library.path=$dir/lib -Djna.nounpack=true -Djava.io.tmpdir=$dir/tmp /system/bin dev.rivqen.spikes.ffi.MainKt --lib $dir/lib/libffi_bench.so"
    loadavg() {
        adb_s shell cat /proc/loadavg 2>/dev/null | tr -d '\r' | clean | awk '{ print $1, $2, $3 }'
    }
    cpus=$(adb_s shell getconf _NPROCESSORS_ONLN 2>/dev/null | tr -d '\r' | clean)
    load_start=$(loadavg)
    say "bench: load at start $load_start ($cpus CPUs)"
    if [ -n "$cpus" ] && [ -n "$load_start" ] &&
        awk -v l="${load_start%% *}" -v c="$cpus" 'BEGIN { exit !(l > c / 2) }'; then
        echo "ffi-android device: WARNING the device load ${load_start%% *} is above half of its $cpus CPUs; the benchmark is not quiet (H-165)" >&2
    fi
    bench_ok=1
    run_device "$report/bench/selfcheck.log" "$harness --selfcheck" || bench_ok=0
    need_online
    run_device "$report/bench/versions.log" "$harness --versions $dir/versions.json && cat $dir/versions.json" || bench_ok=0
    need_online
    grep '^{' "$report/bench/versions.log" | tr -d '\r' >"$report/bench/versions.json"
    if [ "$bench_ok" = 1 ]; then
        for direction in read write; do
            for path in uniffi-kotlin jni-direct jni-bytearray; do
                for chunk in 16384 65536; do
                    case_name=$direction-$path-$chunk
                    say "bench $case_name"
                    if run_device "$report/bench/$case_name.log" "rm -f $dir/case.json && $harness --path $path --direction $direction --size 1048576 --chunk $chunk --warmup $warmup --docs $docs --out $dir/case.json && cat $dir/case.json"; then
                        grep '^{' "$report/bench/$case_name.log" | tr -d '\r' >"$report/bench/$case_name.json"
                        bench_cases="$bench_cases $case_name"
                    else
                        need_online
                        bench_ok=0
                        say "FAIL bench $case_name; log $report/bench/$case_name.log"
                    fi
                done
            done
        done
    else
        say "FAIL bench self-check; log $report/bench/selfcheck.log"
    fi
    load_end=$(loadavg)
    say "bench: load at end $load_end"
    if [ "$bench_ok" = 1 ]; then bench_state=pass; else result=fail; fi
    # The result form of the other ffi-bench targets (merge.mjs; CONTRACT.md section 10).
    if [ "$bench_state" = pass ]; then
        # Each value is shell-quoted: a model or a load text with a quote stays
        # text when the command is pasted (review L-3).
        day=$(date -u +%Y-%m-%d)
        set -- --target android-device --date "$day" --machine "$model" \
            --os "Android $release (API $sdk_level), $kit_abi" \
            --toolchain-file "$report/bench/versions.json" \
            --load-start "$load_start" --load-end "$load_end" \
            --out "$report/bench/android-device.json"
        for c in $bench_cases; do set -- "$@" "$report/bench/$c.json"; done
        merge_cmd="node tools/platform-spikes/ffi-bench/merge.mjs"
        for a in "$@"; do merge_cmd="$merge_cmd $(sq "$a")"; done
        printf '%s\n' "$merge_cmd" >"$report/bench/merge-command.txt"
        if command -v node >/dev/null 2>&1; then
            (cd "$repo" && node tools/platform-spikes/ffi-bench/merge.mjs "$@") >"$report/bench/merge.log" 2>&1 ||
                { bench_state=fail; result=fail; say "FAIL bench merge; log $report/bench/merge.log"; }
        else
            say "node not found: merge the cases later with the command in $report/bench/merge-command.txt"
        fi
    fi
fi

cleanup
write_report
set -- $test_counts
summary="tests $tests_ok/$tests_total binaries ($1 passed, $2 failed, $3 ignored), smoke $smoke_state ($smoke_passed passed, $smoke_failed failed), bench $bench_state"
if [ "$result" = pass ]; then
    say "PASS $summary"
else
    say "FAIL $summary"
fi
say "report: $report"
[ "$result" = pass ]
