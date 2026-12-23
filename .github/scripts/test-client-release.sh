#!/usr/bin/env bash
# Tries client-release.sh: `bash test-client-release.sh`.
set -euo pipefail
script="$(dirname "$0")/client-release.sh"
failed=0

# try <good|refused> <feed> <key> [<Windows publisher> [<Mac publisher> [<ref>]]]
try() {
    came=refused
    if PARTIES_UPDATE_FEED=$2 PARTIES_UPDATE_KEY=$3 \
        PARTIES_WINDOWS_PUBLISHER=${4-Parties} PARTIES_MAC_PUBLISHER=${5-AB12CD34EF} \
        GITHUB_REF=${6-refs/heads/main} bash "$script" > /dev/null; then
        came=good
    fi
    if [ "$came" != "$1" ]; then
        echo "::error::feed '$2', key '$3', publishers '${4-}' '${5-}', ref '${6-}': $came and not $1"
        failed=1
    fi
}

feed=https://updates.example.org/parties
key=00112233445566778899aabbccddeeff00112233445566778899AABBCCDDEEFF
try good $feed $key
try refused "" $key
try refused $feed ""
try refused $feed $key ""
try refused $feed $key Parties ""
for bad in "http://updates.example.org/parties" "updates.example.org/parties" "https://" "https:///parties" \
    "https://updates..example.org" "https://-updates.example.org" "https://user@updates.example.org/parties" \
    "$feed?a=b" "$feed#a" "$feed/../other" "$feed/." "$feed//a" "https://updates.example.org:port/a" \
    " $feed" "$feed " "$feed"$'\n' "https://updates.example.org/part ies"; do
    try refused "$bad" $key
done
for good in "https://updates.example.org" "https://updates.example.org/" "https://updates.example.org:8443/a/b.c_d~e-f/"; do
    try good "$good" $key
done
for bad in 00ff "${key}0" "${key%?}" "${key%?}g" "$key " "$key"$'\n'; do
    try refused $feed "$bad"
done
try good $feed $key "Example & Sons, S.R.O."
for bad in " Parties" "Parties " "Parties"$'\n' "CN=Parties, O=Parties"; do
    try refused $feed $key "$bad"
done
for bad in AB12CD34E AB12CD34EFG ab12cd34ef "AB12CD34E\"" "AB12CD34EF "; do
    try refused $feed $key Parties "$bad"
done
# Where Depot takes a release from, and nowhere else.
try good $feed $key Parties AB12CD34EF refs/heads/feature/rust-rewrite
for ref in "" main refs/tags/main refs/heads/ refs/heads/mai refs/heads/other "refs/heads/main,feature/rust-rewrite" \
    refs/heads/rust-rewrite 'refs/heads/*'; do
    try refused $feed $key Parties AB12CD34EF "$ref"
done
exit $failed
