#!/usr/bin/env bash
# Gives Sentry the debug files of a release, by which it turns the addresses
# in a crash report into functions and lines (docs/architecture/
# 11-quality-and-release.md, section 8): upload-symbols.sh <folder>.
#
# <folder> has one folder for each artifact `handover-symbols-<name>`. FILES
# has a line `<name> <project> <digest>` for each that may be there: the
# variable with the project it goes to, and the digest that the job which made
# it gave as its output.
#
# It ends well whatever happens. A release does not wait for this, and is not
# worse for its users without it: what is missing is a warning on the page of
# the run. No secret is printed.
set -uo pipefail
export LC_ALL=C
folder=${1:?}

# The program of Sentry for this, in one version, and the SHA-256 that GitHub
# gives for the file. It gets a token that may change the projects, so nothing
# else than this file is started.
VERSION=3.8.4
SUM=${SENTRY_CLI_SUM:-a5adb21837465fad4ac0b12648d2f8b82456cd55f2a80c293f6a342ee8b51374}
ADDRESS="https://github.com/getsentry/sentry-cli/releases/download/$VERSION/sentry-cli-Linux-x86_64"

warn() { echo "::warning::$1"; }

# As `parties_crash::Dsn` takes them.
for name in SENTRY_DSN_WINDOWS SENTRY_DSN_MACOS SENTRY_DSN_SERVER; do
    if [ -z "${!name:-}" ]; then
        warn "The secret $name is not set: what is built with it sends no crash reports"
    elif ! [[ ${!name} =~ ^https://[0-9A-Za-z]+@[A-Za-z0-9.-]+(:[0-9]+)?/[0-9]+$ ]]; then
        warn "The secret $name is not the address of a project of Sentry (https://<key>@<host>/<number>)"
    fi
done
for name in SENTRY_AUTH_TOKEN SENTRY_ORG; do
    if [ -z "${!name:-}" ]; then
        warn "The secret $name is not set: no debug files are uploaded, and crash reports of this release hold only addresses"
        exit 0
    fi
done

tool="$(mktemp -d)/sentry-cli"
if ! curl --fail --silent --show-error --location --proto '=https' --max-time 300 --retry 3 --output "$tool" "$ADDRESS"; then
    warn "sentry-cli cannot be fetched: no debug files are uploaded"
    exit 0
fi
if ! sha256sum --check --status <<< "$SUM  $tool"; then
    warn "What was fetched as sentry-cli is another file: no debug files are uploaded"
    exit 0
fi
chmod +x "$tool"

while read -r name variable digest; do
    [ -n "$name" ] || continue
    files="$folder/handover-symbols-$name"
    if [ -z "$digest" ] || ! [ -d "$files" ]; then
        # The server of a feature, or a job that failed.
        warn "There are no debug files of $name"
        continue
    fi
    if [ -z "${!variable:-}" ]; then
        warn "The secret $variable is not set: the debug files of $name are not uploaded"
        continue
    fi
    if ! bash "$(dirname "$0")/handover.sh" check "$digest" "$files" > /dev/null; then
        warn "The debug files of $name are not the ones that were handed over"
        continue
    fi
    if "$tool" debug-files upload --org "$SENTRY_ORG" --project "${!variable}" "$files"; then
        echo "The debug files of $name are uploaded"
    else
        warn "The debug files of $name were not taken"
    fi
done <<< "${FILES:-}"
exit 0
