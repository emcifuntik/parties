//! The form of every result a person reads: tables and lists of fields.
//!
//! Every text of a server passes through [`visible`] before it becomes a
//! cell, so a name cannot move the cursor, clear the screen or reorder the
//! line it stands in. Ids are shown with the name the mirror has for them
//! (`Mila (41…)`); the name is a convenience and may be stale, the id is
//! what the commands take.

use core::fmt::Write as _;

use parties_perm::Permissions;
use parties_proto::v2;

use crate::output::{Names, Output, Status};
use crate::render::json::{
    action_name, channel_kind_name, color, created_at_ms, join_code_state_name, presence_name,
    target_kind_name,
};
use crate::settings::{LimitName, SettingKey, SettingValue, join_policy_name, visibility_name};
use crate::text::{duration, time, visible};
use crate::values::permission_names;

/// What a cell shows for "none" or "not set".
const NONE: &str = "-";

/// Lays rows out in columns: every column as wide as its widest cell, two
/// spaces between columns, the last column not padded. Width is counted in
/// characters.
#[must_use]
pub fn columns(headers: &[&str], rows: &[Vec<String>]) -> String {
    let count = rows
        .iter()
        .map(Vec::len)
        .chain([headers.len()])
        .max()
        .unwrap_or(0);
    let mut widths = vec![0usize; count];
    for (width, header) in widths.iter_mut().zip(headers) {
        *width = header.chars().count();
    }
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut text = String::new();
    let mut write_row = |cells: &mut dyn Iterator<Item = &str>| {
        let mut line = String::new();
        for (index, cell) in cells.enumerate() {
            if index > 0 {
                line.push_str("  ");
            }
            line.push_str(cell);
            if index + 1 < widths.len() {
                let pad = widths[index].saturating_sub(cell.chars().count());
                line.extend(core::iter::repeat_n(' ', pad));
            }
        }
        text.push_str(line.trim_end());
        text.push('\n');
    };
    if !headers.is_empty() {
        write_row(&mut headers.iter().copied());
    }
    for row in rows {
        write_row(&mut row.iter().map(String::as_str));
    }
    text
}

/// A list of fields: `name  value`, the names padded to one width.
fn fields(rows: &[(&str, String)]) -> String {
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|(name, value)| vec![(*name).to_owned(), value.clone()])
        .collect();
    columns(&[], &rows)
}

/// An id with the name the mirror has for it; `-` for none.
fn named(names: &std::collections::BTreeMap<u64, String>, id: u64) -> String {
    match (id, names.get(&id)) {
        (0, _) => NONE.to_owned(),
        (_, Some(name)) => format!("{} ({id})", visible(name)),
        (_, None) => id.to_string(),
    }
}

fn id_or_none(id: u64) -> String {
    if id == 0 {
        NONE.to_owned()
    } else {
        id.to_string()
    }
}

fn text_or_none(text: &str) -> String {
    if text.is_empty() {
        NONE.to_owned()
    } else {
        visible(text).into_owned()
    }
}

fn permission_list(mask: u64) -> String {
    let names = permission_names(Permissions::from_bits_truncate(mask));
    if names.is_empty() {
        NONE.to_owned()
    } else {
        names.join(", ")
    }
}

fn yes_no(flag: bool) -> String {
    if flag { "yes" } else { "no" }.to_owned()
}

fn role_list(names: &Names, roles: &[u64]) -> String {
    if roles.is_empty() {
        return NONE.to_owned();
    }
    roles
        .iter()
        .map(|role| named(&names.roles, *role))
        .collect::<Vec<_>>()
        .join(", ")
}

fn caps_list(caps: Option<&v2::LimitCaps>) -> String {
    let caps = caps.copied().unwrap_or_default();
    let set: Vec<String> = LimitName::ALL
        .into_iter()
        .filter_map(|limit| {
            limit
                .of_caps(&caps)
                .map(|value| format!("{}={value}", limit.name()))
        })
        .collect();
    if set.is_empty() {
        NONE.to_owned()
    } else {
        set.join(", ")
    }
}

fn limits_list(limits: Option<&v2::RoleLimits>) -> String {
    let limits = limits.copied().unwrap_or_default();
    let set: Vec<String> = LimitName::ALL
        .into_iter()
        .filter(|limit| limit.of_role(&limits) != 0)
        .map(|limit| format!("{}={}", limit.name(), limit.of_role(&limits)))
        .collect();
    if set.is_empty() {
        NONE.to_owned()
    } else {
        set.join(", ")
    }
}

/// The value of a setting as people read it.
fn setting_text(value: &SettingValue) -> String {
    match value {
        SettingValue::Text(text) => text_or_none(text),
        SettingValue::Number(number) => number.to_string(),
        SettingValue::Channel(channel) => id_or_none(*channel),
        SettingValue::Flag(flag) => flag.to_string(),
        SettingValue::JoinPolicy(policy) => join_policy_name(*policy).to_owned(),
        SettingValue::Visibility(visibility) => visibility_name(*visibility).to_owned(),
    }
}

fn status(status: &Status) -> String {
    fields(&[
        ("server", text_or_none(&status.name)),
        ("address", status.address.clone()),
        ("server key", status.server_key.clone()),
        ("fingerprint", status.fingerprint.clone()),
        ("six words", status.words.clone()),
        ("owner", id_or_none(status.owner_id)),
        (
            "join policy",
            join_policy_name(status.join_policy).to_owned(),
        ),
        ("settings revision", status.settings_revision.to_string()),
        ("members", status.members.to_string()),
        ("channels", status.channels.to_string()),
        ("roles", status.roles.to_string()),
        (
            "signed in as",
            format!("{} ({})", visible(&status.user_name), status.user_id),
        ),
        ("session", status.session_id.to_string()),
        ("is owner", yes_no(status.is_owner)),
        ("permissions", permission_list(status.permissions)),
    ])
}

fn stats(stats: &v2::FetchServerStatsResult) -> String {
    let host = stats.host.clone().unwrap_or_default();
    let addresses = if host.listen_addresses.is_empty() {
        NONE.to_owned()
    } else {
        host.listen_addresses
            .iter()
            .map(|address| visible(address).into_owned())
            .collect::<Vec<_>>()
            .join(", ")
    };
    fields(&[
        ("server version", text_or_none(&stats.server_version)),
        ("started", time(stats.started_at_ms)),
        ("sessions", stats.sessions.to_string()),
        (
            "unauthenticated connections",
            stats.unauthenticated_connections.to_string(),
        ),
        ("members", stats.members.to_string()),
        ("members online", stats.members_online.to_string()),
        (
            "active voice channels",
            stats.active_voice_channels.to_string(),
        ),
        ("voice participants", stats.voice_participants.to_string()),
        ("audio tracks", stats.audio_tracks.to_string()),
        ("video tracks", stats.video_tracks.to_string()),
        ("ingress", format!("{} bit/s", stats.ingress_bps)),
        ("egress", format!("{} bit/s", stats.egress_bps)),
        ("messages", stats.message_count.to_string()),
        ("database", format!("{} bytes", stats.database_bytes)),
        ("attachments", stats.attachment_count.to_string()),
        (
            "attachment storage",
            format!("{} bytes", stats.attachment_bytes),
        ),
        ("host: listen addresses", addresses),
        ("host: port", host.port.to_string()),
        (
            "host: public address",
            if host.public_address.is_empty() {
                "none: the server makes no join codes".to_owned()
            } else {
                format!(
                    "{} port {}",
                    visible(&host.public_address),
                    host.public_port
                )
            },
        ),
        ("host: max connections", host.max_connections.to_string()),
        (
            "host: max unauthenticated",
            host.max_unauthenticated.to_string(),
        ),
        (
            "host: max file storage",
            format!("{} MiB", host.max_file_storage),
        ),
    ])
}

fn settings(settings: &v2::ServerSettings) -> String {
    let mut rows: Vec<(&str, String)> = vec![("revision", settings.revision.to_string())];
    for key in SettingKey::ALL {
        rows.push((key.name(), setting_text(&key.read(settings))));
    }
    rows.push(("join_password_set", settings.join_password_set.to_string()));
    let new_members = settings.new_members.unwrap_or_default();
    rows.push(("new_members.period", duration(new_members.period_ms / 1000)));
    rows.push((
        "new_members.require_role",
        new_members.require_role.to_string(),
    ));
    rows.push((
        "new_members.restricted",
        permission_list(new_members.restricted),
    ));
    rows.push(("limit_caps", caps_list(settings.limit_caps.as_ref())));
    fields(&rows)
}

/// The channels in the order a client shows them: the top level by
/// position, and the channels of a category under it. A channel whose
/// category is not among them stands at the top level.
fn channel_tree(channels: &[v2::Channel]) -> Vec<(usize, &v2::Channel)> {
    let known = |id: u64| channels.iter().any(|channel| channel.id == id);
    let mut top: Vec<&v2::Channel> = channels
        .iter()
        .filter(|channel| channel.parent_id == 0 || !known(channel.parent_id))
        .collect();
    top.sort_by_key(|channel| (channel.position, channel.id));
    let mut ordered = Vec::with_capacity(channels.len());
    for channel in top {
        ordered.push((0, channel));
        let mut children: Vec<&v2::Channel> = channels
            .iter()
            .filter(|child| child.parent_id == channel.id && child.id != channel.id)
            .collect();
        children.sort_by_key(|child| (child.position, child.id));
        ordered.extend(children.into_iter().map(|child| (1, child)));
    }
    ordered
}

fn channels(channels: &[v2::Channel]) -> String {
    let rows: Vec<Vec<String>> = channel_tree(channels)
        .into_iter()
        .map(|(depth, channel)| {
            vec![
                channel.id.to_string(),
                channel_kind_name(channel.kind).to_owned(),
                id_or_none(channel.parent_id),
                channel.position.to_string(),
                format!("{}{}", "  ".repeat(depth), visible(&channel.name)),
                text_or_none(&channel.topic),
            ]
        })
        .collect();
    columns(&["ID", "KIND", "PARENT", "POS", "NAME", "TOPIC"], &rows)
}

fn overwrites(names: &Names, overwrites: &[v2::Overwrite]) -> String {
    if overwrites.is_empty() {
        return "no overwrites\n".to_owned();
    }
    let rows: Vec<Vec<String>> = overwrites
        .iter()
        .map(|overwrite| {
            let target = match overwrite.target {
                Some(v2::overwrite::Target::RoleId(role)) => {
                    format!("role {}", named(&names.roles, role))
                }
                Some(v2::overwrite::Target::UserId(user)) => {
                    format!("member {}", named(&names.members, user))
                }
                None => NONE.to_owned(),
            };
            vec![
                target,
                permission_list(overwrite.allow),
                permission_list(overwrite.deny),
            ]
        })
        .collect();
    columns(&["TARGET", "ALLOW", "DENY"], &rows)
}

fn channel(names: &Names, channel: &v2::Channel) -> String {
    let mut text = fields(&[
        ("id", channel.id.to_string()),
        ("revision", channel.revision.to_string()),
        ("kind", channel_kind_name(channel.kind).to_owned()),
        ("parent", named(&names.channels, channel.parent_id)),
        ("position", channel.position.to_string()),
        ("name", text_or_none(&channel.name)),
        ("topic", text_or_none(&channel.topic)),
        ("user limit", channel.user_limit.to_string()),
        ("slow mode", duration(u64::from(channel.slow_mode_seconds))),
        ("caps", caps_list(channel.limit_caps.as_ref())),
    ]);
    text.push('\n');
    text.push_str(&overwrites(names, &channel.overwrites));
    text
}

fn roles(roles: &[v2::Role]) -> String {
    let mut sorted: Vec<&v2::Role> = roles.iter().collect();
    sorted.sort_by_key(|role| (core::cmp::Reverse(role.position), role.id));
    let rows: Vec<Vec<String>> = sorted
        .into_iter()
        .map(|role| {
            vec![
                role.id.to_string(),
                role.position.to_string(),
                text_or_none(&role.name),
                color(role.color).unwrap_or_else(|| NONE.to_owned()),
                permission_list(role.permissions),
            ]
        })
        .collect();
    columns(&["ID", "POS", "NAME", "COLOR", "PERMISSIONS"], &rows)
}

fn role(role: &v2::Role) -> String {
    fields(&[
        ("id", role.id.to_string()),
        ("revision", role.revision.to_string()),
        ("name", text_or_none(&role.name)),
        (
            "color",
            color(role.color).unwrap_or_else(|| NONE.to_owned()),
        ),
        ("position", role.position.to_string()),
        ("permissions", permission_list(role.permissions)),
        ("limits", limits_list(role.limits.as_ref())),
        ("hoisted", yes_no(role.hoisted)),
        ("mentionable", yes_no(role.mentionable)),
        ("requires hardware key", yes_no(role.requires_hardware_key)),
    ])
}

/// What moderation has on a member: `timeout until …`, `muted`, `deafened`.
fn member_flags(member: &v2::Member) -> String {
    let mut flags = Vec::new();
    if member.timeout_until_ms != 0 {
        flags.push(format!("timeout until {}", time(member.timeout_until_ms)));
    }
    if member.server_muted {
        flags.push("muted".to_owned());
    }
    if member.server_deafened {
        flags.push("deafened".to_owned());
    }
    if flags.is_empty() {
        NONE.to_owned()
    } else {
        flags.join(", ")
    }
}

fn members(names: &Names, members: &[v2::Member], reached_end: bool) -> String {
    let rows: Vec<Vec<String>> = members
        .iter()
        .map(|member| {
            vec![
                member.user_id.to_string(),
                text_or_none(&member.display_name),
                text_or_none(&member.nickname),
                role_list(names, &member.role_ids),
                presence_name(member.presence).to_owned(),
                time(member.joined_at_ms),
                member_flags(member),
            ]
        })
        .collect();
    let mut text = columns(
        &[
            "ID",
            "NAME",
            "NICKNAME",
            "ROLES",
            "PRESENCE",
            "JOINED",
            "MODERATION",
        ],
        &rows,
    );
    if let Some(last) = members.last()
        && !reached_end
    {
        let _ = writeln!(text, "(more: --after {})", last.user_id);
    }
    text
}

fn member(names: &Names, member: &v2::Member, voice: &[v2::VoiceState]) -> String {
    let mut text = fields(&[
        ("id", member.user_id.to_string()),
        ("display name", text_or_none(&member.display_name)),
        ("nickname", text_or_none(&member.nickname)),
        ("roles", role_list(names, &member.role_ids)),
        ("presence", presence_name(member.presence).to_owned()),
        ("joined", time(member.joined_at_ms)),
        ("last seen", time(member.last_seen_at_ms)),
        ("timeout until", time(member.timeout_until_ms)),
        ("server muted", yes_no(member.server_muted)),
        ("server deafened", yes_no(member.server_deafened)),
        ("picture", yes_no(!member.picture_sha512.is_empty())),
    ]);
    for state in voice {
        let _ = writeln!(
            text,
            "in voice: session {} in channel {}{}{}",
            state.session_id,
            named(&names.channels, state.channel_id),
            if state.self_muted { ", muted" } else { "" },
            if state.self_deafened {
                ", deafened"
            } else {
                ""
            },
        );
    }
    text
}

fn ban_row(names: &Names, ban: &v2::Ban) -> Vec<String> {
    let member = match ban.display_name.as_str() {
        "" => ban.user_id.to_string(),
        name => format!("{} ({})", visible(name), ban.user_id),
    };
    vec![
        ban.id.to_string(),
        time(created_at_ms(ban.id)),
        member,
        named(&names.members, ban.actor_id),
        if ban.expires_at_ms == 0 {
            "never".to_owned()
        } else {
            time(ban.expires_at_ms)
        },
        text_or_none(&ban.reason),
    ]
}

const BAN_HEADERS: [&str; 6] = ["ID", "MADE", "MEMBER", "BY", "EXPIRES", "REASON"];

fn bans(names: &Names, bans: &[v2::Ban], reached_end: bool) -> String {
    let rows: Vec<Vec<String>> = bans.iter().map(|ban| ban_row(names, ban)).collect();
    let mut text = columns(&BAN_HEADERS, &rows);
    if let Some(last) = bans.last()
        && !reached_end
    {
        let _ = writeln!(text, "(more: --before {})", last.id);
    }
    text
}

fn join_code_row(names: &Names, code: &v2::JoinCode) -> Vec<String> {
    vec![
        code.id.to_string(),
        text_or_none(&code.label),
        named(&names.members, code.creator_id),
        format!("{}/{}", code.uses, code.max_uses.max(1)),
        time(code.expires_at_ms),
        join_code_state_name(code.state).to_owned(),
        role_list(names, &code.role_ids),
    ]
}

const JOIN_CODE_HEADERS: [&str; 7] = [
    "ID", "LABEL", "CREATOR", "USES", "EXPIRES", "STATE", "ROLES",
];

fn join_codes(names: &Names, codes: &[v2::JoinCode], reached_end: bool) -> String {
    let rows: Vec<Vec<String>> = codes
        .iter()
        .map(|code| join_code_row(names, code))
        .collect();
    let mut text = columns(&JOIN_CODE_HEADERS, &rows);
    if let Some(last) = codes.last()
        && !reached_end
    {
        let _ = writeln!(text, "(more: --before {})", last.id);
    }
    text
}

fn audit_row(names: &Names, entry: &v2::AuditEntry) -> Vec<String> {
    let actor = if entry.actor_id == 0 {
        "server".to_owned()
    } else {
        named(&names.members, entry.actor_id)
    };
    let target = entry.target.as_ref().map_or_else(
        || NONE.to_owned(),
        |target| {
            let mut text = target_kind_name(target.kind).to_owned();
            if !target.name.is_empty() {
                let _ = write!(text, " {}", visible(&target.name));
            }
            if target.id != 0 {
                let _ = write!(text, " ({})", target.id);
            }
            text
        },
    );
    // An action of a local session (`--local`) has a column of its own:
    // the server's mark is its first change, and is not listed again among
    // what changed.
    let local = super::is_local_action(entry);
    let listed = entry.changes.get(usize::from(local)..).unwrap_or_default();
    let changes = if listed.is_empty() {
        NONE.to_owned()
    } else {
        listed
            .iter()
            .map(|change| {
                if change.secret {
                    format!("{}: changed", visible(&change.field))
                } else {
                    format!(
                        "{}: {} -> {}",
                        visible(&change.field),
                        text_or_none(&change.before),
                        text_or_none(&change.after)
                    )
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    vec![
        entry.id.to_string(),
        time(created_at_ms(entry.id)),
        actor,
        (if local { "local" } else { NONE }).to_owned(),
        action_name(entry.action),
        target,
        text_or_none(&entry.reason),
        changes,
    ]
}

/// The headers of the audit log's table. `LOCAL` says `local` for an action
/// of a local session (`--local`): done at the server's host, under the
/// member in `ACTOR`.
pub const AUDIT_HEADERS: [&str; 8] = [
    "ID", "TIME", "ACTOR", "LOCAL", "ACTION", "TARGET", "REASON", "CHANGES",
];

/// The rows of audit entries without the header line: what `audit tail
/// --follow` prints for every batch after the first.
#[must_use]
pub fn audit_rows(names: &Names, entries: &[v2::AuditEntry]) -> String {
    let rows: Vec<Vec<String>> = entries
        .iter()
        .map(|entry| audit_row(names, entry))
        .collect();
    columns(&[], &rows)
}

fn audit(names: &Names, entries: &[v2::AuditEntry]) -> String {
    let rows: Vec<Vec<String>> = entries
        .iter()
        .map(|entry| audit_row(names, entry))
        .collect();
    columns(&AUDIT_HEADERS, &rows)
}

/// The text of a result for a person.
#[must_use]
pub fn output(output: &Output, names: &Names) -> String {
    match output {
        Output::Done => "ok\n".to_owned(),
        Output::Status(summary) => status(summary),
        Output::Stats(figures) => stats(figures),
        Output::Settings(current) => settings(current),
        Output::Setting { value, .. } => format!("{}\n", setting_text(value)),
        Output::Channels(list) => channels(list),
        Output::Channel(one) => channel(names, one),
        Output::Overwrites {
            overwrites: list, ..
        } => overwrites(names, list),
        Output::Roles(list) => roles(list),
        Output::Role(one) => role(one),
        Output::Members {
            members: list,
            reached_end,
        } => members(names, list, *reached_end),
        Output::Member { member: one, voice } => member(names, one, voice),
        Output::Bans {
            bans: list,
            reached_end,
        } => bans(names, list, *reached_end),
        Output::Ban(one) => columns(&BAN_HEADERS, &[ban_row(names, one)]),
        Output::JoinCodes {
            join_codes: list,
            reached_end,
        } => join_codes(names, list, *reached_end),
        Output::JoinCodeCreated {
            join_code,
            code,
            link,
        } => fields(&[
            ("code", code.clone()),
            ("link", link.clone()),
            ("id", join_code.id.to_string()),
            ("label", text_or_none(&join_code.label)),
            ("uses", join_code.max_uses.max(1).to_string()),
            ("expires", time(join_code.expires_at_ms)),
            ("roles", role_list(names, &join_code.role_ids)),
        ]),
        Output::Audit { entries, .. } => audit(names, entries),
        Output::Permissions(rows) => {
            let rows: Vec<Vec<String>> = rows
                .iter()
                .map(|row| {
                    vec![
                        row.name.to_owned(),
                        row.bit.to_string(),
                        row.group.to_owned(),
                        row.scope.to_owned(),
                        row.grants.to_owned(),
                    ]
                })
                .collect();
            columns(&["NAME", "BIT", "GROUP", "SCOPE", "GRANTS"], &rows)
        }
        Output::Identity {
            public_key,
            fingerprint,
        } => fields(&[
            ("public key", public_key.clone()),
            ("fingerprint", fingerprint.clone()),
        ]),
        Output::Picture(None) => "no picture\n".to_owned(),
        Output::Picture(Some(picture)) => fields(&[
            ("sha512", picture.sha512.clone()),
            ("format", picture.format.to_owned()),
            ("size", format!("{} bytes", picture.bytes.len())),
        ]),
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::bytes::Bytes;
    use parties_proto::ids::TimeSortableId;

    use super::*;
    use crate::output::{PermissionRow, ServerPicture};
    use crate::text::is_hidden;

    /// A name that tries everything: an escape sequence, a direction
    /// override, a line break and a backslash.
    const HOSTILE: &str = "x\u{1b}[2J\u{202e}gpj\nq\\";
    const SHOWN: &str = "x\\u{1b}[2J\\u{202e}gpj\\nq\\\\";

    fn names() -> Names {
        Names {
            roles: [(12, "Moderator".to_owned()), (13, HOSTILE.to_owned())].into(),
            channels: [(50, "Lobby".to_owned())].into(),
            members: [(1, "Mila".to_owned()), (7, HOSTILE.to_owned())].into(),
        }
    }

    /// Nothing but printable text and the line ends of the table itself.
    fn assert_clean(text: &str) {
        for line in text.lines() {
            assert!(
                !line.chars().any(is_hidden),
                "a hidden character in {line:?}"
            );
        }
        assert!(text.ends_with('\n'));
    }

    fn id_at(unix_ms: u64) -> u64 {
        TimeSortableId::from_unix_ms(unix_ms, 1)
            .expect("an id")
            .get()
    }

    #[test]
    fn columns_are_as_wide_as_their_widest_cell() {
        let text = columns(
            &["ID", "NAME"],
            &[
                vec!["1".into(), "general".into()],
                vec!["1000".into(), "x".into()],
            ],
        );
        assert_eq!(text, "ID    NAME\n1     general\n1000  x\n");
        // Width is counted in characters, not bytes.
        let text = columns(&["A", "B"], &[vec!["名前".into(), "x".into()]]);
        assert_eq!(text, "A   B\n名前  x\n");
        // No header, and no trailing spaces.
        assert_eq!(columns(&[], &[vec!["a".into(), String::new()]]), "a\n");
        assert_eq!(columns(&["ID"], &[]), "ID\n");
    }

    #[test]
    fn channels_are_listed_as_a_tree() {
        let channel = |id, kind: v2::ChannelKind, parent_id, position, name: &str| v2::Channel {
            id,
            kind: kind as i32,
            parent_id,
            position,
            name: name.to_owned(),
            ..Default::default()
        };
        let text = output(
            &Output::Channels(vec![
                channel(4, v2::ChannelKind::Voice, 2, 1, "Lobby"),
                channel(1, v2::ChannelKind::Text, 0, 1, "general"),
                channel(3, v2::ChannelKind::Text, 2, 0, HOSTILE),
                channel(2, v2::ChannelKind::Category, 0, 0, "Games"),
                channel(5, v2::ChannelKind::Text, 99, 0, "orphan"),
            ]),
            &names(),
        );
        assert_clean(&text);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6);
        assert!(lines[0].starts_with("ID  KIND"));
        assert!(lines[1].starts_with("2   category  -       0    Games"));
        assert!(lines[2].contains(&format!("    {SHOWN}")));
        assert!(lines[3].starts_with("4   voice     2       1      Lobby"));
        // Position 0 at the top level, after the category with the lower id.
        assert!(lines[4].starts_with("5   text      99      0    orphan"));
        assert!(lines[5].starts_with("1   text      -       1    general"));
    }

    #[test]
    fn a_channel_shows_its_overwrites_with_names() {
        let text = output(
            &Output::Channel(Box::new(v2::Channel {
                id: 4,
                revision: 2,
                kind: v2::ChannelKind::Voice as i32,
                parent_id: 50,
                name: "Stage".into(),
                topic: HOSTILE.into(),
                slow_mode_seconds: 90,
                limit_caps: Some(v2::LimitCaps {
                    max_video_height: Some(720),
                    ..Default::default()
                }),
                overwrites: vec![
                    v2::Overwrite {
                        target: Some(v2::overwrite::Target::RoleId(12)),
                        allow: Permissions::CONNECT.bits(),
                        deny: 0,
                    },
                    v2::Overwrite {
                        target: Some(v2::overwrite::Target::UserId(7)),
                        allow: 0,
                        deny: (Permissions::SPEAK | Permissions::STREAM_SCREEN).bits(),
                    },
                ],
                ..Default::default()
            })),
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains("parent      Lobby (50)"));
        assert!(text.contains(&format!("topic       {SHOWN}")));
        assert!(text.contains("slow mode   1m30s"));
        assert!(text.contains("caps        max_video_height=720"));
        assert!(text.contains("role Moderator (12)"));
        assert!(text.contains(&format!("member {SHOWN} (7)")));
        assert!(text.contains("Speak, StreamScreen"));

        let none = output(
            &Output::Overwrites {
                channel_id: 4,
                overwrites: Vec::new(),
            },
            &names(),
        );
        assert_eq!(none, "no overwrites\n");
    }

    #[test]
    fn roles_are_listed_most_senior_first() {
        let role = |id, position, name: &str, permissions: Permissions| v2::Role {
            id,
            position,
            name: name.to_owned(),
            permissions: permissions.bits(),
            ..Default::default()
        };
        let text = output(
            &Output::Roles(vec![
                role(100, 0, "@everyone", Permissions::VIEW_CHANNEL),
                role(13, 2, HOSTILE, Permissions::EMPTY),
                v2::Role {
                    color: 0x00ff_8800,
                    ..role(
                        12,
                        1,
                        "Moderator",
                        Permissions::KICK_MEMBERS | Permissions::BAN_MEMBERS,
                    )
                },
            ]),
            &names(),
        );
        assert_clean(&text);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].starts_with("13   2"));
        assert!(lines[1].contains(SHOWN));
        assert!(lines[2].starts_with("12   1    Moderator "));
        assert!(lines[2].ends_with("  #ff8800  KickMembers, BanMembers"));
        assert!(lines[3].starts_with("100  0    @everyone"));

        let one = output(
            &Output::Role(Box::new(v2::Role {
                limits: Some(v2::RoleLimits {
                    max_upload_size: 50,
                    ..Default::default()
                }),
                ..role(12, 1, "Moderator", Permissions::KICK_MEMBERS)
            })),
            &names(),
        );
        assert!(one.contains("limits                 max_upload_size=50"));
        assert!(one.contains("permissions            KickMembers"));
    }

    #[test]
    fn members_show_their_roles_and_moderation() {
        let list = vec![
            v2::Member {
                user_id: 1,
                display_name: "Mila".into(),
                role_ids: vec![12, 99],
                presence: v2::Presence::Online as i32,
                joined_at_ms: 1_794_652_205_000,
                ..Default::default()
            },
            v2::Member {
                user_id: 7,
                display_name: HOSTILE.into(),
                nickname: "\u{200f}rtl".into(),
                presence: v2::Presence::Offline as i32,
                timeout_until_ms: 1_794_652_205_000,
                server_muted: true,
                server_deafened: true,
                ..Default::default()
            },
        ];
        let text = output(
            &Output::Members {
                members: list.clone(),
                reached_end: false,
            },
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains("Moderator (12), 99"));
        assert!(text.contains("2026-11-14 10:30:05Z"));
        assert!(text.contains(SHOWN));
        assert!(text.contains("\\u{200f}rtl"));
        assert!(text.contains("timeout until 2026-11-14 10:30:05Z, muted, deafened"));
        assert!(text.ends_with("(more: --after 7)\n"));
        let last = output(
            &Output::Members {
                members: list.clone(),
                reached_end: true,
            },
            &names(),
        );
        assert!(!last.contains("more:"));

        let one = output(
            &Output::Member {
                member: Box::new(list[1].clone()),
                voice: vec![v2::VoiceState {
                    session_id: 3,
                    channel_id: 50,
                    self_muted: true,
                    ..Default::default()
                }],
            },
            &names(),
        );
        assert_clean(&one);
        assert!(one.contains("server muted     yes"));
        assert!(one.contains("in voice: session 3 in channel Lobby (50), muted"));
    }

    #[test]
    fn bans_and_join_codes_are_listed() {
        let ban = v2::Ban {
            id: id_at(1_794_652_205_000),
            user_id: 7,
            display_name: HOSTILE.into(),
            actor_id: 1,
            reason: "spam\u{7}".into(),
            expires_at_ms: 0,
        };
        let text = output(
            &Output::Bans {
                bans: vec![ban.clone()],
                reached_end: false,
            },
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains(&format!("{SHOWN} (7)")));
        assert!(text.contains("Mila (1)"));
        assert!(text.contains("never"));
        assert!(text.contains("spam\\u{7}"));
        assert!(text.contains(&format!("(more: --before {})", ban.id)));
        let one = output(&Output::Ban(Box::new(ban)), &names());
        assert!(one.starts_with("ID"));
        assert_eq!(one.lines().count(), 2);

        let code = v2::JoinCode {
            id: id_at(1_794_652_205_000),
            label: HOSTILE.into(),
            creator_id: 1,
            max_uses: 0,
            uses: 0,
            expires_at_ms: 1_794_652_205_000,
            role_ids: vec![12],
            state: v2::JoinCodeState::Active as i32,
            redeemed_by: Vec::new(),
        };
        let text = output(
            &Output::JoinCodes {
                join_codes: vec![code.clone()],
                reached_end: true,
            },
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains(SHOWN));
        assert!(text.contains("0/1"));
        assert!(text.contains("active"));
        assert!(text.contains("Moderator (12)"));
        let created = output(
            &Output::JoinCodeCreated {
                join_code: Box::new(code),
                code: "7KQ2M-9X01T".into(),
                link: "parties://voice.example.org:7800/j/7KQ2M-9X01T#h=abc".into(),
            },
            &names(),
        );
        assert_clean(&created);
        assert!(created.starts_with("code     7KQ2M-9X01T\n"));
        assert!(created.contains("link     parties://voice.example.org:7800/j/7KQ2M-9X01T#h=abc"));
    }

    #[test]
    fn the_audit_log_names_the_actor_the_target_and_the_reason() {
        let entries = vec![
            v2::AuditEntry {
                id: id_at(1_794_652_205_000),
                actor_id: 1,
                action: v2::AuditAction::MemberKicked as i32,
                target: Some(v2::AuditTarget {
                    kind: v2::AuditTargetKind::Member as i32,
                    id: 7,
                    name: HOSTILE.into(),
                }),
                changes: Vec::new(),
                reason: "spam\u{202e}".into(),
            },
            v2::AuditEntry {
                id: id_at(1_794_652_206_000),
                actor_id: 0,
                action: v2::AuditAction::ServerUpdated as i32,
                target: Some(v2::AuditTarget {
                    kind: v2::AuditTargetKind::Server as i32,
                    ..Default::default()
                }),
                changes: vec![
                    v2::AuditChange {
                        field: "name".into(),
                        before: "Old".into(),
                        after: HOSTILE.into(),
                        secret: false,
                    },
                    v2::AuditChange {
                        field: "join_password".into(),
                        secret: true,
                        ..Default::default()
                    },
                ],
                reason: String::new(),
            },
        ];
        let text = output(
            &Output::Audit {
                entries: entries.clone(),
                reached_end: true,
            },
            &names(),
        );
        assert_clean(&text);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("ID"));
        assert!(lines[1].contains("2026-11-14 10:30:05Z"));
        assert!(lines[1].contains("Mila (1)"));
        assert!(lines[1].contains("member_kicked"));
        assert!(lines[1].contains(&format!("member {SHOWN} (7)")));
        assert!(lines[1].contains("spam\\u{202e}"));
        assert!(lines[2].contains("server  "));
        assert!(lines[2].contains("server_updated"));
        assert!(lines[2].contains(&format!("name: Old -> {SHOWN}; join_password: changed")));

        // The rows of a later batch come without the header.
        let rows = audit_rows(&names(), &entries);
        assert_eq!(rows.lines().count(), 2);
        assert!(!rows.contains("ACTION"));
    }

    #[test]
    fn settings_status_and_stats_are_lists_of_fields() {
        let text = output(
            &Output::Settings(Box::new(v2::ServerSettings {
                revision: 4,
                name: HOSTILE.into(),
                default_slow_mode_seconds: 300,
                join_policy: v2::JoinPolicy::JoinCode as i32,
                query_visibility: v2::QueryVisibility::Full as i32,
                new_members: Some(v2::NewMemberPolicy {
                    period_ms: 600_000,
                    require_role: true,
                    restricted: Permissions::ATTACH_FILES.bits(),
                }),
                ..Default::default()
            })),
            &names(),
        );
        assert_clean(&text);
        for key in SettingKey::ALL {
            assert!(
                text.lines().any(|line| line.starts_with(key.name())),
                "{}",
                key.name()
            );
        }
        assert!(text.contains(&format!("  {SHOWN}")));
        assert!(text.contains("join_policy                       join_code"));
        assert!(text.contains("query_visibility                  full"));
        assert!(text.contains("new_members.period                10m"));
        assert!(text.contains("new_members.restricted            AttachFiles"));
        assert_eq!(
            output(
                &Output::Setting {
                    key: SettingKey::DefaultSlowMode,
                    value: SettingValue::Number(300)
                },
                &names()
            ),
            "300\n"
        );

        let text = output(
            &Output::Status(Box::new(Status {
                name: HOSTILE.into(),
                address: "voice.example.org:7800".into(),
                server_key: "key".into(),
                fingerprint: "00:11".into(),
                words: "one two three four five six".into(),
                user_id: 1,
                user_name: HOSTILE.into(),
                session_id: 3,
                is_owner: true,
                owner_id: 1,
                permissions: Permissions::ADMINISTRATOR.bits(),
                settings_revision: 2,
                members: 5,
                channels: 4,
                roles: 3,
                join_policy: v2::JoinPolicy::Open,
            })),
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains("six words          one two three four five six"));
        assert!(text.contains(&format!("signed in as       {SHOWN} (1)")));
        assert!(text.contains("permissions        Administrator"));

        let text = output(
            &Output::Stats(Box::new(v2::FetchServerStatsResult {
                server_version: HOSTILE.into(),
                started_at_ms: 1_794_652_205_000,
                sessions: 2,
                host: Some(v2::HostConfiguration {
                    listen_addresses: vec!["0.0.0.0".into(), HOSTILE.into()],
                    port: 7800,
                    ..Default::default()
                }),
                ..Default::default()
            })),
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains("started                      2026-11-14 10:30:05Z"));
        assert!(text.contains(&format!("0.0.0.0, {SHOWN}")));
        assert!(text.contains("host: public address         none: the server makes no join codes"));

        let text = output(
            &Output::Stats(Box::new(v2::FetchServerStatsResult {
                host: Some(v2::HostConfiguration {
                    public_address: HOSTILE.into(),
                    public_port: 7801,
                    ..Default::default()
                }),
                ..Default::default()
            })),
            &names(),
        );
        assert_clean(&text);
        assert!(text.contains(&format!("{SHOWN} port 7801")));
    }

    #[test]
    fn the_small_results_are_one_line_or_two() {
        assert_eq!(output(&Output::Done, &names()), "ok\n");
        assert_eq!(output(&Output::Picture(None), &names()), "no picture\n");
        assert_eq!(
            output(
                &Output::Picture(Some(Box::new(ServerPicture {
                    sha512: "ab".into(),
                    format: "png",
                    bytes: Bytes::from_static(b"\x89PNG"),
                }))),
                &names()
            ),
            "sha512  ab\nformat  png\nsize    4 bytes\n"
        );
        assert_eq!(
            output(
                &Output::Identity {
                    public_key: "key".into(),
                    fingerprint: "00:11".into()
                },
                &names()
            ),
            "public key   key\nfingerprint  00:11\n"
        );
        let text = output(
            &Output::Permissions(vec![PermissionRow {
                name: "ViewChannel",
                bit: 0,
                group: "General",
                scope: "channel",
                grants: "See the channel",
            }]),
            &names(),
        );
        assert_eq!(
            text,
            "NAME         BIT  GROUP    SCOPE    GRANTS\nViewChannel  0    General  channel  See the channel\n"
        );
    }
}
