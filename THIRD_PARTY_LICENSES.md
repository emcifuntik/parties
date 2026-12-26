# Third-party licences

Parties is under the [MIT licence](LICENSE). It contains the work of others, under licences of their own.

## The programs

The client, the server and the client for Android each come with `THIRD-PARTY-NOTICES.txt`: every crate and library that
is linked into the programs of that package or packed beside them, with its licence and copyright texts. The file is
made from the build itself, for each of the three:

```bash
cargo run -p parties-release -- licences <client|server|android> --out <folder> [--target <triple>]
```

The command also writes a bill of materials (CycloneDX) for every program. For Android it reads what Gradle and the NDK
say, and Gradle calls it for every release package. How the list is put together, and what to do
when a crate brings no licence text, is in
[docs/architecture/11-quality-and-release.md](docs/architecture/11-quality-and-release.md), section 5.4. Which licences
a dependency may have is in [deny.toml](deny.toml).

## In this repository

| What | Where | From | Licence |
|---|---|---|---|
| The mark of Parties and the icons made from it | `packaging/icons/`, `apps/parties-desktop/res/` | [Phosphor Icons](https://phosphoricons.com/), "confetti" | MIT, Copyright (c) 2023 Phosphor Icons |
| The sounds of the client | `sounds/` | Made by `sounds/generate.py`: ten of thirteen are played with the Fluid (R3) General MIDI SoundFont, three come from the synthesiser of the script | The SoundFont: MIT, Copyright (c) 2000-2002, 2008 Frank Wen, 2008 Toby Smithe |
| The word list of the recovery phrase | `crates/parties-identity/src/wordlist.rs` | [BIP-39](https://github.com/bitcoin/bips/tree/master/bip-0039), the English list | MIT, Copyright (c) 2013 Marek Palatinus, Pavol Rusnak, Aaron Voisine, Sean Bowe |
| Declarations of the NVIDIA Video Codec SDK | `crates/parties-nvcodec/bindgen/nvidia/`, `crates/parties-nvcodec/src/sys/` | NVIDIA | MIT, in `crates/parties-nvcodec/LICENSE-NVIDIA` |
| Declarations of the AMD Advanced Media Framework | `crates/parties-amf/src/` | AMD | MIT, in `crates/parties-amf/LICENSE-AMD` |
| The font of the interface, Inter | `crates/parties-ui/fonts/Inter.ttf` | [Inter](https://github.com/rsms/inter) | OFL-1.1, Copyright 2020 The Inter Project Authors, in `crates/parties-ui/fonts/Inter-OFL.txt` |
| The font of codes and fingerprints, Geist Mono | `crates/parties-ui/fonts/GeistMono.ttf` | [Geist](https://github.com/vercel/geist-font) | OFL-1.1, Copyright 2024 The Geist Project Authors, in `crates/parties-ui/fonts/GeistMono-OFL.txt` |
| A copy of the crate swash 0.2.10 with corrections of ours | `vendor/swash/` | [swash](https://github.com/dfrg/swash) | MIT or Apache-2.0, Copyright (c) 2020 Chad Brokaw, in `vendor/swash/LICENSE-MIT` and `vendor/swash/LICENSE-APACHE` |
| A copy of the crate cosmic-text 0.19.0 with corrections of ours | `vendor/cosmic-text/` | [cosmic-text](https://github.com/pop-os/cosmic-text) | MIT or Apache-2.0, Copyright (c) 2022 System76, in `vendor/cosmic-text/LICENSE-MIT` and `vendor/cosmic-text/LICENSE-APACHE` |
| A copy of the crate jni-sys 0.4.1 with a correction of ours, in the client for Android alone | `vendor/jni-sys/` | [jni-sys](https://github.com/jni-rs/jni-sys) | MIT or Apache-2.0, Copyright (c) 2015 The rust-jni-sys Developers, in `vendor/jni-sys/LICENSE-MIT` and `vendor/jni-sys/LICENSE-APACHE` |

Both fonts are built into the client. Their names in the files were changed to "Parties Inter" and "Parties Geist
Mono", by `crates/parties-ui/fonts/rename.py`, so that a font of the original name on somebody's computer is not taken
for them. Nothing else in them was changed, and they stay under the SIL Open Font License 1.1.

For the scripts they lack (Chinese, Japanese, Korean) and for emoji the client draws with the fonts of the system, which
it does not bring.
