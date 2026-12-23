<div align="center">

<img src="docs/images/icon.png" width="96" alt="">

# Parties

**Voice rooms, chat and a big shared screen for you and your friends, on a server of your own.**

[Download](https://github.com/Parties-App/parties/releases) ·
[Run a server](docs/self-hosting.md) ·
[How it works](docs/architecture/README.md) ·
[Security](SECURITY.md)

<img src="docs/images/tour.webp" width="900" alt="A voice room in Parties while somebody shares a game: rooms on the left, the stream in the middle, members on the right">

</div>

Parties is a small, fast application for hanging out: you see who sits in which room, and you walk in. There is no
account with us, no e-mail and no phone number. Somebody you know runs the server, and you join with a code.

- **Voice** with noise suppression, echo cancellation and a volume for every friend.
- **Screen sharing** of a screen, a window or a game in up to 1440 lines at 60 frames, with its sound. The encoder of your
  graphics card does the work (AV1, H.265 or H.264), and the server passes the picture on as it is.
- **Chat** with files, replies, reactions, pins and search.
- **Roles and permissions** for the party and for each channel, join codes, bans and an audit log, all managed in the
  application.
- **Your key is your account.** It is made on your computer and comes back with a recovery phrase.
- **One open port.** Everything goes over QUIC on UDP 7800.

| A room | The chat |
|---|---|
| <img src="docs/images/room.webp" alt="A voice room with five people, one of them live"> | <img src="docs/images/chat.webp" alt="A text channel with a picture, a file and reactions"> |
| **Roles** | **Eight lights** |
| <img src="docs/images/roles.webp" alt="The roles of a party and their permissions"> | <img src="docs/images/lights.webp" alt="The same window in four of its eight colours"> |

## Get it

| | |
|---|---|
| **Windows 11**, and 10 from version 2004 | `Parties-<version>-windows-x86_64-setup.exe` |
| **macOS 13 and later** | `Parties-<version>-macos-arm64.dmg`, or `-x86_64.dmg` for a Mac with an Intel processor |

Both are on the page [Releases](https://github.com/Parties-App/parties/releases), signed, and keep themselves up to date.
Version 2.0 is in beta, and nobody has tried it on Windows 10 yet. An iPhone version is planned.

## Run a server

```sh
docker run -d --name parties --restart unless-stopped \
  -p 7800:7800/udp -v parties-data:/data \
  -e PARTIES_PUBLIC_ADDRESS=voice.example.org \
  ghcr.io/parties-app/parties-server:beta

docker logs parties    # prints the first join code: whoever uses it is the owner
```

There are packages for Debian, Ubuntu and Fedora and a service for Windows too, on the same page and with the same version
as the application. All of this, the image too, begins with `2.0.0-beta.2`. [Hosting a server](docs/self-hosting.md) has every step, from the open port to backups, and says how
much upload a stream costs.

**What the server sees.** Everything between you and the server is encrypted, and your application checks that it is the
right server. It is not end-to-end encryption: whoever runs the server could read and hear what goes through it. So join
servers of people you trust, or run your own.

## Build it

You need [Rust](https://rustup.rs) (the version is pinned in `rust-toolchain.toml`), CMake and a C compiler. The application
also needs [nasm](https://nasm.us) on Windows and on a Mac with an Intel processor, and the server `libasound2-dev` and
`pkg-config` on Linux.

```sh
sh packaging/macos/patch-lurq.sh           # on a Mac only, once
cargo run --release -p parties-desktop     # the application, on Windows and macOS
cargo run --release -p parties-serverd     # the server, on Windows and Linux
```

| Folder | What is in it |
|---|---|
| `crates/` | The parts: protocol, permissions, transport, audio, video, the engine of the client, the window, the server |
| `apps/` | The programs: the application, the server, `partiesctl`, the installer, the release tool |
| `docs/` | [Architecture and decisions](docs/architecture/README.md), [hosting](docs/self-hosting.md), design |
| `l10n/` | Every text a user sees, ready to be translated |

The window is drawn with [lurq](https://github.com/ivanzaida/lurq). Before you change something, read
[AGENTS.md](AGENTS.md): it has the rules people and agents follow here, and the checks a change has to pass.

## Licence

[MIT](LICENSE). What others made and Parties uses is in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) and in the notices
that come with every package. Version 0.1, written in C++, is in the branch
[`legacy`](https://github.com/Parties-App/parties/tree/legacy). The people and the game in the pictures are made up.
