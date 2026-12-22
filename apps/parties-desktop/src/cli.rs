//! The command line of `parties`, as a pure function of its arguments.
//!
//! A link (`parties://...`) is the one argument that is not an option: the
//! system passes it when the user opens a join link, and a second start
//! hands it to the client that already runs.

use std::path::PathBuf;

use parties_identity::LinkError;
use parties_update::desktop::{FORGET_IDENTITY_OPTION, START_WITH_SYSTEM_OPTION};

use crate::links;

/// What `--help` prints.
pub const HELP: &str = "\
Parties: voice, video and chat with the people you choose.

Usage: parties [OPTIONS] [parties://LINK]

A join link given here opens the join dialog with it. When Parties already
runs with the same data directory, the link is handed to it and this start
ends.

Options:
  --data-dir <DIR>        Keep everything (the database, the logs) in DIR
                          instead of the per-user application data folder.
                          A client with its own data directory changes
                          nothing of the system: no autostart entry, no
                          link handler.
  --position <X>,<Y>      Open the window there, in screen pixels.
  --no-activate           Open the window without taking the keyboard focus.
  --keystore <os|file>    Where identity keys are kept. `os` (the default)
                          is the credential store of the operating system.
                          `file` keeps them UNENCRYPTED in the data
                          directory, so that a trial leaves the real
                          keystore alone; it needs --data-dir and is
                          refused by release builds.
  --audio <system|speakers|none>
                          `none` runs on a silent microphone and speakers
                          nobody hears: no device of the machine is opened
                          and no sound is played. `speakers` plays on the
                          machine's speakers and opens no microphone: the
                          client is heard and never listens.
  --video <system|patterns|none>
                          `none` shares test patterns and runs on the
                          software codecs: no screen, no window and no
                          camera is captured, and the graphics card is not
                          asked to encode or decode. `patterns` shares the
                          same and runs on the codecs of the machine.
  --no-tray               No tray icon: closing the window quits.
  --no-hotkeys            No global shortcuts: the keyboard and the mouse
                          are not watched.
  --no-notifications      No notifications of the system.
  --no-autostart-change   Leave the system as it is: neither the autostart
                          entry nor the handler of parties:// links is
                          written or removed.
  --autostart             Says that the system started Parties at sign-in;
                          the autostart entry passes it. Only such a start
                          honours \"Start minimised\".
  --open-link <LINK>      What the system's link handler passes. It must be
                          the only thing on the command line: a link comes
                          from a web page, and nothing a page appends to it
                          is taken as an option.
  --start-with-system     Turn the setting \"Start with the system\" on. The
                          installer passes it when the user chose that.
  --forget-identity       Remove the keys of the identity of this data
                          directory from the credential store, and end,
                          without a window. The uninstaller passes it when
                          the user removes their data as well. An identity
                          that is removed comes back only with its recovery
                          phrase or its key.
  --verbose               Log at debug level.
  --renderer <wgpu|dx12>  Which of the toolkit's renderers draws the window.
                          `dx12` is its own Direct3D 12 renderer (Windows
                          only, and the default there); `wgpu` is the
                          default everywhere else.
  --log-memory            Log, every few seconds while the window draws,
                          what its renderer holds on the graphics card, and
                          the bytes on the heap in a build with the feature
                          `heap-count`.
  --mcp                   For tests, in a debug build with the feature
                          `mcp` only: serve the toolkit's MCP endpoint on
                          127.0.0.1 behind a token, through which a test
                          sees and drives the window. The clipboard, the
                          file dialogs, the file manager and the
                          notifications of the system are then not used:
                          the test plays their part. Implies
                          `--audio none`, whatever was asked, and
                          `--video none` unless another is asked for.
  -h, --help             Print this text.
  -V, --version           Print the version.
";

/// Where identity keys are kept, as asked for on the command line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeystoreArg {
    /// The credential store of the operating system.
    #[default]
    Os,
    /// Files in the data directory, unencrypted: for a trial.
    File,
}

/// Which audio devices the client runs on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioArg {
    /// The devices of the machine.
    #[default]
    System,
    /// The speakers of the machine and no microphone.
    Speakers,
    /// Synthetic, silent ones.
    None,
}

/// What the client shares and which codecs it runs on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoArg {
    /// The screens, windows and cameras of the machine, and its codecs.
    #[default]
    System,
    /// Test patterns, and the codecs of the machine.
    Patterns,
    /// Test patterns and the software codecs.
    None,
}

/// Which of the toolkit's renderers draws the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererArg {
    /// The wgpu renderer.
    Wgpu,
    /// lurq's own Direct3D 12 renderer.
    Dx12,
}

impl Default for RendererArg {
    /// lurq's Direct3D 12 renderer where there is one, on Windows: it
    /// holds far less memory for the same window
    /// (`docs/rust-rewrite/12-decisions.md`, D-33). The wgpu renderer
    /// everywhere else.
    fn default() -> Self {
        if cfg!(windows) {
            Self::Dx12
        } else {
            Self::Wgpu
        }
    }
}

/// A start of the client, as its arguments describe it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// `--data-dir`.
    pub data_dir: Option<PathBuf>,
    /// `--position`.
    pub position: Option<(i32, i32)>,
    /// `--no-activate`.
    pub no_activate: bool,
    /// `--keystore`.
    pub keystore: KeystoreArg,
    /// `--audio`.
    pub audio: AudioArg,
    /// `--video`.
    pub video: VideoArg,
    /// `--no-tray`.
    pub no_tray: bool,
    /// `--no-hotkeys`.
    pub no_hotkeys: bool,
    /// `--no-notifications`.
    pub no_notifications: bool,
    /// `--no-autostart-change`.
    pub no_autostart_change: bool,
    /// `--autostart`.
    pub autostart: bool,
    /// `--start-with-system`.
    pub start_with_system: bool,
    /// `--forget-identity`.
    pub forget_identity: bool,
    /// `--verbose`.
    pub verbose: bool,
    /// `--renderer`.
    pub renderer: RendererArg,
    /// `--log-memory`.
    pub log_memory: bool,
    /// `--mcp`.
    pub mcp: bool,
    /// The join link, checked. It holds a join code: it is never printed.
    pub link: Option<String>,
}

/// The link stays out of logs and test output.
impl core::fmt::Debug for Options {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Options")
            .field("data_dir", &self.data_dir)
            .field("position", &self.position)
            .field("no_activate", &self.no_activate)
            .field("keystore", &self.keystore)
            .field("audio", &self.audio)
            .field("video", &self.video)
            .field("no_tray", &self.no_tray)
            .field("no_hotkeys", &self.no_hotkeys)
            .field("no_notifications", &self.no_notifications)
            .field("no_autostart_change", &self.no_autostart_change)
            .field("autostart", &self.autostart)
            .field("start_with_system", &self.start_with_system)
            .field("forget_identity", &self.forget_identity)
            .field("verbose", &self.verbose)
            .field("renderer", &self.renderer)
            .field("log_memory", &self.log_memory)
            .field("mcp", &self.mcp)
            .field("link", &self.link.as_ref().map(|_| "..."))
            .finish()
    }
}

/// What the arguments ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Invocation {
    /// Print [`HELP`].
    Help,
    /// Print the version.
    Version,
    /// Run the client.
    Run(Box<Options>),
}

/// Why the arguments were not taken. No variant repeats a link.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    /// An option this client does not have.
    #[error("unknown option {0}")]
    UnknownOption(String),
    /// Something that is neither an option nor a link.
    #[error("unexpected argument: only a parties:// link may follow the options")]
    UnexpectedArgument,
    /// An option that needs a value came last.
    #[error("{0} needs a value")]
    MissingValue(&'static str),
    /// A value that is not one the option takes.
    #[error("{option} takes {expected}")]
    BadValue {
        /// The option.
        option: &'static str,
        /// What it takes.
        expected: &'static str,
    },
    /// More than one link.
    #[error("only one parties:// link can be opened at a time")]
    TwoLinks,
    /// A `parties:` argument that is not a join link.
    #[error("the link is not a join link: {0}")]
    Link(LinkError),
    /// `--open-link` with anything but its link.
    #[error("--open-link takes one link and nothing else on the command line")]
    OpenLinkAlone,
    /// `--keystore file` without `--data-dir`.
    #[error("--keystore file needs --data-dir: it keeps keys in the data directory")]
    FileKeystoreNeedsDataDir,
    /// `--keystore file` in a release build.
    #[error("--keystore file is refused by release builds: it keeps the identity key unencrypted")]
    FileKeystoreInRelease,
    /// `--mcp` in a build without the feature.
    #[error("--mcp needs a debug build with the feature `mcp`: this build cannot be driven")]
    McpNotBuilt,
    /// `--mcp` without `--data-dir`.
    #[error("--mcp needs --data-dir: a client a test drives does not run on the user's data")]
    McpNeedsDataDir,
}

/// Reads the arguments after the program's name.
///
/// # Errors
///
/// A [`CliError`]; `--help` and `--version` win over every error after
/// them, as they do in most programs.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Invocation, CliError> {
    let args: Vec<String> = args.into_iter().collect();
    if args.iter().any(|arg| arg == "--open-link") {
        // The system's link handler: the link is text of a web page, and a
        // page may try to end the quotes around it and append options.
        // So this option stands alone, or the start is refused.
        return match args.as_slice() {
            [option, link] if option == "--open-link" => Ok(Invocation::Run(Box::new(Options {
                link: Some(links::check(link).map_err(CliError::Link)?),
                ..Options::default()
            }))),
            _ => Err(CliError::OpenLinkAlone),
        };
    }
    let mut options = Options::default();
    let mut video_asked = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |option: &'static str| args.next().ok_or(CliError::MissingValue(option));
        match arg.as_str() {
            "-h" | "--help" => return Ok(Invocation::Help),
            "-V" | "--version" => return Ok(Invocation::Version),
            "--data-dir" => {
                let dir = value("--data-dir")?;
                if dir.is_empty() {
                    return Err(CliError::BadValue {
                        option: "--data-dir",
                        expected: "a directory",
                    });
                }
                options.data_dir = Some(PathBuf::from(dir));
            }
            "--position" => {
                let text = value("--position")?;
                options.position = Some(position(&text).ok_or(CliError::BadValue {
                    option: "--position",
                    expected: "<x>,<y> in screen pixels",
                })?);
            }
            "--keystore" => {
                options.keystore = match value("--keystore")?.as_str() {
                    "os" => KeystoreArg::Os,
                    "file" => KeystoreArg::File,
                    _ => {
                        return Err(CliError::BadValue {
                            option: "--keystore",
                            expected: "os or file",
                        });
                    }
                };
            }
            "--audio" => {
                options.audio = match value("--audio")?.as_str() {
                    "system" => AudioArg::System,
                    "speakers" => AudioArg::Speakers,
                    "none" => AudioArg::None,
                    _ => {
                        return Err(CliError::BadValue {
                            option: "--audio",
                            expected: "system, speakers or none",
                        });
                    }
                };
            }
            "--video" => {
                video_asked = true;
                options.video = match value("--video")?.as_str() {
                    "system" => VideoArg::System,
                    "patterns" => VideoArg::Patterns,
                    "none" => VideoArg::None,
                    _ => {
                        return Err(CliError::BadValue {
                            option: "--video",
                            expected: "system, patterns or none",
                        });
                    }
                };
            }
            "--renderer" => {
                options.renderer = match value("--renderer")?.as_str() {
                    "wgpu" => RendererArg::Wgpu,
                    "dx12" => RendererArg::Dx12,
                    _ => {
                        return Err(CliError::BadValue {
                            option: "--renderer",
                            expected: "wgpu or dx12",
                        });
                    }
                };
            }
            "--no-activate" => options.no_activate = true,
            "--no-tray" => options.no_tray = true,
            "--no-hotkeys" => options.no_hotkeys = true,
            "--no-notifications" => options.no_notifications = true,
            "--no-autostart-change" => options.no_autostart_change = true,
            "--autostart" => options.autostart = true,
            START_WITH_SYSTEM_OPTION => options.start_with_system = true,
            FORGET_IDENTITY_OPTION => options.forget_identity = true,
            "--verbose" => options.verbose = true,
            "--log-memory" => options.log_memory = true,
            "--mcp" => options.mcp = true,
            link if links::looks_like_link(link) => {
                if options.link.is_some() {
                    return Err(CliError::TwoLinks);
                }
                options.link = Some(links::check(link).map_err(CliError::Link)?);
            }
            option if option.starts_with('-') => {
                return Err(CliError::UnknownOption(option.to_owned()));
            }
            _ => return Err(CliError::UnexpectedArgument),
        }
    }
    if options.keystore == KeystoreArg::File && options.data_dir.is_none() {
        return Err(CliError::FileKeystoreNeedsDataDir);
    }
    if options.mcp && options.data_dir.is_none() {
        return Err(CliError::McpNeedsDataDir);
    }
    if options.mcp {
        // A driven client opens no device of the machine by itself: its
        // microphone, speakers, screens and cameras are the virtual ones of
        // a test. A trial of the capture asks for the screens by name.
        options.audio = AudioArg::None;
        if !video_asked {
            options.video = VideoArg::None;
        }
    }
    Ok(Invocation::Run(Box::new(options)))
}

/// `<x>,<y>`: two whole numbers, either of which may be negative (a
/// monitor to the left of the main one).
fn position(text: &str) -> Option<(i32, i32)> {
    let (x, y) = text.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Whether this build may keep keys in a file: a debug build may, a
/// release build may not. A file keystore holds the seed of the identity
/// key in the clear, which is right for a trial next to a debugger and
/// wrong for a user.
///
/// # Errors
///
/// [`CliError::FileKeystoreInRelease`].
pub const fn allow_keystore(keystore: KeystoreArg, debug_build: bool) -> Result<(), CliError> {
    match keystore {
        KeystoreArg::File if !debug_build => Err(CliError::FileKeystoreInRelease),
        KeystoreArg::Os | KeystoreArg::File => Ok(()),
    }
}

/// Whether this build serves MCP: only one built with the feature `mcp`,
/// which a release build refuses to compile with.
///
/// # Errors
///
/// [`CliError::McpNotBuilt`].
pub const fn allow_mcp(asked: bool, built: bool) -> Result<(), CliError> {
    if asked && !built {
        Err(CliError::McpNotBuilt)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> String {
        let server = parties_identity::SigningKey::from_seed(&[7; 32]).public_key();
        let hash = parties_identity::KeyHash::of(&server);
        format!("parties://voice.example.org:7800/j/7KQ2M-9X01T#h={hash}")
    }

    fn run(args: &[&str]) -> Result<Invocation, CliError> {
        parse(args.iter().map(|arg| (*arg).to_owned()))
    }

    fn options(args: &[&str]) -> Options {
        match run(args) {
            Ok(Invocation::Run(options)) => *options,
            other => panic!("a run: {other:?}"),
        }
    }

    #[test]
    fn no_argument_is_a_plain_run() {
        assert_eq!(options(&[]), Options::default());
    }

    #[test]
    fn what_the_installer_passes_is_read() {
        let options = options(&["--start-with-system"]);
        assert!(options.start_with_system && !options.forget_identity);
        let options = self::options(&["--forget-identity"]);
        assert!(options.forget_identity && !options.start_with_system);
        for option in ["--start-with-system", "--forget-identity"] {
            assert!(HELP.contains(option), "{option}");
            // A link from the system comes alone, whatever it holds.
            assert!(run(&["--open-link", &link(), option]).is_err());
        }
    }

    #[test]
    fn every_option_of_a_trial_is_read() {
        let options = options(&[
            "--data-dir",
            "trial",
            "--position",
            "-1920, 40",
            "--no-activate",
            "--keystore",
            "file",
            "--audio",
            "none",
            "--video",
            "none",
            "--no-tray",
            "--no-hotkeys",
            "--no-notifications",
            "--no-autostart-change",
            "--verbose",
            "--log-memory",
            "--renderer",
            "dx12",
        ]);
        assert_eq!(options.data_dir, Some(PathBuf::from("trial")));
        assert_eq!(options.position, Some((-1920, 40)));
        assert!(options.no_activate && options.no_tray && options.no_hotkeys);
        assert!(options.no_autostart_change && options.verbose && options.log_memory);
        assert!(options.no_notifications);
        assert!(!options.autostart);
        assert_eq!(options.keystore, KeystoreArg::File);
        assert_eq!(options.audio, AudioArg::None);
        assert_eq!(options.video, VideoArg::None);
        assert_eq!(options.renderer, RendererArg::Dx12);
    }

    #[test]
    fn the_window_is_drawn_by_the_toolkits_direct3d_on_windows_unless_asked() {
        let renderer = options(&[]).renderer;
        if cfg!(windows) {
            assert_eq!(renderer, RendererArg::Dx12);
        } else {
            assert_eq!(renderer, RendererArg::Wgpu);
        }
        assert_eq!(options(&["--renderer", "wgpu"]).renderer, RendererArg::Wgpu);
    }

    #[test]
    fn the_speakers_can_be_asked_for_without_a_microphone() {
        assert_eq!(options(&[]).audio, AudioArg::System);
        assert_eq!(options(&["--audio", "speakers"]).audio, AudioArg::Speakers);
        assert_eq!(
            run(&["--audio", "microphone"]),
            Err(CliError::BadValue {
                option: "--audio",
                expected: "system, speakers or none",
            })
        );
    }

    #[test]
    fn the_video_of_a_trial_is_asked_for_like_its_audio() {
        // The machine is the normal run.
        assert_eq!(options(&[]).video, VideoArg::System);
        assert_eq!(options(&["--video", "system"]).video, VideoArg::System);
        // Like `--audio none`, it needs neither a data directory nor a
        // debug build: it opens less of the machine, not more.
        assert_eq!(options(&["--video", "none"]).video, VideoArg::None);
        assert_eq!(options(&["--video", "patterns"]).video, VideoArg::Patterns);
        assert_eq!(run(&["--video"]), Err(CliError::MissingValue("--video")));
        assert_eq!(
            run(&["--video", "screen"]),
            Err(CliError::BadValue {
                option: "--video",
                expected: "system, patterns or none",
            })
        );
        // A link of a web page cannot ask for it.
        assert_eq!(
            run(&["--open-link", &link(), "--video", "none"]),
            Err(CliError::OpenLinkAlone)
        );
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(run(&["--help"]), Ok(Invocation::Help));
        assert_eq!(run(&["-h", "--nonsense"]), Ok(Invocation::Help));
        assert_eq!(run(&["--no-tray", "-V"]), Ok(Invocation::Version));
        assert_eq!(run(&["--version"]), Ok(Invocation::Version));
    }

    #[test]
    fn the_help_names_every_option() {
        for option in [
            "--data-dir",
            "--position",
            "--no-activate",
            "--keystore",
            "--audio",
            "--video",
            "--no-tray",
            "--no-hotkeys",
            "--no-notifications",
            "--no-autostart-change",
            "--autostart",
            "--open-link",
            "--verbose",
            "--log-memory",
            "--renderer",
            "--mcp",
            "--help",
            "--version",
        ] {
            assert!(HELP.contains(option), "{option}");
        }
    }

    #[test]
    fn what_is_not_an_option_is_refused() {
        assert_eq!(
            run(&["--frobnicate"]),
            Err(CliError::UnknownOption("--frobnicate".to_owned()))
        );
        assert_eq!(run(&["party.txt"]), Err(CliError::UnexpectedArgument));
        assert_eq!(
            run(&["--data-dir"]),
            Err(CliError::MissingValue("--data-dir"))
        );
        assert!(matches!(
            run(&["--data-dir", ""]),
            Err(CliError::BadValue { .. })
        ));
        for position in ["10", "10;20", "a,b", "1,2,3", ""] {
            assert!(
                matches!(
                    run(&["--position", position]),
                    Err(CliError::BadValue { .. })
                ),
                "{position}"
            );
        }
        assert!(matches!(
            run(&["--keystore", "memory"]),
            Err(CliError::BadValue { .. })
        ));
        assert!(matches!(
            run(&["--audio", "loud"]),
            Err(CliError::BadValue { .. })
        ));
        assert!(matches!(
            run(&["--renderer", "vulkan"]),
            Err(CliError::BadValue { .. })
        ));
    }

    #[test]
    fn a_link_is_taken_once_and_only_when_it_is_one() {
        let link = link();
        let with_link = options(&["--no-tray", &link]);
        assert_eq!(with_link.link.as_deref(), Some(link.as_str()));
        assert_eq!(run(&[&link, &link]), Err(CliError::TwoLinks));
        assert!(matches!(run(&["parties://"]), Err(CliError::Link(_))));
        // The scheme in capitals is a link too, and so is one without a
        // code; a link without the server's key is not.
        assert!(run(&[&link.replace("parties://", "PARTIES://")]).is_ok());
        assert!(run(&[&link.replace("/j/7KQ2M-9X01T", "")]).is_ok());
        assert!(matches!(
            run(&["parties://voice.example.org:7800/j/7KQ2M-9X01T"]),
            Err(CliError::Link(LinkError::MissingKey))
        ));
    }

    #[test]
    fn the_link_handler_passes_a_link_and_nothing_a_page_appended() {
        let link = link();
        let opened = options(&["--open-link", &link]);
        assert_eq!(opened.link.as_deref(), Some(link.as_str()));
        assert_eq!(
            Options {
                link: None,
                ..opened
            },
            Options::default(),
            "nothing but the link is set"
        );
        // A page ended the quotes and appended options: refused whole.
        let lines: [&[&str]; 6] = [
            &["--open-link", &link, "--data-dir", r"\evil\share"],
            &["--open-link", &link, "--keystore", "file"],
            &["--no-tray", "--open-link", &link],
            &["--open-link"],
            &["--open-link", &link, "--help"],
            &["--help", "--open-link", &link],
        ];
        for line in lines {
            assert_eq!(run(line), Err(CliError::OpenLinkAlone), "{line:?}");
        }
        assert!(matches!(
            run(&["--open-link", "https://example.org/"]),
            Err(CliError::Link(_))
        ));
        assert!(matches!(
            run(&["--open-link", "--data-dir"]),
            Err(CliError::Link(_))
        ));
    }

    #[test]
    fn the_link_is_never_printed() {
        let options = options(&[&link()]);
        let printed = format!("{options:?}");
        assert!(!printed.contains("7KQ2M"), "{printed}");
        assert!(!printed.contains("example.org"), "{printed}");
        let refused = run(&["parties://voice.example.org/j/SECRETCODE"]).unwrap_err();
        assert!(!refused.to_string().contains("SECRETCODE"), "{refused}");
    }

    #[test]
    fn a_file_keystore_is_for_a_trial_in_a_debug_build() {
        assert_eq!(
            run(&["--keystore", "file"]),
            Err(CliError::FileKeystoreNeedsDataDir)
        );
        assert_eq!(allow_keystore(KeystoreArg::File, true), Ok(()));
        assert_eq!(
            allow_keystore(KeystoreArg::File, false),
            Err(CliError::FileKeystoreInRelease)
        );
        assert_eq!(allow_keystore(KeystoreArg::Os, false), Ok(()));
        assert_eq!(allow_keystore(KeystoreArg::Os, true), Ok(()));
    }

    #[test]
    fn a_driven_client_has_its_own_data_and_a_build_made_for_it() {
        assert_eq!(run(&["--mcp"]), Err(CliError::McpNeedsDataDir));
        assert!(options(&["--data-dir", "trial", "--mcp"]).mcp);
        // No microphone and no speakers, whatever else the line asks for;
        // the screens only when it does.
        let driven = options(&["--data-dir", "t", "--mcp", "--audio", "system"]);
        assert_eq!(driven.audio, AudioArg::None);
        assert_eq!(driven.video, VideoArg::None);
        for (asked, video) in [
            ("none", VideoArg::None),
            ("patterns", VideoArg::Patterns),
            ("system", VideoArg::System),
        ] {
            let driven = options(&["--video", asked, "--data-dir", "t", "--mcp"]);
            assert_eq!(driven.video, video);
        }
        assert!(!options(&["--data-dir", "trial"]).mcp);
        assert_eq!(allow_mcp(true, false), Err(CliError::McpNotBuilt));
        assert_eq!(allow_mcp(true, true), Ok(()));
        assert_eq!(allow_mcp(false, false), Ok(()));
        // The system's link handler cannot ask for it.
        assert_eq!(
            run(&["--open-link", &link(), "--mcp"]),
            Err(CliError::OpenLinkAlone)
        );
    }
}
