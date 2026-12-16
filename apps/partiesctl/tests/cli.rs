//! The grammar of the command line: every command with its options, the
//! mistakes a person makes, and the help of every level.
//!
//! Nothing here touches a file, the environment of the process or the
//! network: `cli::parse` is a pure function of its arguments.

use core::time::Duration;
use std::path::PathBuf;

use parties_core::NamedKey;
use parties_identity::{Host, JoinLink, SigningKey};
use parties_perm::Permissions;
use parties_proto::v2;
use partiesctl::cli::{self, DEFAULT_TIMEOUT, Parsed, UsageError};
use partiesctl::command::{
    AddressRange, AuditQuery, AuditTargetFilter, ChannelEdit, Command, IdentitySource, Invocation,
    JoinSecret, NewBan, NewChannel, NewRole, OverwriteTarget, PermissionEdit, RoleEdit, RoleRef,
    Source, Target,
};
use partiesctl::settings::{LimitName, SettingKey, SettingValue};
use partiesctl::text::Moment;

const NO_ENV: &dyn Fn(&str) -> Option<String> = &|_| None;

fn parse_with(args: &[&str], env: &dyn Fn(&str) -> Option<String>) -> Result<Parsed, UsageError> {
    cli::parse(
        core::iter::once("partiesctl").chain(args.iter().copied()),
        env,
    )
}

/// Parses a command line that names a server and an identity.
fn invocation(args: &[&str]) -> Invocation {
    let mut all = vec!["--server", "voice.example.org", "--identity", "admin.key"];
    all.extend_from_slice(args);
    match parse_with(&all, NO_ENV) {
        Ok(Parsed::Run(invocation)) => *invocation,
        other => panic!("{args:?} did not parse to a command: {other:?}"),
    }
}

fn command(args: &[&str]) -> Command {
    invocation(args).command
}

/// The text of the usage error of a command line that names a server and
/// an identity.
fn refused(args: &[&str]) -> String {
    let mut all = vec!["--server", "voice.example.org", "--identity", "admin.key"];
    all.extend_from_slice(args);
    match parse_with(&all, NO_ENV) {
        Err(UsageError(text)) => text,
        other => panic!("{args:?} was not refused: {other:?}"),
    }
}

fn key() -> String {
    SigningKey::from_seed(&[7; 32]).public_key().to_string()
}

/// A join code: the server at 192.0.2.7 with the key of [`key`], and a
/// secret unless `secret` is `None`.
fn join_code_with(secret: Option<&str>) -> JoinLink {
    JoinLink::new(
        Host::parse("192.0.2.7").expect("a host"),
        7801,
        secret.map(|secret| secret.parse().expect("a secret")),
        SigningKey::from_seed(&[7; 32]).public_key(),
    )
    .expect("a port above zero")
}

/// A join code of the form before this one: Base32 in groups of five,
/// with the whole key.
const EARLIER_CODE: &str = "17000-0G73S-W3SVH-A4YG0-XEMJK-CCFH9-RMGAQ-VTN0Y-RK5V2-ZK5A7-ETQBX-FKVJ9-11XTK-92H3D-4B0KN-W9XT";

/// A whole join code, as a person is handed one.
fn join_code() -> String {
    join_code_with(Some("7KQ2M-9X01T"))
        .to_code()
        .as_str()
        .to_owned()
}

// ---------------------------------------------------------------------
// Connecting
// ---------------------------------------------------------------------

#[test]
fn the_form_of_the_document_parses() {
    let link = format!("parties://voice.example.org:7800#k={}", key());
    let parsed = parse_with(
        &["--server", &link, "--identity", "admin.key", "status"],
        NO_ENV,
    );
    let Ok(Parsed::Run(invocation)) = parsed else {
        panic!("not a command: {parsed:?}");
    };
    assert_eq!(invocation.command, Command::Status);
    let Some(Target::Server(server)) = &invocation.options.server else {
        panic!("no server");
    };
    assert_eq!(server.host.name(), Some("voice.example.org"));
    assert_eq!(server.port, 7800);
    // The whole key of the link is kept as its hash.
    assert_eq!(
        server.key,
        Some(NamedKey::Hash(parties_identity::KeyHash::of(
            &SigningKey::from_seed(&[7; 32]).public_key()
        )))
    );
    assert_eq!(
        invocation.options.identity,
        Some(IdentitySource::KeyFile(PathBuf::from("admin.key")))
    );
    // The defaults.
    let options = &invocation.options;
    assert!(!options.json && !options.trust_on_first_use);
    assert_eq!(options.timeout, DEFAULT_TIMEOUT);
    assert_eq!(options.reason, "");
    assert_eq!(options.join, None);
    assert_eq!(options.display_name, None);
    assert_eq!(options.known_servers, None);
}

#[test]
fn the_shared_options_stand_before_or_after_the_command() {
    let before = invocation(&[
        "--json",
        "--reason",
        "spam",
        "--timeout",
        "5s",
        "--trust-on-first-use",
        "--known-servers",
        "known",
        "--display-name",
        "Ops",
        "member",
        "kick",
        "42",
    ]);
    let after = invocation(&[
        "member",
        "kick",
        "42",
        "--json",
        "--reason",
        "spam",
        "--timeout",
        "5s",
        "--trust-on-first-use",
        "--known-servers",
        "known",
        "--display-name",
        "Ops",
    ]);
    assert_eq!(before, after);
    assert_eq!(before.command, Command::MemberKick { id: 42 });
    let options = before.options;
    assert!(options.json && options.trust_on_first_use);
    assert_eq!(options.reason, "spam");
    assert_eq!(options.timeout, Duration::from_secs(5));
    assert_eq!(options.known_servers, Some(PathBuf::from("known")));
    assert_eq!(options.display_name.as_deref(), Some("Ops"));

    // The server and the identity may follow the command too.
    let parsed = parse_with(
        &["role", "list", "--identity", "k", "--server", "[::1]:7900"],
        NO_ENV,
    );
    let Ok(Parsed::Run(invocation)) = parsed else {
        panic!("not a command: {parsed:?}");
    };
    let Some(Target::Server(server)) = invocation.options.server else {
        panic!("no server");
    };
    assert_eq!(
        (server.host.to_string().as_str(), server.port),
        ("[::1]", 7900)
    );
}

#[test]
fn the_environment_stands_in_for_missing_options() {
    let env = |name: &str| match name {
        "PARTIESCTL_SERVER" => Some("voice.example.org:7900".to_owned()),
        "PARTIESCTL_IDENTITY" => Some("env.key".to_owned()),
        "PARTIESCTL_KNOWN_SERVERS" => Some("env-known".to_owned()),
        "PARTIESCTL_JOIN_CODE" => Some(join_code()),
        _ => None,
    };
    let Ok(Parsed::Run(from_env)) = parse_with(&["status"], &env) else {
        panic!("not a command");
    };
    let Some(Target::Server(server)) = &from_env.options.server else {
        panic!("no server");
    };
    assert_eq!(server.port, 7900);
    assert_eq!(
        from_env.options.identity,
        Some(IdentitySource::KeyFile(PathBuf::from("env.key")))
    );
    assert_eq!(
        from_env.options.known_servers,
        Some(PathBuf::from("env-known"))
    );
    assert!(matches!(
        from_env.options.join,
        Some(JoinSecret::Code(Source::Given(_)))
    ));

    // An argument wins over the environment.
    let Ok(Parsed::Run(mixed)) = parse_with(
        &[
            "--server",
            "other.example.org",
            "--identity",
            "arg.key",
            "--known-servers",
            "arg-known",
            "--join-code-stdin",
            "status",
        ],
        &env,
    ) else {
        panic!("not a command");
    };
    let Some(Target::Server(server)) = &mixed.options.server else {
        panic!("no server");
    };
    assert_eq!(server.host.name(), Some("other.example.org"));
    assert_eq!(
        mixed.options.identity,
        Some(IdentitySource::KeyFile(PathBuf::from("arg.key")))
    );
    assert_eq!(
        mixed.options.known_servers,
        Some(PathBuf::from("arg-known"))
    );
    assert_eq!(mixed.options.join, Some(JoinSecret::Code(Source::Stdin)));

    // An empty variable is no variable.
    let empty = |_: &str| Some(String::new());
    let Err(UsageError(text)) = parse_with(&["status"], &empty) else {
        panic!("not refused");
    };
    assert!(text.contains("no server"));

    // A bad value in the environment names its variable, not its content.
    let bad = |name: &str| {
        (name == "PARTIESCTL_SERVER").then(|| "https://x/j/SECRETCODE-TOO-LONG".to_owned())
    };
    let Err(UsageError(text)) = parse_with(&["--identity", "k", "status"], &bad) else {
        panic!("not refused");
    };
    assert!(text.contains("PARTIESCTL_SERVER") && !text.contains("SECRETCODE"));
}

#[test]
fn a_command_needs_a_server_and_an_identity_unless_it_is_local() {
    let Err(UsageError(text)) = parse_with(&["--identity", "k", "status"], NO_ENV) else {
        panic!("not refused");
    };
    assert!(text.contains("no server") && text.contains("PARTIESCTL_SERVER"));
    let Err(UsageError(text)) = parse_with(&["--server", "voice.example.org", "status"], NO_ENV)
    else {
        panic!("not refused");
    };
    assert!(text.contains("no identity") && text.contains("identity new"));

    // The local commands need neither, or the identity alone.
    for (args, expected) in [
        (vec!["permissions"], Command::Permissions),
        (
            vec!["identity", "new", "admin.key"],
            Command::IdentityNew {
                path: PathBuf::from("admin.key"),
            },
        ),
        (
            vec!["--identity", "admin.key", "identity", "show"],
            Command::IdentityShow,
        ),
    ] {
        let Ok(Parsed::Run(invocation)) = parse_with(&args, NO_ENV) else {
            panic!("{args:?} is not a command");
        };
        assert_eq!(invocation.command, expected);
        assert_eq!(invocation.options.server, None);
    }
    let Err(UsageError(text)) = parse_with(&["identity", "show"], NO_ENV) else {
        panic!("not refused");
    };
    assert!(text.contains("no identity"));
}

#[test]
fn the_identity_and_the_server_have_two_forms_each_and_one_at_a_time() {
    let Ok(Parsed::Run(invocation)) =
        parse_with(&["--local", "--client-data", "data", "status"], NO_ENV)
    else {
        panic!("not a command");
    };
    assert_eq!(
        invocation.options.server,
        Some(Target::Local { data_dir: None })
    );
    assert_eq!(
        invocation.options.identity,
        Some(IdentitySource::ClientData(PathBuf::from("data")))
    );
    assert!(refused(&["--local", "status"]).contains("--server and --local"));
    assert!(refused(&["--client-data", "data", "status"]).contains("--identity and --client-data"));
}

#[test]
fn the_local_server_is_found_by_its_data_directory_and_takes_no_other_credential() {
    // The data directory: before or after the command, as every option.
    for args in [
        [
            "--local",
            "--server-data",
            "srv",
            "--identity",
            "k",
            "status",
        ],
        [
            "status",
            "--identity",
            "k",
            "--server-data",
            "srv",
            "--local",
        ],
    ] {
        let Ok(Parsed::Run(invocation)) = parse_with(&args, NO_ENV) else {
            panic!("{args:?} is not a command");
        };
        assert_eq!(
            invocation.options.server,
            Some(Target::Local {
                data_dir: Some(PathBuf::from("srv"))
            })
        );
    }
    let refuse = |args: &[&str]| match parse_with(args, NO_ENV) {
        Err(UsageError(text)) => text,
        other => panic!("{args:?} was not refused: {other:?}"),
    };
    // The directory of --local without --local means nothing.
    let text = refuse(&[
        "--server",
        "h",
        "--identity",
        "k",
        "--server-data",
        "srv",
        "status",
    ]);
    assert!(text.contains("--server-data"), "{text}");
    // An identity is needed, as for every command that talks to a server.
    assert!(refuse(&["--local", "status"]).contains("no identity"));
    // The local token is the join credential: no second one, and none is
    // repeated in the refusal.
    let code = join_code();
    for extra in [
        vec!["--join-code", code.as_str()],
        vec!["--join-code-stdin"],
        vec!["--password-stdin"],
    ] {
        let mut args = vec!["--local", "--identity", "k"];
        args.extend(extra);
        args.push("status");
        let text = refuse(&args);
        assert!(text.contains("--local takes no join code"), "{text}");
        assert!(!text.contains(&code[..11]), "{text}");
    }
    // One from the environment is for the other servers: it is not used,
    // and it is no contradiction.
    let env = |name: &str| (name == cli::ENV_JOIN_CODE).then(join_code);
    let Ok(Parsed::Run(invocation)) = parse_with(&["--local", "--identity", "k", "status"], &env)
    else {
        panic!("not a command");
    };
    assert_eq!(invocation.options.join, None);
    // There is no option and no variable that carries the local token: it
    // comes from the data directory and from nowhere else.
    for attempt in ["--local-token", "--token"] {
        let text = refuse(&["--local", "--identity", "k", attempt, "aa", "status"]);
        assert!(text.contains("unexpected argument"), "{text}");
    }
}

#[test]
fn a_bad_server_is_refused_without_repeating_it() {
    for server in [
        "https://voice.example.org",
        "voice.example.org:0",
        "voice.example.org:70000",
        "parties://voice.example.org/j/SECRETCODE-TOO-LONG",
        "parties://voice.example.org:7800#k=nonsense",
    ] {
        let Err(UsageError(text)) =
            parse_with(&["--server", server, "--identity", "k", "status"], NO_ENV)
        else {
            panic!("{server} was not refused");
        };
        assert!(text.contains("--server"), "{text}");
        assert!(!text.contains("SECRETCODE"), "{text}");
    }
}

#[test]
fn a_join_code_is_a_server_and_a_mistyped_one_is_told_as_that() {
    let whole = join_code_with(Some("7KQ2M-9X01T"));
    let code = join_code();
    // As printed, as a message wrapped and padded it, and as its link:
    // the same server, with the hash of its key and the secret of a
    // first contact.
    for spelling in [
        code.clone(),
        format!("{}\n{}=", &code[..17], &code[17..]),
        whole.to_uri().as_str().to_owned(),
    ] {
        let Ok(Parsed::Run(invocation)) = parse_with(
            &["--server", &spelling, "--identity", "k", "status"],
            NO_ENV,
        ) else {
            panic!("not a command");
        };
        let Some(Target::Server(server)) = invocation.options.server else {
            panic!("no server");
        };
        assert_eq!(server.host.to_string(), "192.0.2.7");
        assert_eq!(server.port, 7801);
        assert_eq!(server.key, Some(NamedKey::Hash(*whole.key_hash())));
        assert_eq!(server.join_code.as_ref(), whole.join_code());
        // It does not print.
        assert!(!format!("{server:?}").contains("7KQ2M"));
    }
    // The code that only says where the server is: a server, no secret.
    let bare = join_code_with(None).to_code();
    let Ok(Parsed::Run(invocation)) =
        parse_with(&["--server", &bare, "--identity", "k", "status"], NO_ENV)
    else {
        panic!("not a command");
    };
    let Some(Target::Server(server)) = invocation.options.server else {
        panic!("no server");
    };
    assert_eq!(server.key, Some(NamedKey::Hash(*whole.key_hash())));
    assert_eq!(server.join_code, None);

    // One wrong character: a typing mistake in a join code, not a bad
    // address; and the text is not repeated.
    let mut mistyped = code.clone().into_bytes();
    let at = mistyped.len() / 2;
    mistyped[at] = if mistyped[at] == b'A' { b'B' } else { b'A' };
    let mistyped = String::from_utf8(mistyped).expect("ASCII");
    let Err(UsageError(text)) = parse_with(
        &["--server", &mistyped, "--identity", "k", "status"],
        NO_ENV,
    ) else {
        panic!("a mistyped code was not refused");
    };
    assert!(text.contains("--server: not a join code"), "{text}");
    assert!(text.contains("typing mistake"), "{text}");
    assert!(!text.contains(&mistyped[..11]), "{text}");

    // The code of the form before this one, in groups of five: told for
    // what it is, and not repeated.
    let Err(UsageError(text)) = parse_with(
        &["--server", EARLIER_CODE, "--identity", "k", "status"],
        NO_ENV,
    ) else {
        panic!("a code of the earlier form was not refused");
    };
    assert!(text.contains("--server: not a join code"), "{text}");
    assert!(text.contains("earlier form"), "{text}");
    assert!(text.contains("ask for a new one"), "{text}");
    assert!(!text.contains("W3SVH"), "{text}");
}

#[test]
fn the_join_credential_comes_from_one_place() {
    let whole = join_code();
    let code = |args: &[&str]| invocation(args).options.join;
    // The whole join code, as it is handed on or as a message wrapped
    // it, or its link.
    for spelling in [
        whole.clone(),
        format!("  {} {}\r\n", &whole[..9], &whole[9..]),
        join_code_with(Some("7KQ2M-9X01T"))
            .to_uri()
            .as_str()
            .to_owned(),
    ] {
        assert_eq!(
            code(&["--join-code", &spelling, "status"]),
            Some(JoinSecret::Code(Source::Given(join_code_with(Some(
                "7KQ2M-9X01T"
            )))))
        );
    }
    assert_eq!(
        code(&["--join-code-stdin", "status"]),
        Some(JoinSecret::Code(Source::Stdin))
    );
    assert_eq!(
        code(&["--password-stdin", "status"]),
        Some(JoinSecret::Password(Source::Stdin))
    );
    for both in [
        ["--join-code", whole.as_str(), "--join-code-stdin"].as_slice(),
        ["--join-code-stdin", "--password-stdin"].as_slice(),
        ["--join-code", whole.as_str(), "--password-stdin"].as_slice(),
    ] {
        let mut args = both.to_vec();
        args.push("status");
        assert!(refused(&args).contains("exclude one another"));
    }
    // A code that is none is refused without being repeated.
    let text = refused(&["--join-code", "SECRETCODE-TOO-LONG", "status"]);
    assert!(text.contains("--join-code") && !text.contains("SECRETCODE"));
    // The ten characters that were a join code once are none any more,
    // and the refusal says what a join code is now.
    let text = refused(&["--join-code", "7KQ2M-9X01T", "status"]);
    assert!(text.contains("--join-code: not a join code"), "{text}");
    assert!(text.contains("older version"), "{text}");
    assert!(text.contains("ask for a new one"), "{text}");
    assert!(!text.contains("7KQ2M"), "{text}");
    // Nor is the code of the form after that one, in Base32 with the
    // whole key: it has a sentence of its own.
    let text = refused(&["--join-code", EARLIER_CODE, "status"]);
    assert!(text.contains("--join-code: not a join code"), "{text}");
    assert!(text.contains("earlier form"), "{text}");
    assert!(!text.contains("older version"), "{text}");
    assert!(!text.contains("W3SVH"), "{text}");
    // A code without a secret admits nobody.
    let bare = join_code_with(None).to_code();
    let text = refused(&["--join-code", &bare, "status"]);
    assert!(text.contains("holds no secret"), "{text}");

    // A join code names its server: `--server` can be left out with it,
    // and not without it.
    for args in [
        vec!["--join-code", whole.as_str(), "--identity", "k", "status"],
        vec!["--join-code-stdin", "--identity", "k", "status"],
    ] {
        let Ok(Parsed::Run(invocation)) = parse_with(&args, NO_ENV) else {
            panic!("{args:?} is not a command");
        };
        assert_eq!(invocation.options.server, None);
        assert!(matches!(invocation.options.join, Some(JoinSecret::Code(_))));
        assert!(!format!("{invocation:?}").contains("7KQ2M"));
        assert!(!format!("{invocation:?}").contains(&whole[..11]));
    }
    let Err(UsageError(text)) = parse_with(&["--identity", "k", "status"], NO_ENV) else {
        panic!("not refused");
    };
    assert!(text.contains("no server"), "{text}");
    let Err(UsageError(text)) =
        parse_with(&["--password-stdin", "--identity", "k", "status"], NO_ENV)
    else {
        panic!("not refused");
    };
    assert!(
        text.contains("no server"),
        "a password names no server: {text}"
    );

    // The password from the environment; never from an argument.
    let env = |name: &str| (name == "PARTIESCTL_JOIN_PASSWORD").then(|| "hunter2".to_owned());
    let Ok(Parsed::Run(invocation)) = parse_with(
        &["--server", "voice.example.org", "--identity", "k", "status"],
        &env,
    ) else {
        panic!("not a command");
    };
    assert!(matches!(
        invocation.options.join,
        Some(JoinSecret::Password(Source::Given(_)))
    ));
    assert!(
        !format!("{invocation:?}").contains("hunter2"),
        "a secret does not print"
    );
    assert!(refused(&["--password", "hunter2", "status"]).contains("--password"));
    let both = |name: &str| match name {
        "PARTIESCTL_JOIN_PASSWORD" => Some("hunter2".to_owned()),
        "PARTIESCTL_JOIN_CODE" => Some(join_code()),
        _ => None,
    };
    let Err(UsageError(text)) = parse_with(
        &["--server", "voice.example.org", "--identity", "k", "status"],
        &both,
    ) else {
        panic!("not refused");
    };
    assert!(text.contains("both set") && !text.contains("hunter2"));
}

/// The first owner comes in with the join code the server prints: there
/// is no command, no option and no variable for a claim of ownership.
#[test]
fn there_is_no_command_that_claims_a_server() {
    for args in [
        ["owner", "claim"].as_slice(),
        ["owner", "claim", "--token-stdin"].as_slice(),
        ["owner"].as_slice(),
        ["--token-stdin", "status"].as_slice(),
    ] {
        let text = refused(args);
        assert!(
            text.contains("unrecognized subcommand") || text.contains("unexpected argument"),
            "{args:?}: {text}"
        );
    }
    let Ok(Parsed::Print(help)) = parse_with(&["--help"], NO_ENV) else {
        panic!("no help");
    };
    assert!(!help.contains("claim") && !help.contains("CLAIM"), "{help}");
}

#[test]
fn standard_input_carries_one_secret() {
    assert!(
        refused(&["--join-code-stdin", "settings", "password", "--stdin"]).contains("one secret")
    );
    assert_eq!(
        command(&[
            "--join-code",
            &join_code(),
            "settings",
            "password",
            "--stdin"
        ]),
        Command::SettingsPassword {
            password: Source::Stdin,
            revision: None
        }
    );
}

// ---------------------------------------------------------------------
// The commands
// ---------------------------------------------------------------------

#[test]
fn status_and_stats() {
    assert_eq!(command(&["status"]), Command::Status);
    assert_eq!(command(&["stats"]), Command::Stats);
}

#[test]
fn settings_commands() {
    assert_eq!(
        command(&["settings", "get"]),
        Command::SettingsGet { key: None }
    );
    assert_eq!(
        command(&["settings", "show", "join_policy"]),
        Command::SettingsGet {
            key: Some(SettingKey::JoinPolicy)
        }
    );
    assert_eq!(
        command(&[
            "settings",
            "set",
            "name",
            "Night Shift",
            "join_policy",
            "join_code",
            "afk_timeout_seconds",
            "5m",
            "pictures_enabled",
            "false",
            "default_channel_id",
            "none",
            "--revision",
            "7",
        ]),
        Command::SettingsSet {
            changes: vec![
                (SettingKey::Name, SettingValue::Text("Night Shift".into())),
                (
                    SettingKey::JoinPolicy,
                    SettingValue::JoinPolicy(v2::JoinPolicy::JoinCode)
                ),
                (SettingKey::AfkTimeout, SettingValue::Number(300)),
                (SettingKey::PicturesEnabled, SettingValue::Flag(false)),
                (SettingKey::DefaultChannel, SettingValue::Channel(0)),
            ],
            revision: Some(7),
        }
    );
    // Every key is settable by its name.
    for key in SettingKey::ALL {
        let value = match key.kind() {
            partiesctl::settings::SettingKind::JoinPolicy => "open",
            partiesctl::settings::SettingKind::Visibility => "off",
            partiesctl::settings::SettingKind::Flag => "true",
            _ => "1",
        };
        let Command::SettingsSet { changes, .. } = command(&["settings", "set", key.name(), value])
        else {
            panic!("not a set");
        };
        assert_eq!(changes[0].0, *key);
    }
    assert_eq!(
        command(&[
            "settings",
            "password",
            "--file",
            "pw.txt",
            "--revision",
            "3"
        ]),
        Command::SettingsPassword {
            password: Source::File(PathBuf::from("pw.txt")),
            revision: Some(3)
        }
    );
    assert_eq!(
        command(&[
            "settings",
            "new-members",
            "--period",
            "10m",
            "--require-role",
            "true",
            "--restricted",
            "AttachFiles,EmbedLinks",
        ]),
        Command::SettingsNewMembers {
            period_ms: Some(600_000),
            require_role: Some(true),
            restricted: Some(Permissions::ATTACH_FILES | Permissions::EMBED_LINKS),
            revision: None,
        }
    );
    assert_eq!(
        command(&[
            "settings",
            "caps",
            "--cap",
            "max_video_height=1080",
            "--cap",
            "max_upload_size=none",
        ]),
        Command::SettingsCaps {
            caps: vec![
                (LimitName::MaxVideoHeight, Some(1080)),
                (LimitName::MaxUploadSize, None)
            ],
            revision: None,
        }
    );
}

#[test]
fn settings_mistakes() {
    assert!(refused(&["settings", "get", "colour"]).contains("`colour` is not a setting"));
    assert!(refused(&["settings", "set", "name"]).contains("2 values required"));
    assert!(refused(&["settings", "set", "name", "A", "description"]).contains("has no value"));
    assert!(refused(&["settings", "set", "nme", "A"]).contains("`nme` is not a setting"));
    assert!(refused(&["settings", "set", "max_members", "many"]).contains("a number"));
    assert!(refused(&["settings", "set", "max_members", "4294967296"]).contains("max_members"));
    assert!(refused(&["settings", "set", "join_policy", "closed"]).contains("open, password"));
    assert!(refused(&["settings", "set", "name", "A", "name", "B"]).contains("set twice"));
    assert!(refused(&["settings", "password"]).contains("--stdin or --file"));
    assert!(refused(&["settings", "password", "--stdin", "--file", "x"]).contains("cannot both"));
    assert!(refused(&["settings", "new-members"]).contains("nothing to change"));
    assert!(refused(&["settings", "caps"]).contains("--cap"));
    assert!(refused(&["settings", "caps", "--cap", "height=5"]).contains("is not a limit"));
    assert!(
        refused(&[
            "settings",
            "caps",
            "--cap",
            "max_video_fps=30",
            "--cap",
            "max_video_fps=60"
        ])
        .contains("given twice")
    );
}

#[test]
fn channel_commands() {
    assert_eq!(command(&["channel", "list"]), Command::ChannelList);
    assert_eq!(
        command(&["channel", "show", "5"]),
        Command::ChannelShow { id: 5 }
    );
    assert_eq!(
        command(&["channel", "create", "general"]),
        Command::ChannelCreate(NewChannel {
            name: "general".into(),
            kind: v2::ChannelKind::Text,
            parent: 0,
            topic: String::new(),
            user_limit: 0,
            slow_mode: 0,
            caps: Vec::new(),
        })
    );
    assert_eq!(
        command(&[
            "channel",
            "create",
            "Lobby",
            "--kind",
            "voice",
            "--parent",
            "9",
            "--topic",
            "talk here",
            "--user-limit",
            "8",
            "--slow-mode",
            "30s",
            "--cap",
            "max_video_height=720",
        ]),
        Command::ChannelCreate(NewChannel {
            name: "Lobby".into(),
            kind: v2::ChannelKind::Voice,
            parent: 9,
            topic: "talk here".into(),
            user_limit: 8,
            slow_mode: 30,
            caps: vec![(LimitName::MaxVideoHeight, Some(720))],
        })
    );
    assert_eq!(
        command(&[
            "channel",
            "update",
            "5",
            "--name",
            "lounge",
            "--topic",
            "",
            "--parent",
            "top",
            "--user-limit",
            "0",
            "--slow-mode",
            "1m",
            "--cap",
            "max_video_fps=none",
            "--revision",
            "4",
        ]),
        Command::ChannelUpdate {
            id: 5,
            edit: ChannelEdit {
                name: Some("lounge".into()),
                topic: Some(String::new()),
                parent: Some(0),
                user_limit: Some(0),
                slow_mode: Some(60),
                caps: vec![(LimitName::MaxVideoFps, None)],
            },
            revision: Some(4),
        }
    );
    assert_eq!(
        command(&["channel", "set", "5", "--topic", "x"]),
        command(&["channel", "update", "5", "--topic", "x"])
    );
    assert_eq!(
        command(&["channel", "rename", "5", "lounge"]),
        Command::ChannelUpdate {
            id: 5,
            edit: ChannelEdit {
                name: Some("lounge".into()),
                ..ChannelEdit::default()
            },
            revision: None,
        }
    );
    assert_eq!(
        command(&["channel", "move", "5", "9", "--revision", "2"]),
        Command::ChannelUpdate {
            id: 5,
            edit: ChannelEdit {
                parent: Some(9),
                ..ChannelEdit::default()
            },
            revision: Some(2),
        }
    );
    assert_eq!(
        command(&["channel", "move", "5", "top"]),
        Command::ChannelUpdate {
            id: 5,
            edit: ChannelEdit {
                parent: Some(0),
                ..ChannelEdit::default()
            },
            revision: None,
        }
    );
    assert_eq!(
        command(&["channel", "order", "--parent", "9", "3", "1", "2"]),
        Command::ChannelOrder {
            parent: 9,
            ids: vec![3, 1, 2]
        }
    );
    assert_eq!(
        command(&["channel", "order", "3"]),
        Command::ChannelOrder {
            parent: 0,
            ids: vec![3]
        }
    );
    assert_eq!(
        command(&["channel", "delete", "5"]),
        Command::ChannelDelete { id: 5 }
    );
    assert_eq!(
        command(&["channel", "sync", "5", "--revision", "1"]),
        Command::ChannelSync {
            id: 5,
            revision: Some(1)
        }
    );
}

#[test]
fn overwrite_commands() {
    assert_eq!(
        command(&["channel", "overwrite", "list", "5"]),
        Command::OverwriteList { channel: 5 }
    );
    assert_eq!(
        command(&[
            "channel",
            "overwrite",
            "set",
            "5",
            "--role",
            "@everyone",
            "--allow",
            "ViewChannel",
            "--deny",
            "SendMessages,AttachFiles",
            "--revision",
            "3",
        ]),
        Command::OverwriteSet {
            channel: 5,
            target: OverwriteTarget::Role(RoleRef::Everyone),
            allow: Permissions::VIEW_CHANNEL,
            deny: Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES,
            revision: Some(3),
        }
    );
    assert_eq!(
        command(&["channel", "overwrite", "set", "5", "--member", "42"]),
        Command::OverwriteSet {
            channel: 5,
            target: OverwriteTarget::Member(42),
            allow: Permissions::EMPTY,
            deny: Permissions::EMPTY,
            revision: None,
        }
    );
    assert_eq!(
        command(&["channel", "overwrite", "delete", "5", "--role", "12"]),
        Command::OverwriteDelete {
            channel: 5,
            target: OverwriteTarget::Role(RoleRef::Id(12)),
            revision: None,
        }
    );
    assert!(
        refused(&["channel", "overwrite", "set", "5", "--allow", "Speak"])
            .contains("--role ROLE or --member ID")
    );
    assert!(
        refused(&[
            "channel",
            "overwrite",
            "set",
            "5",
            "--role",
            "1",
            "--member",
            "2"
        ])
        .contains("not both")
    );
    let text = refused(&[
        "channel",
        "overwrite",
        "set",
        "5",
        "--role",
        "1",
        "--allow",
        "Speak,Connect",
        "--deny",
        "Speak",
    ]);
    assert!(text.contains("allow and deny the same permission: Speak"));
}

#[test]
fn role_commands() {
    assert_eq!(command(&["role", "list"]), Command::RoleList);
    assert_eq!(
        command(&["role", "show", "@everyone"]),
        Command::RoleShow {
            role: RoleRef::Everyone
        }
    );
    assert_eq!(
        command(&["role", "create", "Moderator"]),
        Command::RoleCreate(NewRole {
            name: "Moderator".into(),
            color: 0,
            permissions: Permissions::EMPTY,
            hoisted: false,
            mentionable: false,
            requires_hardware_key: false,
            limits: Vec::new(),
        })
    );
    assert_eq!(
        command(&[
            "role",
            "create",
            "Moderator",
            "--permissions",
            "KickMembers,BanMembers,timeoutmembers",
            "--color",
            "#ff8800",
            "--hoisted",
            "--mentionable",
            "--requires-hardware-key",
            "--limit",
            "max_upload_size=50",
            "--limit",
            "max_video_height=1080",
        ]),
        Command::RoleCreate(NewRole {
            name: "Moderator".into(),
            color: 0x00ff_8800,
            permissions: Permissions::KICK_MEMBERS
                | Permissions::BAN_MEMBERS
                | Permissions::TIMEOUT_MEMBERS,
            hoisted: true,
            mentionable: true,
            requires_hardware_key: true,
            limits: vec![
                (LimitName::MaxUploadSize, 50),
                (LimitName::MaxVideoHeight, 1080)
            ],
        })
    );
    assert_eq!(
        command(&[
            "role",
            "update",
            "12",
            "--name",
            "Mods",
            "--color",
            "none",
            "--permissions",
            "none",
            "--hoisted",
            "false",
            "--mentionable",
            "true",
            "--requires-hardware-key",
            "false",
            "--limit",
            "max_video_fps=60",
            "--revision",
            "9",
        ]),
        Command::RoleUpdate {
            role: RoleRef::Id(12),
            edit: RoleEdit {
                name: Some("Mods".into()),
                color: Some(0),
                permissions: Some(PermissionEdit::Set(Permissions::EMPTY)),
                hoisted: Some(false),
                mentionable: Some(true),
                requires_hardware_key: Some(false),
                limits: vec![(LimitName::MaxVideoFps, 60)],
            },
            revision: Some(9),
        }
    );
    assert_eq!(
        command(&[
            "role",
            "set",
            "@everyone",
            "--grant",
            "AttachFiles",
            "--revoke",
            "MentionEveryone,EmbedLinks",
        ]),
        Command::RoleUpdate {
            role: RoleRef::Everyone,
            edit: RoleEdit {
                permissions: Some(PermissionEdit::Change {
                    grant: Permissions::ATTACH_FILES,
                    revoke: Permissions::MENTION_EVERYONE | Permissions::EMBED_LINKS,
                }),
                ..RoleEdit::default()
            },
            revision: None,
        }
    );
    assert_eq!(
        command(&["role", "update", "12", "--revoke", "Speak"]),
        Command::RoleUpdate {
            role: RoleRef::Id(12),
            edit: RoleEdit {
                permissions: Some(PermissionEdit::Change {
                    grant: Permissions::EMPTY,
                    revoke: Permissions::SPEAK,
                }),
                ..RoleEdit::default()
            },
            revision: None,
        }
    );
    assert_eq!(
        command(&["role", "order", "3", "1", "2"]),
        Command::RoleOrder { ids: vec![3, 1, 2] }
    );
    assert_eq!(
        command(&["role", "delete", "12"]),
        Command::RoleDelete { id: 12 }
    );
    assert_eq!(
        command(&["role", "assign", "12", "42"]),
        Command::RoleAssign {
            role: 12,
            member: 42
        }
    );
    assert_eq!(
        command(&["role", "revoke", "12", "42"]),
        Command::RoleRevoke {
            role: 12,
            member: 42
        }
    );
    assert_eq!(
        command(&["role", "remove", "12", "42"]),
        command(&["role", "revoke", "12", "42"])
    );
}

#[test]
fn role_mistakes() {
    let text = refused(&["role", "create", "Mods", "--permissions", "KickMembers,Fly"]);
    assert!(text.contains("`Fly` is not a permission"));
    assert!(text.contains("partiesctl permissions"));
    assert!(refused(&["role", "update", "12"]).contains("nothing to change"));
    assert!(
        refused(&[
            "role",
            "update",
            "12",
            "--permissions",
            "Speak",
            "--grant",
            "Connect"
        ])
        .contains("cannot be used with")
    );
    assert!(
        refused(&[
            "role", "update", "12", "--grant", "Speak", "--revoke", "Speak"
        ])
        .contains("granted and revoked at once: Speak")
    );
    assert!(refused(&["role", "create", "Mods", "--color", "red"]).contains("#RRGGBB"));
    assert!(refused(&["role", "update", "12", "--hoisted", "maybe"]).contains("true or false"));
    assert!(refused(&["role", "order", "3", "3"]).contains("given twice"));
    assert!(refused(&["role", "order"]).contains("required"));
    assert!(refused(&["role", "delete", "@everyone"]).contains("positive whole number"));
    assert!(refused(&["role", "assign", "12"]).contains("required"));
    assert!(refused(&["role", "create"]).contains("required"));
    assert!(
        refused(&["role", "create", "Mods", "--limit", "max_upload_size=lots"])
            .contains("not a number")
    );
}

#[test]
fn member_commands() {
    assert_eq!(
        command(&["member", "list"]),
        Command::MemberList {
            query: String::new(),
            role: 0,
            after: 0,
            limit: 0,
            all: false,
        }
    );
    assert_eq!(
        command(&[
            "member", "list", "--query", "mil", "--role", "12", "--after", "40", "--limit", "25",
            "--all",
        ]),
        Command::MemberList {
            query: "mil".into(),
            role: 12,
            after: 40,
            limit: 25,
            all: true,
        }
    );
    assert_eq!(
        command(&["member", "show", "42"]),
        Command::MemberShow { id: 42 }
    );
    assert_eq!(
        command(&["member", "nickname", "42", "Jo"]),
        Command::MemberNickname {
            id: 42,
            nickname: "Jo".into()
        }
    );
    assert_eq!(
        command(&["member", "nickname", "42"]),
        Command::MemberNickname {
            id: 42,
            nickname: String::new()
        }
    );
    assert_eq!(
        command(&["member", "kick", "42"]),
        Command::MemberKick { id: 42 }
    );
    assert_eq!(
        command(&["member", "ban", "42"]),
        Command::Ban(NewBan {
            member: 42,
            range: None,
            duration: 0,
            with_address: false,
            revoke_join_codes: false,
        })
    );
    assert_eq!(
        command(&[
            "member",
            "ban",
            "42",
            "--duration",
            "7d",
            "--with-address",
            "--revoke-join-codes",
        ]),
        Command::Ban(NewBan {
            member: 42,
            range: None,
            duration: 604_800,
            with_address: true,
            revoke_join_codes: true,
        })
    );
    assert_eq!(
        command(&["member", "unban", "77"]),
        Command::Unban { ban: 77 }
    );
    assert_eq!(
        command(&["member", "timeout", "42", "10m"]),
        Command::MemberTimeout {
            id: 42,
            duration: 600
        }
    );
    assert_eq!(
        command(&["member", "timeout", "42", "off"]),
        Command::MemberTimeout {
            id: 42,
            duration: 0
        }
    );
    assert_eq!(
        command(&["member", "mute", "42"]),
        Command::MemberMute {
            id: 42,
            muted: true
        }
    );
    assert_eq!(
        command(&["member", "mute", "42", "--off"]),
        Command::MemberMute {
            id: 42,
            muted: false
        }
    );
    assert_eq!(
        command(&["member", "deafen", "42"]),
        Command::MemberDeafen {
            id: 42,
            deafened: true
        }
    );
    assert_eq!(
        command(&["member", "deafen", "42", "--off"]),
        Command::MemberDeafen {
            id: 42,
            deafened: false
        }
    );
    assert_eq!(
        command(&["member", "move", "42", "50", "--session", "3"]),
        Command::MemberMove {
            id: 42,
            channel: 50,
            session: 3
        }
    );
    assert_eq!(
        command(&["member", "disconnect", "42"]),
        Command::MemberDisconnect { id: 42, session: 0 }
    );
    assert_eq!(
        command(&["member", "remove-picture", "42"]),
        Command::MemberRemovePicture { id: 42 }
    );
}

#[test]
fn member_mistakes() {
    assert!(refused(&["member", "kick"]).contains("required"));
    assert!(refused(&["member", "kick", "jonas"]).contains("positive whole number"));
    assert!(refused(&["member", "kick", "0"]).contains("positive whole number"));
    assert!(refused(&["member", "kick", "-1"]).contains("unexpected argument"));
    assert!(refused(&["member", "kick", "18446744073709551616"]).contains("positive whole number"));
    assert!(refused(&["member", "timeout", "42"]).contains("required"));
    assert!(refused(&["member", "timeout", "42", "29d"]).contains("at most 28 days"));
    assert!(refused(&["member", "timeout", "42", "soon"]).contains("not a duration"));
    assert!(refused(&["member", "ban", "42", "--duration", "forever"]).contains("not a duration"));
    assert!(
        refused(&["member", "ban", "42", "--duration", "99999999999s"])
            .contains("too long a duration")
    );
    assert!(refused(&["member", "list", "--limit", "0"]).contains("from 1 to"));
    assert!(refused(&["member", "list", "--limit", "4294967296"]).contains("from 1 to"));
    assert!(refused(&["member", "move", "42"]).contains("required"));
    assert!(refused(&["member", "promote", "42"]).contains("unrecognized subcommand"));
}

#[test]
fn ban_commands() {
    assert_eq!(
        command(&["ban", "list"]),
        Command::BanList {
            before: 0,
            limit: 0,
            all: false
        }
    );
    assert_eq!(
        command(&["ban", "list", "--before", "9", "--limit", "10", "--all"]),
        Command::BanList {
            before: 9,
            limit: 10,
            all: true
        }
    );
    assert_eq!(
        command(&["ban", "add", "--member", "42"]),
        command(&["member", "ban", "42"])
    );
    let Command::Ban(ban) = command(&[
        "ban",
        "add",
        "--address",
        "203.0.113.77/24",
        "--duration",
        "1h",
    ]) else {
        panic!("not a ban");
    };
    assert_eq!(
        ban,
        NewBan {
            member: 0,
            range: Some(AddressRange {
                address: "203.0.113.0".parse().expect("an address"),
                prefix_len: 24,
            }),
            duration: 3600,
            with_address: false,
            revoke_join_codes: false,
        }
    );
    let Command::Ban(both) = command(&[
        "ban",
        "add",
        "--member",
        "42",
        "--address",
        "2001:db8::/32",
        "--with-address",
    ]) else {
        panic!("not a ban");
    };
    assert_eq!(both.member, 42);
    assert_eq!(both.range.map(|range| range.prefix_len), Some(32));
    assert!(both.with_address);
    assert_eq!(
        command(&["ban", "remove", "77"]),
        Command::Unban { ban: 77 }
    );

    assert!(refused(&["ban", "add"]).contains("whom to ban"));
    assert!(refused(&["ban", "add", "--address", "203.0.113.0/33"]).contains("0 to 32"));
    assert!(refused(&["ban", "add", "--address", "example.org"]).contains("ADDRESS/PREFIX"));
    assert!(
        refused(&["ban", "add", "--address", "10.0.0.0/8", "--with-address"])
            .contains("--with-address needs --member")
    );
}

#[test]
fn joincode_commands() {
    assert_eq!(
        command(&["joincode", "create"]),
        Command::JoinCodeCreate {
            label: String::new(),
            max_uses: 0,
            lifetime: 0,
            roles: Vec::new(),
        }
    );
    assert_eq!(
        command(&[
            "joincode",
            "create",
            "--label",
            "for Jonas",
            "--uses",
            "5",
            "--lifetime",
            "2d",
            "--role",
            "12",
            "--role",
            "13",
        ]),
        Command::JoinCodeCreate {
            label: "for Jonas".into(),
            max_uses: 5,
            lifetime: 172_800,
            roles: vec![12, 13],
        }
    );
    assert_eq!(
        command(&["joincode", "list"]),
        Command::JoinCodeList {
            before: 0,
            limit: 0,
            all: false,
            include_inactive: false,
            creator: 0,
        }
    );
    assert_eq!(
        command(&[
            "joincode",
            "list",
            "--before",
            "9",
            "--limit",
            "10",
            "--all",
            "--include-inactive",
            "--creator",
            "42",
        ]),
        Command::JoinCodeList {
            before: 9,
            limit: 10,
            all: true,
            include_inactive: true,
            creator: 42,
        }
    );
    assert_eq!(
        command(&["joincode", "revoke", "9"]),
        Command::JoinCodeRevoke { id: 9 }
    );
    assert!(refused(&["joincode", "create", "--uses", "0"]).contains("from 1 to"));
    assert!(refused(&["joincode", "create", "--role", "1", "--role", "1"]).contains("given twice"));
    assert!(refused(&["joincode", "revoke"]).contains("required"));
}

#[test]
fn audit_commands() {
    assert_eq!(
        command(&["audit", "tail"]),
        Command::AuditTail(AuditQuery::default())
    );
    assert_eq!(command(&["audit", "list"]), command(&["audit", "tail"]));
    assert_eq!(
        command(&[
            "audit",
            "tail",
            "--follow",
            "--limit",
            "20",
            "--after",
            "9",
            "--actor",
            "42",
            "--action",
            "member_banned",
            "--target",
            "member:7",
            "--since",
            "2026-11-01",
            "--until",
            "1h",
        ]),
        Command::AuditTail(AuditQuery {
            follow: true,
            limit: 20,
            before: 0,
            after: 9,
            actor: 42,
            action: Some(v2::AuditAction::MemberBanned),
            target: Some(AuditTargetFilter {
                kind: v2::AuditTargetKind::Member,
                id: 7
            }),
            since: Some(Moment::At(1_793_491_200_000)),
            until: Some(Moment::Ago(Duration::from_secs(3600))),
        })
    );
    assert_eq!(
        command(&["audit", "tail", "--before", "9", "--target", "role"]),
        Command::AuditTail(AuditQuery {
            before: 9,
            target: Some(AuditTargetFilter {
                kind: v2::AuditTargetKind::Role,
                id: 0
            }),
            ..AuditQuery::default()
        })
    );
    assert!(
        refused(&["audit", "tail", "--before", "9", "--after", "3"])
            .contains("cannot be used with")
    );
    assert!(
        refused(&["audit", "tail", "--before", "9", "--follow"]).contains("cannot be used with")
    );
    assert!(refused(&["audit", "tail", "--action", "kicked"]).contains("member_kicked"));
    assert!(refused(&["audit", "tail", "--target", "user:1"]).contains("KIND or KIND:ID"));
    assert!(refused(&["audit", "tail", "--since", "yesterday"]).contains("neither a time"));
}

#[test]
fn message_commands() {
    assert_eq!(
        command(&["message", "delete", "9"]),
        Command::MessageDelete { id: 9 }
    );
    assert_eq!(
        command(&["message", "pin", "9"]),
        Command::MessagePin {
            id: 9,
            pinned: true
        }
    );
    assert_eq!(
        command(&["message", "unpin", "9"]),
        Command::MessagePin {
            id: 9,
            pinned: false
        }
    );
}

// ---------------------------------------------------------------------
// Mistakes of the whole command line
// ---------------------------------------------------------------------

#[test]
fn the_common_mistakes_are_named() {
    assert!(refused(&["frobnicate"]).contains("unrecognized subcommand 'frobnicate'"));
    // A near miss gets a suggestion.
    assert!(refused(&["chanel", "list"]).contains("channel"));
    assert!(refused(&["channel", "lst"]).contains("list"));
    assert!(refused(&["status", "--jsno"]).contains("--json"));
    assert!(refused(&["status", "extra"]).contains("unexpected argument"));
    assert!(refused(&["--timeout", "0", "status"]).contains("longer than nothing"));
    assert!(refused(&["--timeout", "fast", "status"]).contains("not a duration"));
    assert!(refused(&["--reason"]).contains("--reason"));
    // No command at all: the help is the error.
    let Err(UsageError(text)) = parse_with(&[], NO_ENV) else {
        panic!("not refused");
    };
    assert!(text.contains("Usage:"));
    let Err(UsageError(text)) = parse_with(&["channel"], NO_ENV) else {
        panic!("not refused");
    };
    assert!(text.contains("Usage:") && text.contains("overwrite"));
    // Bytes that are not text in an argument that must be text.
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt as _;
        let bad = OsString::from_vec(vec![0xff, 0xfe]);
        let args = [
            OsString::from("partiesctl"),
            OsString::from("--reason"),
            bad,
            OsString::from("status"),
        ];
        assert!(cli::parse(args, NO_ENV).is_err());
    }
}

#[test]
fn no_argument_makes_the_parser_panic() {
    // A sweep of hostile single arguments at every position that takes a
    // value.
    let hostile = [
        "",
        " ",
        "-",
        "--",
        "---",
        "-1",
        "0",
        "99999999999999999999999999",
        "\u{1b}[2J",
        "\u{202e}",
        "a=b=c",
        "=",
        "@everyone",
        "parties://",
        "#k=",
        "%s%s%n",
        "\0",
    ];
    let shapes: [&[&str]; 14] = [
        &["member", "kick", "?"],
        &["member", "timeout", "1", "?"],
        &["member", "ban", "1", "--duration", "?"],
        &["role", "create", "x", "--permissions", "?"],
        &["role", "create", "x", "--color", "?"],
        &["role", "create", "x", "--limit", "?"],
        &["role", "update", "?", "--grant", "Speak"],
        &["channel", "create", "x", "--parent", "?"],
        &["channel", "overwrite", "set", "1", "--role", "?"],
        &["settings", "set", "name", "?"],
        &["settings", "set", "?", "1"],
        &["ban", "add", "--address", "?"],
        &["audit", "tail", "--target", "?"],
        &["--server", "?", "status"],
    ];
    for shape in shapes {
        for value in hostile {
            let args: Vec<&str> = shape
                .iter()
                .map(|arg| if *arg == "?" { value } else { arg })
                .collect();
            // Whatever comes out, it is an answer and not a panic.
            let _ = parse_with(
                &[&["--identity", "k", "--server", "h"][..], &args].concat(),
                NO_ENV,
            );
        }
    }
}

// ---------------------------------------------------------------------
// Help
// ---------------------------------------------------------------------

/// Every command of the grammar as its path of names.
fn paths(grammar: &clap::Command, prefix: &[String], all: &mut Vec<Vec<String>>) {
    for sub in grammar.get_subcommands() {
        if sub.get_name() == "help" {
            continue;
        }
        let mut path = prefix.to_vec();
        path.push(sub.get_name().to_owned());
        all.push(path.clone());
        paths(sub, &path, all);
    }
}

#[test]
fn every_level_has_help() {
    let grammar = cli::grammar();
    let mut all = vec![Vec::new()];
    paths(&grammar, &[], &mut all);
    assert!(all.len() >= 63, "{} commands and groups", all.len());
    for path in &all {
        let mut args: Vec<&str> = path.iter().map(String::as_str).collect();
        args.push("--help");
        let Ok(Parsed::Print(text)) = parse_with(&args, NO_ENV) else {
            panic!("{path:?} has no --help");
        };
        assert!(text.contains("Usage: partiesctl"), "{path:?}: {text}");
        // The options that stand anywhere are listed on every level.
        assert!(text.contains("--server <SERVER>"), "{path:?}");
        assert!(text.contains("--reason <TEXT>"), "{path:?}");
        assert!(text.contains("--json"), "{path:?}");
    }
    // `-h` and the `help` command say the same.
    assert!(matches!(
        parse_with(&["member", "kick", "-h"], NO_ENV),
        Ok(Parsed::Print(_))
    ));
    assert!(matches!(
        parse_with(&["help", "member", "kick"], NO_ENV),
        Ok(Parsed::Print(_))
    ));
    let Ok(Parsed::Print(version)) = parse_with(&["--version"], NO_ENV) else {
        panic!("no --version");
    };
    assert!(version.starts_with("partiesctl "));
}

#[test]
fn every_command_and_every_argument_is_described() {
    fn check(grammar: &clap::Command, path: &str) {
        assert!(grammar.get_about().is_some(), "`{path}` has no description");
        for arg in grammar.get_arguments() {
            assert!(
                arg.get_help().is_some(),
                "`{path}`: <{}> has no description",
                arg.get_id()
            );
        }
        for sub in grammar.get_subcommands() {
            check(sub, &format!("{path} {}", sub.get_name()));
        }
    }
    let mut grammar = cli::grammar();
    grammar.build();
    check(&grammar, "partiesctl");
}

#[test]
fn the_top_help_names_the_groups_the_environment_and_the_exit_codes() {
    let Ok(Parsed::Print(text)) = parse_with(&["--help"], NO_ENV) else {
        panic!("no help");
    };
    for group in [
        "status",
        "stats",
        "settings",
        "channel",
        "role",
        "member",
        "ban",
        "joincode",
        "audit",
        "message",
        "permissions",
        "identity",
    ] {
        assert!(
            text.lines()
                .any(|line| line.trim_start().starts_with(group)),
            "{group}"
        );
    }
    for needle in [
        "PARTIESCTL_SERVER",
        "PARTIESCTL_JOIN_CODE",
        "Exit codes:",
        "trust refused",
        "refused by the server",
        "--trust-on-first-use",
        "Identifiers are strings",
    ] {
        assert!(text.contains(needle), "{needle}");
    }
    // The help of a command lists what it takes.
    let Ok(Parsed::Print(text)) = parse_with(&["settings", "set", "--help"], NO_ENV) else {
        panic!("no help");
    };
    for key in SettingKey::ALL {
        assert!(text.contains(key.name()), "{}", key.name());
    }
    let Ok(Parsed::Print(text)) = parse_with(&["audit", "tail", "--help"], NO_ENV) else {
        panic!("no help");
    };
    assert!(text.contains("member_kicked") && text.contains("--follow"));
}

#[test]
fn the_grammar_is_well_formed() {
    // clap checks the whole tree in debug builds: two arguments with one
    // name, a conflict with an argument that does not exist, and so on.
    cli::grammar().debug_assert();
}
