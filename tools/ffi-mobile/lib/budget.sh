# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# The size budget of the mobile FFI libraries (H-190): sourced by
# tools/ffi-android/build.sh and tools/ffi-ios/run.sh. No git (H-187).
#
# The file is tools/ffi-mobile/size-budget.json (schema
# rivqen-ffi-size-budget/1); RQ_SIZE_BUDGET names another file (a test seam).
# The JSON is read with plutil when it is on PATH (macOS), else with python3.

RQ_BUDGET_NAME="tools/ffi-mobile/size-budget.json, H-190"

# rq_budget_value <file> <keypath>: prints the value at <keypath> (keys joined
# with "."); exit 1 when there is no such value.
rq_budget_value() {
    if command -v plutil >/dev/null 2>&1; then
        plutil -extract "$2" raw -o - "$1" 2>/dev/null
    else
        python3 -I - "$1" "$2" <<'PY'
import json, sys
try:
    v = json.load(open(sys.argv[1]))
    for k in sys.argv[2].split("."):
        v = v[k]
except (OSError, ValueError, KeyError, TypeError):
    sys.exit(1)
if isinstance(v, (dict, list)):
    sys.exit(1)
print(v)
PY
    fi
}

# rq_bytes_ok <value>: exit 0 when <value> is 1 to 12 digits and nothing else.
rq_bytes_ok() {
    case "$1" in
        "" | *[!0-9]*) return 1 ;;
    esac
    [ "${#1}" -le 12 ]
}

# rq_size_check <file> <section: android or ios> <name: ABI or slice> <size>:
# exit 0 when <size> is at most the budget of <name>. Otherwise prints one line
# and exits 1: the size above the budget, no entry for <name>, or a file that
# cannot be read.
rq_size_check() {
    if [ ! -f "$1" ]; then
        echo "$3 has no budget: the file $1 is missing ($RQ_BUDGET_NAME)"
        return 1
    fi
    schema=$(rq_budget_value "$1" schema) || schema=""
    if [ "$schema" != rivqen-ffi-size-budget/1 ]; then
        echo "$3 has no budget: $1 is not a rivqen-ffi-size-budget/1 file ($RQ_BUDGET_NAME)"
        return 1
    fi
    limit=$(rq_budget_value "$1" "$2.builds.$3.budget") || limit=""
    if [ -z "$limit" ]; then
        echo "$3 has no budget entry ($2.builds.$3.budget in $RQ_BUDGET_NAME)"
        return 1
    fi
    # Fail closed: only a plain non-negative integer of at most 12 digits (no
    # sign, point, exponent, space or other text) goes into the test below.
    rq_bytes_ok "$limit" ||
        { echo "$3 has a budget that is not a plain integer of at most 12 digits: '$limit' ($RQ_BUDGET_NAME)"; return 1; }
    rq_bytes_ok "$4" ||
        { echo "$3 has a measured size that is not a plain integer of at most 12 digits: '$4' ($RQ_BUDGET_NAME)"; return 1; }
    if [ "$4" -gt "$limit" ]; then
        echo "$3 $4 bytes is above the budget $limit bytes ($RQ_BUDGET_NAME)"
        return 1
    fi
    return 0
}
