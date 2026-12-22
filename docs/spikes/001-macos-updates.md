# Spike 001: what a Mac does while a client replaces itself

**Date:** 2026-12-22  
**Question:** can a client that runs put a new bundle in its own place in one step and have it started after its own end, and
what does the system leave behind when an image is given up while it opens?  
**Verdict:** confirmed on APFS — the two bundles change places in one step, a shell in a process group of its own outlives
the client also under `launchd`, and an image that opens late can be waited for and closed.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `a29ff7f` with the change that adds the updates on macOS, not yet committed |
| Rust toolchain | 1.97.1 |
| Key crates | `rustix` 1.1.6, `objc2-foundation` 0.3.2 |
| Operating system | macOS 26.7.3 (25G342), Darwin 25.6.0 |
| GPU, driver | not used |
| Devices (kind, not name) | an Apple M5 MacBook Air with macOS 26.7.3; Xcode 27.2, Apple clang 21.0.0; no Rosetta |

No client was started: the bundles are stand-ins, small programs signed ad hoc that write a line into a file and end.

## What was done

All of it in a folder of its own, which was removed afterwards. Images were opened with `-nobrowse`.

### 1. The process group under launchd

`group.c` starts a child and ends after one second. The child waits three seconds and then writes a line. With `own` it is
put in a process group of its own, with `same` it stays in the one of its parent.

```c
int main(int n, char **a) {
  pid_t child = fork();
  if (child == 0) {
    if (!strcmp(a[1], "own")) setpgid(0, 0);
    sleep(3);
    FILE *f = fopen(a[2], "a"); fprintf(f, "%s: the child lived\n", a[1]); fclose(f);
    return 0;
  }
  if (!strcmp(a[1], "own")) setpgid(child, child);
  sleep(1);
  return 0;
}
```

```sh
cc group.c -o group
for g in own same own same; do
  launchctl submit -l org.parties.try.$g -- "$PWD/group" $g "$PWD/lived"
  sleep 1.7; launchctl list | grep org.parties.try.$g
  sleep 3.5; launchctl remove org.parties.try.$g
  echo "== $g"; cat lived 2>/dev/null; rm -f lived; sleep 1
done
```

```text
== own
own: the child lived
== same
== own
own: the child lived
== same
```

Then the installer itself: the test program `the_old_client` of `apps/parties-desktop/src/os/macos/installer/tests.rs` was
put into a bundle `Our voices.app` of version 2.0.0, beside an image with a stand-in of version 2.0.1, and started once as
an app and once by `launchd`. An earlier stand-in had a shell script as its executable, which `open` refused
with error -10669; a compiled program works, also with an empty environment.

```sh
A="--ignored --exact os::macos::installer::tests::the_old_client"
open -n -g "$R/world/apps/Our voices.app" --env PARTIES_TEST_OLD_CLIENT="$R/world" --args $A
launchctl submit -l org.parties.try -o "$R/out.txt" -e "$R/err.txt" -- \
  /usr/bin/env PARTIES_TEST_OLD_CLIENT="$R/world" "$R/world/apps/Our voices.app/Contents/MacOS/parties" $A
```

Both times the file said `old ends` and then `new starts`, and the bundle at the path was 2.0.1.

### 2. The change of places

```python
# sw.py <folder>
import ctypes,os,sys
l=ctypes.CDLL(None,use_errno=True)
d=sys.argv[1]
for n in "ab": os.makedirs(f"{d}/{n}.app",exist_ok=True); open(f"{d}/{n}.app/{n}","w").close()
r=l.renamex_np(f"{d}/a.app".encode(),f"{d}/b.app".encode(),2)
print(d.split("/")[-1],r,os.strerror(ctypes.get_errno()) if r else "swapped",os.listdir(f"{d}/a.app"))
```

```sh
mkdir -p apfs; python3 sw.py $PWD/apfs
for fs in HFS+ ExFAT; do
  mkdir -p v-$fs
  hdiutil create -quiet -size 20m -fs $fs -volname T -ov t.dmg
  hdiutil attach -quiet -nobrowse -noautoopen -mountpoint $PWD/v-$fs t.dmg </dev/null
  python3 sw.py $PWD/v-$fs
  hdiutil detach -quiet $PWD/v-$fs
done
```

```text
apfs 0 swapped ['b']
v-HFS+ -1 Operation not supported ['a']
v-ExFAT -1 Operation not supported ['a']
```

### 3. An image that opens after it was given up

An image of 64 MB (`hdiutil create -volname Parties -fs HFS+ -format ULMO -srcfolder shown big.dmg`). `hdiutil attach` was
stopped with `SIGKILL` after a limit of 10 to 105 ms, three times at each of 20 limits, through `run`, `wait_for` and
`close` of `apps/parties-desktop/src/os/macos/disk_image.rs`, in a test that was written for this and is not kept:

```sh
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$PWD/volume" big.dmg
```

```text
10ms never
30ms open at once false, after 98.434209ms
65ms open at once false, after 62.408542ms
105ms open at once false, after 22.856542ms
opened in time 0, late 48, never 12
```

Before that, a script did the same with the folder removed right after the kill, as the client did at first. Of 11 attempts
that were stopped, 4 had the image open at the removed folder afterwards.

### 4. Which system a client needs

A bundle was signed ad hoc with several values of `LSMinimumSystemVersion`, and `codesign` was asked:

```sh
codesign --verify --deep --strict '-R=info[LSMinimumSystemVersion] <= "26.7.3"' t.app
```

| Value | Exit code |
|---|---|
| 9, 9.0, 13, 13.0, 26, 26.7, 26.7.3, empty | 0, met |
| 26.7.4, 26.10, 27.0, 99.0, 100.0, `abc` | 3, not met |
| no such key; the number 99.0 instead of a text | 3, not met |
| 13.0.0, asked for `<= "13.0"` | 3, not met |

## Findings

1. **Observed:** when a job of `launchd` ends, what it left running in its process group is ended too; a process in a group
   of its own goes on. **Reported** (`launchd.plist(5)`, `AbandonProcessGroup`): that this is meant.
2. **Observed:** an app started with `open` and one started by `launchd` were both followed by the new one.
3. **Observed:** `renamex_np` with `RENAME_SWAP` changes two folders on APFS, and is not supported on HFS+ and exFAT, where
   both stay as they were.
4. **Observed:** the system opens an image although `hdiutil`, which asked for it, was stopped: in 48 of 60 cases, 13 to
   109 ms after that. It never happened that an image was attached and not opened. After the image was waited for and
   closed, none was open a second later.
5. **Reported** (the reviewer of the change, on the same Mac): with the folder removed at once, the image was open
   afterwards in 32 of 53 cases.
6. **Observed:** `codesign` compares versions part by part as numbers, and a version with fewer parts is the older one. A
   signed bundle that needs macOS 99.0 meets every other requirement a client asks for.
7. **Assumed:** that five seconds of waiting are enough on a Mac that is so slow that opening an image takes longer than
   two minutes. If not, the image is closed at the next start of the client.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| From the end of `hdiutil` to the image being open | at most 109 ms | 48 images, as in part 3 |
| Opening the 64 MB image to the end | 1.15 s the first time | once |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| The new client starts after the old one, started as an app | pass | with stand-ins |
| The same, started by `launchd` | pass | with stand-ins |
| The real client updates itself | not checked | |
| An update signed with a Developer ID | not checked | |
| macOS asks for a client in Downloads, Desktop or Documents | not checked | it would put a dialog on the screen |

Pictures: none

## Issues observed

- A test that failed on purpose left its image open; it was closed by hand with `hdiutil detach`.
- An executable that is a shell script is refused by `open` (error -10669).

## What this settles

- Section of the documents or open decision affected: [11](../rust-rewrite/11-quality-and-release.md) section 6.1; it is
  evidence for the part of D-17 about macOS, which the owner has not decided.
- Does the result contradict a document? no
- Next step: a signed and notarised build of the real client from a real feed.
