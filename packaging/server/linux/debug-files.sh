#!/bin/sh
# Takes the debug information out of a program that was built with it:
#   debug-files.sh <folder> <program>
# What is taken out goes to <folder>/<name of the program>.debug, for whoever
# reads crash reports (docs/architecture/11-quality-and-release.md, section 8).
# The program that is left is the one people get. Both hold the same build ID:
# by it a report finds its debug file.
#
# Without a build ID or without debug information there is no such file: that is
# a warning and no reason to do without the program. A program that keeps its
# debug information is an error: nobody is to get one.
set -eu
folder=$1 program=$2
file="$folder/$(basename "$program").debug"

mkdir -p "$folder"
if ! readelf -n "$program" | grep 'Build ID' > /dev/null; then
    echo "::warning::$program has no build ID: link it with --build-id=sha1" >&2
elif ! readelf -S --wide "$program" | grep '\.debug_line' > /dev/null; then
    echo "::warning::$program was built without debug information" >&2
elif ! objcopy --only-keep-debug "$program" "$file"; then
    echo "::warning::the debug information of $program could not be kept" >&2
    rm -f "$file"
fi
objcopy --strip-debug "$program"
# Not `.debug_` alone: the standard library has a `.debug_gdb_scripts`, a name.
if readelf -S --wide "$program" | grep -e '\.debug_line' -e '\.debug_info' > /dev/null; then
    echo "$program still holds debug information" >&2
    exit 1
fi
