#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Tests of check-exports.sh and check-elf.sh on fixture lists (WP-09 S3 T-01).
# Needs only a POSIX shell, awk, sed and grep: no compiler, no library.
#
# Usage: sh tools/ffi-android/lib/test.sh
# Exit code: 0 when every case passes, 1 otherwise.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
fx="$here/fixtures"
work=$(mktemp -d "${TMPDIR:-/tmp}/rq-ffi-android-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0
passed=0

# expect <name> <exit code> <stderr text or ""> <command ...>
expect() {
    name=$1 want=$2 text=$3
    shift 3
    if "$@" >"$work/out" 2>"$work/err"; then got=0; else got=$?; fi
    if [ "$got" != "$want" ]; then
        echo "FAIL $name: exit $got, want $want"
        sed 's/^/     /' "$work/err"
        failed=$((failed + 1))
    elif [ -n "$text" ] && ! grep -qF -- "$text" "$work/err"; then
        echo "FAIL $name: stderr has no '$text'"
        sed 's/^/     /' "$work/err"
        failed=$((failed + 1))
    else
        echo "PASS $name"
        passed=$((passed + 1))
    fi
}

exports() { sh "$here/check-exports.sh" "$1" "$fx/header.h" "$fx/jni.rs" "$2"; }
elf() { sh "$here/check-elf.sh" "$1"; }

# --- exports ---------------------------------------------------------------
expect exports_fixture_list_passes 0 "" exports "$fx/exports-good.txt" yes
grep -q '^exports ok: 2 C ABI, 2 JNI, 5 UniFFI functions, 2 UniFFI metadata$' "$work/out" ||
    { echo "FAIL exports_summary_counts: $(cat "$work/out")"; failed=$((failed + 1)); }

cp "$fx/exports-good.txt" "$work/extra"
echo "00000000000f0000 T sqlite3_open" >>"$work/extra"
expect exports_other_function_fails 1 "unexpected export: T sqlite3_open" exports "$work/extra" yes

cp "$fx/exports-good.txt" "$work/data"
echo "00000000000f0000 D rust_eh_personality_data" >>"$work/data"
expect exports_other_data_fails 1 "unexpected export: D rust_eh_personality_data" exports "$work/data" yes

grep -v ' rq_fixture_close$' "$fx/exports-good.txt" >"$work/no-close"
expect exports_missing_c_function_fails 1 "missing C ABI function: rq_fixture_close" exports "$work/no-close" yes

grep -v ' Java_dev_rivqen_Fixture_read$' "$fx/exports-good.txt" >"$work/no-read"
expect exports_missing_jni_function_fails 1 "missing JNI function: Java_dev_rivqen_Fixture_read" exports "$work/no-read" yes

expect exports_jni_in_build_without_jni_fails 1 "Java_ export in a build without jni" exports "$fx/exports-good.txt" no
grep -v ' Java_' "$fx/exports-good.txt" >"$work/no-jni"
expect exports_build_without_jni_passes 0 "" exports "$work/no-jni" no

cp "$fx/exports-good.txt" "$work/stray-java"
echo "00000000000f0000 T Java_dev_rivqen_Other_run" >>"$work/stray-java"
expect exports_unknown_jni_function_fails 1 "unexpected export: T Java_dev_rivqen_Other_run" exports "$work/stray-java" yes

grep -v ' ffi_rivqen_ffi_uniffi_contract_version$' "$fx/exports-good.txt" >"$work/no-contract"
expect exports_missing_uniffi_contract_fails 1 "missing UniFFI scaffolding" exports "$work/no-contract" yes

sed 's/ T rq_fixture_read$/ D rq_fixture_read/' "$fx/exports-good.txt" >"$work/c-data"
expect exports_c_function_as_data_fails 1 "wrong type D (want T): rq_fixture_read" exports "$work/c-data" yes

sed 's/ R UNIFFI_META_NAMESPACE_RIVQEN_FFI$/ T UNIFFI_META_NAMESPACE_RIVQEN_FFI/' "$fx/exports-good.txt" >"$work/meta-text"
expect exports_metadata_as_function_fails 1 "wrong type T (want R)" exports "$work/meta-text" yes

sed 's/ T uniffi_rivqen_ffi_fn_func_ffi_abi_version$/ T uniffi_other_crate_fn_func_x/' "$fx/exports-good.txt" >"$work/other-crate"
expect exports_uniffi_of_other_crate_fails 1 "unexpected export: T uniffi_other_crate_fn_func_x" exports "$work/other-crate" yes

sed 's/ T rq_fixture_read$/ T rq_fixture_read@@RQ_1/' "$fx/exports-good.txt" >"$work/versioned"
expect exports_symbol_version_is_ignored 0 "" exports "$work/versioned" yes

expect exports_header_without_declaration_is_usage_error 2 "no rq_ function declaration" \
    sh "$here/check-exports.sh" "$fx/exports-good.txt" "$fx/jni.rs" "$fx/jni.rs" yes
expect exports_bad_jni_argument_is_usage_error 2 "must be yes or no" exports "$fx/exports-good.txt" maybe

# The real header and jni.rs: a list made from their names passes, so the
# parsers read the sources of the crate (not only the fixtures).
real_h="$repo/crates/rivqen-ffi/include/rivqen_stream.h"
real_j="$repo/crates/rivqen-ffi/src/abi/jni.rs"
{
    sed -n 's/^[A-Za-z_].*[ *]\(rq_[A-Za-z0-9_]*\)(.*);$/0000000000001000 T \1/p' "$real_h"
    grep -o 'Java_[A-Za-z0-9_]*' "$real_j" | sort -u | sed 's/^/0000000000002000 T /'
    echo "0000000000003000 T ffi_rivqen_ffi_uniffi_contract_version"
} >"$work/real"
expect exports_real_sources_pass 0 "" sh "$here/check-exports.sh" "$work/real" "$real_h" "$real_j" yes
grep -q '^exports ok: 4 C ABI, 6 JNI, 1 UniFFI functions, 0 UniFFI metadata$' "$work/out" ||
    { echo "FAIL exports_real_sources_counts: $(cat "$work/out")"; failed=$((failed + 1)); }

# --- elf -------------------------------------------------------------------
expect elf_fixture_passes 0 "" elf "$fx/objdump-good.txt"
grep -q '^elf ok: 3 LOAD segments aligned to 16 KiB or more; NEEDED libdl.so libm.so libc.so$' "$work/out" ||
    { echo "FAIL elf_summary: $(cat "$work/out")"; failed=$((failed + 1)); }

awk '$1 == "LOAD" && !done { sub(/align 2\*\*14/, "align 2**12"); done = 1 } { print }' \
    "$fx/objdump-good.txt" >"$work/4k"
expect elf_4k_load_fails 1 "LOAD segment 1 is aligned to 2**12" elf "$work/4k"

sed 's/align 2\*\*14/align 2**16/' "$fx/objdump-good.txt" >"$work/64k"
expect elf_64k_load_passes 0 "" elf "$work/64k"

sed 's/NEEDED       libm.so/NEEDED       libc++_shared.so/' "$fx/objdump-good.txt" >"$work/cxx"
expect elf_other_needed_fails 1 "NEEDED library not allowed: libc++_shared.so" elf "$work/cxx"

sed 's/NEEDED       libm.so/NEEDED       liblog.so/' "$fx/objdump-good.txt" >"$work/log"
expect elf_liblog_passes 0 "" elf "$work/log"

grep -v '^ *LOAD ' "$fx/objdump-good.txt" >"$work/noload"
expect elf_no_load_fails 1 "no LOAD segment" elf "$work/noload"

sed '/^ *LOAD /s/ align 2\*\*14//' "$fx/objdump-good.txt" >"$work/noalign"
expect elf_load_without_align_fails 1 "has no align field" elf "$work/noalign"

expect elf_missing_file_is_usage_error 2 "no file" elf "$work/does-not-exist"

# --- no git (H-187): lib/repo.sh, and its use in build.sh and kit.sh --------
# A fake git first on PATH: a call writes a mark and fails. No script may call
# git (on the Mac git refuses the repository of the shared disk).
fake=$work/fake
mkdir -p "$fake"
cat >"$fake/git" <<GIT
#!/bin/sh
echo "git \$*" >>"$work/git-called"
echo "fake git: called with \$*" >&2
exit 99
GIT
for tool in cargo rustc java kotlinc unzip gzip llvm-objcopy llvm-objdump llvm-nm llvm-ar; do
    printf '#!/bin/sh\necho "fake %s $*"\n' "$tool" >"$fake/$tool"
done
chmod +x "$fake"/*
mkdir -p "$fake/clang"
: >"$fake/d8.jar"
: >"$fake/android.jar"
: >"$fake/kotlin-stdlib.jar"
no_git() { # no_git <case name>: fails the case when a script called git
    if [ -e "$work/git-called" ]; then
        echo "FAIL $1: git was called: $(cat "$work/git-called")"
        failed=$((failed + 1))
        rm -f "$work/git-called"
    fi
}
# Copies of the scripts in a small tree: their default directories are in
# that tree, not in this checkout.
tree=$work/tree
mkdir -p "$tree/tools/ffi-android/lib"
cp "$repo/tools/ffi-android/build.sh" "$repo/tools/ffi-android/kit.sh" "$tree/tools/ffi-android/"
cp "$here/toolchain.sh" "$here/repo.sh" "$here/check-exports.sh" "$here/check-elf.sh" "$tree/tools/ffi-android/lib/"
mkdir -p "$tree/tools/ffi-mobile/lib"
cp "$repo/tools/ffi-mobile/lib/budget.sh" "$tree/tools/ffi-mobile/lib/"
t=$tree/tools/ffi-android
in_tree() { # in_tree [NAME=value]... sh <script> [args]: with the fake tools (RQ_JNA_AAR stops kit.sh before a download)
    env PATH="$fake:$PATH" RQ_ANDROID_CLANG_DIR="$fake/clang" RQ_ANDROID_LLVM_DIR="$fake" \
        RQ_D8_JAR="$fake/d8.jar" RQ_ANDROID_JAR="$fake/android.jar" KOTLIN_STDLIB="$fake/kotlin-stdlib.jar" \
        RQ_JNA_AAR="$work/no-such.aar" "$@"
}
runs() { # runs <args of in_tree>: the output in out/err; the exit code is not checked
    in_tree "$@" >"$work/out" 2>"$work/err" || true
}
has() { # has <case> <fixed text>: the case fails when err has no such line part
    if grep -qF -- "$2" "$work/err"; then
        echo "PASS $1"
        passed=$((passed + 1))
    else
        echo "FAIL $1: stderr has no '$2'"
        sed 's/^/     /' "$work/err"
        failed=$((failed + 1))
    fi
}
hasnt() { # hasnt <case> <fixed text>
    if grep -qF -- "$2" "$work/err"; then
        echo "FAIL $1: stderr has '$2'"
        sed 's/^/     /' "$work/err"
        failed=$((failed + 1))
    else
        echo "PASS $1"
        passed=$((passed + 1))
    fi
}
for script in build.sh kit.sh; do
    rm -rf "$tree/out" "$tree/target"
    runs sh "$t/$script"
    has "${script%.sh}_commit_file_missing_warns" "warning: $tree/out/commit.txt is missing; commit: unknown"
    hasnt "${script%.sh}_default_dir_allowed" "not below $tree/out"
    no_git "${script%.sh}_commit_file_missing_no_git"
    mkdir -p "$tree/out"
    echo 0123abcd >"$tree/out/commit.txt"
    runs sh "$t/$script"
    hasnt "${script%.sh}_commit_file_present_no_warning" "commit: unknown"
    no_git "${script%.sh}_commit_file_present_no_git"
    echo 'not-a-commit' >"$tree/out/commit.txt"
    runs sh "$t/$script"
    has "${script%.sh}_commit_file_malformed_warns" "is not one line with a commit id"
    no_git "${script%.sh}_commit_file_malformed_no_git"
done
expect build_dir_in_repo_outside_out_stops 1 \
    "the build directory $tree/target/x is in the repository but not below $tree/out" \
    in_tree RQ_ANDROID_BUILD_DIR="$tree/target/x" sh "$t/build.sh"
no_git build_dir_in_repo_outside_out_no_git
expect build_dir_outside_repo_allowed_no_message 1 "" in_tree RQ_ANDROID_BUILD_DIR="$work/elsewhere" sh "$t/build.sh"
! grep -q 'not below' "$work/err" || { echo "FAIL build_dir_outside_repo_allowed: refused"; failed=$((failed + 1)); }
expect kit_out_in_repo_outside_out_stops 1 "$tree/docs/kit is in the repository but not below $tree/out" \
    in_tree sh "$t/kit.sh" --out "$tree/docs/kit"
[ ! -e "$tree/docs" ] || { echo "FAIL kit_out_refused_is_not_made"; failed=$((failed + 1)); }
expect kit_build_dir_in_repo_outside_out_stops 1 "$tree/target/kit is in the repository but not below $tree/out" \
    in_tree RQ_KIT_BUILD_DIR="$tree/target/kit" sh "$t/kit.sh"
expect kit_out_is_repository_stops 1 "$tree is in the repository but not below $tree/out" \
    in_tree sh "$t/kit.sh" --out "$tree"
no_git kit_dirs_no_git

# rq_commit and rq_dir_allowed themselves.
commit_of() { # commit_of <file content, printf format>: rq_commit of a repository with that out/commit.txt
    rm -rf "$work/r"
    mkdir -p "$work/r/out"
    printf "$1" >"$work/r/out/commit.txt"
    RQ_WHO=t sh -c '. "$1"; rq_commit "$2"' sh "$here/repo.sh" "$work/r"
}
commit_is() { # commit_is <case> <file content> <want id> <want warning: yes or no>
    if got=$(commit_of "$2" 2>"$work/err") && [ "$got" = "$3" ] &&
        { [ "$4" = yes ] && grep -q '^t: warning: .*; commit: unknown$' "$work/err" ||
            { [ "$4" = no ] && [ ! -s "$work/err" ]; }; }; then
        echo "PASS $1"
        passed=$((passed + 1))
    else
        echo "FAIL $1: got '$got', stderr: $(cat "$work/err")"
        failed=$((failed + 1))
    fi
}
commit_is commit_short_id 'abc1234\n' abc1234 no
commit_is commit_full_id '0123456789abcdef0123456789abcdef01234567\n' 0123456789abcdef0123456789abcdef01234567 no
commit_is commit_without_newline 'abc1234' abc1234 no
commit_is commit_spaces_and_cr_removed '  abc1234 \r\n' abc1234 no
commit_is commit_empty_file '' unknown yes
commit_is commit_blank_line '  \n' unknown yes
commit_is commit_too_short 'abc123\n' unknown yes
commit_is commit_too_long '0123456789abcdef0123456789abcdef012345678\n' unknown yes
commit_is commit_upper_case 'ABC1234\n' unknown yes
commit_is commit_dirty_suffix 'abc1234-dirty\n' unknown yes
commit_is commit_two_lines 'abc1234\ndef5678\n' unknown yes
rm -rf "$work/r"
mkdir -p "$work/r"
expect commit_missing_file_warns 0 "t: warning: $work/r/out/commit.txt is missing; commit: unknown" \
    env RQ_WHO=t sh -c '. "$1"; rq_commit "$2"' sh "$here/repo.sh" "$work/r"
[ "$(cat "$work/out")" = unknown ] || { echo "FAIL commit_missing_file_is_unknown"; failed=$((failed + 1)); }

allowed() { sh -c '. "$1"; rq_dir_allowed "$2" "$3"' sh "$here/repo.sh" "$@"; }
expect dir_outside_repository_allowed 0 "" allowed /r /elsewhere/build
expect dir_out_allowed 0 "" allowed /r /r/out
expect dir_below_out_allowed 0 "" allowed /r /r/out/ffi-ios-build
expect dir_repository_refused 1 "" allowed /r /r
expect dir_target_refused 1 "" allowed /r /r/target/ffi-android
expect dir_outside_named_like_out_refused 1 "" allowed /r /r/outside
expect dir_sibling_with_repository_prefix_allowed 0 "" allowed /r /r2/out
expect gitignore_ignores_out 0 "" grep -qx '/out/' "$repo/.gitignore"

# --- build.sh: the size budget (H-190) -------------------------------------
# A fake build toolchain (first on PATH): cargo writes a library of
# FAKE_SO_<arch> + 100 bytes, llvm-objcopy removes 100 bytes (the stripped
# size is FAKE_SO_<arch>),
# llvm-nm and llvm-objdump print the fixture lists; the header and jni.rs of
# the tree are the fixtures.
fb=$work/fake-build
mkdir -p "$fb/clang" "$fb/sysroot/lib/rustlib/aarch64-linux-android" "$fb/sysroot/lib/rustlib/x86_64-linux-android"
cat >"$fb/cargo" <<'EOF'
#!/bin/sh
target=""
while [ $# -gt 0 ]; do
    [ "$1" != --target ] || target=$2
    shift
done
mkdir -p "$CARGO_TARGET_DIR/$target/release"
case "$target" in
    aarch64-*) n=$FAKE_SO_aarch64 ;;
    *) n=$FAKE_SO_x86_64 ;;
esac
head -c "$((n + 100))" /dev/zero >"$CARGO_TARGET_DIR/$target/release/librivqen_ffi.so"
EOF
cat >"$fb/rustc" <<EOF
#!/bin/sh
case "\$*" in
    "--print sysroot") echo "$fb/sysroot" ;;
    *) echo "rustc 1.99.1 (fake)" ;;
esac
EOF
printf '#!/bin/sh\n[ "$1" != --strip-all ] || head -c "$(($(wc -c <"$2") - 100))" "$2" >"$3"\n' >"$fb/llvm-objcopy"
printf '#!/bin/sh\n[ "$1" = --version ] || cat "%s"\n' "$fx/exports-good.txt" >"$fb/llvm-nm"
printf '#!/bin/sh\n[ "$1" = --version ] || cat "%s"\n' "$fx/objdump-good.txt" >"$fb/llvm-objdump"
printf '#!/bin/sh\necho fake llvm-ar\n' >"$fb/llvm-ar"
for triple in aarch64-linux-android x86_64-linux-android; do
    printf '#!/bin/sh\necho "Android clang 21 (fake)"\n' >"$fb/clang/${triple}26-clang"
done
chmod +x "$fb"/* "$fb"/clang/*
mkdir -p "$tree/crates/rivqen-ffi/include" "$tree/crates/rivqen-ffi/src/abi"
cp "$fx/header.h" "$tree/crates/rivqen-ffi/include/rivqen_stream.h"
cp "$fx/jni.rs" "$tree/crates/rivqen-ffi/src/abi/jni.rs"
# budget_file <arm64-v8a budget or -> <x86_64 budget or ->: $work/budget.json
budget_file() {
    python3 - "$work/budget.json" "$1" "$2" <<'EOF'
import json, sys
b = {abi: {"budget": int(v), "base": 1, "date": "2026-12-23", "source": "test"}
     for abi, v in (("arm64-v8a", sys.argv[2]), ("x86_64", sys.argv[3])) if v != "-"}
json.dump({"schema": "rivqen-ffi-size-budget/1", "android": {"builds": b}}, open(sys.argv[1], "w"))
EOF
}
built() { # built [NAME=value]...: build.sh of the tree with the fake build toolchain; stripped arm64 3000, x86_64 5000 bytes
    env PATH="$fb:$fake:$PATH" RQ_ANDROID_CLANG_DIR="$fb/clang" RQ_ANDROID_LLVM_DIR="$fb" \
        RQ_ANDROID_BUILD_DIR="$work/budget-build" RQ_SIZE_BUDGET="$work/budget.json" \
        FAKE_SO_aarch64=3000 FAKE_SO_x86_64=5000 "$@" sh "$t/build.sh"
}
sizes_kept() { # sizes_kept <case>: sizes.json is valid JSON with four builds
    if python3 -c 'import json, sys; assert len(json.load(open(sys.argv[1]))["builds"]) == 4' "$work/budget-build/sizes.json"; then
        echo "PASS $1"
        passed=$((passed + 1))
    else
        echo "FAIL $1"
        failed=$((failed + 1))
    fi
}
budget_file 3001 5001
expect build_budget_under_passes 0 "" built
grep -q '^ffi-android: all checks pass; every stripped size is within the budget ' "$work/out" ||
    { echo "FAIL build_budget_under_pass_line: $(tail -n 1 "$work/out")"; failed=$((failed + 1)); }
budget_file 3000 5000
expect build_budget_equal_passes 0 "" built
budget_file 3000 4999
expect build_budget_above_fails 1 \
    "ffi-android: build legacy: x86_64 5000 bytes is above the budget 4999 bytes (tools/ffi-mobile/size-budget.json, H-190)" built
has build_budget_above_names_each_build \
    "ffi-android: build default: x86_64 5000 bytes is above the budget 4999 bytes (tools/ffi-mobile/size-budget.json, H-190)"
hasnt build_budget_above_only_the_abi_above "arm64-v8a 3000 bytes"
sizes_kept build_budget_above_keeps_sizes
budget_file 3000 -
expect build_budget_missing_entry_fails 1 \
    "ffi-android: build legacy: x86_64 has no budget entry (android.builds.x86_64.budget in tools/ffi-mobile/size-budget.json, H-190)" built
budget_file 3000 4999
expect build_budget_only_listed_abis 0 "" built RQ_ANDROID_ABIS=arm64-v8a
no_git build_budget_no_git

# The budget file of the repository: H-190 numbers, each above its base and at
# most the base + 10 % rounded up to 1000 bytes.
expect budget_file_of_the_repository 0 "" python3 - "$repo/tools/ffi-mobile/size-budget.json" <<'EOF'
import json, math, sys
d = json.load(open(sys.argv[1]))
assert d["schema"] == "rivqen-ffi-size-budget/1", d["schema"]
want = {"android": {"arm64-v8a": (4094000, 3721048), "x86_64": (4341000, 3946144)},
        "ios": {"ios-arm64": (4541000, 4127920), "ios-arm64-simulator": (4593000, 4175376)}}
for section, builds in want.items():
    got = d[section]["builds"]
    assert set(got) == set(builds), (section, sorted(got))
    for name, (budget, base) in builds.items():
        e = got[name]
        assert (e["budget"], e["base"]) == (budget, base), (name, e)
        assert e["base"] < budget <= math.ceil(e["base"] * 1.1 / 1000) * 1000, (name, e)
        day = "2026-12-18" if section == "android" else "2026-12-23"
        assert e["date"] == day and e["source"], (name, e)
EOF

# rq_size_check itself (review I-7): a budget or a size that is not a plain
# non-negative integer of at most 12 digits fails closed with one line.
raw_budget() { # raw_budget <JSON text of the arm64-v8a budget>: $work/raw.json
    printf '{"schema": "rivqen-ffi-size-budget/1", "android": {"builds": {"arm64-v8a": {"budget": %s}}}}\n' "$1" >"$work/raw.json"
}
check_size() { # check_size <size>: rq_size_check of $work/raw.json
    sh -c '. "$1"; rq_size_check "$2" android arm64-v8a "$3"' sh "$repo/tools/ffi-mobile/lib/budget.sh" "$work/raw.json" "$1"
}
# The value text in a line depends on the reader (plutil prints 4000.500000 and
# true, python3 4000.5 and True): <want> is a pattern.
size_case() { # size_case <case> <JSON budget> <size> <want exit> <want pattern or "">
    raw_budget "$2"
    if out=$(check_size "$3"); then got=0; else got=$?; fi
    # shellcheck disable=SC2254 # $5 is a pattern
    if [ "$got" = "$4" ] && case "$out" in $5) true ;; *) false ;; esac; then
        echo "PASS $1"
        passed=$((passed + 1))
    else
        echo "FAIL $1: exit $got, output '$out'"
        failed=$((failed + 1))
    fi
}
not_plain="has a budget that is not a plain integer of at most 12 digits"
size_case budget_12_digits_passes 999999999999 5 0 ""
size_case budget_13_digits_fails_closed_also_for_size_0 1000000000000 0 1 "arm64-v8a $not_plain: *"
size_case budget_13_digits_fails 1000000000000 5 1 "arm64-v8a $not_plain: '1000000000000' (tools/ffi-mobile/size-budget.json, H-190)"
size_case budget_negative_fails -1 5 1 "arm64-v8a $not_plain: '-1' (tools/ffi-mobile/size-budget.json, H-190)"
size_case budget_fraction_fails 4000.5 5 1 "arm64-v8a $not_plain: '4000.5*' (tools/ffi-mobile/size-budget.json, H-190)"
size_case budget_exponent_fails 4e6 5 1 "arm64-v8a $not_plain: '4000000.0*' (tools/ffi-mobile/size-budget.json, H-190)"
size_case budget_boolean_fails true 5 1 "arm64-v8a $not_plain: '[Tt]rue' (tools/ffi-mobile/size-budget.json, H-190)"
size_case budget_zero_passes_size_zero 0 0 0 ""
size_case size_13_digits_fails 4000 1234567890123 1 \
    "arm64-v8a has a measured size that is not a plain integer of at most 12 digits: '1234567890123' (tools/ffi-mobile/size-budget.json, H-190)"
size_case size_with_a_sign_fails 4000 +5 1 \
    "arm64-v8a has a measured size that is not a plain integer of at most 12 digits: '+5' (tools/ffi-mobile/size-budget.json, H-190)"

echo "ffi-android lib tests: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
