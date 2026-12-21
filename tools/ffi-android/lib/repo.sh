# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# Facts about the repository for the FFI build and run scripts
# (tools/ffi-android, tools/ffi-ios, tools/ffi-mobile), without git (H-187).
# Sourced, not run. On the Mac the repository is on a shared disk with another
# owner, and git refuses it; so these scripts never call git.
#
# rq_commit <repo>
#   Prints the commit id from <repo>/out/commit.txt: one line, 7 to 40
#   characters 0-9 and a-f (the architect writes it before each Mac run).
#   Spaces and a CR at the ends of the line are removed. When the file is
#   missing, empty or malformed, it prints "unknown" and a warning line on
#   stderr. It always returns 0: a run without a commit id goes on.
#
# rq_dir_allowed <repo> <dir>
#   Returns 0 when <dir> (an absolute path, made with `cd ... && pwd`) is
#   outside <repo> or is <repo>/out or below it. The root .gitignore ignores
#   /out/ (tools/ffi-android/lib/test.sh checks that line). Returns 1 for any
#   other path in <repo>; the caller stops with its own message.
#
# RQ_WHO is the name at the start of each message (default: the script).

rq_commit() {
    rq_commit_file=$1/out/commit.txt
    rq_commit_who=${RQ_WHO:-$(basename "$0")}
    rq_commit_why=""
    rq_commit_id=""
    if [ ! -f "$rq_commit_file" ]; then
        rq_commit_why="$rq_commit_file is missing"
    else
        rq_commit_lines=$(grep -c '' "$rq_commit_file" 2>/dev/null) || rq_commit_lines=0
        rq_commit_id=$(sed -n '1{s/[[:space:]]*$//;s/^[[:space:]]*//;p;}' "$rq_commit_file" 2>/dev/null) || rq_commit_id=""
        if [ "$rq_commit_lines" = 0 ] || [ -z "$rq_commit_id" ]; then
            rq_commit_why="$rq_commit_file is empty"
        elif [ "$rq_commit_lines" != 1 ] ||
            ! printf '%s\n' "$rq_commit_id" | grep -Eqx '[0-9a-f]{7,40}'; then
            rq_commit_why="$rq_commit_file is not one line with a commit id (7 to 40 characters 0-9, a-f)"
        fi
    fi
    if [ -n "$rq_commit_why" ]; then
        echo "$rq_commit_who: warning: $rq_commit_why; commit: unknown" >&2
        echo unknown
    else
        echo "$rq_commit_id"
    fi
    return 0
}

rq_dir_allowed() {
    case "$2/" in
        "$1"/out/*) return 0 ;;
        "$1"/*) return 1 ;;
        *) return 0 ;;
    esac
}
