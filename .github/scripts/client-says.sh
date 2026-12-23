#!/usr/bin/env bash
# Asks a client that was just built what it is: client-says.sh <client> <output>.
# It has to be Parties VERSION. The number of the data it opens, which the
# manifest needs, goes to the output <output> of the step. It is asked where
# it was built, because it is not started where it is signed or published.
set -euo pipefail
client=${1:?} output=${2:?}
says="$("$client" --version | tr -d '\r')"
if [ "$says" != "Parties ${VERSION:?}" ]; then
    echo "::error::The client is to be Parties $VERSION, and says that it is $says"
    exit 1
fi
data="$("$client" --data-version | tr -d '\r')"
if ! [[ $data =~ ^[0-9]{1,9}$ ]]; then
    echo "::error::The client does not say which data it opens"
    exit 1
fi
echo "$says, data $data"
echo "$output=$data" >> "${GITHUB_OUTPUT:?}"
