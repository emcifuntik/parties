#!/usr/bin/env bash
# The compiled dependencies of the Rust workspace, kept as a package of the
# repository: ghcr.io/<owner>/parties-rust-deps.
#
#   deps-cache.sh pull <system>    unpacks what is kept for this Cargo.lock,
#                                  or else the last one of this month; writes
#                                  `exact=true|false` to $GITHUB_OUTPUT
#   deps-cache.sh push <system>    keeps what is compiled now
#   deps-cache.sh prune <count>    deletes all but the newest <count> versions
#
# What the workspace itself compiles to is left out: it changes with every
# commit. A month starts anew, so what no Cargo.lock names any more does not
# pile up. Needs `oras`, `zstd` and GITHUB_TOKEN.
set -Eeuo pipefail
# A build goes on without its dependencies; this says on the page of the run
# that it did.
trap 'echo "::warning title=Compiled dependencies::$1 failed at line $LINENO of deps-cache.sh"' ERR
export LC_ALL=C

owner=$(printf %s "$GITHUB_REPOSITORY_OWNER" | tr '[:upper:]' '[:lower:]')
package=parties-rust-deps
image=ghcr.io/$owner/$package
archive=parties-rust-deps.tar.zst
dir=${RUNNER_TEMP:?}/deps-cache
home=${CARGO_HOME:-$HOME/.cargo}

digest() { git hash-object --stdin | cut -c1-12; }

# Runs a command with each file in vendor/: none once the last of those crates
# is gone.
vendored() {
    if [ ! -d vendor ]; then return 0; fi
    find vendor -type f -print0 | sort -z | while IFS= read -r -d '' file; do "$@" "$file"; done
}

tags() {
    # What the compiled files depend on besides Cargo.lock, which has no
    # digest of the crates in vendor/.
    local tools
    tools=$({ cat rust-toolchain.toml packaging/macos/patch-lurq.sh "$0" && vendored cat; } | digest)
    exact=$1-$tools-$(digest < Cargo.lock)
    recent=$1-$tools-$(date -u +%Y%m)
}

login() {
    command -v zstd > /dev/null || brew install zstd
    printf %s "$GITHUB_TOKEN" | oras login ghcr.io --username "$GITHUB_ACTOR" --password-stdin
}

pack() {
    local here drop have
    here=$PWD; drop=$dir/drop; have=$dir/have
    if command -v cygpath > /dev/null; then here=$(cygpath -m "$PWD"); fi
    # Cargo itself says which files are those of the workspace.
    cargo clean --workspace --dry-run -v 2> /dev/null | tr '\\' '/' | sed "s|^$here/||" | sort -u > "$drop"
    find target/debug/deps target/debug/build target/debug/.fingerprint \( -type f -o -type d -empty \) | sort > "$have"
    # It leaves out the libraries of the members, which go by their names.
    comm -23 "$have" "$drop" | grep -vE '^target/debug/deps/(lib)?parties' > "$dir/keep"
    printf '%s\n' target/.rustc_info.json target/CACHEDIR.TAG >> "$dir/keep"
    # `posix` keeps the parts of a second in the times of the files, which
    # cargo compares.
    tar --format=posix -cf - -T "$dir/keep" | zstd -q -T0 -3 -f -o "$dir/$archive"
    local parts=(registry/index registry/cache)
    if [ -d "$home/git" ]; then parts+=(git); fi
    tar --format=posix -cf - -C "$home" "${parts[@]}" | zstd -q -T0 -3 -f -o "$dir/cargo-$archive"
    ls -lh "$dir"/*.zst
}

unpack() {
    mkdir -p "$home"
    zstd -q -dc "$dir/cargo-$archive" | tar -xf - -C "$home"
    # Half of it would look finished to cargo.
    if ! zstd -q -dc "$dir/$archive" | tar -xf -; then rm -rf target; return 1; fi
    # Cargo goes by the time of these files, and the checkout is newer than what
    # was compiled of them. The tag says they are the same: without this the
    # window library, which is built on one of them, would be compiled again.
    vendored touch -t 202601010000
}

mkdir -p "$dir"
case $1 in
    pull)
        tags "$2"; login; found=
        for tag in "$exact" "$recent"; do
            if (cd "$dir" && oras pull --no-tty "$image:$tag"); then found=$tag; break; fi
        done
        if [ -n "$found" ]; then unpack; rm -f "$dir"/*.zst; fi
        echo "::notice title=Compiled dependencies::${found:-none kept yet}"
        if [ "$found" = "$exact" ]; then hit=true; else hit=false; fi
        echo "exact=$hit" >> "$GITHUB_OUTPUT"
        ;;
    push)
        tags "$2"; login; pack
        cd "$dir"
        oras push --no-tty "$image:$exact,$recent" \
            --artifact-type application/vnd.parties.rust-deps.v1 \
            --annotation "org.opencontainers.image.source=https://github.com/$GITHUB_REPOSITORY" \
            "$archive:application/zstd" "cargo-$archive:application/zstd"
        echo "::notice title=Compiled dependencies::kept $exact, $(du -ch ./*.zst | tail -1 | cut -f1)"
        rm -f ./*.zst
        ;;
    prune)
        versions=orgs/$owner/packages/container/$package/versions
        gh api --paginate "$versions?per_page=100" --jq '.[].id' | tail -n +$(($2 + 1)) | while read -r id; do
            gh api --method DELETE "$versions/$id" && echo "deleted version $id"
        done
        ;;
    pack | unpack) "$1" ;; # for a trial without the registry
    *) echo "deps-cache.sh pull|push <system>, or prune <count>" >&2; exit 2 ;;
esac
