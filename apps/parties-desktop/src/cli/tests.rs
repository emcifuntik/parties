//! The arguments the client takes and the ones it refuses.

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
    assert_eq!(run(&["--data-version"]), Ok(Invocation::DataVersion));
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
