#!/usr/bin/env bash
# Tries handover.sh: `bash test-handover.sh`.
set -euo pipefail
script="$(cd "$(dirname "$0")" && pwd)/handover.sh"
folder="$(mktemp -d)"
trap 'rm -rf "$folder"' EXIT
export GITHUB_OUTPUT="$folder/output"
failed=0

# try <good|refused> <what it is about> <arguments of handover.sh>
try() {
    local came=refused
    # What it says would be an error on the page of the run.
    if bash "$script" "${@:3}" > /dev/null 2>&1; then came=good; fi
    if [ "$came" != "$1" ]; then
        echo "::error::$2: $came and not $1"
        failed=1
    fi
}
# The files as they were handed over, in the folder `there`.
hand_over() {
    rm -rf "$folder/there"
    cp -R "$folder/here" "$folder/there"
}

mkdir "$folder/here"
printf 'MZ\r\n\0client' > "$folder/here/parties.exe"
printf 'notices\n' > "$folder/here/notices.txt"
try good "the digest" digest made "$folder/here"
digest="$(sed -n 's/^made=//p' "$GITHUB_OUTPUT")"
hand_over
try good "the same files" check "$digest" "$folder/there"

try refused "no digest" check "" "$folder/there"
try refused "a digest of nothing" check \
    e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 "$folder/there"
try refused "a digest that was cut off" check "${digest%?}" "$folder/there"
try refused "the pattern of a digest" check '*' "$folder/there"

printf 'MZ\r\n\0CLIENT' > "$folder/there/parties.exe"
try refused "a changed file" check "$digest" "$folder/there"
hand_over
touch "$folder/there/.more"
try refused "one more file" check "$digest" "$folder/there"
hand_over
rm "$folder/there/notices.txt"
try refused "one file less" check "$digest" "$folder/there"
hand_over
mv "$folder/there/notices.txt" "$folder/there/licence.txt"
try refused "another name" check "$digest" "$folder/there"
hand_over
mkdir "$folder/there/more"
try refused "a folder in it" check "$digest" "$folder/there"
rm -r "$folder/there"
mkdir "$folder/there"
try refused "an empty folder" check "$digest" "$folder/there"
try refused "an empty folder" digest made "$folder/there"
try refused "nothing there" check "$digest" "$folder/nowhere"
touch "$folder/there/a b"
try refused "a name that is not taken" digest made "$folder/there"

# One file alone, and the lines for the page.
try good "one file" digest one "$folder/here/parties.exe"
one="$(sed -n 's/^one=//p' "$GITHUB_OUTPUT")"
try good "one file" check "$one" "$folder/here/parties.exe"
try refused "another file" check "$one" "$folder/here/notices.txt"
try good "the sums" sums sums "$folder/SHA256SUMS" "$folder/here"
lines="$(sed -n '/^sums<<END$/,/^END$/p' "$GITHUB_OUTPUT" | sed '1d;$d')"
if [ "$lines" != "$(cat "$folder/SHA256SUMS")" ] || [ "$(grep -c '' <<< "$lines")" != 2 ]; then
    echo "::error::The output and the file differ"
    failed=1
fi
check=(sha256sum)
if ! command -v sha256sum > /dev/null; then check=(shasum -a 256); fi
if ! (cd "$folder/here" && "${check[@]}" -c "$folder/SHA256SUMS" > /dev/null); then
    echo "::error::The lines are not ones of sha256sum"
    failed=1
fi
exit $failed
