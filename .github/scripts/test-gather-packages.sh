#!/usr/bin/env bash
# Tries gather-packages.sh and client-says.sh: `bash test-gather-packages.sh`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export GITHUB_OUTPUT="$work/output" VERSION=2.1.0
failed=0

# expect <good|refused> <what is tried> <command>...
expect() {
    local came=refused
    : > "$GITHUB_OUTPUT"
    if "${@:3}" > "$work/said"; then came=good; fi
    if [ "$came" != "$1" ]; then
        echo "::error::$2: $came and not $1: $(cat "$work/said")"
        failed=1
    fi
}

# What the jobs of a run hand over, and the outputs they have.
made() {
    rm -rf "$work/packages"
    mkdir "$work/packages"
    local one
    for one in windows:windows-x86_64-setup.exe arm64:macos-arm64.dmg x86_64:macos-x86_64.dmg; do
        mkdir "$work/one"
        echo "package ${one#*:}" > "$work/one/Parties-$VERSION-${one#*:}"
        echo "{}" > "$work/one/parties-$VERSION-${one%%:*}.cdx.json"
        bash "$here/handover.sh" sums sums "$work/one/SHA256SUMS-${one%%:*}" "$work/one" > /dev/null
        cp "$work"/one/* "$work/packages/"
        rm "$work/one"/SHA256SUMS-*
        bash "$here/handover.sh" sums sums "$work/sums" "$work/one" > /dev/null
        printf -v "sums_${one%%:*}" '%s' "$(cat "$work/sums")"
        rm -r "$work/one"
    done
}
gather() {
    WINDOWS=$sums_windows ARM64=$sums_arm64 X86_64=$sums_x86_64 DATA=${data-"4 4 4"} \
        bash "$here/gather-packages.sh" "$work/packages"
}

made
expect good "what was made" gather
[ "$(cat "$GITHUB_OUTPUT")" = data=4 ] || { echo "::error::no number of the data"; failed=1; }
[ "$(ls "$work/packages" | wc -l)" -eq 6 ] || { echo "::error::the checksums of the artifacts stay"; failed=1; }
echo x >> "$work/packages/Parties-2.1.0-macos-arm64.dmg"
expect refused "a changed package" gather
made
echo x > "$work/packages/another.exe"
expect refused "one more file" gather
made
rm "$work/packages/Parties-2.1.0-macos-x86_64.dmg"
expect refused "one less" gather
made
VERSION=2.1.1 expect refused "another version" gather
for data in "4 4 5" "4 5 4" "5 4 4" "4 4" "" "x x x" "4 4 4 4"; do expect refused "the data '$data'" gather; done

client() {
    printf '#!/usr/bin/env bash\nif [ "$1" = --version ]; then printf "%s"; else printf "%s"; fi\n' "$1" "$2" > "$work/client"
    chmod +x "$work/client"
    bash "$here/client-says.sh" "$work/client" data
}
expect good "a client" client 'Parties 2.1.0\r\n' '4\r\n'
[ "$(cat "$GITHUB_OUTPUT")" = data=4 ] || { echo "::error::no number of one client"; failed=1; }
expect refused "a client of another version" client 'Parties 0.0.0\n' '4\n'
expect refused "a client without a number" client 'Parties 2.1.0\n' '\n'
expect refused "a client that says more" client 'Parties 2.1.0\n' '4\nx=1\n'
exit $failed
