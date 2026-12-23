#!/usr/bin/env bash
# Whether a run of client-packages.yml can make a release at all, before
# anything is built: the variables of the repository, and where it was started.
# What was typed for it is judged by the release command (depot.py plan).
#
# The build of a client refuses a wrong variable too, only much later, and
# Depot refuses a run from another branch when all is built and signed.
set -euo pipefail
# The ranges below are the letters of ASCII.
export LC_ALL=C

refuse() {
    echo "::error::$1"
    exit 1
}

for name in PARTIES_UPDATE_FEED PARTIES_UPDATE_KEY PARTIES_WINDOWS_PUBLISHER PARTIES_MAC_PUBLISHER; do
    if [ -z "${!name:-}" ]; then
        refuse "The variable $name of the repository is not set (docs/rust-rewrite/11-quality-and-release.md, section 5.7)"
    fi
done
# As `parties_update::config::FeedUrl` takes it: a folder on a server.
label='[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?'
address="^https://$label(\\.$label)*(:[0-9]{1,5})?(/[A-Za-z0-9._~-]+)*/?\$"
if ! [[ $PARTIES_UPDATE_FEED =~ $address && ! $PARTIES_UPDATE_FEED/ =~ /\.\.?/ ]]; then
    refuse "The variable PARTIES_UPDATE_FEED is not the https:// address of a folder"
fi
if ! [[ $PARTIES_UPDATE_KEY =~ ^[0-9A-Fa-f]{64}$ ]]; then
    refuse "The variable PARTIES_UPDATE_KEY is not a public release key: 64 hexadecimal digits"
fi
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

# GITHUB_BRANCHES in the wrangler.toml of Depot, which lives in another
# repository. test_depot.py compares the two.
branches="main,feature/rust-rewrite"
branch=${GITHUB_REF:-}
if [[ $branch != refs/heads/* || $branch == *,* || ,$branches, != *",${branch#refs/heads/},"* ]]; then
    refuse "Depot takes releases from the branches $branches alone: choose one of them where the run is started"
fi
