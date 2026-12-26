//! What no command finds out: kept by hand.
//!
//! [`WITHOUT_TEXT`] has the crates whose archive holds no licence text. An
//! entry says which of the licences the crate declares is used, and whose
//! copyright it is: the line of the licence file in the project's
//! repository where there is one, and the crate's authors where there is
//! none. An entry that is no longer needed fails, so that the table does not
//! outlive the crates.
//!
//! [`WORKS`] has what is inside of a crate and has a name, a version or a
//! licence of its own: C and C++ that is compiled in, code that was
//! translated, data that is built in. A crate whose sources bring in
//! another work is seen only by whoever adds the crate: put it here then.

/// A crate whose archive holds no licence text.
#[derive(Clone, Copy, Debug)]
pub struct WithoutText {
    /// Its name.
    pub name: &'static str,
    /// How its version starts, when another of its versions has a text.
    pub version: &'static str,
    /// The licence it is used under, one of those it declares.
    pub licence: Standard,
    /// The copyright notices.
    pub copyright: &'static str,
}

/// A licence whose text is in `licences/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standard {
    /// The MIT licence.
    Mit,
    /// The Apache licence, version 2.0.
    Apache2,
    /// The BSD licence with three clauses.
    Bsd3,
    /// The Boost software licence.
    Boost,
}

impl Standard {
    /// The SPDX name.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Mit => "MIT",
            Self::Apache2 => "Apache-2.0",
            Self::Bsd3 => "BSD-3-Clause",
            Self::Boost => "BSL-1.0",
        }
    }

    /// The text, with the copyright notices.
    #[must_use]
    pub fn text(self, copyright: &str) -> String {
        const PLACE: &str = "{copyright}";
        let text = match self {
            Self::Mit => include_str!("../../licences/MIT.txt"),
            Self::Apache2 => include_str!("../../licences/Apache-2.0.txt"),
            Self::Bsd3 => include_str!("../../licences/BSD-3-Clause.txt"),
            Self::Boost => include_str!("../../licences/BSL-1.0.txt"),
        };
        if text.contains(PLACE) {
            text.replace(PLACE, copyright)
        } else {
            format!("{copyright}\n\n{text}")
        }
    }
}

const fn without(name: &'static str, licence: Standard, copyright: &'static str) -> WithoutText {
    WithoutText {
        name,
        version: "",
        licence,
        copyright,
    }
}

/// The licence file of lyon's repository.
const LYON: &str = "Copyright (c) 2013 Nicolas Silva";

/// The licence file of the repository of objc2. It lets the
/// crates of the system's frameworks be used under this licence too.
const OBJC2: &str = "Copyright 2026 Mads Marquart";
/// The older versions of these name another author first.
const OBJC2_CORE: &str = "Copyright Steven Sheldon\nCopyright 2026 Mads Marquart";

/// The crates for the NDK, whose archives name their authors and no copyright.
/// The MIT licence in the repository of `ndk` and `ndk-sys` has no copyright
/// line either (seen on 2026-12-26). So the other one is taken, which asks for
/// no notice.
const RUST_MOBILE: &str = "Copyright The Rust Mobile contributors";
const RUST_WINDOWING: &str = "Copyright The Rust Windowing contributors";

const TRACT: &str = "Copyright Mathieu Poumeyrol and Louis Chouraki";

/// The crates without a licence text. Looked up on 2026-12-22; those for Android
/// on 2026-12-26, in the archives alone.
pub const WITHOUT_TEXT: &[WithoutText] = &[
    // Its COPYING has the notice, and only names the licences.
    without(
        "anymap3",
        Standard::Mit,
        "Copyright (c) 2014-2022 Chris Morgan",
    ),
    without("block2", Standard::Mit, OBJC2_CORE),
    // The licence file of the repository is the bare text, without a notice.
    without("clipboard-win", Standard::Boost, "Author: Douman"),
    without(
        "dasp_sample",
        Standard::Mit,
        "Copyright (c) 2016 RustAudio Developers",
    ),
    // This one and `malloc_buf` have no licence file in their repositories:
    // the author the crates name.
    without("dispatch", Standard::Mit, "Copyright Steven Sheldon"),
    without(
        "dispatch2",
        Standard::Mit,
        "Copyright 2026 Mads Marquart\nCopyright Mary",
    ),
    without(
        "fluent-langneg",
        Standard::Mit,
        "Copyright Mozilla Foundation",
    ),
    without(
        "harfrust",
        Standard::Mit,
        "Copyright (c) HarfBuzz developers\nCopyright (c) 2020 Yevhenii Reizner",
    ),
    // The repository has no licence file, and its description names the
    // Apache licence only: that one, with the authors the crate names.
    without(
        "intl_pluralrules",
        Standard::Apache2,
        "Copyright Kekoa Riggin and Zibi Braniecki",
    ),
    // The licence file that its version 0.21 holds.
    WithoutText {
        version: "0.22.",
        ..without(
            "jni",
            Standard::Mit,
            "Copyright (c) 2016 Prevoty, Inc. and jni-rs contributors",
        )
    },
    without("lurq", Standard::Mit, "Copyright (c) 2026 ivanzaida"),
    without("lyon", Standard::Mit, LYON),
    without("lyon_algorithms", Standard::Mit, LYON),
    without("lyon_geom", Standard::Mit, LYON),
    without("lyon_path", Standard::Mit, LYON),
    without("lyon_tessellation", Standard::Mit, LYON),
    without("malloc_buf", Standard::Mit, "Copyright Steven Sheldon"),
    without("ndk", Standard::Apache2, RUST_MOBILE),
    without("ndk-context", Standard::Apache2, RUST_WINDOWING),
    without("ndk-sys", Standard::Apache2, RUST_WINDOWING),
    // The licence file is in the repository of `nom`.
    without(
        "nom-language",
        Standard::Mit,
        "Copyright (c) 2014-2019 Geoffroy Couprie",
    ),
    without("objc-sys", Standard::Mit, OBJC2),
    without("objc2", Standard::Mit, OBJC2_CORE),
    without("objc2-app-kit", Standard::Mit, OBJC2),
    without("objc2-audio-toolbox", Standard::Mit, OBJC2),
    without("objc2-av-foundation", Standard::Mit, OBJC2),
    without("objc2-avf-audio", Standard::Mit, OBJC2),
    without("objc2-core-audio", Standard::Mit, OBJC2),
    without("objc2-core-audio-types", Standard::Mit, OBJC2),
    without("objc2-core-foundation", Standard::Mit, OBJC2),
    without("objc2-core-graphics", Standard::Mit, OBJC2),
    without("objc2-core-media", Standard::Mit, OBJC2),
    without("objc2-core-video", Standard::Mit, OBJC2),
    without("objc2-encode", Standard::Mit, OBJC2_CORE),
    without("objc2-foundation", Standard::Mit, OBJC2_CORE),
    without("objc2-metal", Standard::Mit, OBJC2),
    without("objc2-quartz-core", Standard::Mit, OBJC2),
    without("objc2-screen-capture-kit", Standard::Mit, OBJC2),
    without("objc2-user-notifications", Standard::Mit, OBJC2),
    without("objc2-video-toolbox", Standard::Mit, OBJC2),
    // The notice in its description; the repository has no licence file.
    without(
        "phosphor-svgs",
        Standard::Mit,
        "Copyright (c) 2024-2026 Meadowsys",
    ),
    without(
        "profiling",
        Standard::Mit,
        "Copyright (c) 2020 Philip Degarmo and other contributors",
    ),
    // The licence file of the repository, which `rustls-platform-verifier` holds.
    without(
        "rustls-platform-verifier-android",
        Standard::Mit,
        "Copyright (c) 2022 1Password",
    ),
    // The licence file of the repository, which the other sonora crates hold.
    without(
        "sonora-aec3",
        Standard::Bsd3,
        "Copyright (c) 2011, The WebRTC Project Authors. All rights reserved.\n\
         Copyright (c) 2016, Arun Raghavan and contributors. All rights reserved.\n\
         Copyright (c) 2026, dignifiedquire. All rights reserved.",
    ),
    // The licence file of the repository is the bare text: the author the
    // crate names.
    without("spirv", Standard::Apache2, "Copyright Lei Zhang"),
    // Its sisters have the bare text too: the authors these crates name.
    without("tract-extra", Standard::Mit, TRACT),
    without("tract-transformers", Standard::Mit, TRACT),
];

/// Files that look like the licence of something in a program and are not:
/// the crate, the start of the path, and what it is about.
pub const NOT_IN_A_PROGRAM: &[(&str, &str, &str)] = &[(
    "cosmic-text",
    "fonts/",
    "the fonts of its tests: none of them is built into the client",
)];

/// Something inside of a crate that is not the crate's own.
#[derive(Clone, Copy, Debug)]
pub struct Work {
    /// The crate.
    pub inside: &'static str,
    /// Its name.
    pub name: &'static str,
    /// Where its version stands.
    pub version: Option<VersionLine>,
    /// Its licence, as an SPDX expression.
    pub licence: &'static str,
    /// Where the text of the licence is.
    pub text: WorkText,
    /// Where it comes from.
    pub url: &'static str,
    /// The package URL of a bill of materials, without the version.
    pub purl: Option<&'static str>,
}

/// The version of a work in a file of the crate: what stands between two
/// texts.
#[derive(Clone, Copy, Debug)]
pub struct VersionLine {
    /// The file.
    pub file: &'static str,
    /// What stands before it.
    pub before: &'static str,
    /// What stands after it.
    pub after: &'static str,
}

/// The text of the licence of a work.
#[derive(Clone, Copy, Debug)]
pub enum WorkText {
    /// Files of the crate.
    Files(&'static [&'static str]),
    /// A standard licence, with its copyright notice.
    Standard(Standard, &'static str),
    /// A text of `licences/`.
    Own(&'static str),
}

/// The works inside of crates.
pub const WORKS: &[Work] = &[
    // The two fonts the client draws with (decision D-46). Only their names
    // were changed; `fonts/rename.py` does that and writes the versions.
    Work {
        inside: "parties-ui",
        name: "Inter",
        version: Some(VersionLine {
            file: "fonts/versions.txt",
            before: "Inter ",
            after: "\n",
        }),
        licence: "OFL-1.1",
        text: WorkText::Files(&["fonts/Inter-OFL.txt"]),
        url: "https://github.com/rsms/inter",
        purl: Some("pkg:github/rsms/inter"),
    },
    Work {
        inside: "parties-ui",
        name: "Geist Mono",
        version: Some(VersionLine {
            file: "fonts/versions.txt",
            before: "Geist Mono ",
            after: "\n",
        }),
        licence: "OFL-1.1",
        text: WorkText::Files(&["fonts/GeistMono-OFL.txt"]),
        url: "https://github.com/vercel/geist-font",
        purl: Some("pkg:github/vercel/geist-font"),
    },
    Work {
        inside: "libsqlite3-sys",
        name: "SQLite",
        version: Some(VersionLine {
            file: "sqlite3/sqlite3.h",
            before: "#define SQLITE_VERSION        \"",
            after: "\"",
        }),
        licence: "blessing",
        text: WorkText::Own(include_str!("../../licences/SQLite.txt")),
        url: "https://sqlite.org/",
        purl: Some("pkg:generic/sqlite"),
    },
    // Compiled from source: the binary Cisco distributes, and the patent
    // licence that comes with it, are not used (decision D-18).
    Work {
        inside: "openh264-sys2",
        name: "OpenH264",
        version: Some(VersionLine {
            file: "upstream/VERSION",
            before: "https://github.com/cisco/openh264\n",
            after: "\n",
        }),
        licence: "BSD-2-Clause",
        text: WorkText::Files(&["upstream/LICENSE"]),
        url: "https://github.com/cisco/openh264",
        purl: Some("pkg:github/cisco/openh264"),
    },
    Work {
        inside: "opusic-sys",
        name: "Opus",
        version: Some(VersionLine {
            file: "opus/package_version",
            before: "PACKAGE_VERSION=\"",
            after: "\"",
        }),
        licence: "BSD-3-Clause",
        text: WorkText::Files(&["opus/COPYING"]),
        url: "https://opus-codec.org/",
        purl: Some("pkg:generic/opus"),
    },
    Work {
        inside: "ring",
        name: "BoringSSL (parts)",
        version: None,
        licence: "Apache-2.0",
        text: WorkText::Files(&["LICENSE-BoringSSL"]),
        url: "https://boringssl.googlesource.com/boringssl",
        purl: None,
    },
    Work {
        inside: "ring",
        name: "fiat-crypto (generated code)",
        version: None,
        licence: "Apache-2.0",
        text: WorkText::Files(&["third_party/fiat/LICENSE", "LICENSE-BoringSSL"]),
        url: "https://github.com/mit-plv/fiat-crypto",
        purl: None,
    },
    Work {
        inside: "rav1d",
        name: "dav1d (translated to Rust, and its assembly)",
        version: None,
        licence: "BSD-2-Clause",
        // The second is the patent licence of the Alliance for Open Media,
        // which asks to be given with every implementation of AV1.
        text: WorkText::Files(&["COPYING", "doc/PATENTS"]),
        url: "https://code.videolan.org/videolan/dav1d",
        purl: None,
    },
    Work {
        inside: "nnnoiseless",
        name: "RNNoise (translated to Rust, and its model)",
        version: None,
        licence: "BSD-3-Clause",
        text: WorkText::Files(&["COPYING"]),
        url: "https://gitlab.xiph.org/xiph/rnnoise",
        purl: None,
    },
    Work {
        inside: "parties-audio",
        name: "DeepFilterNet3 (the model, and its signal processing written anew)",
        version: None,
        licence: "MIT",
        text: WorkText::Files(&["model/deepfilternet3/LICENSE-MIT"]),
        url: "https://github.com/Rikorose/DeepFilterNet",
        purl: Some("pkg:github/rikorose/deepfilternet"),
    },
    Work {
        inside: "sonora-common-audio",
        name: "WebRTC audio processing (translated to Rust)",
        version: None,
        licence: "BSD-3-Clause",
        text: WorkText::Files(&["LICENSE"]),
        url: "https://webrtc.googlesource.com/src",
        purl: None,
    },
    // The crate translates both and names them; the notices of the two are
    // the ones of the originals.
    Work {
        inside: "sonora-fft",
        name: "FFT package of Takuya Ooura (translated to Rust)",
        version: None,
        licence: "LicenseRef-takuya-ooura",
        text: WorkText::Own(include_str!("../../licences/Ooura.txt")),
        url: "http://www.kurims.kyoto-u.ac.jp/~ooura/fft.html",
        purl: None,
    },
    Work {
        inside: "sonora-fft",
        name: "PFFFT (translated to Rust)",
        version: None,
        licence: "LicenseRef-PFFFT",
        text: WorkText::Own(include_str!("../../licences/PFFFT.txt")),
        url: "https://github.com/marton78/pffft",
        purl: None,
    },
    Work {
        inside: "phosphor-svgs",
        name: "Phosphor Icons",
        version: None,
        licence: "MIT",
        text: WorkText::Standard(Standard::Mit, "Copyright (c) 2023 Phosphor Icons"),
        url: "https://phosphoricons.com",
        purl: None,
    },
    // Its LICENSE says which folder this is, and that it has this licence alone.
    Work {
        inside: "android-activity",
        name: "GameActivity and GameTextInput (C++, with the native app glue)",
        version: Some(VersionLine {
            file: "README.md",
            before: "`androidx.games:games-activity:",
            after: "`",
        }),
        licence: "Apache-2.0",
        text: WorkText::Files(&["LICENSE-APACHE"]),
        url: "https://android.googlesource.com/platform/frameworks/opt/gamesdk",
        purl: None,
    },
    Work {
        inside: "parties-amf",
        name: "AMD Advanced Media Framework SDK (declarations of its headers)",
        version: None,
        licence: "MIT",
        text: WorkText::Files(&["LICENSE-AMD"]),
        url: "https://github.com/GPUOpen-LibrariesAndSDKs/AMF",
        purl: None,
    },
    Work {
        inside: "parties-nvcodec",
        name: "NVIDIA Video Codec SDK (declarations of its headers)",
        version: None,
        licence: "MIT",
        text: WorkText::Files(&["LICENSE-NVIDIA"]),
        url: "https://developer.nvidia.com/video-codec-sdk",
        purl: None,
    },
    Work {
        inside: "parties-identity",
        name: "BIP-39 English word list",
        version: None,
        licence: "MIT",
        text: WorkText::Standard(
            Standard::Mit,
            "Copyright (c) 2013 Marek Palatinus, Pavol Rusnak, Aaron Voisine, Sean Bowe",
        ),
        url: "https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki",
        purl: None,
    },
    // `sounds/generate.py` makes the cues, and names this instrument set as
    // its default. Three of the thirteen files come from the script's own synthesiser.
    Work {
        inside: "parties-audio",
        name: "Fluid (R3) General MIDI SoundFont (the cues are played with it)",
        version: None,
        licence: "MIT",
        text: WorkText::Standard(
            Standard::Mit,
            "Copyright (c) 2000-2002, 2008 Frank Wen\nCopyright (c) 2008 Toby Smithe",
        ),
        url: "https://packages.debian.org/source/stable/fluid-soundfont",
        purl: None,
    },
];
