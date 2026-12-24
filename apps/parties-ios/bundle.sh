#!/bin/sh
# Puts a built program together with its Info.plist, texts, icon and privacy
# manifest into Parties.app. Runs on a Mac with Xcode.
#
#     export IPHONEOS_DEPLOYMENT_TARGET=26.0
#     cargo build -p parties-ios --target aarch64-apple-ios-sim
#     sh apps/parties-ios/bundle.sh simulator \
#         target/aarch64-apple-ios-sim/debug/parties-ios target/ios
#
#     bundle.sh simulator|device PROGRAM FOLDER
#
# FOLDER/Parties.app is made anew. For the simulator it is signed ad hoc, which
# takes no identity; the entitlements are in the program (build.rs). For a
# phone it is not signed: no phone takes it before somebody has signed it with
# a profile of their own. Nothing here knows a team or an account.
#
# lurq 0.85.0 has to be mended before the build, or it does not compile:
# packaging/macos/patch-lurq.sh. A start in the simulator needs one line of wgpu-hal changed before the build:
# packaging/macos/patch-wgpu-hal.sh.
set -eu

fail() {
    echo "bundle.sh: $1" >&2
    exit 1
}

[ $# = 3 ] || fail "usage: bundle.sh simulator|device PROGRAM FOLDER"
case $1 in
simulator) platform=iphonesimulator named=iPhoneSimulator built=IOSSIMULATOR ;;
device) platform=iphoneos named=iPhoneOS built=IOS ;;
*) fail "the first word is simulator or device, not '$1'" ;;
esac
program=$2
folder=$3
[ -f "$program" ] || fail "there is no program at $program"

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
app=$folder/Parties.app
info=$app/Info.plist

# What the program was built for is written in it.
build=$(xcrun vtool -show-build "$program")
echo "$build" | grep -q "platform $built\$" || fail "$program is not built for the $1"
oldest=$(plutil -extract MinimumOSVersion raw "$here/res/Info.plist")
echo "$build" | grep -q "minos $oldest\$" ||
    fail "$program is not built for iOS $oldest: set IPHONEOS_DEPLOYMENT_TARGET=$oldest"

rm -rf "$app"
mkdir -p "$app"
cp "$program" "$app/Parties"
cp "$here/res/PrivacyInfo.xcprivacy" "$app/"
printf 'APPL????' > "$app/PkgInfo"

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml")
# A version of the App Store is numbers alone; what follows a dash is ours.
version=${version%%-*}
[ -n "$version" ] || fail "Cargo.toml names no version"
sed "s/@VERSION@/$version/" "$here/res/Info.plist" > "$info"
plutil -insert CFBundleSupportedPlatforms -array "$info"
plutil -insert CFBundleSupportedPlatforms.0 -string "$named" "$info"

# The text of a message in l10n/<language>/ios-permissions.ftl.
permission() {
    sed -n "s/^$2 = //p" "$1/ios-permissions.ftl"
}

# In English in the Info.plist, which counts where a language lacks one, and in
# every language in the file iOS looks for.
for pair in NSMicrophoneUsageDescription:microphone NSLocalNetworkUsageDescription:local-network; do
    text=$(permission "$root/l10n/en" "${pair#*:}")
    [ -n "$text" ] || fail "there is no English text for ${pair%%:*}"
    plutil -insert "${pair%%:*}" -string "$text" "$info"
    for language in "$root"/l10n/*/; do
        [ -f "$language/ios-permissions.ftl" ] || continue
        text=$(permission "$language" "${pair#*:}")
        [ -n "$text" ] || continue
        texts=$app/$(basename "$language").lproj
        mkdir -p "$texts"
        printf '"%s" = "%s";\n' "${pair%%:*}" \
            "$(printf '%s' "$text" | sed 's/["\\]/\\&/g')" >> "$texts/InfoPlist.strings"
    done
done

# The icon and the colour of the launch screen, and what the Info.plist has to
# say of them.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
xcrun actool "$here/res/Assets.xcassets" --compile "$app" --platform "$platform" \
    --minimum-deployment-target "$oldest" --target-device iphone --app-icon AppIcon \
    --output-partial-info-plist "$work/assets.plist" --output-format human-readable-text \
    --warnings --errors
[ -f "$app/Assets.car" ] || fail "actool made no Assets.car"
/usr/libexec/PlistBuddy -c "Merge $work/assets.plist" "$info" > /dev/null

plutil -convert binary1 "$info"
plutil -lint "$info" "$app/PrivacyInfo.xcprivacy" "$app"/*.lproj/InfoPlist.strings
for key in CFBundleIdentifier CFBundleIcons NSMicrophoneUsageDescription; do
    plutil -extract "$key" json -o /dev/null "$info" 2> /dev/null ||
        plutil -extract "$key" raw "$info" > /dev/null || fail "the Info.plist lacks $key"
done

if [ "$1" = simulator ]; then
    otool -s __TEXT __entitlements "$app/Parties" | grep -q '^0' ||
        fail "the program has no entitlements for the simulator"
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
fi
echo "$app: $version for the $1"
