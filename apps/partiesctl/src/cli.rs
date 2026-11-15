//! The command line: from arguments to an [`Invocation`].
//!
//! [`parse`] is a pure function of the arguments and of the environment
//! variables it is handed: it reads no file, no standard input and no
//! network, so the whole grammar is tested without any of them. The
//! grammar itself is a `clap` command tree ([`grammar`]), which gives
//! `--help` on every level; the values with a form of their own are read
//! by [`crate::values`].
//!
//! The options that say where to connect and as whom are accepted before
//! or after the command, so `partiesctl --json role list` and
//! `partiesctl role list --json` are the same.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, Command as Grammar};
use parties_identity::JoinCode;
use parties_perm::Permissions;
use parties_proto::v2;

use crate::command::{
    AddressRange, AuditQuery, AuditTargetFilter, ChannelEdit, ClaimToken, Command, IdentitySource,
    Invocation, JoinSecret, NewBan, NewChannel, NewRole, Options, OverwriteTarget, PermissionEdit,
    RoleEdit, RoleRef, Secret, Source, Target,
};
use crate::settings::{self, LimitName, SettingKey};
use crate::text::{self, Moment};
use crate::values;

/// The environment variable that names the server when `--server` does not.
pub const ENV_SERVER: &str = "PARTIESCTL_SERVER";
/// The environment variable that names the key file when `--identity` does
/// not.
pub const ENV_IDENTITY: &str = "PARTIESCTL_IDENTITY";
/// The environment variable that names the file of known servers.
pub const ENV_KNOWN_SERVERS: &str = "PARTIESCTL_KNOWN_SERVERS";
/// The environment variable that carries the join code of a first contact.
pub const ENV_JOIN_CODE: &str = "PARTIESCTL_JOIN_CODE";
/// The environment variable that carries the join password.
pub const ENV_JOIN_PASSWORD: &str = "PARTIESCTL_JOIN_PASSWORD";
/// The environment variable that carries the ownership claim token.
pub const ENV_CLAIM_TOKEN: &str = "PARTIESCTL_CLAIM_TOKEN";

/// How long connecting, and each request, may take when `--timeout` does
/// not say.
pub const DEFAULT_TIMEOUT: core::time::Duration = core::time::Duration::from_secs(30);

/// What a command line turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    /// A command to carry out.
    Run(Box<Invocation>),
    /// A text to print and nothing else: `--help`, `--version`.
    Print(String),
}

/// A command line that cannot be carried out, as the text to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

impl UsageError {
    fn new(message: impl AsRef<str>) -> Self {
        Self(format!(
            "error: {}\n\nFor more information, try '--help'.\n",
            message.as_ref()
        ))
    }
}

const AFTER_HELP: &str = "\
Environment:
  PARTIESCTL_SERVER          the server, when --server is not given
  PARTIESCTL_IDENTITY        the key file, when --identity is not given
  PARTIESCTL_KNOWN_SERVERS   the file of servers trusted on first use
  PARTIESCTL_JOIN_CODE       the join code of a first contact
  PARTIESCTL_JOIN_PASSWORD   the join password of a first contact
  PARTIESCTL_CLAIM_TOKEN     the token of `owner claim`
  PARTIES_DATA_DIR           the server's data directory for --local, when
                             --server-data is not given (the server reads
                             the same variable)

Exit codes:
  0  done
  1  failed on this side: the key file, a file, an answer that cannot be read
  2  bad arguments
  3  could not connect, or the server did not admit the identity
  4  trust refused: the server's key is unknown, or not the trusted one
  5  refused by the server: the status and the missing permissions are printed
  6  no answer: the connection was lost or timed out, the outcome is unknown

Output:
  Tables on standard output by default, one JSON object on one line with
  --json. Errors go to standard error, as one JSON object with --json.
  Identifiers are strings in JSON. Text of the server is printed as data:
  control characters and direction marks are written as escapes.";

/// The name a positional argument has in the usage line: its own name in
/// capitals.
fn placeholder(name: &'static str) -> &'static str {
    match name {
        "id" => "ID",
        "name" => "NAME",
        "role" => "ROLE",
        "member" => "MEMBER",
        "channel" => "CHANNEL",
        "ban" => "BAN",
        "parent" => "PARENT",
        "file" => "FILE",
        "duration" => "DURATION",
        other => other,
    }
}

fn positional(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .value_name(placeholder(name))
        .required(true)
        .help(help)
}

fn option(name: &'static str, value: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).value_name(value).help(help)
}

fn switch(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn id_arg(name: &'static str, help: &'static str) -> Arg {
    positional(name, help).value_parser(values::id)
}

fn revision_arg() -> Arg {
    option(
        "revision",
        "N",
        "The revision the change is based on; the server refuses when the object changed since [default: the current one]",
    )
    .value_parser(values::revision)
}

fn limit_arg(max: &'static str) -> Arg {
    option("limit", "N", max).value_parser(values::count)
}

fn all_arg() -> Arg {
    switch("all", "Read every page, not only the first")
}

fn cap_arg() -> Arg {
    option(
        "cap",
        "NAME=VALUE",
        "Set a cap on a role limit, or remove it with NAME=none; may be repeated. Names: max_video_bitrate (kbit/s), max_video_height, max_video_fps, max_aux_audio_bitrate (kbit/s), max_upload_size (MiB), daily_upload_quota (MiB), max_published_video_tracks",
    )
    .action(ArgAction::Append)
    .value_parser(settings::parse_cap)
}

fn role_limit_arg() -> Arg {
    option(
        "limit",
        "NAME=VALUE",
        "Set a limit of the role, 0 for not set; may be repeated. Names: max_video_bitrate (kbit/s), max_video_height, max_video_fps, max_aux_audio_bitrate (kbit/s), max_upload_size (MiB), daily_upload_quota (MiB), max_published_video_tracks",
    )
    .action(ArgAction::Append)
    .value_parser(settings::parse_limit)
}

fn group(name: &'static str, about: &'static str) -> Grammar {
    Grammar::new(name)
        .about(about)
        .subcommand_required(true)
        .arg_required_else_help(true)
}

fn leaf(name: &'static str, about: &'static str) -> Grammar {
    Grammar::new(name).about(about)
}

fn global_options(grammar: Grammar) -> Grammar {
    let global = |arg: Arg| arg.global(true).help_heading("Connection and output");
    grammar
        .arg(global(option(
            "server",
            "LINK",
            "The server: parties://host:port#k=<key> (the key is the trust anchor), or host[:port] for a server that is already trusted [env: PARTIESCTL_SERVER]",
        )))
        .arg(global(switch(
            "local",
            "The server on this host, with the local token of its data directory: for an identity that is no member or has no rights. The session has the rights of the owner while it lasts, and what it does is in the audit log as local actions",
        )))
        .arg(global(
            option(
                "server-data",
                "DIR",
                "With --local: the data directory of the server [env: PARTIES_DATA_DIR] [default: the server's own default]",
            )
            .value_parser(clap::value_parser!(PathBuf)),
        ))
        .arg(global(
            option(
                "identity",
                "FILE",
                "The key file of the identity to sign in with: 32 bytes, 64 hex digits, or a recovery phrase of twelve words [env: PARTIESCTL_IDENTITY]",
            )
            .value_parser(clap::value_parser!(PathBuf)),
        ))
        .arg(global(
            option(
                "client-data",
                "DIR",
                "Sign in as the desktop client of this data directory: its database, and its key in the keystore of the operating system",
            )
            .value_parser(clap::value_parser!(PathBuf)),
        ))
        .arg(global(
            option(
                "known-servers",
                "FILE",
                "The file of servers trusted on first use [env: PARTIESCTL_KNOWN_SERVERS] [default: in the user's configuration directory]",
            )
            .value_parser(clap::value_parser!(PathBuf)),
        ))
        .arg(global(switch(
            "trust-on-first-use",
            "Trust the key of a server that is not known yet, and record it; without this the six words of the key are printed and nothing is sent",
        )))
        .arg(global(option(
            "join-code",
            "CODE",
            "The join code of a first contact. It shows in the process list: prefer --join-code-stdin or PARTIESCTL_JOIN_CODE",
        )))
        .arg(global(switch(
            "join-code-stdin",
            "Read the join code from the first line of standard input",
        )))
        .arg(global(switch(
            "password-stdin",
            "Read the join password from the first line of standard input [env: PARTIESCTL_JOIN_PASSWORD]",
        )))
        .arg(global(option(
            "display-name",
            "NAME",
            "The display name: of a new member, or a new one for a member",
        )))
        .arg(global(switch(
            "json",
            "Write the result as one JSON object on one line",
        )))
        .arg(global(
            option(
                "timeout",
                "DURATION",
                "How long connecting, and each request, may take [default: 30s]",
            )
            .value_parser(text::parse_duration),
        ))
        .arg(global(option(
            "reason",
            "TEXT",
            "The reason the audit log keeps for an administrative command",
        )))
}

fn settings_commands() -> Grammar {
    let keys = SettingKey::ALL
        .iter()
        .map(|key| {
            format!(
                "  {:<34} {} ({})",
                key.name(),
                key.help(),
                key.kind().describe()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    group("settings", "Show and change the runtime settings of the server")
        .subcommand(
            leaf("get", "Show the settings, or one of them")
                .visible_alias("show")
                .arg(Arg::new("key").value_name("KEY").help("One setting"))
                .after_help(format!("Keys:\n{keys}")),
        )
        .subcommand(
            leaf("set", "Change settings, all in one request (ManageServer)")
                .arg(
                    Arg::new("pairs")
                        .required(true)
                        .num_args(2..)
                        .value_names(["KEY", "VALUE"])
                        .help("A setting and its new value; more pairs may follow"),
                )
                .arg(revision_arg())
                .after_help(format!("Keys:\n{keys}")),
        )
        .subcommand(
            leaf(
                "password",
                "Set the join password; it is read from standard input or a file, never from an argument (ManageServer)",
            )
            .arg(switch(
                "stdin",
                "Read the password from the first line of standard input",
            ))
            .arg(
                option("file", "FILE", "Read the password from the first line of a file")
                    .value_parser(clap::value_parser!(PathBuf)),
            )
            .arg(revision_arg()),
        )
        .subcommand(
            leaf(
                "new-members",
                "Change the restrictions on members who are not yet trusted (ManageServer)",
            )
            .arg(
                option(
                    "period",
                    "DURATION",
                    "How long after joining a member is restricted; 0 turns the age rule off",
                )
                .value_parser(text::parse_duration),
            )
            .arg(
                option(
                    "require-role",
                    "BOOL",
                    "Whether a member with no role besides @everyone is restricted",
                )
                .value_parser(values::flag),
            )
            .arg(
                option(
                    "restricted",
                    "PERMISSIONS",
                    "The permissions a restricted member loses: names separated by commas, or none",
                )
                .value_parser(values::permissions),
            )
            .arg(revision_arg()),
        )
        .subcommand(
            leaf(
                "caps",
                "Change the server-wide caps on role limits (ManageServer)",
            )
            .arg(cap_arg().required(true))
            .arg(revision_arg()),
        )
}

fn owner_commands() -> Grammar {
    group("owner", "The ownership of the server").subcommand(
        leaf(
            "claim",
            "Claim a server that has no owner, with the one-time token it printed at its first start",
        )
        .arg(option(
            "token",
            "TOKEN",
            "The token: 64 hex digits. It shows in the process list: prefer the other forms [env: PARTIESCTL_CLAIM_TOKEN]",
        ))
        .arg(switch(
            "token-stdin",
            "Read the token from standard input",
        ))
        .arg(
            option(
                "token-file",
                "FILE",
                "Read the token from a file: the token alone, or the server's owner-claim.txt",
            )
            .value_parser(clap::value_parser!(PathBuf)),
        ),
    )
}

fn channel_commands() -> Grammar {
    let target_args = |grammar: Grammar| {
        grammar
            .arg(
                option(
                    "role",
                    "ROLE",
                    "The overwrite of a role: an id, or @everyone",
                )
                .value_parser(values::role),
            )
            .arg(option("member", "ID", "The overwrite of one member").value_parser(values::id))
    };
    let edit_args = |grammar: Grammar| {
        grammar
            .arg(option("topic", "TEXT", "The topic"))
            .arg(
                option(
                    "user-limit",
                    "N",
                    "Voice: how many members may be in the channel; 0 for no limit",
                )
                .value_parser(values::number),
            )
            .arg(
                option(
                    "slow-mode",
                    "DURATION",
                    "Text: the least time between two messages of one member; 0 for off",
                )
                .value_parser(text::parse_seconds),
            )
            .arg(cap_arg())
    };
    group("channel", "Channels, categories and their overwrites")
        .subcommand(leaf("list", "List the channels the identity may view"))
        .subcommand(
            leaf("show", "Show one channel with its overwrites")
                .arg(id_arg("id", "The channel")),
        )
        .subcommand(edit_args(
            leaf("create", "Create a channel or a category (ManageChannels)")
                .arg(positional("name", "The name"))
                .arg(
                    option("kind", "KIND", "text, voice or category [default: text]")
                        .value_parser(values::channel_kind),
                )
                .arg(
                    option(
                        "parent",
                        "ID",
                        "The category to create the channel in, or top [default: top]",
                    )
                    .value_parser(values::parent),
                ),
        ))
        .subcommand(edit_args(
            leaf("update", "Change the settings of a channel (ManageChannels)")
                .visible_alias("set")
                .arg(id_arg("id", "The channel"))
                .arg(option("name", "NAME", "A new name"))
                .arg(
                    option("parent", "ID", "Move it to this category, or to the top level with top")
                        .value_parser(values::parent),
                )
                .arg(revision_arg()),
        ))
        .subcommand(
            leaf("rename", "Rename a channel (ManageChannels)")
                .arg(id_arg("id", "The channel"))
                .arg(positional("name", "The new name"))
                .arg(revision_arg()),
        )
        .subcommand(
            leaf(
                "move",
                "Move a channel to another category, after its new siblings (ManageChannels)",
            )
            .arg(id_arg("id", "The channel"))
            .arg(
                positional("parent", "The category, or top for the top level")
                    .value_parser(values::parent),
            )
            .arg(revision_arg()),
        )
        .subcommand(
            leaf(
                "order",
                "Reorder the channels of one category in one step (ManageChannels)",
            )
            .arg(
                option(
                    "parent",
                    "ID",
                    "The category whose channels are reordered, or top [default: top]",
                )
                .value_parser(values::parent),
            )
            .arg(
                Arg::new("ids")
                    .value_name("ID")
                    .required(true)
                    .num_args(1..)
                    .value_parser(values::id)
                    .help("Every channel of that category, in the new order"),
            ),
        )
        .subcommand(
            leaf("delete", "Delete a channel or a category (ManageChannels)")
                .arg(id_arg("id", "The channel")),
        )
        .subcommand(
            leaf(
                "sync",
                "Replace the overwrites of a channel with a copy of its category's (ManageRoles in the channel)",
            )
            .arg(id_arg("id", "The channel"))
            .arg(revision_arg()),
        )
        .subcommand(
            group("overwrite", "The permission overwrites of a channel")
                .subcommand(
                    leaf("list", "List the overwrites of a channel")
                        .arg(id_arg("channel", "The channel")),
                )
                .subcommand(target_args(
                    leaf(
                        "set",
                        "Set the overwrite of a role or a member; both masks are replaced (ManageRoles in the channel)",
                    )
                    .arg(id_arg("channel", "The channel"))
                    .arg(
                        option(
                            "allow",
                            "PERMISSIONS",
                            "The permissions it allows: names separated by commas [default: none]",
                        )
                        .value_parser(values::permissions),
                    )
                    .arg(
                        option(
                            "deny",
                            "PERMISSIONS",
                            "The permissions it denies: names separated by commas [default: none]",
                        )
                        .value_parser(values::permissions),
                    )
                    .arg(revision_arg()),
                ))
                .subcommand(target_args(
                    leaf(
                        "delete",
                        "Delete the overwrite of a role or a member (ManageRoles in the channel)",
                    )
                    .arg(id_arg("channel", "The channel"))
                    .arg(revision_arg()),
                )),
        )
}

fn role_commands() -> Grammar {
    group("role", "Roles and who has them")
        .subcommand(leaf("list", "List the roles, the most senior first"))
        .subcommand(
            leaf("show", "Show one role").arg(
                positional("role", "The role: an id, or @everyone").value_parser(values::role),
            ),
        )
        .subcommand(
            leaf(
                "create",
                "Create a role, directly above @everyone (ManageRoles)",
            )
            .arg(positional("name", "The name"))
            .arg(
                option(
                    "permissions",
                    "PERMISSIONS",
                    "The permissions it grants: names separated by commas [default: none]",
                )
                .value_parser(values::permissions),
            )
            .arg(
                option("color", "RRGGBB", "The colour, or none [default: none]")
                    .value_parser(values::color),
            )
            .arg(switch(
                "hoisted",
                "List its members separately in the member list",
            ))
            .arg(switch("mentionable", "Anyone can mention the role"))
            .arg(switch(
                "requires-hardware-key",
                "Its members must sign in with a hardware key",
            ))
            .arg(role_limit_arg()),
        )
        .subcommand(
            leaf("update", "Change a role (ManageRoles, hierarchy rules)")
                .visible_alias("set")
                .arg(positional("role", "The role: an id, or @everyone").value_parser(values::role))
                .arg(option("name", "NAME", "A new name"))
                .arg(option("color", "RRGGBB", "A new colour, or none").value_parser(values::color))
                .arg(
                    option(
                        "permissions",
                        "PERMISSIONS",
                        "The whole new set of permissions: names separated by commas, or none",
                    )
                    .value_parser(values::permissions)
                    .conflicts_with_all(["grant", "revoke"]),
                )
                .arg(
                    option(
                        "grant",
                        "PERMISSIONS",
                        "Permissions to add; the others stay as they are",
                    )
                    .value_parser(values::permissions),
                )
                .arg(
                    option(
                        "revoke",
                        "PERMISSIONS",
                        "Permissions to take away; the others stay as they are",
                    )
                    .value_parser(values::permissions),
                )
                .arg(
                    option("hoisted", "BOOL", "List its members separately or not")
                        .value_parser(values::flag),
                )
                .arg(
                    option("mentionable", "BOOL", "Anyone can mention the role or not")
                        .value_parser(values::flag),
                )
                .arg(
                    option(
                        "requires-hardware-key",
                        "BOOL",
                        "Its members must sign in with a hardware key or not",
                    )
                    .value_parser(values::flag),
                )
                .arg(role_limit_arg())
                .arg(revision_arg()),
        )
        .subcommand(
            leaf("order", "Reorder the roles in one step (ManageRoles)").arg(
                Arg::new("ids")
                    .value_name("ID")
                    .required(true)
                    .num_args(1..)
                    .value_parser(values::id)
                    .help("Every role except @everyone, the lowest first"),
            ),
        )
        .subcommand(leaf("delete", "Delete a role (ManageRoles)").arg(id_arg("role", "The role")))
        .subcommand(
            leaf("assign", "Give a role to a member (ManageRoles)")
                .arg(id_arg("role", "The role"))
                .arg(id_arg("member", "The member")),
        )
        .subcommand(
            leaf("revoke", "Take a role away from a member (ManageRoles)")
                .visible_alias("remove")
                .arg(id_arg("role", "The role"))
                .arg(id_arg("member", "The member")),
        )
}

fn ban_args(grammar: Grammar) -> Grammar {
    grammar
        .arg(
            option(
                "duration",
                "DURATION",
                "How long the ban lasts [default: it does not end]",
            )
            .value_parser(text::parse_seconds),
        )
        .arg(switch(
            "with-address",
            "Also ban the address the member last connected from",
        ))
        .arg(switch(
            "revoke-join-codes",
            "Also revoke the member's unused join codes",
        ))
}

fn member_commands() -> Grammar {
    let session = || {
        option(
            "session",
            "ID",
            "Only this session [default: every session of the member that is in a voice channel]",
        )
        .value_parser(values::id)
    };
    group("member", "Members and their moderation")
        .subcommand(
            leaf("list", "Page through the member directory")
                .arg(option(
                    "query",
                    "TEXT",
                    "Only members whose display name or nickname contains this text",
                ))
                .arg(option("role", "ID", "Only members who have this role").value_parser(values::id))
                .arg(
                    option("after", "ID", "Continue a listing: only members with a greater id")
                        .value_parser(values::id),
                )
                .arg(limit_arg(
                    "How many members at most; the server gives at most 200 [default: 100]",
                ))
                .arg(all_arg()),
        )
        .subcommand(
            leaf("show", "Show one member").arg(id_arg("id", "The member")),
        )
        .subcommand(
            leaf(
                "nickname",
                "Set the name a member has on this server (ManageNicknames; one's own: ChangeNickname)",
            )
            .arg(id_arg("id", "The member"))
            .arg(
                Arg::new("nickname")
                    .value_name("NICKNAME")
                    .help("The nickname; left out, the display name is restored"),
            ),
        )
        .subcommand(
            leaf("kick", "Remove a member from the server (KickMembers)")
                .arg(id_arg("id", "The member")),
        )
        .subcommand(ban_args(
            leaf("ban", "Ban a member (BanMembers)").arg(id_arg("id", "The member")),
        ))
        .subcommand(
            leaf("unban", "Lift a ban (BanMembers)").arg(id_arg("ban", "The id of the ban")),
        )
        .subcommand(
            leaf(
                "timeout",
                "Time a member out: until it ends they can only read (TimeoutMembers)",
            )
            .arg(id_arg("id", "The member"))
            .arg(
                positional(
                    "duration",
                    "How long from now, at most 28 days; off lifts the timeout",
                )
                .value_name("DURATION")
                .value_parser(values::timeout),
            ),
        )
        .subcommand(
            leaf("mute", "Set or clear the server mute of a member (MuteMembers)")
                .arg(id_arg("id", "The member"))
                .arg(switch("off", "Clear the server mute")),
        )
        .subcommand(
            leaf(
                "deafen",
                "Set or clear the server deafen of a member (DeafenMembers)",
            )
            .arg(id_arg("id", "The member"))
            .arg(switch("off", "Clear the server deafen")),
        )
        .subcommand(
            leaf("move", "Move a member to another voice channel (MoveMembers)")
                .arg(id_arg("id", "The member"))
                .arg(id_arg("channel", "The voice channel to move them to"))
                .arg(session()),
        )
        .subcommand(
            leaf(
                "disconnect",
                "Remove a member from the voice channel they are in (DisconnectMembers)",
            )
            .arg(id_arg("id", "The member"))
            .arg(session()),
        )
        .subcommand(
            leaf(
                "remove-picture",
                "Remove the profile picture of a member (ManageNicknames)",
            )
            .arg(id_arg("id", "The member")),
        )
}

fn ban_commands() -> Grammar {
    group("ban", "The bans of the server")
        .subcommand(
            leaf("list", "List the bans, the newest first (BanMembers)")
                .arg(
                    option(
                        "before",
                        "ID",
                        "Continue a listing: only bans made before this one",
                    )
                    .value_parser(values::id),
                )
                .arg(limit_arg(
                    "How many bans at most; the server gives at most 100 [default: 50]",
                ))
                .arg(all_arg()),
        )
        .subcommand(ban_args(
            leaf(
                "add",
                "Ban a member, a range of addresses, or both (BanMembers)",
            )
            .arg(option("member", "ID", "The member to ban").value_parser(values::id))
            .arg(
                option(
                    "address",
                    "RANGE",
                    "A range of addresses to ban: 203.0.113.0/24, 2001:db8::/32, or one address",
                )
                .value_parser(values::address_range),
            ),
        ))
        .subcommand(
            leaf("remove", "Lift a ban (BanMembers)").arg(id_arg("ban", "The id of the ban")),
        )
}

fn joincode_commands() -> Grammar {
    group("joincode", "Join codes")
        .subcommand(
            leaf(
                "create",
                "Create a join code; the code is shown once (CreateJoinCodes)",
            )
            .arg(option(
                "label",
                "TEXT",
                "Free text for the creator, for example who the code is for",
            ))
            .arg(
                option(
                    "uses",
                    "N",
                    "How often the code can be redeemed; more than once needs ManageJoinCodes [default: 1]",
                )
                .value_parser(values::count),
            )
            .arg(
                option(
                    "lifetime",
                    "DURATION",
                    "How long the code is valid [default: the server's, seven days]",
                )
                .value_parser(text::parse_seconds),
            )
            .arg(
                option("role", "ID", "A role the code grants; may be repeated")
                    .action(ArgAction::Append)
                    .value_parser(values::id),
            ),
        )
        .subcommand(
            leaf(
                "list",
                "List join codes: one's own, or everyone's with ManageJoinCodes",
            )
            .arg(
                option("before", "ID", "Continue a listing: only codes created before this one")
                    .value_parser(values::id),
            )
            .arg(limit_arg(
                "How many codes at most; the server gives at most 100 [default: 50]",
            ))
            .arg(all_arg())
            .arg(switch(
                "include-inactive",
                "Also list codes that are spent, expired or revoked",
            ))
            .arg(option("creator", "ID", "Only codes this member created").value_parser(values::id)),
        )
        .subcommand(
            leaf(
                "revoke",
                "Revoke a join code that is still active (one's own, or ManageJoinCodes)",
            )
            .arg(id_arg("id", "The id of the join code")),
        )
}

fn audit_commands() -> Grammar {
    let actions = values::audit_actions()
        .into_iter()
        .map(values::audit_action_name)
        .collect::<Vec<_>>()
        .join(", ");
    group("audit", "The audit log").subcommand(
        leaf(
            "tail",
            "Read the audit log, the newest entries first (ViewAuditLog)",
        )
        .visible_alias("list")
        .arg(switch(
            "follow",
            "Keep running and print new entries as they are written, the oldest first",
        ))
        .arg(limit_arg(
            "How many entries at most; the server gives at most 100 [default: 50]",
        ))
        .arg(
            option("before", "ID", "Only entries older than this one")
                .value_parser(values::id)
                .conflicts_with_all(["after", "follow"]),
        )
        .arg(
            option(
                "after",
                "ID",
                "Only entries newer than this one, the oldest first",
            )
            .value_parser(values::id),
        )
        .arg(option("actor", "ID", "Only entries of this member").value_parser(values::id))
        .arg(
            option("action", "ACTION", "Only entries of this action")
                .value_parser(values::audit_action),
        )
        .arg(
            option(
                "target",
                "KIND[:ID]",
                "Only entries about this target: server, channel, role, member, message, join_code or ban, with or without an id",
            )
            .value_parser(values::audit_target),
        )
        .arg(
            option(
                "since",
                "TIME",
                "Only entries written at or after this time: 2026-11-14, 2026-11-14T10:30:00Z, or a duration ago such as 2h",
            )
            .value_parser(text::parse_moment),
        )
        .arg(
            option("until", "TIME", "Only entries written before this time")
                .value_parser(text::parse_moment),
        )
        .after_help(format!("Actions:\n  {actions}")),
    )
}

fn message_commands() -> Grammar {
    group("message", "Moderation of messages")
        .subcommand(
            leaf("delete", "Delete a message (one's own, or ManageMessages)")
                .arg(id_arg("id", "The message")),
        )
        .subcommand(leaf("pin", "Pin a message (PinMessages)").arg(id_arg("id", "The message")))
        .subcommand(leaf("unpin", "Unpin a message (PinMessages)").arg(id_arg("id", "The message")))
}

fn identity_commands() -> Grammar {
    group("identity", "The identity this program signs in with")
        .subcommand(
            leaf(
                "new",
                "Make a new identity key and write it to a file only its owner can read",
            )
            .arg(
                positional("file", "Where to write the key file; an existing file is not replaced")
                    .value_name("FILE")
                    .value_parser(clap::value_parser!(PathBuf)),
            ),
        )
        .subcommand(leaf(
            "show",
            "Show the public key and the fingerprint of the identity; the key itself is never printed",
        ))
}

/// The whole grammar of the command line.
#[must_use]
pub fn grammar() -> Grammar {
    let grammar = Grammar::new("partiesctl")
        // The same name in every help text, whatever the file is called.
        .bin_name("partiesctl")
        .version(env!("CARGO_PKG_VERSION"))
        .about("The admin command-line client of Parties: every management request of the protocol as a command")
        .long_about(
            "The admin command-line client of Parties.\n\n\
             It signs in to a server over the network like any client, with an identity key, \
             and sends the same requests the window sends: its power is exactly that of the \
             identity's roles.",
        )
        .subcommand_required(true)
        .arg_required_else_help(true)
        .after_help(AFTER_HELP)
        .subcommand(leaf("status", "Show a summary of the server and of this connection"))
        .subcommand(leaf(
            "stats",
            "Show the live figures of the server and what its host is configured to do (ManageServer)",
        ))
        .subcommand(settings_commands())
        .subcommand(owner_commands())
        .subcommand(channel_commands())
        .subcommand(role_commands())
        .subcommand(member_commands())
        .subcommand(ban_commands())
        .subcommand(joincode_commands())
        .subcommand(audit_commands())
        .subcommand(message_commands())
        .subcommand(leaf(
            "permissions",
            "List the permissions by name, as the options that take permissions accept them",
        ))
        .subcommand(identity_commands());
    global_options(grammar)
}

/// Reads a command line.
///
/// `args` begins with the name of the program. `env` answers for the
/// environment variables named in this module; nothing else of the
/// process is looked at.
///
/// # Errors
///
/// A [`UsageError`] with the text to show when the arguments do not form a
/// command.
pub fn parse<I, S>(args: I, env: &dyn Fn(&str) -> Option<String>) -> Result<Parsed, UsageError>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString> + Clone,
{
    let matches = match grammar().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) => {
            return match error.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    Ok(Parsed::Print(error.to_string()))
                }
                _ => Err(UsageError(error.to_string())),
            };
        }
    };
    invocation(&matches, env)
        .map(|invocation| Parsed::Run(Box::new(invocation)))
        .map_err(UsageError::new)
}

/// One value of an argument. An argument the grammar does not define reads
/// as absent: a mistake in this file is a usage error, not a panic.
fn one<T: Clone + Send + Sync + 'static>(matches: &ArgMatches, name: &str) -> Option<T> {
    matches.try_get_one::<T>(name).ok().flatten().cloned()
}

fn many<T: Clone + Send + Sync + 'static>(matches: &ArgMatches, name: &str) -> Vec<T> {
    matches
        .try_get_many::<T>(name)
        .ok()
        .flatten()
        .map(|values| values.cloned().collect())
        .unwrap_or_default()
}

fn is_set(matches: &ArgMatches, name: &str) -> bool {
    one::<bool>(matches, name).unwrap_or(false)
}

fn required<T: Clone + Send + Sync + 'static>(
    matches: &ArgMatches,
    name: &str,
) -> Result<T, String> {
    one(matches, name).ok_or_else(|| format!("<{name}> is missing"))
}

fn text_of(matches: &ArgMatches, name: &str) -> String {
    one::<String>(matches, name).unwrap_or_default()
}

/// The command of a command line and the matches of its last level, which
/// hold the options that may stand anywhere.
fn command(matches: &ArgMatches) -> Result<(Command, &ArgMatches), String> {
    let no_command = || "a command is missing".to_owned();
    let (name, sub) = matches.subcommand().ok_or_else(no_command)?;
    let nested = || sub.subcommand().ok_or_else(no_command);
    Ok(match name {
        "status" => (Command::Status, sub),
        "stats" => (Command::Stats, sub),
        "permissions" => (Command::Permissions, sub),
        "settings" => {
            let (name, leaf) = nested()?;
            (settings_command(name, leaf)?, leaf)
        }
        "owner" => {
            let (_, leaf) = nested()?;
            // The token is settled with the options: it may come from
            // the environment.
            (
                Command::OwnerClaim {
                    token: Source::Stdin,
                },
                leaf,
            )
        }
        "channel" => {
            let (name, leaf) = nested()?;
            if name == "overwrite" {
                let (name, leaf) = leaf.subcommand().ok_or_else(no_command)?;
                (overwrite_command(name, leaf)?, leaf)
            } else {
                (channel_command(name, leaf)?, leaf)
            }
        }
        "role" => {
            let (name, leaf) = nested()?;
            (role_command(name, leaf)?, leaf)
        }
        "member" => {
            let (name, leaf) = nested()?;
            (member_command(name, leaf)?, leaf)
        }
        "ban" => {
            let (name, leaf) = nested()?;
            (ban_command(name, leaf)?, leaf)
        }
        "joincode" => {
            let (name, leaf) = nested()?;
            (joincode_command(name, leaf)?, leaf)
        }
        "audit" => {
            let (_, leaf) = nested()?;
            (audit_command(leaf), leaf)
        }
        "message" => {
            let (name, leaf) = nested()?;
            let id = required(leaf, "id")?;
            let command = match name {
                "delete" => Command::MessageDelete { id },
                "pin" => Command::MessagePin { id, pinned: true },
                _ => Command::MessagePin { id, pinned: false },
            };
            (command, leaf)
        }
        "identity" => {
            let (name, leaf) = nested()?;
            let command = match name {
                "new" => Command::IdentityNew {
                    path: required(leaf, "file")?,
                },
                _ => Command::IdentityShow,
            };
            (command, leaf)
        }
        other => return Err(format!("`{other}` is not a command")),
    })
}

fn settings_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    let revision = one(leaf, "revision");
    Ok(match name {
        "get" => Command::SettingsGet {
            key: match one::<String>(leaf, "key") {
                None => None,
                Some(name) => Some(setting_key(&name)?),
            },
        },
        "set" => {
            let pairs = many::<String>(leaf, "pairs");
            if !pairs.len().is_multiple_of(2) {
                return Err(format!(
                    "`{}` has no value: settings are given as KEY VALUE pairs",
                    text::visible(pairs.last().map_or("", String::as_str))
                ));
            }
            let mut changes = Vec::with_capacity(pairs.len() / 2);
            for pair in pairs.chunks_exact(2) {
                let key = setting_key(&pair[0])?;
                if changes.iter().any(|(seen, _)| *seen == key) {
                    return Err(format!("{} is set twice", key.name()));
                }
                changes.push((key, key.parse(&pair[1])?));
            }
            Command::SettingsSet { changes, revision }
        }
        "password" => {
            let password = match (is_set(leaf, "stdin"), one::<PathBuf>(leaf, "file")) {
                (true, None) => Source::Stdin,
                (false, Some(file)) => Source::File(file),
                (true, Some(_)) => return Err("--stdin and --file cannot both be given".to_owned()),
                (false, None) => {
                    return Err(
                        "say where the password comes from: --stdin or --file FILE".to_owned()
                    );
                }
            };
            Command::SettingsPassword { password, revision }
        }
        "new-members" => {
            let period_ms = one::<core::time::Duration>(leaf, "period")
                .map(|period| u64::try_from(period.as_millis()).unwrap_or(u64::MAX));
            let require_role = one(leaf, "require-role");
            let restricted = one(leaf, "restricted");
            if period_ms.is_none() && require_role.is_none() && restricted.is_none() {
                return Err(
                    "nothing to change: give --period, --require-role or --restricted".to_owned(),
                );
            }
            Command::SettingsNewMembers {
                period_ms,
                require_role,
                restricted,
                revision,
            }
        }
        _ => Command::SettingsCaps {
            caps: caps(leaf)?,
            revision,
        },
    })
}

fn setting_key(name: &str) -> Result<SettingKey, String> {
    SettingKey::from_name(name).ok_or_else(|| {
        format!(
            "`{}` is not a setting; `partiesctl settings get --help` lists them",
            text::visible(name)
        )
    })
}

/// The caps of a command line; a cap named twice is a mistake.
fn caps(leaf: &ArgMatches) -> Result<Vec<(LimitName, Option<u32>)>, String> {
    let caps = many::<(LimitName, Option<u32>)>(leaf, "cap");
    distinct(caps.iter().map(|(name, _)| *name))?;
    Ok(caps)
}

fn role_limits(leaf: &ArgMatches) -> Result<Vec<(LimitName, u32)>, String> {
    let limits = many::<(LimitName, u32)>(leaf, "limit");
    distinct(limits.iter().map(|(name, _)| *name))?;
    Ok(limits)
}

fn distinct(names: impl Iterator<Item = LimitName>) -> Result<(), String> {
    let mut seen = Vec::new();
    for name in names {
        if seen.contains(&name) {
            return Err(format!("{} is given twice", name.name()));
        }
        seen.push(name);
    }
    Ok(())
}

fn channel_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    let revision = one(leaf, "revision");
    Ok(match name {
        "list" => Command::ChannelList,
        "show" => Command::ChannelShow {
            id: required(leaf, "id")?,
        },
        "create" => Command::ChannelCreate(NewChannel {
            name: required(leaf, "name")?,
            kind: one(leaf, "kind").unwrap_or(v2::ChannelKind::Text),
            parent: one(leaf, "parent").unwrap_or(0),
            topic: text_of(leaf, "topic"),
            user_limit: one(leaf, "user-limit").unwrap_or(0),
            slow_mode: one(leaf, "slow-mode").unwrap_or(0),
            caps: caps(leaf)?,
        }),
        "update" => {
            let edit = ChannelEdit {
                name: one(leaf, "name"),
                topic: one(leaf, "topic"),
                parent: one(leaf, "parent"),
                user_limit: one(leaf, "user-limit"),
                slow_mode: one(leaf, "slow-mode"),
                caps: caps(leaf)?,
            };
            if edit == ChannelEdit::default() {
                return Err(
                    "nothing to change: give --name, --topic, --parent, --user-limit, --slow-mode or --cap"
                        .to_owned(),
                );
            }
            Command::ChannelUpdate {
                id: required(leaf, "id")?,
                edit,
                revision,
            }
        }
        "rename" => Command::ChannelUpdate {
            id: required(leaf, "id")?,
            edit: ChannelEdit {
                name: Some(required(leaf, "name")?),
                ..ChannelEdit::default()
            },
            revision,
        },
        "move" => Command::ChannelUpdate {
            id: required(leaf, "id")?,
            edit: ChannelEdit {
                parent: Some(required(leaf, "parent")?),
                ..ChannelEdit::default()
            },
            revision,
        },
        "order" => {
            let ids = many::<u64>(leaf, "ids");
            no_duplicates(&ids)?;
            Command::ChannelOrder {
                parent: one(leaf, "parent").unwrap_or(0),
                ids,
            }
        }
        "delete" => Command::ChannelDelete {
            id: required(leaf, "id")?,
        },
        _ => Command::ChannelSync {
            id: required(leaf, "id")?,
            revision,
        },
    })
}

fn no_duplicates(ids: &[u64]) -> Result<(), String> {
    for (index, id) in ids.iter().enumerate() {
        if ids[..index].contains(id) {
            return Err(format!("the id {id} is given twice"));
        }
    }
    Ok(())
}

fn overwrite_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    let channel = required(leaf, "channel")?;
    if name == "list" {
        return Ok(Command::OverwriteList { channel });
    }
    let target = match (one::<RoleRef>(leaf, "role"), one::<u64>(leaf, "member")) {
        (Some(role), None) => OverwriteTarget::Role(role),
        (None, Some(member)) => OverwriteTarget::Member(member),
        (Some(_), Some(_)) => {
            return Err("an overwrite is for a role or for a member, not both".to_owned());
        }
        (None, None) => {
            return Err("say whose overwrite: --role ROLE or --member ID".to_owned());
        }
    };
    let revision = one(leaf, "revision");
    Ok(match name {
        "set" => {
            let allow = one(leaf, "allow").unwrap_or(Permissions::EMPTY);
            let deny = one(leaf, "deny").unwrap_or(Permissions::EMPTY);
            if allow.intersects(deny) {
                return Err(format!(
                    "an overwrite cannot allow and deny the same permission: {}",
                    values::permission_names(allow.intersection(deny)).join(", ")
                ));
            }
            Command::OverwriteSet {
                channel,
                target,
                allow,
                deny,
                revision,
            }
        }
        _ => Command::OverwriteDelete {
            channel,
            target,
            revision,
        },
    })
}

fn role_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    Ok(match name {
        "list" => Command::RoleList,
        "show" => Command::RoleShow {
            role: required(leaf, "role")?,
        },
        "create" => Command::RoleCreate(NewRole {
            name: required(leaf, "name")?,
            color: one(leaf, "color").unwrap_or(0),
            permissions: one(leaf, "permissions").unwrap_or(Permissions::EMPTY),
            hoisted: is_set(leaf, "hoisted"),
            mentionable: is_set(leaf, "mentionable"),
            requires_hardware_key: is_set(leaf, "requires-hardware-key"),
            limits: role_limits(leaf)?,
        }),
        "update" => {
            let grant = one::<Permissions>(leaf, "grant");
            let revoke = one::<Permissions>(leaf, "revoke");
            let permissions = match one::<Permissions>(leaf, "permissions") {
                Some(set) => Some(PermissionEdit::Set(set)),
                None if grant.is_some() || revoke.is_some() => {
                    let grant = grant.unwrap_or(Permissions::EMPTY);
                    let revoke = revoke.unwrap_or(Permissions::EMPTY);
                    if grant.intersects(revoke) {
                        return Err(format!(
                            "a permission cannot be granted and revoked at once: {}",
                            values::permission_names(grant.intersection(revoke)).join(", ")
                        ));
                    }
                    Some(PermissionEdit::Change { grant, revoke })
                }
                None => None,
            };
            let edit = RoleEdit {
                name: one(leaf, "name"),
                color: one(leaf, "color"),
                permissions,
                hoisted: one(leaf, "hoisted"),
                mentionable: one(leaf, "mentionable"),
                requires_hardware_key: one(leaf, "requires-hardware-key"),
                limits: role_limits(leaf)?,
            };
            if edit == RoleEdit::default() {
                return Err(
                    "nothing to change: give --name, --color, --permissions, --grant, --revoke, --hoisted, --mentionable, --requires-hardware-key or --limit"
                        .to_owned(),
                );
            }
            Command::RoleUpdate {
                role: required(leaf, "role")?,
                edit,
                revision: one(leaf, "revision"),
            }
        }
        "order" => {
            let ids = many::<u64>(leaf, "ids");
            no_duplicates(&ids)?;
            Command::RoleOrder { ids }
        }
        "delete" => Command::RoleDelete {
            id: required(leaf, "role")?,
        },
        "assign" => Command::RoleAssign {
            role: required(leaf, "role")?,
            member: required(leaf, "member")?,
        },
        _ => Command::RoleRevoke {
            role: required(leaf, "role")?,
            member: required(leaf, "member")?,
        },
    })
}

fn new_ban(leaf: &ArgMatches, member: u64, range: Option<AddressRange>) -> NewBan {
    NewBan {
        member,
        range,
        duration: one(leaf, "duration").unwrap_or(0),
        with_address: is_set(leaf, "with-address"),
        revoke_join_codes: is_set(leaf, "revoke-join-codes"),
    }
}

fn member_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    if name == "list" {
        return Ok(Command::MemberList {
            query: text_of(leaf, "query"),
            role: one(leaf, "role").unwrap_or(0),
            after: one(leaf, "after").unwrap_or(0),
            limit: one(leaf, "limit").unwrap_or(0),
            all: is_set(leaf, "all"),
        });
    }
    if name == "unban" {
        return Ok(Command::Unban {
            ban: required(leaf, "ban")?,
        });
    }
    let id = required(leaf, "id")?;
    Ok(match name {
        "show" => Command::MemberShow { id },
        "nickname" => Command::MemberNickname {
            id,
            nickname: text_of(leaf, "nickname"),
        },
        "kick" => Command::MemberKick { id },
        "ban" => Command::Ban(new_ban(leaf, id, None)),
        "timeout" => Command::MemberTimeout {
            id,
            duration: required(leaf, "duration")?,
        },
        "mute" => Command::MemberMute {
            id,
            muted: !is_set(leaf, "off"),
        },
        "deafen" => Command::MemberDeafen {
            id,
            deafened: !is_set(leaf, "off"),
        },
        "move" => Command::MemberMove {
            id,
            channel: required(leaf, "channel")?,
            session: one(leaf, "session").unwrap_or(0),
        },
        "disconnect" => Command::MemberDisconnect {
            id,
            session: one(leaf, "session").unwrap_or(0),
        },
        _ => Command::MemberRemovePicture { id },
    })
}

fn ban_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    Ok(match name {
        "list" => Command::BanList {
            before: one(leaf, "before").unwrap_or(0),
            limit: one(leaf, "limit").unwrap_or(0),
            all: is_set(leaf, "all"),
        },
        "add" => {
            let member = one::<u64>(leaf, "member");
            let range = one::<AddressRange>(leaf, "address");
            if member.is_none() && range.is_none() {
                return Err("say whom to ban: --member ID, --address RANGE, or both".to_owned());
            }
            if member.is_none() && is_set(leaf, "with-address") {
                return Err("--with-address needs --member".to_owned());
            }
            Command::Ban(new_ban(leaf, member.unwrap_or(0), range))
        }
        _ => Command::Unban {
            ban: required(leaf, "ban")?,
        },
    })
}

fn joincode_command(name: &str, leaf: &ArgMatches) -> Result<Command, String> {
    Ok(match name {
        "create" => {
            let roles = many::<u64>(leaf, "role");
            no_duplicates(&roles)?;
            Command::JoinCodeCreate {
                label: text_of(leaf, "label"),
                max_uses: one(leaf, "uses").unwrap_or(0),
                lifetime: one(leaf, "lifetime").unwrap_or(0),
                roles,
            }
        }
        "list" => Command::JoinCodeList {
            before: one(leaf, "before").unwrap_or(0),
            limit: one(leaf, "limit").unwrap_or(0),
            all: is_set(leaf, "all"),
            include_inactive: is_set(leaf, "include-inactive"),
            creator: one(leaf, "creator").unwrap_or(0),
        },
        _ => Command::JoinCodeRevoke {
            id: required(leaf, "id")?,
        },
    })
}

fn audit_command(leaf: &ArgMatches) -> Command {
    Command::AuditTail(AuditQuery {
        follow: is_set(leaf, "follow"),
        limit: one(leaf, "limit").unwrap_or(0),
        before: one(leaf, "before").unwrap_or(0),
        after: one(leaf, "after").unwrap_or(0),
        actor: one(leaf, "actor").unwrap_or(0),
        action: one::<v2::AuditAction>(leaf, "action"),
        target: one::<AuditTargetFilter>(leaf, "target"),
        since: one::<Moment>(leaf, "since"),
        until: one::<Moment>(leaf, "until"),
    })
}

/// Reads the join code of an argument or of the environment. What is wrong
/// with it is said without repeating it.
fn join_code(text: &str, origin: &str) -> Result<JoinCode, String> {
    JoinCode::parse(text.trim()).map_err(|error| format!("{origin}: {error}"))
}

/// The options that may stand anywhere, the environment behind them, and
/// what the command needs of them.
fn invocation(
    matches: &ArgMatches,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Invocation, String> {
    let (mut command, leaf) = command(matches)?;
    let env = |name: &str| env(name).filter(|value| !value.is_empty());

    // Where to connect.
    let local = is_set(leaf, "local");
    let server_data = one::<PathBuf>(leaf, "server-data");
    if server_data.is_some() && !local {
        return Err(
            "--server-data names the data directory of --local: give --local too".to_owned(),
        );
    }
    // The link is read here and not by the grammar, whose errors repeat
    // the value: a link may carry a join code.
    let server = match one::<String>(leaf, "server") {
        Some(_) if local => return Err("--server and --local cannot both be given".to_owned()),
        Some(text) => Some(Target::Server(
            values::server(&text).map_err(|error| format!("--server: {error}"))?,
        )),
        None if local => Some(Target::Local {
            data_dir: server_data,
        }),
        None => match env(ENV_SERVER) {
            Some(text) => Some(Target::Server(
                values::server(&text).map_err(|error| format!("{ENV_SERVER}: {error}"))?,
            )),
            None => None,
        },
    };

    // As whom.
    let identity = match (
        one::<PathBuf>(leaf, "identity"),
        one::<PathBuf>(leaf, "client-data"),
    ) {
        (Some(_), Some(_)) => {
            return Err("--identity and --client-data cannot both be given".to_owned());
        }
        (Some(file), None) => Some(IdentitySource::KeyFile(file)),
        (None, Some(directory)) => Some(IdentitySource::ClientData(directory)),
        (None, None) => env(ENV_IDENTITY).map(|file| IdentitySource::KeyFile(PathBuf::from(file))),
    };

    // The join credential of a first contact: an argument wins over the
    // environment.
    let code_argument = one::<String>(leaf, "join-code");
    let code_stdin = is_set(leaf, "join-code-stdin");
    let password_stdin = is_set(leaf, "password-stdin");
    if usize::from(code_argument.is_some()) + usize::from(code_stdin) + usize::from(password_stdin)
        > 1
    {
        return Err(
            "--join-code, --join-code-stdin and --password-stdin exclude one another".to_owned(),
        );
    }
    let mut join = if let Some(code) = code_argument {
        Some(JoinSecret::Code(Source::Given(join_code(
            &code,
            "--join-code",
        )?)))
    } else if code_stdin {
        Some(JoinSecret::Code(Source::Stdin))
    } else if password_stdin {
        Some(JoinSecret::Password(Source::Stdin))
    } else {
        match (env(ENV_JOIN_CODE), env(ENV_JOIN_PASSWORD)) {
            (Some(_), Some(_)) => {
                return Err(format!(
                    "{ENV_JOIN_CODE} and {ENV_JOIN_PASSWORD} are both set: a first contact takes one join credential"
                ));
            }
            (Some(code), None) => Some(JoinSecret::Code(Source::Given(join_code(
                &code,
                ENV_JOIN_CODE,
            )?))),
            (None, Some(password)) => {
                Some(JoinSecret::Password(Source::Given(Secret::new(password))))
            }
            (None, None) => None,
        }
    };

    // The claim token is the join credential of `owner claim`.
    if let Command::OwnerClaim { token } = &mut command {
        let given = one::<String>(leaf, "token");
        let from_stdin = is_set(leaf, "token-stdin");
        let file = one::<PathBuf>(leaf, "token-file");
        if usize::from(given.is_some()) + usize::from(from_stdin) + usize::from(file.is_some()) > 1
        {
            return Err("--token, --token-stdin and --token-file exclude one another".to_owned());
        }
        let not_a_token = |origin: &str| format!("{origin}: a claim token is 64 hex digits");
        *token = if let Some(text) = given {
            Source::Given(ClaimToken::parse(&text).ok_or_else(|| not_a_token("--token"))?)
        } else if from_stdin {
            Source::Stdin
        } else if let Some(file) = file {
            Source::File(file)
        } else if let Some(text) = env(ENV_CLAIM_TOKEN) {
            Source::Given(ClaimToken::parse(&text).ok_or_else(|| not_a_token(ENV_CLAIM_TOKEN))?)
        } else {
            return Err(format!(
                "say where the claim token comes from: --token-stdin, --token-file FILE, {ENV_CLAIM_TOKEN} or --token TOKEN"
            ));
        };
        // A join credential from the environment is for the other
        // commands; one on this command line is a contradiction.
        if code_stdin || password_stdin || one::<String>(leaf, "join-code").is_some() {
            return Err(
                "owner claim takes no join code and no password: the token admits its bearer"
                    .to_owned(),
            );
        }
        join = None;
    }

    // The local token is the join credential of `--local`, and a login
    // presents one. A join credential from the environment is for the
    // other servers; one on this command line is a contradiction.
    if local {
        if code_stdin || password_stdin || one::<String>(leaf, "join-code").is_some() {
            return Err(
                "--local takes no join code and no password: the local token admits its bearer"
                    .to_owned(),
            );
        }
        join = None;
    }

    // Standard input carries one secret.
    let stdin_readers = usize::from(matches!(
        join,
        Some(JoinSecret::Code(Source::Stdin) | JoinSecret::Password(Source::Stdin))
    )) + usize::from(matches!(
        command,
        Command::OwnerClaim {
            token: Source::Stdin
        } | Command::SettingsPassword {
            password: Source::Stdin,
            ..
        }
    ));
    if stdin_readers > 1 {
        return Err("standard input can carry one secret, and two are asked from it".to_owned());
    }

    let timeout = one::<core::time::Duration>(leaf, "timeout").unwrap_or(DEFAULT_TIMEOUT);
    if timeout.is_zero() {
        return Err("--timeout must be longer than nothing".to_owned());
    }

    if command.needs_server() && server.is_none() {
        return Err(format!("no server: give --server LINK or set {ENV_SERVER}"));
    }
    if command.needs_identity() && identity.is_none() {
        return Err(format!(
            "no identity: give --identity FILE, --client-data DIR, or set {ENV_IDENTITY} (`partiesctl identity new FILE` makes a key file)"
        ));
    }

    Ok(Invocation {
        options: Options {
            server,
            identity,
            known_servers: one::<PathBuf>(leaf, "known-servers")
                .or_else(|| env(ENV_KNOWN_SERVERS).map(PathBuf::from)),
            trust_on_first_use: is_set(leaf, "trust-on-first-use"),
            join,
            display_name: one(leaf, "display-name"),
            json: is_set(leaf, "json"),
            timeout,
            reason: text_of(leaf, "reason"),
        },
        command,
    })
}
