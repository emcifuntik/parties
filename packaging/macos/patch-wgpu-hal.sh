#!/bin/sh
# Mends wgpu-hal 31.0.1 for the simulator of iOS, in the copy cargo has
# unpacked. Run once before a build of apps/parties-ios for the simulator; a
# second run changes nothing. A build for a phone does the same with it and
# without it. It goes with the wgpu-hal that has it by itself.
#
# As it starts, wgpu-hal tries whether the card takes an indirect command
# buffer. The simulator ends the program for that instead of refusing it
# (docs/spikes/007-ios-first-window.md), so it is not tried there.
#
# Cargo does not notice a changed copy: a target folder that has wgpu-hal
# built already needs `cargo clean -p wgpu-hal --target aarch64-apple-ios-sim`.
set -eu
for hal in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/wgpu-hal-31.0.1; do
    adapter=$hal/src/metal/adapter.rs
    [ -f "$adapter" ] || { echo "wgpu-hal 31.0.1 is not unpacked: cargo fetch --locked" >&2; exit 1; }
    before='^    !is_virtual && !tier1_mac$'
    after='    !is_virtual \&\& !tier1_mac \&\& !cfg!(target_abi = "sim")'
    grep -qF '!tier1_mac && !cfg!(target_abi = "sim")' "$adapter" && continue
    sed "s/$before/$after/" "$adapter" > "$adapter.new"
    [ "$(grep -cF '!tier1_mac && !cfg!(target_abi = "sim")' "$adapter.new")" = 1 ]
    cat "$adapter.new" > "$adapter"
    rm "$adapter.new"
done
