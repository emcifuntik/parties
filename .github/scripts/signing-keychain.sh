#!/bin/bash
# The keychain of one job that signs for macOS.
#
#   signing-keychain.sh create
#       Makes it, with the certificate MACOS_CERTIFICATE_P12 (base64, its
#       password is MACOS_CERTIFICATE_PASSWORD), and writes to the outputs of
#       the step where it is and which identity to sign with.
#   signing-keychain.sh credentials <profile>
#       Puts the credentials for the notarisation into it: MACOS_APPLE_ID,
#       MACOS_APP_PASSWORD and MACOS_TEAM_ID. notarytool asks Apple first
#       whether they are good.
#   signing-keychain.sh delete
#       Deletes it. Also when it was never made.
#
# codesign alone is on the list of programs that may use the key; for any other
# one the system asks a user, and there is none. The key is imported with `-x`,
# as one that is not to be exported, and that is not what protects it: macOS
# 26.7 keeps such a key marked as extractable all the same. Nothing here prints a secret or the name in the
# certificate.
set -euo pipefail
keychain="${RUNNER_TEMP:?}/signing.keychain-db"

case "${1:-}" in
create)
    certificate="$RUNNER_TEMP/signing.p12"
    trap 'rm -f "$certificate"' EXIT
    (umask 077 && printf '%s' "${MACOS_CERTIFICATE_P12:?}" | base64 --decode > "$certificate")
    # Of this job alone, and known to nobody after this step.
    password="$(uuidgen)"
    security create-keychain -p "$password" "$keychain"
    # Six hours: longer than Apple may take to look at an image.
    security set-keychain-settings -lut 21600 "$keychain"
    security unlock-keychain -p "$password" "$keychain"
    security import "$certificate" -k "$keychain" -P "${MACOS_CERTIFICATE_PASSWORD:?}" \
        -f pkcs12 -x -T /usr/bin/codesign
    # Without this the system asks the user whether codesign may use the key.
    security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" > /dev/null
    # codesign looks for the identity in the keychains of this list.
    security list-keychains -d user -s "$keychain" login.keychain-db
    identity="$(security find-identity -v -p codesigning "$keychain" \
        | awk '/"Developer ID Application: / { print $2; exit }')"
    if [ -z "$identity" ]; then
        echo "::error::The certificate has no valid Developer ID Application identity"
        exit 1
    fi
    { echo "keychain=$keychain"; echo "identity=$identity"; } >> "${GITHUB_OUTPUT:?}"
    ;;
credentials)
    xcrun notarytool store-credentials "${2:?}" --keychain "$keychain" \
        --apple-id "${MACOS_APPLE_ID:?}" --team-id "${MACOS_TEAM_ID:?}" --password "${MACOS_APP_PASSWORD:?}"
    ;;
delete)
    if [ -e "$keychain" ]; then security delete-keychain "$keychain"; fi
    ;;
*)
    echo "signing-keychain.sh create|credentials <profile>|delete" >&2
    exit 2
    ;;
esac
