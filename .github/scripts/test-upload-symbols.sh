#!/usr/bin/env bash
# Tries upload-symbols.sh against a stand-in for sentry-cli, without a network:
# `bash test-upload-symbols.sh`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failed=0

# `curl` that "fetches" a sentry-cli which writes down how it was called.
mkdir "$work/bin"
cat > "$work/sentry-cli" <<END
#!/usr/bin/env bash
echo "\$*" >> "$work/calls"
[ ! -e "$work/refuse" ]
END
cat > "$work/bin/curl" <<END
#!/usr/bin/env bash
while [ \$# -gt 0 ]; do
    if [ "\$1" = --output ]; then cp "$work/sentry-cli" "\$2"; fi
    shift
done
END
chmod +x "$work/bin/curl"
sum="$(sha256sum < "$work/sentry-cli")"

mkdir -p "$work/symbols/handover-symbols-client-windows" "$work/symbols/handover-symbols-server-windows"
echo pdb > "$work/symbols/handover-symbols-client-windows/parties.pdb"
echo pdb > "$work/symbols/handover-symbols-server-windows/parties_server.pdb"
digest() {
    : > "$work/output"
    GITHUB_OUTPUT="$work/output" bash "$here/handover.sh" digest digest "$work/symbols/handover-symbols-$1"
    sed 's/^digest=//' "$work/output"
}
client="$(digest client-windows)" server="$(digest server-windows)"

# upload <variable=value>...: what it said goes to $work/said.
upload() {
    : > "$work/calls"
    env PATH="$work/bin:$PATH" SENTRY_CLI_SUM="${sum%% *}" \
        SENTRY_DSN_WINDOWS=https://0a1b@o1.ingest.example/1 SENTRY_DSN_MACOS=https://0a1b@o1.ingest.example/2 \
        SENTRY_DSN_SERVER=https://0a1b@o1.ingest.example/3 \
        SENTRY_AUTH_TOKEN=secret-token SENTRY_ORG=org SENTRY_PROJECT_WINDOWS=windows SENTRY_PROJECT_SERVER=server \
        FILES="client-windows SENTRY_PROJECT_WINDOWS $client
server-windows SENTRY_PROJECT_SERVER $server" \
        "$@" bash "$here/upload-symbols.sh" "$work/symbols" > "$work/said" 2>&1 \
        || { echo "::error::it failed with $*"; failed=1; }
    if grep -F -e secret-token -e 0a1b "$work/said"; then
        echo "::error::a secret is printed"
        failed=1
    fi
}
# expect <calls> <warnings> <what is tried>
expect() {
    local calls warnings
    calls="$(wc -l < "$work/calls")"
    warnings="$(grep -c '^::warning::' "$work/said" || true)"
    if [ "$calls" -ne "$1" ] || [ "$warnings" -ne "$2" ]; then
        echo "::error::$3: $calls uploads and $warnings warnings, and not $1 and $2"
        cat "$work/said"
        failed=1
    fi
}

upload
expect 2 0 "all of it"
if ! grep -xF "debug-files upload --org org --project server $work/symbols/handover-symbols-server-windows" "$work/calls" > /dev/null; then
    echo "::error::the server goes elsewhere"
    failed=1
fi
upload SENTRY_AUTH_TOKEN=
expect 0 1 "no token"
upload SENTRY_ORG=
expect 0 1 "no organisation"
upload SENTRY_PROJECT_SERVER=
expect 1 1 "no project for the server"
upload SENTRY_DSN_MACOS= SENTRY_DSN_SERVER=o1.ingest.example/3
expect 2 2 "no address, and one that is none"
upload SENTRY_CLI_SUM="$(printf '0%.0s' {1..64})"
expect 0 1 "another program"
upload FILES="client-windows SENTRY_PROJECT_WINDOWS $server"
expect 0 1 "files that were changed"
upload FILES="client-windows SENTRY_PROJECT_WINDOWS "
expect 0 1 "a job that made none"
touch "$work/refuse"
upload
expect 2 2 "Sentry takes none"
exit $failed
