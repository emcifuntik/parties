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
# the list of the tests that failed.
START = re.compile(r"^(error\b|---- .* stdout ----|test .* FAILED$|\s+\S+ \(signal|failures:$)")


def blocks(lines):
    """The paragraphs that begin with an error."""
    block = []
    for line in lines:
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
    found = list(dict.fromkeys("\n".join(block)[:LONGEST] for block in blocks(lines)))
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
