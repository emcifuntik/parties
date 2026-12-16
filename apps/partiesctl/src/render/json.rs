//! The `--json` form of every result.
//!
//! One JSON object on one line per result. The shape is stable: a key is
//! never renamed or removed, and a new one may be added.
//!
//! Conventions:
//!
//! - **Identifiers are strings** of decimal digits (`"user_id": "41…"`):
//!   they are 64-bit and do not fit the numbers of JavaScript or `jq`. An
//!   identifier that is not set is `null`.
//! - **Instants** are numbers, milliseconds since the Unix epoch, in keys
//!   that end in `_at_ms` or `_until_ms`; 0 stands for "never" or "not
//!   set", as in the protocol.
//! - **Permissions** are arrays of the names of the catalogue
//!   (`partiesctl permissions`); a bit the catalogue does not define is
//!   `"bitN"`.
//! - **Enumerations** are lower-case names: `"text"`, `"online"`,
//!   `"member_kicked"`.
//! - **Text of the server** is given exactly, as JSON strings. Control
//!   characters and the characters that change the writing direction are
//!   written as `\uXXXX` escapes, so a terminal never acts on them and a
//!   JSON reader gets the text back unchanged.
//!
//! | Command | Object |
//! |---|---|
//! | `status` | `{"server": {"name", "address", "key", "fingerprint", "words", "owner_id", "join_policy", "settings_revision", "members", "channels", "roles"}, "session": {"user_id", "name", "session_id", "is_owner", "permissions"}}` |
//! | `stats` | `{"stats": {"server_version", "started_at_ms", "sessions", "unauthenticated_connections", "members", "members_online", "active_voice_channels", "voice_participants", "audio_tracks", "video_tracks", "ingress_bps", "egress_bps", "message_count", "database_bytes", "attachment_count", "attachment_bytes", "host": {"listen_addresses", "port", "public_address", "public_port", "max_connections", "max_unauthenticated", "max_file_storage"}}}` |
//! | `settings get`, `settings set`, `settings password`, `settings new-members`, `settings caps` | `{"settings": {"revision", <every key of settings get>, "join_password_set", "new_members": {"period_ms", "require_role", "restricted"}, "limit_caps": <caps>}}` |
//! | `settings get KEY` | `{"setting": {"key", "value"}}` |
//! | `channel list` | `{"channels": [<channel>]}` |
//! | `channel show`, `create`, `update`, `rename`, `move`, `sync`, `overwrite set`, `overwrite delete` | `{"channel": <channel>}` |
//! | `channel overwrite list` | `{"channel_id", "overwrites": [<overwrite>]}` |
//! | `role list` | `{"roles": [<role>]}` |
//! | `role show`, `create`, `update` | `{"role": <role>}` |
//! | `member list` | `{"members": [<member>], "reached_end", "next_after"}` |
//! | `member show` | `{"member": <member>, "voice": [{"session_id", "channel_id", "self_muted", "self_deafened"}]}` |
//! | `member ban`, `ban add` | `{"ban": <ban>}` |
//! | `ban list` | `{"bans": [<ban>], "reached_end", "next_before"}` |
//! | `joincode create` | `{"join_code": <join code>, "code", "link"}` |
//! | `joincode list` | `{"join_codes": [<join code>], "reached_end", "next_before"}` |
//! | `audit tail` | `{"entries": [<entry>], "reached_end"}`; with `--follow` one such object per batch of new entries |
//! | `permissions` | `{"permissions": [{"name", "bit", "group", "scope", "grants"}]}` |
//! | `identity show`, `identity new` | `{"identity": {"public_key", "fingerprint"}}` |
//! | Every other command | `{"ok": true}` |
//!
//! | Value | Keys |
//! |---|---|
//! | channel | `id`, `revision`, `kind` (`text`, `voice`, `category`), `parent_id`, `position`, `name`, `topic`, `user_limit`, `slow_mode_seconds`, `limit_caps`, `overwrites` |
//! | overwrite | `role_id`, `user_id` (one of them `null`), `allow`, `deny` |
//! | caps | The seven limits by name; `null` for a limit that is not capped |
//! | role | `id`, `revision`, `name`, `color` (`"#rrggbb"` or `null`), `position`, `permissions`, `limits` (the seven limits by name, 0 for not set), `hoisted`, `mentionable`, `requires_hardware_key` |
//! | member | `user_id`, `display_name`, `nickname`, `role_ids`, `presence` (`offline`, `online`, `idle`, `do_not_disturb`), `joined_at_ms`, `timeout_until_ms`, `server_muted`, `server_deafened`, `last_seen_at_ms`, `has_picture` |
//! | ban | `id`, `created_at_ms`, `user_id`, `display_name`, `address_range` (`"203.0.113.0/24"` or `null`), `with_address`, `actor_id`, `reason`, `expires_at_ms` |
//! | join code | `id`, `created_at_ms`, `label`, `creator_id`, `max_uses`, `uses`, `expires_at_ms`, `role_ids`, `state` (`active`, `spent`, `expired`, `revoked`), `redeemed_by` |
//! | entry | `id`, `at_ms`, `actor_id` (`null` for the server itself), `local` (whether it was done by a local session, `--local`, under that member), `action`, `target` (`{"kind", "id", "name"}`), `changes` (`[{"field", "before", "after", "secret"}]`), `reason` |
//!
//! An error is written to standard error as
//! `{"error": {"kind", "exit_code", "message", ...}}`
//! ([`CtlError::json`](crate::error::CtlError::json)).

use core::fmt::Write as _;
use core::net::{Ipv4Addr, Ipv6Addr};

use parties_perm::Permissions;
use parties_proto::ids::TimeSortableId;
use parties_proto::v2;
use serde_json::{Map, Value, json};

use crate::output::{Output, Status};
use crate::settings::{LimitName, SettingKey, SettingValue, join_policy_name, visibility_name};
use crate::text::is_hidden;
use crate::values::{AUDIT_TARGET_KINDS, audit_action_name, permission_names};

/// An identifier: a string of digits, or `null` for none.
fn id(id: u64) -> Value {
    if id == 0 {
        Value::Null
    } else {
        Value::String(id.to_string())
    }
}

fn ids(ids: &[u64]) -> Value {
    Value::Array(ids.iter().copied().map(id).collect())
}

/// When a time-sortable identifier was assigned; 0 for one that is none.
#[must_use]
pub fn created_at_ms(id: u64) -> u64 {
    TimeSortableId::from_raw(id).map_or(0, TimeSortableId::unix_ms)
}

fn permissions(mask: u64) -> Value {
    json!(permission_names(Permissions::from_bits_truncate(mask)))
}

/// The name of a channel kind.
#[must_use]
pub fn channel_kind_name(kind: i32) -> &'static str {
    match v2::ChannelKind::try_from(kind) {
        Ok(v2::ChannelKind::Category) => "category",
        Ok(v2::ChannelKind::Voice) => "voice",
        Ok(v2::ChannelKind::Text) => "text",
        Ok(v2::ChannelKind::Unspecified) | Err(_) => "unspecified",
    }
}

/// The name of a presence.
#[must_use]
pub fn presence_name(presence: i32) -> &'static str {
    match v2::Presence::try_from(presence) {
        Ok(v2::Presence::Offline) => "offline",
        Ok(v2::Presence::Online) => "online",
        Ok(v2::Presence::Idle) => "idle",
        Ok(v2::Presence::DoNotDisturb) => "do_not_disturb",
        Ok(v2::Presence::Unspecified) | Err(_) => "unspecified",
    }
}

/// The name of the state of a join code.
#[must_use]
pub fn join_code_state_name(state: i32) -> &'static str {
    match v2::JoinCodeState::try_from(state) {
        Ok(v2::JoinCodeState::Active) => "active",
        Ok(v2::JoinCodeState::Spent) => "spent",
        Ok(v2::JoinCodeState::Expired) => "expired",
        Ok(v2::JoinCodeState::Revoked) => "revoked",
        Ok(v2::JoinCodeState::Unspecified) | Err(_) => "unspecified",
    }
}

/// The name of an audit action; a number this version does not know is
/// `unknown_N`.
#[must_use]
pub fn action_name(action: i32) -> String {
    match v2::AuditAction::try_from(action) {
        Ok(v2::AuditAction::Unspecified) | Err(_) => format!("unknown_{action}"),
        Ok(action) => audit_action_name(action),
    }
}

/// The name of the kind of an audit target.
#[must_use]
pub fn target_kind_name(kind: i32) -> &'static str {
    v2::AuditTargetKind::try_from(kind)
        .ok()
        .and_then(|kind| {
            AUDIT_TARGET_KINDS
                .iter()
                .find(|(known, _)| *known == kind)
                .map(|(_, name)| *name)
        })
        .unwrap_or("unspecified")
}

/// A range of addresses as text: `203.0.113.0/24`. `None` for a range that
/// is not set or whose address has neither 4 nor 16 bytes.
#[must_use]
pub fn address_range(range: Option<&v2::AddressRange>) -> Option<String> {
    let range = range?;
    let address = if let Ok(bytes) = <[u8; 4]>::try_from(&range.address[..]) {
        Ipv4Addr::from(bytes).to_string()
    } else if let Ok(bytes) = <[u8; 16]>::try_from(&range.address[..]) {
        Ipv6Addr::from(bytes).to_string()
    } else {
        return None;
    };
    Some(format!("{address}/{}", range.prefix_len))
}

/// A colour as text: `#rrggbb`; `None` for no colour.
#[must_use]
pub fn color(color: u32) -> Option<String> {
    (color != 0).then(|| format!("#{:06x}", color & 0x00ff_ffff))
}

fn caps(caps: Option<&v2::LimitCaps>) -> Value {
    let caps = caps.copied().unwrap_or_default();
    let mut object = Map::new();
    for limit in LimitName::ALL {
        object.insert(limit.name().to_owned(), json!(limit.of_caps(&caps)));
    }
    Value::Object(object)
}

fn role_limits(limits: Option<&v2::RoleLimits>) -> Value {
    let limits = limits.copied().unwrap_or_default();
    let mut object = Map::new();
    for limit in LimitName::ALL {
        object.insert(limit.name().to_owned(), json!(limit.of_role(&limits)));
    }
    Value::Object(object)
}

fn overwrite(overwrite: &v2::Overwrite) -> Value {
    let (role_id, user_id) = match overwrite.target {
        Some(v2::overwrite::Target::RoleId(role)) => (role, 0),
        Some(v2::overwrite::Target::UserId(user)) => (0, user),
        None => (0, 0),
    };
    json!({
        "role_id": id(role_id),
        "user_id": id(user_id),
        "allow": permissions(overwrite.allow),
        "deny": permissions(overwrite.deny),
    })
}

fn channel(channel: &v2::Channel) -> Value {
    json!({
        "id": id(channel.id),
        "revision": channel.revision,
        "kind": channel_kind_name(channel.kind),
        "parent_id": id(channel.parent_id),
        "position": channel.position,
        "name": channel.name,
        "topic": channel.topic,
        "user_limit": channel.user_limit,
        "slow_mode_seconds": channel.slow_mode_seconds,
        "limit_caps": caps(channel.limit_caps.as_ref()),
        "overwrites": channel.overwrites.iter().map(overwrite).collect::<Vec<_>>(),
    })
}

fn role(role: &v2::Role) -> Value {
    json!({
        "id": id(role.id),
        "revision": role.revision,
        "name": role.name,
        "color": color(role.color),
        "position": role.position,
        "permissions": permissions(role.permissions),
        "limits": role_limits(role.limits.as_ref()),
        "hoisted": role.hoisted,
        "mentionable": role.mentionable,
        "requires_hardware_key": role.requires_hardware_key,
    })
}

fn member(member: &v2::Member) -> Value {
    json!({
        "user_id": id(member.user_id),
        "display_name": member.display_name,
        "nickname": member.nickname,
        "role_ids": ids(&member.role_ids),
        "presence": presence_name(member.presence),
        "joined_at_ms": member.joined_at_ms,
        "timeout_until_ms": member.timeout_until_ms,
        "server_muted": member.server_muted,
        "server_deafened": member.server_deafened,
        "last_seen_at_ms": member.last_seen_at_ms,
        "has_picture": !member.picture_sha512.is_empty(),
    })
}

fn ban(ban: &v2::Ban) -> Value {
    json!({
        "id": id(ban.id),
        "created_at_ms": created_at_ms(ban.id),
        "user_id": id(ban.user_id),
        "display_name": ban.display_name,
        "address_range": address_range(ban.address_range.as_ref()),
        "with_address": ban.with_address,
        "actor_id": id(ban.actor_id),
        "reason": ban.reason,
        "expires_at_ms": ban.expires_at_ms,
    })
}

fn join_code(code: &v2::JoinCode) -> Value {
    json!({
        "id": id(code.id),
        "created_at_ms": created_at_ms(code.id),
        "label": code.label,
        "creator_id": id(code.creator_id),
        "max_uses": code.max_uses,
        "uses": code.uses,
        "expires_at_ms": code.expires_at_ms,
        "role_ids": ids(&code.role_ids),
        "state": join_code_state_name(code.state),
        "redeemed_by": ids(&code.redeemed_by),
    })
}

fn audit_entry(entry: &v2::AuditEntry) -> Value {
    let target = entry.target.clone().unwrap_or_default();
    json!({
        "id": id(entry.id),
        "at_ms": created_at_ms(entry.id),
        "actor_id": id(entry.actor_id),
        // An action of a local session (`--local`), done under the member
        // of `actor_id`. The server's mark stays in `changes` as it came.
        "local": super::is_local_action(entry),
        "action": action_name(entry.action),
        "target": {
            "kind": target_kind_name(target.kind),
            "id": id(target.id),
            "name": target.name,
        },
        "changes": entry.changes.iter().map(|change| json!({
            "field": change.field,
            "before": change.before,
            "after": change.after,
            "secret": change.secret,
        })).collect::<Vec<_>>(),
        "reason": entry.reason,
    })
}

/// The value of one setting.
#[must_use]
pub fn setting_value(value: &SettingValue) -> Value {
    match value {
        SettingValue::Text(text) => json!(text),
        SettingValue::Number(number) => json!(number),
        SettingValue::Channel(channel) => id(*channel),
        SettingValue::Flag(flag) => json!(flag),
        SettingValue::JoinPolicy(policy) => json!(join_policy_name(*policy)),
        SettingValue::Visibility(visibility) => json!(visibility_name(*visibility)),
    }
}

fn settings(settings: &v2::ServerSettings) -> Value {
    let mut object = Map::new();
    object.insert("revision".to_owned(), json!(settings.revision));
    for key in SettingKey::ALL {
        object.insert(key.name().to_owned(), setting_value(&key.read(settings)));
    }
    object.insert(
        "join_password_set".to_owned(),
        json!(settings.join_password_set),
    );
    let new_members = settings.new_members.unwrap_or_default();
    object.insert(
        "new_members".to_owned(),
        json!({
            "period_ms": new_members.period_ms,
            "require_role": new_members.require_role,
            "restricted": permissions(new_members.restricted),
        }),
    );
    object.insert("limit_caps".to_owned(), caps(settings.limit_caps.as_ref()));
    Value::Object(object)
}

fn stats(stats: &v2::FetchServerStatsResult) -> Value {
    let host = stats.host.clone().unwrap_or_default();
    json!({
        "server_version": stats.server_version,
        "started_at_ms": stats.started_at_ms,
        "sessions": stats.sessions,
        "unauthenticated_connections": stats.unauthenticated_connections,
        "members": stats.members,
        "members_online": stats.members_online,
        "active_voice_channels": stats.active_voice_channels,
        "voice_participants": stats.voice_participants,
        "audio_tracks": stats.audio_tracks,
        "video_tracks": stats.video_tracks,
        "ingress_bps": stats.ingress_bps,
        "egress_bps": stats.egress_bps,
        "message_count": stats.message_count,
        "database_bytes": stats.database_bytes,
        "attachment_count": stats.attachment_count,
        "attachment_bytes": stats.attachment_bytes,
        "host": {
            "listen_addresses": host.listen_addresses,
            "port": host.port,
            "public_address": host.public_address,
            "public_port": host.public_port,
            "max_connections": host.max_connections,
            "max_unauthenticated": host.max_unauthenticated,
            "max_file_storage": host.max_file_storage,
        },
    })
}

fn status(status: &Status) -> Value {
    json!({
        "server": {
            "name": status.name,
            "address": status.address,
            "key": status.server_key,
            "fingerprint": status.fingerprint,
            "words": status.words,
            "owner_id": id(status.owner_id),
            "join_policy": join_policy_name(status.join_policy),
            "settings_revision": status.settings_revision,
            "members": status.members,
            "channels": status.channels,
            "roles": status.roles,
        },
        "session": {
            "user_id": id(status.user_id),
            "name": status.user_name,
            "session_id": id(status.session_id),
            "is_owner": status.is_owner,
            "permissions": permissions(status.permissions),
        },
    })
}

/// The JSON object of a result.
#[must_use]
pub fn output(output: &Output) -> Value {
    match output {
        Output::Done => json!({ "ok": true }),
        Output::Status(summary) => status(summary),
        Output::Stats(figures) => json!({ "stats": stats(figures) }),
        Output::Settings(current) => json!({ "settings": settings(current) }),
        Output::Setting { key, value } => json!({
            "setting": { "key": key.name(), "value": setting_value(value) },
        }),
        Output::Channels(channels) => json!({
            "channels": channels.iter().map(channel).collect::<Vec<_>>(),
        }),
        Output::Channel(one) => json!({ "channel": channel(one) }),
        Output::Overwrites {
            channel_id,
            overwrites,
        } => json!({
            "channel_id": id(*channel_id),
            "overwrites": overwrites.iter().map(overwrite).collect::<Vec<_>>(),
        }),
        Output::Roles(roles) => json!({ "roles": roles.iter().map(role).collect::<Vec<_>>() }),
        Output::Role(one) => json!({ "role": role(one) }),
        Output::Members {
            members,
            reached_end,
        } => json!({
            "members": members.iter().map(member).collect::<Vec<_>>(),
            "reached_end": reached_end,
            "next_after": next(*reached_end, members.last().map(|member| member.user_id)),
        }),
        Output::Member { member: one, voice } => json!({
            "member": member(one),
            "voice": voice.iter().map(|state| json!({
                "session_id": id(state.session_id),
                "channel_id": id(state.channel_id),
                "self_muted": state.self_muted,
                "self_deafened": state.self_deafened,
            })).collect::<Vec<_>>(),
        }),
        Output::Bans { bans, reached_end } => json!({
            "bans": bans.iter().map(ban).collect::<Vec<_>>(),
            "reached_end": reached_end,
            "next_before": next(*reached_end, bans.last().map(|ban| ban.id)),
        }),
        Output::Ban(one) => json!({ "ban": ban(one) }),
        Output::JoinCodes {
            join_codes,
            reached_end,
        } => json!({
            "join_codes": join_codes.iter().map(join_code).collect::<Vec<_>>(),
            "reached_end": reached_end,
            "next_before": next(*reached_end, join_codes.last().map(|code| code.id)),
        }),
        Output::JoinCodeCreated {
            join_code: record,
            code,
            link,
        } => json!({
            "join_code": join_code(record),
            "code": code,
            "link": link,
        }),
        Output::Audit {
            entries,
            reached_end,
        } => json!({
            "entries": entries.iter().map(audit_entry).collect::<Vec<_>>(),
            "reached_end": reached_end,
        }),
        Output::Permissions(rows) => json!({
            "permissions": rows.iter().map(|row| json!({
                "name": row.name,
                "bit": row.bit,
                "group": row.group,
                "scope": row.scope,
                "grants": row.grants,
            })).collect::<Vec<_>>(),
        }),
        Output::Identity {
            public_key,
            fingerprint,
        } => json!({
            "identity": { "public_key": public_key, "fingerprint": fingerprint },
        }),
    }
}

/// Where the next page of a listing starts: the id of its last row, or
/// `null` when the listing is at its end.
fn next(reached_end: bool, last: Option<u64>) -> Value {
    match last {
        Some(last) if !reached_end => id(last),
        _ => Value::Null,
    }
}

/// A JSON value on one line, with its line end. Every character a terminal
/// would act on is an escape: the serializer escapes the control characters
/// below U+0020, and what [`is_hidden`] names besides them is written as
/// `\uXXXX` here. Such a character can only stand inside a string, so the
/// value reads back unchanged.
#[must_use]
pub fn line(value: &Value) -> String {
    let text = value.to_string();
    let mut escaped = String::with_capacity(text.len() + 1);
    for character in text.chars() {
        if is_hidden(character) {
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                // Writing to a `String` cannot fail.
                let _ = write!(escaped, "\\u{unit:04x}");
            }
        } else {
            escaped.push(character);
        }
    }
    escaped.push('\n');
    escaped
}

#[cfg(test)]
mod tests {
    use parties_proto::bytes::Bytes;

    use super::*;
    use crate::output::PermissionRow;

    /// An id as the server assigns them: above 2^53, where the numbers of
    /// JavaScript stop being exact.
    const BIG: u64 = (27_000_000_000 << 22) | 5;
    const _: () = assert!(BIG > 1 << 53);

    fn round_trip(value: &Value) -> Value {
        let text = line(value);
        assert!(text.ends_with('\n'));
        assert_eq!(text.matches('\n').count(), 1, "one line");
        assert!(
            !text.trim_end().chars().any(is_hidden),
            "nothing a terminal acts on: {text:?}"
        );
        serde_json::from_str(&text).expect("valid JSON")
    }

    #[test]
    fn ids_are_strings_and_none_is_null() {
        assert_eq!(id(BIG), json!(BIG.to_string()));
        assert_eq!(id(0), Value::Null);
        assert_eq!(ids(&[1, BIG]), json!(["1", BIG.to_string()]));
    }

    #[test]
    fn hostile_text_is_escaped_and_reads_back_unchanged() {
        let name = "a\u{1b}[2J\u{202e}gpj.exe\u{200f}\n\"\\\u{7f}\u{e0041}שלום";
        let value = output(&Output::Channel(Box::new(v2::Channel {
            id: BIG,
            name: name.to_owned(),
            ..Default::default()
        })));
        let text = line(&value);
        assert!(text.contains("\\u001b"));
        assert!(text.contains("\\u202e"));
        assert!(text.contains("\\u200f"));
        assert!(text.contains("\\u007f"));
        // A character above the basic plane is a surrogate pair.
        assert!(text.contains("\\udb40\\udc41"));
        // Right-to-left text itself stays text.
        assert!(text.contains("שלום"));
        let read = round_trip(&value);
        assert_eq!(read["channel"]["name"], name);
        assert_eq!(read, value);
    }

    #[test]
    fn a_channel_has_its_shape() {
        let value = round_trip(&output(&Output::Channel(Box::new(v2::Channel {
            id: BIG,
            revision: 3,
            kind: v2::ChannelKind::Voice as i32,
            parent_id: 0,
            position: 2,
            name: "Lobby".into(),
            topic: "talk".into(),
            overwrites: vec![
                v2::Overwrite {
                    target: Some(v2::overwrite::Target::RoleId(9)),
                    allow: Permissions::CONNECT.bits(),
                    deny: Permissions::SPEAK.bits() | (1 << 15),
                },
                v2::Overwrite {
                    target: Some(v2::overwrite::Target::UserId(BIG)),
                    allow: 0,
                    deny: 0,
                },
            ],
            user_limit: 8,
            limit_caps: Some(v2::LimitCaps {
                max_video_height: Some(720),
                ..Default::default()
            }),
            slow_mode_seconds: 0,
        }))));
        assert_eq!(
            value,
            json!({"channel": {
                "id": BIG.to_string(),
                "revision": 3,
                "kind": "voice",
                "parent_id": null,
                "position": 2,
                "name": "Lobby",
                "topic": "talk",
                "user_limit": 8,
                "slow_mode_seconds": 0,
                "limit_caps": {
                    "max_video_bitrate": null,
                    "max_video_height": 720,
                    "max_video_fps": null,
                    "max_aux_audio_bitrate": null,
                    "max_upload_size": null,
                    "daily_upload_quota": null,
                    "max_published_video_tracks": null,
                },
                "overwrites": [
                    {"role_id": "9", "user_id": null, "allow": ["Connect"], "deny": ["bit15", "Speak"]},
                    {"role_id": null, "user_id": BIG.to_string(), "allow": [], "deny": []},
                ],
            }})
        );
        let list = output(&Output::Channels(vec![v2::Channel::default()]));
        assert_eq!(list["channels"][0]["kind"], "unspecified");
        let overwrites = output(&Output::Overwrites {
            channel_id: 4,
            overwrites: vec![v2::Overwrite::default()],
        });
        assert_eq!(overwrites["channel_id"], "4");
        assert_eq!(overwrites["overwrites"][0]["role_id"], Value::Null);
    }

    #[test]
    fn a_role_has_its_shape() {
        let value = round_trip(&output(&Output::Role(Box::new(v2::Role {
            id: 12,
            revision: 1,
            name: "Moderator".into(),
            color: 0x00ff_8800,
            position: 3,
            permissions: (Permissions::KICK_MEMBERS | Permissions::BAN_MEMBERS).bits(),
            limits: Some(v2::RoleLimits {
                max_upload_size: 50,
                ..Default::default()
            }),
            hoisted: true,
            mentionable: false,
            requires_hardware_key: false,
        }))));
        assert_eq!(
            value,
            json!({"role": {
                "id": "12",
                "revision": 1,
                "name": "Moderator",
                "color": "#ff8800",
                "position": 3,
                "permissions": ["KickMembers", "BanMembers"],
                "limits": {
                    "max_video_bitrate": 0,
                    "max_video_height": 0,
                    "max_video_fps": 0,
                    "max_aux_audio_bitrate": 0,
                    "max_upload_size": 50,
                    "daily_upload_quota": 0,
                    "max_published_video_tracks": 0,
                },
                "hoisted": true,
                "mentionable": false,
                "requires_hardware_key": false,
            }})
        );
        let list = output(&Output::Roles(vec![v2::Role::default()]));
        assert_eq!(list["roles"][0]["color"], Value::Null);
    }

    #[test]
    fn members_have_their_shape_and_say_where_the_next_page_starts() {
        let member = v2::Member {
            user_id: BIG,
            display_name: "Mila".into(),
            nickname: "M".into(),
            role_ids: vec![12],
            picture_sha512: Bytes::from_static(&[1; 64]),
            presence: v2::Presence::DoNotDisturb as i32,
            joined_at_ms: 1_794_652_205_000,
            timeout_until_ms: 0,
            server_muted: true,
            server_deafened: false,
            last_seen_at_ms: 0,
        };
        let page = round_trip(&output(&Output::Members {
            members: vec![member.clone()],
            reached_end: false,
        }));
        assert_eq!(
            page,
            json!({
                "members": [{
                    "user_id": BIG.to_string(),
                    "display_name": "Mila",
                    "nickname": "M",
                    "role_ids": ["12"],
                    "presence": "do_not_disturb",
                    "joined_at_ms": 1_794_652_205_000_u64,
                    "timeout_until_ms": 0,
                    "server_muted": true,
                    "server_deafened": false,
                    "last_seen_at_ms": 0,
                    "has_picture": true,
                }],
                "reached_end": false,
                "next_after": BIG.to_string(),
            })
        );
        let last = output(&Output::Members {
            members: vec![member.clone()],
            reached_end: true,
        });
        assert_eq!(last["next_after"], Value::Null);
        let empty = output(&Output::Members {
            members: Vec::new(),
            reached_end: false,
        });
        assert_eq!(empty["next_after"], Value::Null);

        let one = round_trip(&output(&Output::Member {
            member: Box::new(member),
            voice: vec![v2::VoiceState {
                session_id: 3,
                user_id: BIG,
                channel_id: 50,
                self_muted: true,
                ..Default::default()
            }],
        }));
        assert_eq!(one["member"]["user_id"], BIG.to_string());
        assert_eq!(
            one["voice"],
            json!([{"session_id": "3", "channel_id": "50", "self_muted": true, "self_deafened": false}])
        );
    }

    #[test]
    fn bans_and_join_codes_have_their_shapes() {
        let made = TimeSortableId::from_unix_ms(1_794_652_205_000, 1)
            .expect("an id")
            .get();
        let ban = v2::Ban {
            id: made,
            user_id: 7,
            display_name: "Jonas".into(),
            address_range: Some(v2::AddressRange {
                address: Bytes::from_static(&[203, 0, 113, 0]),
                prefix_len: 24,
            }),
            with_address: true,
            actor_id: 1,
            reason: "spam".into(),
            expires_at_ms: 0,
        };
        let value = round_trip(&output(&Output::Bans {
            bans: vec![ban.clone()],
            reached_end: false,
        }));
        assert_eq!(
            value,
            json!({
                "bans": [{
                    "id": made.to_string(),
                    "created_at_ms": 1_794_652_205_000_u64,
                    "user_id": "7",
                    "display_name": "Jonas",
                    "address_range": "203.0.113.0/24",
                    "with_address": true,
                    "actor_id": "1",
                    "reason": "spam",
                    "expires_at_ms": 0,
                }],
                "reached_end": false,
                "next_before": made.to_string(),
            })
        );
        assert_eq!(
            output(&Output::Ban(Box::new(ban)))["ban"]["id"],
            made.to_string()
        );
        let v6 = v2::AddressRange {
            address: Bytes::copy_from_slice(
                &"2001:db8::".parse::<Ipv6Addr>().expect("v6").octets(),
            ),
            prefix_len: 32,
        };
        assert_eq!(address_range(Some(&v6)).as_deref(), Some("2001:db8::/32"));
        let odd = v2::AddressRange {
            address: Bytes::from_static(&[1, 2, 3]),
            prefix_len: 8,
        };
        assert_eq!(address_range(Some(&odd)), None);
        assert_eq!(address_range(None), None);

        let record = v2::JoinCode {
            id: made,
            label: "for Jonas".into(),
            creator_id: 1,
            max_uses: 1,
            uses: 1,
            expires_at_ms: 1_794_652_999_000,
            role_ids: vec![12],
            state: v2::JoinCodeState::Spent as i32,
            redeemed_by: vec![7],
        };
        let created = round_trip(&output(&Output::JoinCodeCreated {
            join_code: Box::new(record.clone()),
            code: "7KQ2M-9X01T".into(),
            link: "parties://voice.example.org:7800/j/7KQ2M-9X01T#k=abc".into(),
        }));
        assert_eq!(
            created,
            json!({
                "join_code": {
                    "id": made.to_string(),
                    "created_at_ms": 1_794_652_205_000_u64,
                    "label": "for Jonas",
                    "creator_id": "1",
                    "max_uses": 1,
                    "uses": 1,
                    "expires_at_ms": 1_794_652_999_000_u64,
                    "role_ids": ["12"],
                    "state": "spent",
                    "redeemed_by": ["7"],
                },
                "code": "7KQ2M-9X01T",
                "link": "parties://voice.example.org:7800/j/7KQ2M-9X01T#k=abc",
            })
        );
        let list = output(&Output::JoinCodes {
            join_codes: vec![record],
            reached_end: true,
        });
        assert_eq!(list["join_codes"][0]["state"], "spent");
        assert_eq!(list["next_before"], Value::Null);
    }

    #[test]
    fn an_audit_entry_has_its_shape() {
        let made = TimeSortableId::from_unix_ms(1_794_652_205_000, 9)
            .expect("an id")
            .get();
        let value = round_trip(&output(&Output::Audit {
            entries: vec![
                v2::AuditEntry {
                    id: made,
                    actor_id: 1,
                    action: v2::AuditAction::MemberKicked as i32,
                    target: Some(v2::AuditTarget {
                        kind: v2::AuditTargetKind::Member as i32,
                        id: 7,
                        name: "Jonas".into(),
                    }),
                    changes: vec![v2::AuditChange {
                        field: "join_password".into(),
                        before: String::new(),
                        after: String::new(),
                        secret: true,
                    }],
                    reason: "spam".into(),
                },
                v2::AuditEntry {
                    id: made + 1,
                    actor_id: 0,
                    action: 999,
                    ..Default::default()
                },
            ],
            reached_end: true,
        }));
        assert_eq!(
            value,
            json!({
                "entries": [
                    {
                        "id": made.to_string(),
                        "at_ms": 1_794_652_205_000_u64,
                        "actor_id": "1",
                        "local": false,
                        "action": "member_kicked",
                        "target": {"kind": "member", "id": "7", "name": "Jonas"},
                        "changes": [{"field": "join_password", "before": "", "after": "", "secret": true}],
                        "reason": "spam",
                    },
                    {
                        "id": (made + 1).to_string(),
                        "at_ms": 1_794_652_205_000_u64,
                        "actor_id": null,
                        "local": false,
                        "action": "unknown_999",
                        "target": {"kind": "unspecified", "id": null, "name": ""},
                        "changes": [],
                        "reason": "",
                    },
                ],
                "reached_end": true,
            })
        );
    }

    #[test]
    fn settings_have_every_key_of_the_command_line() {
        let current = v2::ServerSettings {
            revision: 4,
            name: "Night Shift".into(),
            default_channel_id: BIG,
            join_policy: v2::JoinPolicy::JoinCode as i32,
            join_password_set: true,
            query_visibility: v2::QueryVisibility::Basic as i32,
            pictures_enabled: true,
            new_members: Some(v2::NewMemberPolicy {
                period_ms: 600_000,
                require_role: true,
                restricted: Permissions::ATTACH_FILES.bits(),
            }),
            ..Default::default()
        };
        let value = round_trip(&output(&Output::Settings(Box::new(current))));
        let settings = &value["settings"];
        for key in SettingKey::ALL {
            assert!(settings.get(key.name()).is_some(), "{}", key.name());
        }
        assert_eq!(settings["revision"], 4);
        assert_eq!(settings["name"], "Night Shift");
        assert_eq!(settings["default_channel_id"], BIG.to_string());
        assert_eq!(settings["afk_channel_id"], Value::Null);
        assert_eq!(settings["join_policy"], "join_code");
        assert_eq!(settings["query_visibility"], "basic");
        assert_eq!(settings["pictures_enabled"], true);
        assert_eq!(settings["join_password_set"], true);
        assert_eq!(
            settings["new_members"],
            json!({"period_ms": 600_000, "require_role": true, "restricted": ["AttachFiles"]})
        );
        assert_eq!(settings["limit_caps"]["max_video_fps"], Value::Null);

        let one = output(&Output::Setting {
            key: SettingKey::JoinPolicy,
            value: SettingValue::JoinPolicy(v2::JoinPolicy::Open),
        });
        assert_eq!(
            one,
            json!({"setting": {"key": "join_policy", "value": "open"}})
        );
    }

    #[test]
    fn status_stats_and_the_small_results_have_their_shapes() {
        let summary = Status {
            name: "Night Shift".into(),
            address: "voice.example.org:7800".into(),
            server_key: "key".into(),
            fingerprint: "00:11".into(),
            words: "one two three four five six".into(),
            user_id: BIG,
            user_name: "Mila".into(),
            session_id: 3,
            is_owner: true,
            owner_id: BIG,
            permissions: Permissions::ADMINISTRATOR.bits(),
            settings_revision: 2,
            members: 5,
            channels: 4,
            roles: 3,
            join_policy: v2::JoinPolicy::JoinCode,
        };
        assert_eq!(
            round_trip(&output(&Output::Status(Box::new(summary)))),
            json!({
                "server": {
                    "name": "Night Shift",
                    "address": "voice.example.org:7800",
                    "key": "key",
                    "fingerprint": "00:11",
                    "words": "one two three four five six",
                    "owner_id": BIG.to_string(),
                    "join_policy": "join_code",
                    "settings_revision": 2,
                    "members": 5,
                    "channels": 4,
                    "roles": 3,
                },
                "session": {
                    "user_id": BIG.to_string(),
                    "name": "Mila",
                    "session_id": "3",
                    "is_owner": true,
                    "permissions": ["Administrator"],
                },
            })
        );

        let figures = v2::FetchServerStatsResult {
            server_version: "2.0.0".into(),
            sessions: 2,
            host: Some(v2::HostConfiguration {
                listen_addresses: vec!["0.0.0.0".into()],
                port: 7800,
                ..Default::default()
            }),
            ..Default::default()
        };
        let value = round_trip(&output(&Output::Stats(Box::new(figures))));
        assert_eq!(value["stats"]["server_version"], "2.0.0");
        assert_eq!(value["stats"]["sessions"], 2);
        assert_eq!(value["stats"]["host"]["port"], 7800);
        // A host that configured no public address: empty, and port 0.
        assert_eq!(value["stats"]["host"]["public_address"], "");
        assert_eq!(value["stats"]["host"]["public_port"], 0);
        assert_eq!(
            value["stats"]["host"]["listen_addresses"],
            json!(["0.0.0.0"])
        );
        assert_eq!(
            value["stats"].as_object().map(Map::len),
            Some(17),
            "every figure of the schema"
        );

        assert_eq!(output(&Output::Done), json!({"ok": true}));
        assert_eq!(
            output(&Output::Identity {
                public_key: "key".into(),
                fingerprint: "00:11".into()
            }),
            json!({"identity": {"public_key": "key", "fingerprint": "00:11"}})
        );
        assert_eq!(
            output(&Output::Permissions(vec![PermissionRow {
                name: "ViewChannel",
                bit: 0,
                group: "General",
                scope: "channel",
                grants: "See the channel",
            }])),
            json!({"permissions": [{
                "name": "ViewChannel", "bit": 0, "group": "General", "scope": "channel",
                "grants": "See the channel",
            }]})
        );
    }
}
