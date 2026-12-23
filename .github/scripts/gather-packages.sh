#!/usr/bin/env bash
# Whether the packages in a folder are the ones the jobs of this run made, and
# whether they are one release: gather-packages.sh <folder>.
#
# WINDOWS, ARM64 and X86_64 are the lines with the checksums, the outputs of
# those jobs; DATA is the numbers their clients gave, one for each. The number
# they agree on goes to the output `data`.
set -euo pipefail
export LC_ALL=C
folder=${1:?}

refuse() {
    echo "::error::$1"
    exit 1
}

# Each artifact has these too. Whoever could replace a package in the run
# could replace them with it, so they count for nothing here.
rm -f "$folder"/SHA256SUMS-*
expected="$(printf '%s\n' "${WINDOWS:?}" "${ARM64:?}" "${X86_64:?}" | sort)"
came="$(mktemp)"
trap 'rm -f "$came"' EXIT
GITHUB_OUTPUT=/dev/null bash "$(dirname "$0")/handover.sh" sums unused "$came" "$folder" > /dev/null
if [ "$(sort "$came")" != "$expected" ]; then
    refuse "The packages are not the ones that the jobs of this run made"
fi
for package in windows-x86_64-setup.exe macos-arm64.dmg macos-x86_64.dmg; do
    [ -f "$folder/Parties-${VERSION:?}-$package" ] || refuse "There is no Parties-$VERSION-$package"
done

read -r windows arm64 x86_64 more <<< "${DATA:-}"
if ! [[ ${windows:-} =~ ^[0-9]{1,9}$ && -z ${more:-} ]]; then
    refuse "The clients do not say which data they open"
fi
if [ "$windows" != "${arm64:-}" ] || [ "$windows" != "${x86_64:-}" ]; then
    refuse "The clients of one release open different data: ${DATA}"
fi
echo "data=$windows" >> "${GITHUB_OUTPUT:?}"
