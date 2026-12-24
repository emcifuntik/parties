# The Parties server as a container image.
#
#   docker build -f packaging/server/Dockerfile -t parties-server .
#
# from the root of the repository. What to give the container is in
# docs/self-hosting.md.
#
# Needs BuildKit, the default builder of Docker since version 23: the cache
# mounts, and the ignore list beside this file.

ARG RUST_VERSION=1.97.1
FROM rust:${RUST_VERSION}-bookworm AS build

# CMake builds Opus; the ALSA headers are for the audio crate. partiesctl has
# both from the client engine it is built on, and uses neither. The linker leaves
# the audio library out on x86-64 and not on arm64, so it is looked at below.
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake libasound2-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY . .

# Where crash reports go once the operator turns them on. Without it the server
# is built like any other from source, and sends none.
ARG PARTIES_SENTRY_DSN=

# What the runtime image gets is laid out in /out. libasound is the one
# library of partiesctl that the runtime image does not have; it goes where
# the image keeps the libraries of its architecture. It is under the LGPL,
# which asks for its notice, its licence and a way to its source. The
# licences of what is compiled into the two programs are in
# THIRD-PARTY-NOTICES.txt.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eu; \
    PARTIES_SENTRY_DSN="$PARTIES_SENTRY_DSN" CARGO_PROFILE_RELEASE_DEBUG=line-tables-only \
    RUSTFLAGS='-C link-arg=-Wl,--build-id=sha1' \
        cargo build --release --locked -p parties-serverd -p partiesctl; \
    mkdir -p /out/usr/bin /out/data; \
    cp target/release/parties-server target/release/partiesctl /out/usr/bin/; \
    sh packaging/server/linux/debug-files.sh /symbols /out/usr/bin/parties-server; \
    objcopy --strip-debug /out/usr/bin/partiesctl; \
    library="$(ldd target/release/partiesctl | awk '$1 == "libasound.so.2" { print $3 }')"; \
    documents=/out/usr/share/doc; \
    if [ -n "$library" ]; then \
        directory="/out/usr/lib/$(gcc -print-multiarch)"; \
        mkdir -p "$directory" "$documents/libasound2"; \
        cp -L "$library" "$directory/libasound.so.2"; \
        cp -L /usr/share/doc/libasound2/copyright /usr/share/common-licenses/LGPL-2.1 "$documents/libasound2/"; \
        dpkg-query -W -f 'https://snapshot.debian.org/package/${source:Package}/${source:Version}/\n' libasound2 \
            > "$documents/libasound2/source.txt"; \
    fi; \
    cargo run --locked -p parties-release -- licences server --out /tmp/licences; \
    mkdir -p "$documents/parties-server"; \
    cp LICENSE /tmp/licences/THIRD-PARTY-NOTICES.txt "$documents/parties-server/"

# What was taken out of the server, for whoever reads the crash reports. Only
# `--target symbols` makes this one.
FROM scratch AS symbols
COPY --from=build /symbols/ /

# glibc, the C runtime and CA certificates; no shell and no package manager.
FROM gcr.io/distroless/cc-debian12:nonroot

COPY --from=build /out/usr/ /usr/
# The volume gets the owner and the mode of this directory when it is new.
COPY --from=build --chown=nonroot:nonroot --chmod=700 /out/data /data

ENV PARTIES_DATA_DIR=/data \
    PARTIES_METRICS_LISTEN=127.0.0.1:9187

USER nonroot
WORKDIR /data
VOLUME /data
EXPOSE 7800/udp

HEALTHCHECK --interval=30s --timeout=10s --start-period=60s --retries=3 \
    CMD ["/usr/bin/parties-server", "healthcheck"]

# SIGTERM is a clean stop.
ENTRYPOINT ["/usr/bin/parties-server"]
