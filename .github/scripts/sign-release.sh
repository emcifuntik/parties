#!/usr/bin/env bash
# Signs the manifests of a release: sign-release.sh <packages> <feed>.
#
# <feed> has the manifests that will be replaced, and gets the new ones with
# the packages beside them. CHANNELS, ROLLOUT and DATA are what the plan and
# the build said (depot.py). A ROLLOUT of 0 takes back what is out, and then
# there are no packages.
#
# The release key is in PARTIES_RELEASE_KEY. It goes to the release command
# through a pipe: it is on no command line, in no file, and not in the
# environment of anything that is started here.
set -euo pipefail
packages=${1:?} feed=${2:?}
command=${RELEASE_COMMAND:?}
# Without the end of the last line, which a secret may have or not.
key="$(printf '%s' "${PARTIES_RELEASE_KEY:-}")"
unset PARTIES_RELEASE_KEY
if [ -z "$key" ]; then
    echo "::error::The environment release has no secret PARTIES_RELEASE_KEY"
    exit 1
fi

# release <hint> <argument>...: the release command, with what is on the input.
# Why it refuses goes onto the page of the run: the log is for whoever is
# signed in. It never says what the key is.
release() {
    local hint=$1 said
    shift
    if ! said="$("$command" "$@" 2>&1)"; then
        said="$said. $hint"
        said=${said//'%'/%25}
        echo "::error::${said//$'\n'/%0A}"
        exit 1
    fi
    printf '%s\n' "$said"
}
whole="If it is the key: PARTIES_RELEASE_KEY has to be the whole file of the release key, both lines"

if [ "${ROLLOUT:?}" = 0 ]; then
    printf '%s\n' "$key" | release "$whole" take-back --secret - "$feed"
    exit
fi

options=(--out "$feed" --data "${DATA:?}" --rollout "$ROLLOUT")
for channel in ${CHANNELS:?}; do options+=(--channel "$channel"); done
printf '%s\n' "$key" | release "$whole" manifest --secret - "${options[@]}" "$packages"/Parties-*.exe "$packages"/Parties-*.dmg
# The key may be another one than the clients know.
release "If it is the signature: PARTIES_UPDATE_KEY is not the public half of PARTIES_RELEASE_KEY" \
    verify --key "${PARTIES_UPDATE_KEY:?}" "$feed" < /dev/null
