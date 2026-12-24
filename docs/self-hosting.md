# Hosting a Parties server

This is about `parties-server` and `partiesctl`, which manages it from a
terminal. Nothing of a server of version 0.1 is taken over.

**Where to get it.** Client and server come out together, with one version.
The packages of the server are on
[the page "Releases"](https://github.com/Parties-App/parties/releases), among
the files of that version; `2.0.0-beta.1` alone came out without a server. The
container image is `ghcr.io/parties-app/parties-server`.

| Your computer | File, or image |
|---|---|
| Windows | `parties-server-<version>-windows-x86_64.zip` |
| Debian, Ubuntu | `parties-server-<version>-linux-x86_64.deb`, or `-arm64.deb` for a processor of ARM |
| Fedora | `parties-server-<version>-linux-x86_64.rpm`, or `-arm64.rpm` |
| Docker, on either processor | `ghcr.io/parties-app/parties-server:latest` |

A version with a hyphen, such as `2.0.0-beta.1`, is a test version. Until the
first version without one is out there is no image `latest`: use `beta`.

`SHA256SUMS` on the same page has the checksum of every file. On Linux, in the
folder with what you downloaded: `sha256sum --check --ignore-missing SHA256SUMS`.
The two programs for Windows are signed; the packages for Linux and the image
are not.

The licences of the software of others that is in the server are in
`THIRD-PARTY-NOTICES.txt`: in the zip, in `/usr/share/doc/parties-server`
(`.deb` and container image) or in `/usr/share/licenses/parties-server`
(`.rpm`). The files `*.cdx.json` beside the packages list every component of
each program, for tools that look for known vulnerabilities.

## What you need

- A computer that is on when your people want to talk: Windows 10 or later,
  Windows Server 2019 or later, or Linux with systemd. The `.deb` is for
  Debian 12, Ubuntu 24.04 and later; the `.rpm` for Fedora.
- **One open port: UDP 7800.** Everything goes through it: sign-in, voice,
  video, chat, files. Open it in the firewall of the computer, and forward it
  in your router when the computer is behind one. It is UDP, not TCP.
- An address people reach the computer at: a host name, or a public IP
  address that stays the same.
- Upload bandwidth, when people share their screens: see
  [What streams cost](#what-streams-cost).

The steps are the same everywhere:

1. Install.
2. Set the public address.
3. Open the port.
4. Start the server.
5. Join with the first join code. That makes you the owner.

## Install on Windows

Unpack the zip to a directory that only administrators can write to. In a
PowerShell window opened with "Run as administrator":

```powershell
# Where you unpacked the zip: parties-server.exe, partiesctl.exe, server.toml
New-Item -ItemType Directory "C:\Program Files\Parties Server"
Copy-Item *.exe "C:\Program Files\Parties Server"

cd "C:\Program Files\Parties Server"
.\parties-server service install
```

The server is now a Windows service, `PartiesServer`, that starts with
Windows. It runs under an account of its own, `NT SERVICE\PartiesServer`,
which has no password and can write to nothing but its data directory,
`C:\ProgramData\Parties`. Only that account and administrators can read the
directory, so every command below needs the administrator's window.

Copy `server.toml` from the zip into the data directory and set the address:

```powershell
Copy-Item <where you unpacked the zip>\server.toml C:\ProgramData\Parties
notepad C:\ProgramData\Parties\server.toml
.\parties-server check-config
```

```toml
[public]
address = "voice.example.org"
```

Let the port through the firewall, start the service, and read the first
join code:

```powershell
New-NetFirewallRule -DisplayName "Parties Server" -Direction Inbound -Protocol UDP -LocalPort 7800 -Action Allow
.\parties-server service start
Get-Content C:\ProgramData\Parties\first-join-code.txt
```

| Command | |
|---|---|
| `parties-server service status` | Whether it runs, and where its data and its log are |
| `parties-server service stop` | A clean stop: members see that the server went down, the database is closed |
| `parties-server service uninstall` | Removes the service; the data stays |

Without the service, `parties-server` in a console window runs the server
until Ctrl+C.

To keep the data elsewhere, name the directory when you install:
`parties-server service install --data-dir D:\Parties`. It must be a
directory of its own: its permissions are replaced. When something in it
belongs to another account, the installation stops and names it, because
whoever put a database there could own your server. That also happens when
you copied `server.toml` there as one user and install as another; the
message says how to go on. Add
`--data-dir D:\Parties` to the other `parties-server` commands on this page
too (but not to `service start`, `stop`, `status` and `uninstall`), and
`--server-data D:\Parties` to `partiesctl --local`.

## Install on Debian and Ubuntu

```sh
sudo apt install ./parties-server-*-linux-x86_64.deb       # -arm64.deb on ARM
sudo nano /etc/parties/server.toml       # address, under [public]
sudo parties-server check-config
sudo ufw allow 7800/udp                  # if you use ufw
sudo systemctl enable --now parties-server
sudo cat /var/lib/parties/first-join-code.txt
```

## Install on Fedora

```sh
sudo dnf install ./parties-server-*-linux-x86_64.rpm       # -arm64.rpm on ARM
sudo nano /etc/parties/server.toml       # address, under [public]
sudo parties-server check-config
sudo firewall-cmd --permanent --add-port=7800/udp
sudo firewall-cmd --reload
sudo systemctl enable --now parties-server
sudo cat /var/lib/parties/first-join-code.txt
```

On both, the package makes a user `parties` that owns `/var/lib/parties` and
nothing else, and a systemd unit that lets the server write there only. The
server is not started by the installation, because it cannot give you a join
code before it knows its address. The log is in the journal:
`journalctl -u parties-server`. `partiesctl` comes with the package; it needs
the ALSA library, which is installed with it, and plays no sound.

## Run in Docker

```sh
docker run -d --name parties --restart unless-stopped \
  -p 7800:7800/udp \
  -v parties-data:/data \
  -e PARTIES_PUBLIC_ADDRESS=voice.example.org \
  ghcr.io/parties-app/parties-server:latest
docker logs parties                      # prints the first join code
```

| Tag of the image | What you get |
|---|---|
| `latest` | The newest version for everybody. There is none before the first one is out |
| `beta` | The newest version of all, test versions too |
| `2.1.0` | That version, and never another |

To build it yourself, from the root of the repository (Docker 23 or later):
`docker build -f packaging/server/Dockerfile -t parties-server .`, and write
`parties-server` in the place of the image above.

The server runs as user 65532 and keeps everything in the volume at `/data`.
A directory of the host in its place has to belong to that user:
`sudo chown 65532:65532 /srv/parties`.

| Variable | In `server.toml` |
|---|---|
| `PARTIES_PUBLIC_ADDRESS` | `address` under `[public]` |
| `PARTIES_PUBLIC_PORT` | `port` under `[public]`: set it when you publish another port, as in `-p 9000:7800/udp` |
| `PARTIES_PORT` | `port` under `[listen]` |
| `PARTIES_OWNER_KEY` | `key` under `[owner]` |
| `PARTIES_LOG_LEVEL` | `level` under `[log]` |
| `PARTIES_METRICS_LISTEN` | `listen` under `[metrics]`; the image sets it to `127.0.0.1:9187` for its health check |
| `PARTIES_CRASH_REPORTS` | `send` under `[crash_reports]`: `true` turns [crash reports](#crash-reports) on |

For anything else put a `server.toml` into the volume
(`docker cp server.toml parties:/data/`) and restart the container; the
variables win over the file. On Linux, `--network host` instead of `-p`
spares the server Docker's address translation. It also lets the server see
where each member comes from. Where Docker hides that (Docker Desktop does),
all members look like one address, and the limits that hold off somebody who
guesses join codes count for all of them together. So does the limit on new
members in a day ([Who may join](#who-may-join)).

## The first join code

At its first start the server makes a join code. **Whoever joins with it
becomes the owner**, so keep it to yourself. In Parties, on Home, choose
"Join with a code" and paste it.

It works once. Until then every start gives the same code, in
`first-join-code.txt` in the data directory; the file goes away once the
server has an owner. The code is never written to the log.

As the owner, you make join codes for the others in the client. A code
carries the address and the key of the server, so nobody has to type an
address.

No first join code? The server says why in its log. Nearly always
`address` under `[public]` is missing.

If the owner lost their identity, stop the server and run
`parties-server owner reset`. It prints a new first join code. Your members,
channels and messages stay.

## Who may join

A new server admits with join codes only. You can open it to everybody or to
everybody with a password, in the client or with `partiesctl`. Making an
identity costs nothing, so then one address on the internet makes at most
**100 new members in 24 hours**. A school or an office behind one address
gets in; somebody who wants to flood your server with members does not get
far. With a join code people get in beyond that number, and members you have
already are never affected.

`max_new_identities_per_address` under `[ceilings]` in `server.toml` changes
the number; 0 is no limit. Raise it when the server cannot tell its members
apart by their address (Docker Desktop, some proxies).

**Under attack.** `always_retry = true` under `[transport]` makes every
connection prove first that its address is its own. The server asks for that
by itself when it is under load, so you need it only when somebody floods it
with forged addresses. It makes each connection take one round trip longer.

## Managing it from the terminal

Nearly everything is managed in the client. `partiesctl` does the same from a
terminal. On the computer of the server it needs no rights but access to the
data directory:

```sh
partiesctl identity new admin.key                        # once; keep the file
sudo partiesctl --local --identity admin.key status
sudo partiesctl --local --identity admin.key settings set name "Friday night"
sudo partiesctl --local --identity admin.key joincode create
sudo partiesctl --local --identity admin.key stats       # sessions, traffic, sizes
```

On Windows, leave out `sudo` and write `.\partiesctl`, in the administrator's
window and the directory of the program. In Docker,
keep the key in the volume:

```sh
docker exec parties partiesctl identity new /data/admin.key
docker exec parties partiesctl --local --identity /data/admin.key status
```

`partiesctl --help` lists all commands.

## What streams cost

The server does not mix or re-encode anything. It sends each stream on to
everyone who watches it, as it came. So **every viewer costs you the
stream's bitrate in upload**:

> upload = bitrate × viewers

| Stream | 1 viewer | 5 viewers | 10 viewers |
|---|---|---|---|
| 4 Mbit/s | 4 Mbit/s | 20 Mbit/s | 40 Mbit/s |
| 8 Mbit/s: what a share starts with | 8 Mbit/s | 40 Mbit/s | 80 Mbit/s |
| 40 Mbit/s: the most a member may send on a new server | 40 Mbit/s | 200 Mbit/s | 400 Mbit/s |

Several streams add up. A home connection with 40 Mbit/s of upload carries
one 8 Mbit/s stream to four people, with some room left. When it is full,
voice suffers too.
The download direction costs each stream once.

If your upload is small, lower what members may send, in kbit/s. For one
role, or for the whole server whatever the roles say:

```sh
sudo partiesctl --local --identity admin.key role update '@everyone' --limit max_video_bitrate=4000
sudo partiesctl --local --identity admin.key settings caps --cap max_video_bitrate=6000
```

`partiesctl stats` shows what the server sends at the moment (`egress`).

## Where the data is

| | |
|---|---|
| Windows | `C:\ProgramData\Parties` |
| Linux packages | `/var/lib/parties`; the configuration is `/etc/parties/server.toml`, and `server.toml` in the data directory is a link to it |
| Docker | The volume at `/data` |

| In it | |
|---|---|
| `parties.db` | Everything but the attachments: members, roles, messages, settings, **and the server's identity key** |
| `files/` | Attachments |
| `backups/` | Copies of the database |
| `logs/` | The log, on Windows as a service: at most five files of 10 MB |
| `crash-reports/` | Crash reports that wait to be sent, only while you have them on |

Whoever has `parties.db` or a backup of it can pose as your server. Lose all
copies, and your members have to join a new server with new codes.

On Linux, to have the data on another disk, mount that disk at
`/var/lib/parties`; the unit lets the server write nowhere else.

## Backup

The server copies its database into `backups/` every 24 hours and keeps the
last seven copies; `[backup]` in `server.toml` changes both. To make a copy
now, also while the server runs:

```sh
sudo parties-server backup               # Linux
docker exec parties parties-server backup
```

```powershell
.\parties-server backup                  # Windows, as administrator
```

It prints the path of the copy. These copies are on the same disk as the
server: **copy them to another computer**, and `files/` with them if the
attachments matter. From Docker:
`docker cp parties:/data/backups ./parties-backups`.

**Keep the copies as secret as the server itself.** A backup is not
encrypted. It holds the server's identity key and every message, and whoever
steals one can also find the secrets of the join codes that are still open:
the copy holds only their hashes, but a code is short enough to be found by
trying. If a backup gets into the wrong hands, revoke the open join codes
at once. This version cannot give a server a new identity key, so whoever has
the copy can still pose as your server.

## Restore

Stop the server, put the copy in the place of `parties.db`, start it again.
The files `parties.db-wal` and `parties.db-shm` belong to the old database
and have to go with it.

Linux:

```sh
sudo systemctl stop parties-server
sudo sh -c 'cd /var/lib/parties &&
  mkdir -p backups/before-restore &&
  mv parties.db* backups/before-restore/ &&
  install -o parties -g parties -m 600 backups/<copy>.db parties.db'
sudo systemctl start parties-server
```

Windows, as administrator:

```powershell
.\parties-server service stop
cd C:\ProgramData\Parties
New-Item -ItemType Directory -Force backups\before-restore
Move-Item parties.db* backups\before-restore
Copy-Item backups\<copy>.db parties.db
cd "C:\Program Files\Parties Server"
.\parties-server service start
```

Docker: copy the volume's content out, exchange the files, and copy it back,
or do it from a container with a shell that has the volume mounted:

```sh
docker stop parties
docker run --rm -v parties-data:/data debian:stable-slim sh -c 'cd /data &&
  mkdir -p backups/before-restore &&
  mv parties.db* backups/before-restore/ &&
  install -o 65532 -g 65532 -m 600 backups/<copy>.db parties.db'
docker start parties
```

To move the server to another computer, install it there, stop it, and put
the copy (and `files/`) into the new data directory in the same way. It is
the same server to your members. If its address changes, set the new one
under `[public]`: old join codes carry the old address.

## Updating

Read the notes of the release, and make a backup first.

| | |
|---|---|
| Debian, Ubuntu | `sudo apt install ./parties-server-<version>-linux-x86_64.deb`; a running server is restarted |
| Fedora | `sudo dnf install ./parties-server-<version>-linux-x86_64.rpm`; the same |
| Windows | `.\parties-server service stop`, copy the new `.exe` files over the old ones, `.\parties-server service start` |
| Docker | `docker pull ghcr.io/parties-app/parties-server:latest`, `docker rm -f parties`, and the `docker run` from above; the volume keeps the data |

Your configuration and data stay. When a new version changes the database, it
copies the old one to `backups/parties-v….db` first. An older server does not
open a newer database: to go back, restore that copy.

## Removing

| | |
|---|---|
| Debian, Ubuntu | `sudo apt remove parties-server` keeps the data and the configuration; `sudo apt purge parties-server` **deletes both** |
| Fedora | `sudo dnf remove parties-server` keeps the data; delete `/var/lib/parties` yourself |
| Windows | `.\parties-server service uninstall`, then delete the program, the firewall rule, and `C:\ProgramData\Parties` if you want the data gone |
| Docker | `docker rm -f parties`; `docker volume rm parties-data` deletes the data |

## Troubleshooting

**Where to look first.** `journalctl -u parties-server` on Linux,
`logs\parties-server.log` in the data directory on Windows, `docker logs
parties`. `parties-server check-config` finds mistakes in `server.toml` and
prints what the server makes of it.

| What you see | What to do |
|---|---|
| The service does not start | Read the log. A key the server does not know in `server.toml` is an error, so a typing mistake stops it |
| On Linux it stays stopped after you corrected the mistake | After five failures within five minutes systemd stops trying: `sudo systemctl reset-failed parties-server`, then start it |
| `cannot listen on …:7800` | Another program, or a second server, has the port. Change `port` under `[listen]`, or stop the other one |
| `cannot listen on [::]:7800` | The computer has no IPv6. Set `addresses = ["0.0.0.0"]` under `[listen]` |
| `another parties-server process uses this data directory` | `owner show` and `owner reset` need the server stopped |
| You can join from home, others cannot | The port is not open: UDP (not TCP) 7800 in the firewall and in the router. Some providers give you no public IPv4 address of your own; then use IPv6, or host elsewhere |
| Others can join, you cannot from the same network | The router does not lead your own public address back in. Point the host name at the computer's local address in your network, if your router can do that |
| Voice breaks up when somebody shares | The upload is full: see [What streams cost](#what-streams-cost) |
| Voice breaks up on a Linux server with many members although neither the upload nor the processor is full | The system limits how much may wait at the server's port. Raise it as described below, "Many members on Linux" |
| `partiesctl --local` finds no server | It runs as a user who cannot read the data directory (use `sudo`, or the administrator's window), the data is elsewhere (`--server-data`), or the server does not run |
| The firewall or the router shows no TCP connection to port 7800 | There is none; QUIC runs over UDP |

**A port below 1024** (443, say, for networks that block others) needs a right
the systemd unit takes away. `sudo systemctl edit parties-server`:

```ini
[Service]
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
```

**Many members on Linux.** The server asks for 4 MiB of room for packets
that arrive while it is busy; Linux gives at most 208 KiB unless told
otherwise, and drops what does not fit. For a server with hundreds of
members, write this to `/etc/sysctl.d/60-parties.conf`, run
`sudo sysctl --system`, and restart the server:

```ini
net.core.rmem_max = 4194304
net.core.wmem_max = 4194304
```

**Metrics.** `listen = "127.0.0.1:9187"` under `[metrics]` serves numbers for
Prometheus at `/metrics` and lets `parties-server healthcheck` say whether the
server is healthy.

## Crash reports

The server sends nothing about itself to anybody. If you want to help, let it
report its crashes: `send = true` under `[crash_reports]` in `server.toml`, or
`PARTIES_CRASH_REPORTS=true`, and restart it. When it crashes or a part of it
fails, it then sends a report of a few kilobytes over HTTPS to the makers of
Parties, who collect them at Sentry (sentry.io). That is an outgoing connection
a firewall may have to allow, and on Linux it needs the certificates of the
system (the package `ca-certificates`; the container image has them). When a
report cannot be delivered, the log says so once and nothing else changes. At
most ten reports are sent in a day.

A report contains:

- a random number, and the time;
- the version of the server;
- the system with its version, and the kind of processor;
- what went wrong: a fixed text of the program, or the name and the numbers of
  the system's error;
- where: the file and the line in the source, and the calls that led there, as
  numbers;
- which versions of the program and of the system's libraries these calls lie
  in. Of any other library it says only that it is one.

It never contains names, addresses, messages, rooms, join codes, passwords or
keys, nor lines of the log, the memory of the server, its configuration, or
the name of the computer. As with every connection, whoever receives it sees
the address it comes from.

`send = false` and a restart turn it off again and delete what waits. A server
you build from source has no address to send reports to and never sends any.
