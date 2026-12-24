#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Checks the dynamic export list of an Android build of rivqen-ffi (WP-09 S3
# T-01, DL-276). The list must be exactly:
#   - the rq_ functions that the C header declares (type T),
#   - the Java_ functions of abi/jni.rs when the build has the feature jni (type T),
#   - the UniFFI scaffolding: functions uniffi_rivqen_ffi_* and ffi_rivqen_ffi_*
#     (type T) and the metadata UNIFFI_META_RIVQEN_FFI_* and
#     UNIFFI_META_NAMESPACE_RIVQEN_FFI (type R).
# Every header function, every Java_ function (jni builds) and
# ffi_rivqen_ffi_uniffi_contract_version must be present.
#
# Usage: check-exports.sh <dynsym> <header> <jni.rs> <jni: yes|no>
#   <dynsym>  the output of `llvm-nm -D --defined-only <library>`
# Exit code: 0 when the list is correct, 1 otherwise (one line per defect on
# stderr), 2 for wrong arguments.
set -eu

fail() {
    echo "check-exports: $*" >&2
    exit 2
}

[ $# -eq 4 ] || fail "usage: check-exports.sh <dynsym> <header> <jni.rs> <yes|no>"
syms=$1
header=$2
jnirs=$3
jni=$4
for f in "$syms" "$header" "$jnirs"; do
    [ -f "$f" ] || fail "no file: $f"
done
case "$jni" in
    yes | no) ;;
    *) fail "the fourth argument must be yes or no, not '$jni'" ;;
esac

work=$(mktemp -d "${TMPDIR:-/tmp}/rq-exports.XXXXXX")
trap 'rm -rf "$work"' EXIT

# A declaration is one line that starts with a type and ends with ");".
# Comment lines start with "/*" or " *" and are not declarations.
sed -n 's/^[A-Za-z_][A-Za-z0-9_ *]*[ *]\(rq_[A-Za-z0-9_]*\)(.*);[[:space:]]*$/\1/p' "$header" |
    sort -u >"$work/c"
[ -s "$work/c" ] || fail "no rq_ function declaration in $header"
grep -o 'Java_[A-Za-z0-9_]*' "$jnirs" | sort -u >"$work/java"
[ -s "$work/java" ] || fail "no Java_ function in $jnirs"

awk -v jni="$jni" '
    FILENAME == ARGV[1] { c[$1] = 1; next }
    FILENAME == ARGV[2] { j[$1] = 1; next }
    function bad(msg) { print "check-exports: " msg > "/dev/stderr"; errors++ }
    NF >= 2 {
        type = $(NF - 1)
        name = $NF
        sub(/@.*/, "", name)
        if (name in c) {
            if (type != "T") bad("wrong type " type " (want T): " name)
            seen[name] = 1; nc++
        } else if (name in j) {
            if (jni != "yes") bad("Java_ export in a build without jni: " name)
            else if (type != "T") bad("wrong type " type " (want T): " name)
            seen[name] = 1; nj++
        } else if (name ~ /^(uniffi_rivqen_ffi_|ffi_rivqen_ffi_)/) {
            if (type != "T") bad("wrong type " type " (want T): " name)
            seen[name] = 1; nu++
        } else if (name ~ /^UNIFFI_META_(RIVQEN_FFI_|NAMESPACE_RIVQEN_FFI$)/) {
            if (type != "R") bad("wrong type " type " (want R): " name)
            nm++
        } else {
            bad("unexpected export: " type " " name)
        }
    }
    END {
        for (n in c) if (!(n in seen)) bad("missing C ABI function: " n)
        if (jni == "yes") for (n in j) if (!(n in seen)) bad("missing JNI function: " n)
        if (!("ffi_rivqen_ffi_uniffi_contract_version" in seen))
            bad("missing UniFFI scaffolding: ffi_rivqen_ffi_uniffi_contract_version")
        if (errors > 0) exit 1
        printf "exports ok: %d C ABI, %d JNI, %d UniFFI functions, %d UniFFI metadata\n", nc, nj, nu, nm
    }
' "$work/c" "$work/java" "$syms"
