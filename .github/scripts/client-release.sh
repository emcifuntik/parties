#!/usr/bin/env bash
# Which release of the client a run of client-packages.yml makes, before
# anything is built: whether the tag names the version of the workspace, and
# whether the client gets an updater.
#
# Reads VERSION (what Cargo.toml says), TAG and the variables of the
# repository; writes `updates=true|false` for the jobs that follow.
#
# | Version | Feed and key | |
# |---|---|---|
# | 2.0.1 | both | A client that updates itself |
# | 2.0.1 | one is missing | Refused: its users would have to install every later one by hand |
# | 2.0.1-beta.1 | both | A client that updates itself |
# | 2.0.1-beta.1 | one is missing | A client without an updater |
#
# A variable that is set and is not what it should be is refused for every
# version: a client that is given such a one has no updater and says so in its
# log only.
set -euo pipefail
# The ranges below are the letters of ASCII.
export LC_ALL=C

refuse() {
    echo "::error::$1"
    exit 1
}

if [ "${VERSION:?}" = 0.0.0 ]; then
    refuse "The version is 0.0.0: set the one of the release in the Cargo.toml of the workspace"
fi
if [ "${TAG:-}" != "client-v$VERSION" ]; then
    refuse "The tag is ${TAG:-missing} and the version in Cargo.toml is $VERSION"
fi
# The signatures are compared with these, whatever is built.
for name in PARTIES_WINDOWS_PUBLISHER PARTIES_MAC_PUBLISHER; do
    if [ -z "${!name:-}" ]; then
        refuse "The variable $name of the repository is not set: it says whose signature the packages have to have"
    fi
done
# As `signer.ps1` reads it from a certificate: the name, and not the whole
# subject.
publisher=$PARTIES_WINDOWS_PUBLISHER
if [[ $publisher =~ ^[[:space:]]|[[:space:]]$|[[:cntrl:]] || $publisher == CN=* ]]; then
    refuse "The variable PARTIES_WINDOWS_PUBLISHER is not the name in a certificate as Windows shows it"
fi
# As `parties_update::mac::team_requirement` takes it.
if ! [[ $PARTIES_MAC_PUBLISHER =~ ^[A-Z0-9]{10}$ ]]; then
    refuse "The variable PARTIES_MAC_PUBLISHER is not the identifier of a developer team: ten capital letters and digits"
fi

# As `parties_update::config::FeedUrl` takes it: a folder on a server.
label='[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?'
address="^https://$label(\\.$label)*(:[0-9]{1,5})?(/[A-Za-z0-9._~-]+)*/?\$"
feed=${PARTIES_UPDATE_FEED:-}
if [ -n "$feed" ] && ! [[ $feed =~ $address && ! $feed/ =~ /\.\.?/ ]]; then
    refuse "The variable PARTIES_UPDATE_FEED is not the https:// address of a folder"
fi
key=${PARTIES_UPDATE_KEY:-}
if [ -n "$key" ] && ! [[ $key =~ ^[0-9A-Fa-f]{64}$ ]]; then
    refuse "The variable PARTIES_UPDATE_KEY is not a public release key: 64 hexadecimal digits"
fi

updates=true
for name in PARTIES_UPDATE_FEED PARTIES_UPDATE_KEY; do
    if [ -n "${!name:-}" ]; then continue; fi
    case $VERSION in
        *-*) updates=false ;;
        *) refuse "The variable $name of the repository is not set: a release has an updater" ;;
    esac
done
if [ "$updates" = false ]; then
    echo "::warning::PARTIES_UPDATE_FEED or PARTIES_UPDATE_KEY is not set: this test version does not update itself"
fi
echo "updates=$updates" >> "${GITHUB_OUTPUT:?}"
