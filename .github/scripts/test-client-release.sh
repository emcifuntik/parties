#!/usr/bin/env bash
# Tries client-release.sh: `bash test-client-release.sh`.
set -euo pipefail
script="$(dirname "$0")/client-release.sh"
output="$(mktemp)"
trap 'rm -f "$output"' EXIT
failed=0

# try <what has to come out> <version> <tag> <feed> <key> [<Windows publisher> [<Mac publisher>]]
try() {
    : > "$output"
    if VERSION=$2 TAG=$3 PARTIES_UPDATE_FEED=$4 PARTIES_UPDATE_KEY=$5 GITHUB_OUTPUT=$output \
        PARTIES_WINDOWS_PUBLISHER=${6-Parties} PARTIES_MAC_PUBLISHER=${7-AB12CD34EF} \
        bash "$script" > /dev/null; then
        came="$(cat "$output")"
    else
        came="refused$(cat "$output")"
    fi
    if [ "$came" != "$1" ]; then
        echo "::error::version '$2', tag '$3', feed '$4', key '$5', publishers '${6-}' '${7-}': $came and not $1"
        failed=1
    fi
}

feed=https://updates.example.org/parties
key=00112233445566778899aabbccddeeff00112233445566778899AABBCCDDEEFF
try updates=true 2.0.1 client-v2.0.1 $feed $key
try updates=true 2.0.1-beta.1 client-v2.0.1-beta.1 $feed $key
try updates=false 2.0.1-beta.1 client-v2.0.1-beta.1 "" ""
try updates=false 2.0.1-beta.1 client-v2.0.1-beta.1 $feed ""
try updates=false 2.0.1-beta.1 client-v2.0.1-beta.1 "" $key
try refused 2.0.1 client-v2.0.1 "" ""
try refused 2.0.1 client-v2.0.1 $feed ""
try refused 2.0.1 client-v2.0.1 "" $key
# A tag of another version, of 1.x, of the server, and none.
try refused 2.0.1 client-v2.0.2 $feed $key
try refused 2.0.1 client-v2.0.1-beta.1 $feed $key
try refused 2.0.1 v2.0.1 $feed $key
try refused 2.0.1 server-v2.0.1 $feed $key
try refused 2.0.1 "" $feed $key
try refused 0.0.0 client-v0.0.0 $feed $key
# Nobody to compare a signature with.
try refused 2.0.1 client-v2.0.1 $feed $key ""
try refused 2.0.1 client-v2.0.1 $feed $key Parties ""
# Variables that are set and are not ones: for a test version as well, and
# when the other one is missing.
for bad in "http://updates.example.org/parties" "updates.example.org/parties" "https://" "https:///parties" \
    "https://updates..example.org" "https://-updates.example.org" "https://user@updates.example.org/parties" \
    "$feed?a=b" "$feed#a" "$feed/../other" "$feed/." "$feed//a" "https://updates.example.org:port/a" \
    " $feed" "$feed " "$feed"$'\n' "https://updates.example.org/part ies"; do
    try refused 2.0.1 client-v2.0.1 "$bad" $key
    try refused 2.0.1-beta.1 client-v2.0.1-beta.1 "$bad" ""
done
for bad in 00ff "${key}0" "${key%?}" "${key%?}g" "$key " "$key"$'\n'; do
    try refused 2.0.1 client-v2.0.1 $feed "$bad"
    try refused 2.0.1-beta.1 client-v2.0.1-beta.1 "" "$bad"
done
for good in "https://updates.example.org" "https://updates.example.org/" "https://updates.example.org:8443/a/b.c_d~e-f/"; do
    try updates=true 2.0.1 client-v2.0.1 "$good" $key
done
try updates=true 2.0.1 client-v2.0.1 $feed $key "Example & Sons, S.R.O."
for bad in " Parties" "Parties " "Parties"$'\n' "CN=Parties, O=Parties"; do
    try refused 2.0.1 client-v2.0.1 $feed $key "$bad"
done
for bad in AB12CD34E AB12CD34EFG ab12cd34ef "AB12CD34E\"" "AB12CD34EF "; do
    try refused 2.0.1 client-v2.0.1 $feed $key Parties "$bad"
done
exit $failed
