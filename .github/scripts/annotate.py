"""Shows what went wrong in a log as annotations of the run.

GitHub shows a log only to people who are signed in, and only after some
clicks; annotations are on the page of the run and of a pull request. Used
after a step that failed: `python annotate.py <title> <log>`.
"""

import re
import sys

# What GitHub takes from one step, and what stays readable of one.
MOST = 10
LONGEST = 3500

COLOUR = re.compile(r"\x1b\[[0-9;]*m")
# An error of rustc, clippy, cargo or cargo-deny; what a failed test printed;
# the list of the tests that failed; a failed test of Python.
START = re.compile(
    r"^(error\b|warning: \S+@\S+: |---- .* stdout ----|test .* FAILED$|\s+\S+ \(signal|failures:$|(ERROR|FAIL): \S+ \()"
)

# A build script that failed says why some paragraphs further down, among
# what it told cargo. It ends where cargo goes on.
SCRIPT = "error: failed to run custom build command"
TOLD = re.compile(r"^\s*(cargo:(?!warning)|[A-Z0-9_a-z-]+ = (None|Some))")
ON = re.compile(r"^(error|warning: build failed)")
# What cargo is doing meanwhile, between the lines of an error.
PROGRESS = re.compile(r"^\s+(Compiling|Checking|Building|Finished|Downloading|Downloaded|Running) ")


def blocks(lines):
    """The paragraphs that begin with an error."""
    block = []
    for line in lines:
        if PROGRESS.match(line):
            continue
        if block and block[0].startswith(SCRIPT):
            if not ON.match(line):
                if line.strip() and not TOLD.match(line):
                    block.append(line)
                continue
            yield block
            block = []
        if START.match(line):
            if block:
                yield block
            block = [line]
        elif block:
            if line.strip() or block[0].startswith("----"):
                block.append(line)
            if not line.strip() and (not block[0].startswith("----") or len(block) > 25):
                yield block
                block = []
    if block:
        yield block


def escaped(text):
    return text.replace("%", "%25").replace("\r", "").replace("\n", "%0A")


def main():
    title, path = sys.argv[1:3]
    with open(path, encoding="utf-8", errors="replace") as log:
        lines = [COLOUR.sub("", line.rstrip("\r\n")) for line in log]
    found = []
    for block in blocks(lines):
        # The reason of a build script is at its end.
        if len(block) > 45:
            block = block[:5] + ["..."] + block[-40:]
        text = "\n".join(block)[:LONGEST]
        if text not in found:
            found.append(text)
    if not found:
        found = ["\n".join(lines[-40:])[-LONGEST:]]
    pages = [""]
    for text in found:
        if pages[-1] and len(pages[-1]) + len(text) > LONGEST:
            pages.append("")
        pages[-1] += text + "\n\n"
    if len(pages) > MOST:
        pages[MOST - 1] += f"... and {len(pages) - MOST} more pages: see the log"
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    for number, page in enumerate(pages[:MOST], 1):
        print(f"::error title={title} {number}/{len(pages)}::{escaped(page.strip())}")


main()
