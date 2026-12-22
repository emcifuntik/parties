#!/bin/bash
# Whether a Mac that never saw it opens the disk image, and the client in it:
# check-mac-image.sh <image> <team>. The image and the bundle have to be
# signed by the developer team <team> and notarised, and the image has to have
# the ticket of Apple in it. Where the system assesses what is opened, it also
# has to accept both; a machine of a build service may have that switched off,
# and then this says that the system was not asked.
#
# The name in the certificate is not printed: of what a program says here
# only the verdict is told.
set -euo pipefail
image="${1:?}"
team="${2:?}"
volume="$(mktemp -d)"

leave() {
    hdiutil detach -quiet -force "$volume" 2> /dev/null || true
    rmdir "$volume"
}
trap leave EXIT

refuse() {
    echo "::error::${image##*/}: $1"
    exit 1
}

# accepts <what> <path> <arguments of spctl>
accepts() {
    local said
    said="$(spctl --assess --verbose=2 "${@:3}" "$2" 2>&1)" || refuse "the system does not open $1"
    grep -q '^source=Notarized Developer ID$' <<< "$said" || refuse "$1 is not opened because it is notarised"
}

# signed <what> <path> <arguments of codesign>
signed() {
    local found
    codesign --verify --strict "${@:3}" "$2" 2> /dev/null || refuse "the signature of $1 is not valid"
    found="$(codesign --display --verbose=2 "$2" 2>&1)"
    grep -qxF "TeamIdentifier=$team" <<< "$found" || refuse "$1 is not signed by the expected team"
    grep -q '^Timestamp=' <<< "$found" || refuse "the signature of $1 has no time stamp"
    codesign --verify --check-notarization -R=notarized "$2" 2> /dev/null || refuse "$1 is not notarised"
}

assesses=false
if spctl --status 2>&1 | grep -qx 'assessments enabled'; then assesses=true; fi

signed "the image" "$image"
xcrun stapler validate -q "$image" || refuse "there is no ticket of Apple in the image"
if $assesses; then accepts "the image" "$image" --type open --context context:primary-signature; fi
hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$volume" "$image"
signed "the client" "$volume/Parties.app" --deep
if $assesses; then
    accepts "the client" "$volume/Parties.app" --type execute
    echo "${image##*/}: signed by the expected team, notarised, accepted by the system"
else
    echo "${image##*/}: signed by the expected team, notarised"
    echo "::warning::The system was not asked whether it opens ${image##*/}: assessments are off on this machine"
fi
