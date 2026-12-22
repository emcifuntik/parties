#!/bin/sh
# Mends lurq 0.85.0 for macOS, in the copy cargo has unpacked. Run once
# before a build on a Mac; a second run changes nothing. It goes with the
# lurq that has all of it by itself.
#
# 1. It does not compile with its `image` feature: its renderer moves to a
#    thread of its own and holds a CoreVideo texture, which nothing says may
#    move. It may: a CoreFoundation object is released on any thread.
# 2. A window nobody can see (behind another one, or closed to the menu bar)
#    gets no picture to draw into. The frame that could not be shown was
#    asked for again at once, a thousand times a second: a whole core for
#    nothing. Such a window asks for its frame when it shows again, or once
#    for a call through MCP, which may be for a picture of it.
# 3. A window besides the main one that shows a video (a stream in a window of
#    its own) turned the loop without a pause while a frame of it waited to
#    be drawn: a whole core again. It asks for the frame once and sleeps
#    until the frame is due, as the main window does.
#
# Cargo does not notice a changed copy: a target folder that has lurq built
# already needs `cargo clean -p lurq`.
set -eu
cd "$(dirname "$0")/../.."
cargo fetch --locked
for lurq in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/lurq-0.85.0/src/app; do
    texture=$lurq/wgpu_render/mod.rs
    grep -q 'unsafe impl Send for CvMetalTexture' "$texture" || printf '%s\n' \
        '#[cfg(all(feature = "raster", any(target_os = "macos", target_os = "ios")))]' \
        'unsafe impl Send for CvMetalTexture {}' >> "$texture"

    shell=$lurq/winit_shell.rs
    # From the file as it came, whatever an older script made of it.
    [ -f "$shell.orig" ] || cp "$shell" "$shell.orig"
    sed -e 's/if self\.tree\.needs_redraw() && self\.tree\.ready_for_frame() {/if self.tree.needs_redraw() \&\& self.tree.ready_for_frame() \&\& !self.frames.hidden() {/' \
        -e 's/if tree\.needs_redraw() && tree\.ready_for_frame() {/if (tree.needs_redraw() || tree.has_continuous_redraw_video()) \&\& tree.ready_for_frame() \&\& !self.frames.hidden() {/' \
        -e 's/\.is_some_and(|secondary| secondary\.tree()\.has_continuous_redraw_video() && /&!secondary_window.frames.pending() \&\& !secondary_window.frames.hidden() \&\& /' \
        -e 's/^\( *self\.present_mcp_input(event_loop);\)$/\1 if self.main.tree.needs_redraw() { self.main.request_redraw(); }/' \
        "$shell.orig" > "$shell.new"
    # The main window and the others.
    [ "$(grep -c 'ready_for_frame() && !self.frames.hidden() {' "$shell.new")" = 2 ]
    [ "$(grep -c 'secondary_window.frames.pending() && !secondary' "$shell.new")" = 1 ]
    [ "$(grep -c 'present_mcp_input(event_loop); if' "$shell.new")" = 1 ]
    cmp -s "$shell" "$shell.new" || cat "$shell.new" > "$shell"
    rm "$shell.new"
done
