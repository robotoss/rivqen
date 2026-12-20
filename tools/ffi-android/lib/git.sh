# SPDX-License-Identifier: Apache-2.0
# SPDX-FileCopyrightText: The Rivqen Authors
#
# One way to call git for the FFI build and run scripts (tools/ffi-android,
# tools/ffi-ios, tools/ffi-mobile). Sourced, not run.
#
# rq_git <repo> <git arguments...>
#   Runs `git -C <repo> <arguments>`. The output of git goes to stdout.
#   Returns 0 when git exits 0, and 1 when git exits 1 with no message (the
#   answer "no" of `git check-ignore -q`). Any other result is an error: it
#   prints the message of git and stops the script with exit status 1. When git
#   refuses the repository because another user owns it ("dubious ownership"),
#   it also prints the command that allows it. It never runs that command.
#
# A call in a command substitution stops only the subshell: write
#   value=$(rq_git "$repo" rev-parse --short HEAD) || exit 1
#
# RQ_GIT_WHO is the name at the start of each message (default: the script).

rq_git() {
    rq_git_repo=$1
    shift
    rq_git_who=${RQ_GIT_WHO:-$(basename "$0")}
    if ! command -v git >/dev/null 2>&1; then
        echo "$rq_git_who: missing tool: git" >&2
        exit 1
    fi
    rq_git_err=$(mktemp "${TMPDIR:-/tmp}/rq-git.XXXXXX") || {
        echo "$rq_git_who: cannot make a temporary file for git" >&2
        exit 1
    }
    # In an `if`, a failed git does not stop a caller that uses `set -e`.
    if git -C "$rq_git_repo" "$@" 2>"$rq_git_err"; then
        rq_git_code=0
    else
        rq_git_code=$?
    fi
    if [ "$rq_git_code" = 0 ] || { [ "$rq_git_code" = 1 ] && [ ! -s "$rq_git_err" ]; }; then
        rm -f "$rq_git_err"
        return "$rq_git_code"
    fi
    {
        echo "$rq_git_who: git $1 failed (exit $rq_git_code) in $rq_git_repo:"
        sed 's/^/    /' "$rq_git_err"
        if grep -q 'dubious ownership\|safe\.directory' "$rq_git_err"; then
            echo "$rq_git_who: another user owns the repository. If you trust it, run this command, then run the script again:"
            echo "    git config --global --add safe.directory $rq_git_repo"
        fi
    } >&2
    rm -f "$rq_git_err"
    exit 1
}
