# Spike 008: the engine on iOS, connected to a server

**Date:** 2026-12-23  
**Question:** do the engine, the client database and the Keychain work on iOS, and does the client come back after the
application was away?  
**Verdict:** confirmed in the simulator. Not tried on an iPhone, and not on a network of its own.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `7ac5f54`, whose code is that of `b7a85fe` on `main` |
| Rust toolchain | 1.97.1 |
| Key crates | lurq 0.85.0 and wgpu-hal 31.0.1 as in [spike 016](016-ios-first-window.md), apple-native-keyring-store 1.0.2 (`protected`), quinn as in `Cargo.lock` |
| Operating system | macOS 26.7.3, arm64; Xcode 27.2; simulator with iOS 27.0 (24A434) |
| GPU, driver | The simulator's Metal device |
| Devices (kind, not name) | A simulated iPhone 17, made for this and deleted after it |

## What was done

A server from the same commit ran on the Mac, on the loopback interface with a port and a data directory of its own.
The probe is a small program outside of the repository. It opens the database in `Library/Application Support` of its
container, makes an identity when there is none, and drives `parties-core` as any headless client does. The audio and
video of the engine were the synthetic ones. A page of lurq shows what the session's state says.

```bash
cargo build --locked -p parties-serverd -p partiesctl
parties-server --data-dir server                       # prints the first join code
cargo build --target aarch64-apple-ios-sim             # the probe
codesign -s - --force Probe.app
SIMCTL_CHILD_PROBE_JOIN_CODE=<code> xcrun simctl launch --stdout=out.log <device> org.example.ios-probe
```

The first start could not store the key:

```text
keychain error: PlatformFailure(Error { code: -34018, message: "A required entitlement is not present." })
```

Signing ad hoc with `--entitlements` made a program the simulator does not start ("did not return a process handle").
What works is what is said of Xcode's own simulator builds: the entitlements (`application-identifier`,
`keychain-access-groups`, with a made-up name) go into the section `__TEXT,__entitlements` of the program, through the
linker, and the signature stays plain.

```rust
println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__entitlements,{file}");
```

Then, in this order: joined with the code; renamed the party and made two rooms and a channel with `partiesctl`;
started the probe again without a code; stopped the server for 6 seconds; put another application in front for 42
seconds and came back.

## Findings

1. **Observed:** the join code admitted the probe, and it became the owner: 50 ms from the call to the session.
2. **Observed:** the new name, rooms and channels appeared on the phone's page while it was open.
3. **Observed:** the second start found the identity in the database and its secret in the Keychain, the party on
   record, and connected without a code in 38 ms.
4. **Observed:** the server went away and came back; the session said "Reconnecting" and was connected again by itself.
5. **Observed:** behind another application the process used no processor time at all for 42 seconds and wrote nothing.
   On coming back it said "Reconnecting" and the server admitted it about 1.5 seconds after the start of the return.
   So the system stops the application, as [18](../architecture/18-ios-client.md) section 3 says.
6. **Observed:** a reconnect reads the Keychain again. **Reported** (Apple's names, as the crate documents them): the
   default access is "when unlocked". The probe asked for "after first unlock, this device only".
   **Assumed:** with the default, a reconnect behind a locked screen would fail to sign in. An iPhone would show it.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| First join | 50 ms | Once, loopback, debug build |
| Sign-in with a known party | 38 ms | Once, the same |
| Return after 42 s away | about 1.5 s | Once, from the times of the launch and of the server's log |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| Database in the container | pass | Simulator |
| Keychain: store, read in a later run | pass | Simulator, with a made-up identifier |
| Join, live events, reconnect | pass | Loopback |
| Return from the background | pass | Outside of a voice room |
| Keychain behind a locked screen | not checked | The simulator has no lock worth measuring |
| The question for the local network, IPv6, mobile data, a change of network | not checked | Loopback asks for nothing |
| Voice | not checked | Synthetic devices, no room was entered |

![The rooms of the test server](assets/008/rooms.png)

## Issues observed

- The Keychain of the simulator needs the entitlements in the program, which an Xcode project does by itself and a plain
  `cargo build` does not.

## What this settles

- Section of the documents or open decision affected: [18](../architecture/18-ios-client.md) sections 1 and 4, step 2.
- Does the result contradict a document? no
- Next step: `parties-store` gets the Keychain of iOS, with the access "after first unlock, this device only". Then the
  application itself, `apps/parties-ios`, and the phone layout.
