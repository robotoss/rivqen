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

# --- git (lib/git.sh, and its use in build.sh and kit.sh) ---------------------
# A fake git first on PATH: "dubious" fails as git does for a repository of
# another user (exit 128); "notignored" answers "not ignored" (exit 1) and
# gives a commit; "ok" answers "ignored" and gives a commit.
fake=$work/fake
mkdir -p "$fake"
cat >"$fake/git" <<'GIT'
#!/bin/sh
case "${FAKE_GIT:-dubious}" in
    dubious)
        echo "fatal: detected dubious ownership in repository at '$2'" >&2
        echo "To add an exception for this directory, call:" >&2
        echo "" >&2
        echo "	git config --global --add safe.directory $2" >&2
        exit 128
        ;;
esac
case "$3" in
    check-ignore) [ "$FAKE_GIT" = ok ] ;;
    rev-parse) echo abc1234 ;;
    status) ;;
    *) exit 0 ;;
esac
GIT
for tool in cargo rustc java kotlinc unzip llvm-objcopy llvm-objdump; do
    printf '#!/bin/sh\necho "fake %s $*"\n' "$tool" >"$fake/$tool"
done
chmod +x "$fake"/*
mkdir -p "$fake/clang"
: >"$fake/d8.jar"
: >"$fake/android.jar"
: >"$fake/kotlin-stdlib.jar"
# Copies of the scripts in a small tree: their default build directories are
# in that tree, not in this checkout.
tree=$work/tree
mkdir -p "$tree/tools/ffi-android/lib"
cp "$repo/tools/ffi-android/build.sh" "$repo/tools/ffi-android/kit.sh" "$tree/tools/ffi-android/"
cp "$here/toolchain.sh" "$here/git.sh" "$tree/tools/ffi-android/lib/"
in_tree() { # in_tree <git mode> <script> [args]
    mode=$1
    shift
    env PATH="$fake:$PATH" FAKE_GIT="$mode" RQ_ANDROID_CLANG_DIR="$fake/clang" RQ_ANDROID_LLVM_DIR="$fake" \
        RQ_D8_JAR="$fake/d8.jar" RQ_ANDROID_JAR="$fake/android.jar" KOTLIN_STDLIB="$fake/kotlin-stdlib.jar" \
        sh "$tree/tools/ffi-android/$@"
}
hint="git config --global --add safe.directory $tree"
expect build_git_dubious_ownership_stops 1 "$hint" in_tree dubious build.sh
grep -q "^ffi-android: git rev-parse failed (exit 128) in $tree:\$" "$work/err" &&
    grep -q "^    fatal: detected dubious ownership in repository at '$tree'\$" "$work/err" &&
    ! grep -q 'does not ignore' "$work/err" && [ ! -e "$tree/target" ] ||
    { echo "FAIL build_git_dubious_message: $(cat "$work/err")"; failed=$((failed + 1)); }
expect build_dir_not_ignored_fails 1 "the build directory $tree/target/ffi-android is in the repository and git does not ignore it" \
    in_tree notignored build.sh
expect kit_git_dubious_ownership_stops 1 "$hint" in_tree dubious kit.sh
grep -q "^ffi-android-kit: git rev-parse failed (exit 128) in $tree:\$" "$work/err" &&
    ! grep -q 'does not ignore' "$work/err" && [ ! -e "$tree/out" ] ||
    { echo "FAIL kit_git_dubious_message: $(cat "$work/err")"; failed=$((failed + 1)); }
expect kit_dir_not_ignored_fails 1 "$tree/target/ffi-android-kit is in the repository and git does not ignore it" \
    in_tree notignored kit.sh

# rq_git itself: 0 and 1 (no message) are answers; anything else stops.
rq() { # rq <git mode> <git arguments...>: the status of rq_git, or of the stop
    mode=$1
    shift
    env PATH="$fake:$PATH" FAKE_GIT="$mode" RQ_GIT_WHO=t sh -c '. "$1"; shift; rq_git /r "$@"; echo "returned $?"' \
        sh "$here/git.sh" "$@"
}
expect git_helper_answer_yes 0 "" rq ok check-ignore -q /r/x
grep -q '^returned 0$' "$work/out" || { echo "FAIL git_helper_answer_yes_returns"; failed=$((failed + 1)); }
expect git_helper_answer_no 0 "" rq notignored check-ignore -q /r/x
grep -q '^returned 1$' "$work/out" || { echo "FAIL git_helper_answer_no_returns"; failed=$((failed + 1)); }
expect git_helper_error_stops 1 "git config --global --add safe.directory /r" rq dubious rev-parse HEAD
! grep -q '^returned' "$work/out" || { echo "FAIL git_helper_error_does_not_return"; failed=$((failed + 1)); }
printf '#!/bin/sh\necho "fatal: not a git repository" >&2\nexit 128\n' >"$work/notrepo-git"
mkdir -p "$work/notrepo"
mv "$work/notrepo-git" "$work/notrepo/git"
chmod +x "$work/notrepo/git"
expect git_helper_other_error_no_hint 1 "fatal: not a git repository" \
    env PATH="$work/notrepo:$PATH" RQ_GIT_WHO=t sh -c '. "$1"; rq_git /r rev-parse HEAD' sh "$here/git.sh"
! grep -q 'safe.directory' "$work/err" || { echo "FAIL git_helper_other_error_no_hint: hint printed"; failed=$((failed + 1)); }

echo "ffi-android lib tests: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
