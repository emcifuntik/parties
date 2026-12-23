# Third-party licences

Parties is under the [MIT licence](LICENSE). It contains the work of others, under licences of their own.

## The programs

The client and the server each come with `THIRD-PARTY-NOTICES.txt`: every crate and library that is linked into the
programs of that package, with its licence and copyright texts. The file is made from the build itself, for the client
or for the server:

```bash
cargo run -p parties-release -- licences <client|server> --out <folder> [--target <triple>]
```

The command also writes a bill of materials (CycloneDX) for every program. How the list is put together, and what to do
when a crate brings no licence text, is in
[docs/architecture/11-quality-and-release.md](docs/architecture/11-quality-and-release.md), section 5.4. Which licences
a dependency may have is in [deny.toml](deny.toml).

## In this repository

| What | Where | From | Licence |
|---|---|---|---|
| The mark of Parties and the icons made from it | `packaging/icons/`, `apps/parties-desktop/res/` | [Phosphor Icons](https://phosphoricons.com/), "confetti" | MIT, Copyright (c) 2023 Phosphor Icons |
| The sounds of the client | `sounds/` | Made by `sounds/generate.py`: ten of twelve are played with the Fluid (R3) General MIDI SoundFont, two come from the synthesiser of the script | The SoundFont: MIT, Copyright (c) 2000-2002, 2008 Frank Wen, 2008 Toby Smithe |
| The word list of the recovery phrase | `crates/parties-identity/src/wordlist.rs` | [BIP-39](https://github.com/bitcoin/bips/tree/master/bip-0039), the English list | MIT, Copyright (c) 2013 Marek Palatinus, Pavol Rusnak, Aaron Voisine, Sean Bowe |
| Declarations of the NVIDIA Video Codec SDK | `crates/parties-nvcodec/bindgen/nvidia/`, `crates/parties-nvcodec/src/sys/` | NVIDIA | MIT, in `crates/parties-nvcodec/LICENSE-NVIDIA` |
| Declarations of the AMD Advanced Media Framework | `crates/parties-amf/src/` | AMD | MIT, in `crates/parties-amf/LICENSE-AMD` |

No font is in the repository or in the programs: the client draws with the fonts of the system.
