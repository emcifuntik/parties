# Security

## Supported versions

| Version | |
|---|---|
| 2.x, the Rust server and client | The latest release gets security fixes. There is no release yet; until then, the branch it is developed on |
| 0.1.x, the C++ server and client | Replaced by 2.0 |

> **For the owner to fill in before the first release:** whether 0.1.x still
> gets security fixes, and until when.

## Reporting a vulnerability

Please do not open a public issue. Report it privately on GitHub: the
**Security** tab of this repository, then **Report a vulnerability**. Only
the maintainers see the report.

> **For the owner:** this works once private vulnerability reporting is
> switched on (Settings → Advanced Security). Until then the button is
> missing.

What helps:

- what somebody can do with it, and what they need first (nothing, a join
  code, an account on the server, access to the computer);
- the version or the commit, and the system;
- the steps, or a program that shows it.

Try it on a server of your own. Please do not test on servers or accounts of
other people, and do not read or keep their data.

## What to expect

We read the report, tell you whether we can reproduce it, and discuss the fix
and the publication with you in the report itself. A fixed vulnerability is
published as a security advisory of this repository, with your name if you
want it there. There is no bug bounty.

> **For the owner to fill in, or to remove:** within how many days a report is
> answered. No time has been agreed on, so none is promised.

## What is in scope

- The server, the desktop client, `partiesctl`, the installer and the
  updater, and the protocol between them.
- Everything that lets somebody do what their role does not allow, read what
  they may not see, take over an identity or a server, stop a server for
  others with little effort, or run code on a member's or an operator's
  computer.
- The build and release workflows of this repository.

What to know before you look is in
[docs/rust-rewrite/04-connection-security.md](docs/rust-rewrite/04-connection-security.md):
the threat model, the rules, and the limits.

Not a vulnerability in itself:

- What the operator of a server can do on their own server (see below).
- What somebody can do who already runs programs as the user, or as an
  administrator, on that computer.
- Filling the network connection of a server with traffic.
- A vulnerability in a dependency that Parties does not reach. If it does,
  please report it.

## What Parties does not protect you from

- **The server can read everything.** Connections are encrypted between each
  client and the server (QUIC, TLS 1.3). There is no end-to-end encryption:
  whoever runs the server, or takes it over, can read messages and files, and
  hear and see calls. Join servers of people you trust.
- **Video is decoded inside the client.** Decoders and graphics drivers read
  data other members made, in the same process as the rest of the client and
  with the user's rights. There is no sandbox around them. A hole in one of
  them can be a hole in Parties; keep the graphics driver up to date.
- **A backup of a server is the server.** It holds the identity key, all
  messages, and enough to find open join codes. Keep backups as safe as the
  server itself.
- **Your identity is a key on your computer.** Whoever copies it, or the
  recovery phrase, is you on every server.
