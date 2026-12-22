#!/usr/bin/env bash
# Says which files a job of client-packages.yml made, and whether another job
# has the same ones.
#
#   handover.sh digest <output> <path>...
#       Writes one digest of the files, with their names, to the output
#       <output> of the step.
#   handover.sh check <digest> <path>...
#       Ends well only when the files are the ones of that digest: the same
#       ones with the same names, and no other.
#   handover.sh sums <output> <file> <path>...
#       Writes a line for every file, as `sha256sum -c` reads them, to <file>
#       and to the output <output> of the step.
#
# A path is a file, or a folder and stands for all that is in it.
#
# An artifact belongs to the run, and every job of it can put another one in
# its place under the same name. The outputs of a job are its own, so what is
# handed over is compared with those.
set -euo pipefail
# One order of the names, and the ranges below are the letters of ASCII.
export LC_ALL=C
shopt -s dotglob nullglob

refuse() {
    echo "::error::$1"
    exit 1
}

# The tool of the system, wherever the PATH leads.
if [ -x /usr/bin/sha256sum ]; then
    tool=(/usr/bin/sha256sum -b)
else
    tool=(/usr/bin/shasum -a 256 -b)
fi
sha256() {
    local said
    said="$("${tool[@]}")"
    said=${said%% *}
    [[ $said =~ ^[0-9a-f]{64}$ ]] || return 1
    printf '%s' "$said"
}

# list <path>...: a line with the digest and the name of every file.
list() {
    local path file name sum files=()
    for path in "$@"; do
        if [ -d "$path" ]; then files+=("$path"/*); else files+=("$path"); fi
    done
    [ ${#files[@]} -gt 0 ] || refuse "There is no file" >&2
    for file in "${files[@]}"; do
        name=${file##*/}
        # The lines get into the outputs of a step and onto the page of the run.
        [[ $name =~ ^[A-Za-z0-9._-]+$ ]] || refuse "A file has a name that is not taken" >&2
        if [ -L "$file" ] || ! [ -f "$file" ]; then refuse "$name is not a file" >&2; fi
        sum="$(sha256 < "$file")" || refuse "$name has no digest" >&2
        printf '%s  %s\n' "$sum" "$name"
    done
}

[ $# -ge 3 ] || refuse "handover.sh digest|check|sums, and at least one path"
command=$1 word=$2
shift 2
case $command in
digest)
    lines="$(list "$@")"
    digest="$(sha256 <<< "$lines")"
    echo "$word=$digest" >> "${GITHUB_OUTPUT:?}"
    ;;
check)
    # An output that nobody wrote is an empty text, and no word of approval.
    [[ $word =~ ^[0-9a-f]{64}$ ]] || refuse "The job that made the files gave no digest of them"
    lines="$(list "$@")"
    [ "$(sha256 <<< "$lines")" = "$word" ] || refuse "The files are not the ones that were handed over"
    echo "The files are the ones that were handed over"
    ;;
sums)
    file=$1
    shift
    lines="$(list "$@")"
    printf '%s\n' "$lines" | tee "$file"
    # No line of it is the end mark: every one begins with a digest.
    printf '%s<<END\n%s\nEND\n' "$word" "$lines" >> "${GITHUB_OUTPUT:?}"
    ;;
*)
    refuse "handover.sh digest|check|sums, and not $command"
    ;;
esac
