//! The mapping: from the rows of a 1.x server to the rows of a 2.0 server.
//!
//! Everything here is a function of its arguments: no database, no file, no
//! clock. The import time is an argument, and so is what the disk said
//! about each file. What a function repairs or leaves out goes into the
//! [`Report`] it is handed.
//!
//! # Rules
//!
//! **Names** (of users, channels, the server). A name the 2.0 rules accept
//! (`parties_proto::text`) is taken in the normal form they return. One
//! they reject is repaired in this order, and each step is reported:
//! characters no name may hold are removed; a name that is too long is cut
//! at the end; a name of which nothing is left is replaced by a generated
//! one (`User 17`, `channel-3`). Two channels of the same kind that end up
//! with the same name are told apart by a number: `Lobby`, `Lobby (2)`.
//!
//! **Roles.** The 1.x role numbers become the roles of a new 2.0 server
//! (`docs/rust-rewrite/05-permissions-and-roles.md` sections 9 and 12):
//! Admin becomes the role "Admin", Moderator the role "Moderator", User
//! and every other number a member with `@everyone` alone. A user whose
//! key has a configured root fingerprint counts as Owner, as 1.x would have
//! made them at their next login. The fingerprint is computed here from
//! the key of the row, as 1.x computed it from the key that signed in: all
//! 32 bytes of `SHA-256(public key)`. The `fingerprint` column of the row
//! is not looked at, and an entry of `root_fingerprints` that is not a
//! whole fingerprint names nobody. What the import writes is the owner's
//! account, which is known by its key: nothing in 2.0 grants by
//! fingerprint.
//!
//! **The owner.** A 2.0 server has one owner, and the import does not
//! guess who it is ([`choose_owner`]). The user the host names is the
//! owner. Otherwise the one user whose key has a root fingerprint is: the
//! 1.x host named that key, and a row with the role Owner may be anybody
//! an Owner promoted. Without a root fingerprint that matches, the one
//! user with the role Owner is. Where several are left, the import stops
//! with an [`OwnerQuestion`] and the host names one. Every other Owner
//! gets "Admin".
//!
//! **Channel permissions.** A row of `channel_permissions` replaced the
//! mask of one role in one voice channel, and the only bit the server ever
//! asked such a row for was `JoinChannel`. So a row becomes at most a
//! denial of `Connect`: for `@everyone` when Users were kept out (with an
//! allowance for "Moderator" when Moderators were not), for "Moderator"
//! when Moderators were kept out. Admins cannot be kept out of a channel in
//! 2.0, and the Owner never was.
//!
//! **Identifiers.** Members and channels get identifiers in the order of
//! their 1.x creation times; the generated roles and categories at the
//! import time. Messages get identifiers that carry their 1.x time, in the
//! order of their 1.x ids, with their attachments right behind them. No
//! identifier is assigned twice, whatever the kinds.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use parties_identity::{Fingerprint, PublicKey};
use parties_perm::{
    ChannelId, LimitKind, Overwrite, OverwriteTarget, Permissions, Preset, Role, RoleId,
    RoleLimits, ServerDefaults, Timestamp, UserId,
};
use parties_proto::ids::{AttachmentId, EPOCH_UNIX_MS, MessageId};
use parties_proto::limits::{
    MAX_ATTACHMENTS_PER_MESSAGE, MAX_DISPLAY_NAME_CHARS, MAX_FILE_NAME_CHARS,
    MAX_MESSAGE_CHARS_CEILING, MAX_NAME_CHARS, MAX_PINS_PER_CHANNEL,
};
use parties_proto::text::{self, TextError};

use super::report::{
    ChannelMapping, GeneratedRole, ItemKind, MAX_LISTED_NAMES, OverwriteMapping, OwnerMapping,
    Reason, Report, RoleMapping, RoleTarget, SettingMapping, ShapeNote,
};
use super::v1::{self, ChannelTable, permission};
use crate::bounds::{MAX_CHANNELS, MAX_MEMBERS, MAX_RETENTION_DAYS, MIB};
use crate::ids::IdGenerator;
use crate::model::{AccountKey, ChannelKind, ChannelState, KeyAlgorithm, MemberState, RoleState};
use crate::settings::{JoinPolicy, QueryVisibility, Settings};

/// The name of the generated category the text channels are under.
pub const TEXT_CATEGORY: &str = "Text channels";
/// The name of the generated category the voice channels are under.
pub const VOICE_CATEGORY: &str = "Voice channels";
/// The name of the text channel a database from before the chat gets.
pub const GENERAL_CHANNEL: &str = "general";
/// The media type of an attachment whose recorded type is unusable.
pub const UNKNOWN_MEDIA_TYPE: &str = "application/octet-stream";
/// The longest text a 2.0 server stores for a message, in characters.
pub const MAX_STORED_MESSAGE_CHARS: usize = MAX_MESSAGE_CHARS_CEILING as usize;

/// What a 1.x permission bit is in 2.0: the bits a member needs in order
/// to do what the 1.x bit let them do. Empty for a value that is not one
/// 1.x bit.
///
/// | 1.x | 2.0 |
/// |---|---|
/// | `JoinChannel` | `Connect` |
/// | `Speak` | `Speak` |
/// | `MuteOthers` | `MuteMembers` |
/// | `DeafenOthers` | `DeafenMembers` |
/// | `KickFromChannel` | `DisconnectMembers`, and `ManageMessages`: the bit is what let a 1.x user delete the messages of others |
/// | `KickFromServer` | `KickMembers` |
/// | `CreateChannel`, `DeleteChannel` | `ManageChannels` |
/// | `ManagePermissions`, `ManageRoles` | `ManageRoles` |
/// | `ManageServer` | `ManageServer` |
/// | `SendText` | `SendMessages` |
/// | `UploadFiles` | `AttachFiles` |
/// | `ShareScreen` | `StreamScreen` |
/// | `ShareWebcam` | `StreamCamera` |
#[must_use]
pub const fn permissions_for(v1_permission: u32) -> Permissions {
    match v1_permission {
        permission::JOIN_CHANNEL => Permissions::CONNECT,
        permission::SPEAK => Permissions::SPEAK,
        permission::MUTE_OTHERS => Permissions::MUTE_MEMBERS,
        permission::DEAFEN_OTHERS => Permissions::DEAFEN_MEMBERS,
        permission::KICK_FROM_CHANNEL => {
            Permissions::DISCONNECT_MEMBERS.union(Permissions::MANAGE_MESSAGES)
        }
        permission::KICK_FROM_SERVER => Permissions::KICK_MEMBERS,
        permission::CREATE_CHANNEL | permission::DELETE_CHANNEL => Permissions::MANAGE_CHANNELS,
        permission::MANAGE_PERMISSIONS | permission::MANAGE_ROLES => Permissions::MANAGE_ROLES,
        permission::MANAGE_SERVER => Permissions::MANAGE_SERVER,
        permission::SEND_TEXT => Permissions::SEND_MESSAGES,
        permission::UPLOAD_FILES => Permissions::ATTACH_FILES,
        permission::SHARE_SCREEN => Permissions::STREAM_SCREEN,
        permission::SHARE_WEBCAM => Permissions::STREAM_CAMERA,
        _ => Permissions::EMPTY,
    }
}

/// What a 1.x role number becomes, before the question of several Owners
/// is settled. `None` for no role at all.
#[must_use]
pub const fn role_target(role: Option<i64>) -> RoleTarget {
    match role {
        Some(v1::ROLE_OWNER) => RoleTarget::Owner,
        Some(v1::ROLE_ADMIN) => RoleTarget::Admin,
        Some(v1::ROLE_MODERATOR) => RoleTarget::Moderator,
        _ => RoleTarget::Member,
    }
}

// ----------------------------------------------------------------------
// Times
// ----------------------------------------------------------------------

/// The number of days from 1970-01-01 to a date of the Gregorian calendar.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Reads a time as SQLite's `datetime('now')` writes it, `YYYY-MM-DD
/// HH:MM:SS` in UTC, as milliseconds since the Unix epoch. A `T` between
/// date and time and a fraction of a second are accepted; anything else,
/// and a time before 1970, is `None`.
#[must_use]
pub fn parse_datetime(text: &str) -> Option<u64> {
    let bytes = text.trim().as_bytes();
    if bytes.len() < 19 || !bytes.is_ascii() {
        return None;
    }
    let number = |range: core::ops::Range<usize>| -> Option<i64> {
        let digits = bytes.get(range)?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        core::str::from_utf8(digits).ok()?.parse().ok()
    };
    let separators = bytes[4] == b'-'
        && bytes[7] == b'-'
        && matches!(bytes[10], b' ' | b'T')
        && bytes[13] == b':'
        && bytes[16] == b':';
    if !separators {
        return None;
    }
    // After the seconds: nothing, a fraction, or the letter of UTC.
    let rest = &bytes[19..];
    let rest = rest.strip_suffix(b"Z").unwrap_or(rest);
    let fraction_ok = rest.is_empty()
        || (rest[0] == b'.' && rest.len() > 1 && rest[1..].iter().all(u8::is_ascii_digit));
    if !fraction_ok {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    if day < 1 || day > days_in_month || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    u64::try_from(seconds).ok()?.checked_mul(1000)
}

// ----------------------------------------------------------------------
// Names
// ----------------------------------------------------------------------

/// A rule of `parties_proto::text` for a name.
type NameRule = fn(&str) -> Result<Cow<'_, str>, TextError>;

/// The longest prefix of `input` that `rule` accepts as at most `max`
/// characters, in the form the rule returns.
fn shortened(input: &str, max: usize, rule: NameRule) -> Option<String> {
    // White space at the start is not part of the name: the rule trims it.
    let input = input.trim_start();
    let mut keep = max;
    while keep > 0 {
        let cut: String = input.chars().take(keep).collect();
        match rule(&cut) {
            Ok(name) => return Some(name.into_owned()),
            // Normalisation can lengthen a text: keep less and try again.
            Err(TextError::TooLong { chars, max }) => {
                keep = keep.saturating_sub(chars.saturating_sub(max).max(1));
            }
            Err(_) => return None,
        }
    }
    None
}

/// A name the 2.0 rules accept, made from `input` by the steps of the
/// module documentation, with the steps that were needed.
pub fn repair_name(
    input: &str,
    rule: NameRule,
    max_chars: usize,
    fallback: impl FnOnce() -> String,
) -> (String, Vec<Reason>) {
    if let Ok(name) = rule(input) {
        return (name.into_owned(), Vec::new());
    }
    let mut repairs = Vec::new();
    let cleaned: String = input
        .chars()
        .filter(|character| !text::is_forbidden_in_names(*character))
        .collect();
    if cleaned.len() != input.len() {
        repairs.push(Reason::NameCleaned);
    }
    let name = match rule(&cleaned) {
        Ok(name) => Some(name.into_owned()),
        Err(TextError::TooLong { .. }) => {
            let name = shortened(&cleaned, max_chars, rule);
            if name.is_some() {
                repairs.push(Reason::NameShortened);
            }
            name
        }
        Err(_) => None,
    };
    match name {
        Some(name) => (name, repairs),
        None => (fallback(), vec![Reason::NameReplaced]),
    }
}

/// A name that no channel in `taken` has: `name` itself, or `name` with a
/// number appended, cut so that it stays within the bound.
fn untaken(name: String, taken: &HashSet<String>) -> (String, bool) {
    if !taken.contains(&name) {
        return (name, false);
    }
    let mut number = 2u32;
    loop {
        let suffix = format!(" ({number})");
        let room = MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
        let base: String = name.chars().take(room).collect();
        let candidate = format!("{}{suffix}", base.trim_end());
        if !taken.contains(&candidate) {
            return (candidate, true);
        }
        number = number.saturating_add(1);
    }
}

// ----------------------------------------------------------------------
// Members, roles, channels, settings
// ----------------------------------------------------------------------

/// The rows of a 1.x database that are held in memory: everything but the
/// chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// `users`.
    pub users: Vec<v1::User>,
    /// `channels`.
    pub voice_channels: Vec<v1::Channel>,
    /// `text_channels`; `None` when the database has no such table.
    pub text_channels: Option<Vec<v1::Channel>>,
    /// `channel_permissions`.
    pub permissions: Vec<v1::ChannelPermission>,
}

/// Everything of a 2.0 server but its chat, with what the chat needs to
/// refer to it.
#[derive(Clone, Debug)]
pub struct Structure {
    /// The runtime settings. The join password is not set: deriving its
    /// key takes a random salt and time, which is the caller's part.
    pub settings: Settings,
    /// The owner.
    pub owner: Option<UserId>,
    /// `@everyone`, "Moderator", "Admin".
    pub roles: Vec<RoleState>,
    /// The categories first, then their channels.
    pub channels: Vec<ChannelState>,
    /// The members, in the order of their 1.x ids.
    pub members: Vec<MemberState>,
    /// The member each imported 1.x user became.
    pub users: HashMap<i64, UserId>,
    /// The channel each imported 1.x text channel became.
    pub text_channels: HashMap<i64, ChannelId>,
    /// Every identifier assigned so far.
    pub taken: HashSet<u64>,
}

struct MemberDraft {
    v1_id: i64,
    name: String,
    key: PublicKey,
    target: RoleTarget,
    /// The fingerprint of the key is one of the configured root
    /// fingerprints.
    rooted: bool,
    joined_at: Timestamp,
    last_seen_at: Option<Timestamp>,
    repairs: Vec<Reason>,
}

/// A 1.x user who could be the owner of the imported server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerCandidate {
    /// The 1.x id: what `--owner` takes.
    pub v1_id: i64,
    /// The name the member is imported with.
    pub name: String,
}

/// Why the import cannot say who owns the server. The host answers on the
/// command line (`--owner`), and the import is run again.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OwnerQuestion {
    /// Several users could be the owner, and nothing tells them apart.
    #[error("{}", several(.candidates, *.by_root_fingerprint))]
    Several {
        /// The users, in the order of their 1.x ids.
        candidates: Vec<OwnerCandidate>,
        /// They are the users whose key has a root fingerprint; otherwise
        /// the users with the role Owner.
        by_root_fingerprint: bool,
    },
    /// The host named a user the import does not take.
    #[error(
        "`--owner` names the 1.x user {v1_id}, who is not imported: there is no such user, or \
         the user has no key a 2.0 server accepts"
    )]
    NotImported {
        /// The id the host named.
        v1_id: i64,
    },
}

/// What [`OwnerQuestion::Several`] says: who the candidates are, why they
/// are, and how the host answers.
fn several(candidates: &[OwnerCandidate], by_root_fingerprint: bool) -> String {
    let listed = candidates
        .iter()
        .map(|candidate| format!("{} \"{}\"", candidate.v1_id, candidate.name))
        .collect::<Vec<_>>()
        .join(", ");
    let why = if by_root_fingerprint {
        "have a key with a configured root fingerprint"
    } else {
        "have the role Owner"
    };
    format!(
        "{} 1.x users {why}, and the import does not guess which of them owns the server: \
         {listed}. Name the one who does with `--owner <1.x user id>`; the others get the role \
         \"Admin\"",
        candidates.len()
    )
}

/// Settles who the owner is, and makes every other Owner an Admin. See the
/// module documentation for the rule.
fn choose_owner(drafts: &mut [MemberDraft], named: Option<i64>) -> Result<(), OwnerQuestion> {
    let candidates = |drafts: &[MemberDraft], of: fn(&MemberDraft) -> bool| -> Vec<usize> {
        drafts
            .iter()
            .enumerate()
            .filter(|(_, draft)| of(draft))
            .map(|(index, _)| index)
            .collect()
    };
    let question =
        |drafts: &[MemberDraft], indices: &[usize], by_root_fingerprint| OwnerQuestion::Several {
            candidates: indices
                .iter()
                .map(|index| OwnerCandidate {
                    v1_id: drafts[*index].v1_id,
                    name: drafts[*index].name.clone(),
                })
                .collect(),
            by_root_fingerprint,
        };
    let chosen = match named {
        Some(v1_id) => Some(
            drafts
                .iter()
                .position(|draft| draft.v1_id == v1_id)
                .ok_or(OwnerQuestion::NotImported { v1_id })?,
        ),
        None => {
            let rooted = candidates(drafts, |draft| draft.rooted);
            let owners = candidates(drafts, |draft| draft.target == RoleTarget::Owner);
            match (rooted.as_slice(), owners.as_slice()) {
                ([one], _) | ([], [one]) => Some(*one),
                ([], []) => None,
                ([], several) => return Err(question(drafts, several, false)),
                (several, _) => return Err(question(drafts, several, true)),
            }
        }
    };
    for (index, draft) in drafts.iter_mut().enumerate() {
        if Some(index) == chosen {
            if draft.target != RoleTarget::Owner {
                draft.target = RoleTarget::Owner;
                draft.repairs.push(Reason::NamedOwner);
            }
        } else if draft.target == RoleTarget::Owner {
            // The others keep everything an Admin has.
            draft.target = RoleTarget::Admin;
            draft.repairs.push(Reason::SecondOwner);
        }
    }
    Ok(())
}

struct ChannelDraft {
    table: ChannelTable,
    v1_id: Option<i64>,
    v1_name: String,
    name: String,
    user_limit: u32,
    created_at: Timestamp,
    /// Whether Users, Moderators may join: what the rows of
    /// `channel_permissions` said.
    users_may_join: bool,
    moderators_may_join: bool,
    repairs: Vec<Reason>,
}

fn push_once(repairs: &mut Vec<Reason>, reason: Reason) {
    if !repairs.contains(&reason) {
        repairs.push(reason);
    }
}

/// A time of the 1.x database as 2.0 keeps it: never after the import.
fn not_after(time: u64, now: Timestamp, repairs: &mut Vec<Reason>) -> Timestamp {
    if time > now.0 {
        push_once(repairs, Reason::TimeAfterImport);
        now
    } else {
        Timestamp(time)
    }
}

fn member_drafts(
    users: &[v1::User],
    config: &v1::Config,
    now: Timestamp,
    report: &mut Report,
) -> Vec<MemberDraft> {
    let mut users: Vec<&v1::User> = users.iter().collect();
    users.sort_by_key(|user| user.id);
    let mut holders: HashMap<PublicKey, i64> = HashMap::new();
    let mut drafts: Vec<MemberDraft> = Vec::new();
    // Whole fingerprints only: 1.x compared the 95 characters it computed
    // from a key, so anything else never named anyone there either.
    let roots: Vec<Fingerprint> = config
        .root_fingerprints
        .iter()
        .filter_map(|text| text.trim().parse().ok())
        .collect();
    for user in users {
        report.count_read(ItemKind::User);
        let mut skip = |reason| report.count_skipped(ItemKind::User, user.id, reason);
        if user.is_bot {
            skip(Reason::BotAccount);
            continue;
        }
        let Some(bytes) = &user.public_key else {
            skip(Reason::NoPublicKey);
            continue;
        };
        if bytes.len() != parties_identity::keys::PUBLIC_KEY_LEN {
            skip(Reason::KeyLength { bytes: bytes.len() });
            continue;
        }
        let Ok(key) = PublicKey::from_slice(bytes) else {
            skip(Reason::KeyInvalid);
            continue;
        };
        if let Some(by) = holders.get(&key) {
            skip(Reason::KeyTaken { by: *by });
            continue;
        }
        if drafts.len() >= MAX_MEMBERS {
            skip(Reason::TooManyMembers);
            continue;
        }
        holders.insert(key, user.id);

        let (name, mut repairs) = repair_name(
            &user.display_name,
            text::display_name,
            MAX_DISPLAY_NAME_CHARS,
            || format!("User {}", user.id),
        );
        if user.not_utf8 {
            repairs.push(Reason::NotUtf8);
        }
        let mut target = role_target(user.role);
        match user.role {
            None => repairs.push(Reason::NoRole),
            Some(role) if v1::role_name(role).is_none() => {
                repairs.push(Reason::UnknownRole { role });
            }
            Some(_) => {}
        }
        let rooted = roots.contains(&key.fingerprint());
        if rooted && target != RoleTarget::Owner {
            target = RoleTarget::Owner;
            repairs.push(Reason::RootFingerprint);
        }
        let joined_at = match user.created_at.as_deref().and_then(parse_datetime) {
            Some(time) => not_after(time, now, &mut repairs),
            None => {
                repairs.push(Reason::CreatedAtUnreadable);
                now
            }
        };
        let last_seen_at = match user.last_login.as_deref() {
            None => None,
            Some(text) => match parse_datetime(text) {
                Some(time) => Some(not_after(time, now, &mut repairs)),
                None => {
                    repairs.push(Reason::LastLoginUnreadable);
                    None
                }
            },
        };
        drafts.push(MemberDraft {
            v1_id: user.id,
            name,
            key,
            target,
            rooted,
            joined_at,
            last_seen_at,
            repairs,
        });
    }
    drafts
}

/// The user limit of a voice channel: its own when it sets one, else the
/// default of the 1.x server, which 1.x enforced for every such channel.
fn user_limit(max_users: i64, config: &v1::Config) -> u32 {
    let limit = if max_users > 0 {
        max_users
    } else {
        config.max_users_per_channel.max(0)
    };
    u32::try_from(limit).unwrap_or(u32::MAX)
}

fn channel_drafts(
    rows: &Rows,
    config: &v1::Config,
    now: Timestamp,
    report: &mut Report,
) -> Vec<ChannelDraft> {
    let mut drafts = Vec::new();
    let text_rows: &[v1::Channel] = rows.text_channels.as_deref().unwrap_or_default();
    if rows.text_channels.is_none() {
        report.shape.push(ShapeNote::GeneralCreated);
        drafts.push(ChannelDraft {
            table: ChannelTable::Text,
            v1_id: None,
            v1_name: String::new(),
            name: GENERAL_CHANNEL.to_owned(),
            user_limit: 0,
            created_at: now,
            users_may_join: true,
            moderators_may_join: true,
            repairs: Vec::new(),
        });
    }
    // The two categories count as channels too.
    let room = MAX_CHANNELS - 2;
    for (table, channels) in [
        (ChannelTable::Text, text_rows),
        (ChannelTable::Voice, rows.voice_channels.as_slice()),
    ] {
        let kind = ItemKind::from(table);
        let mut channels: Vec<&v1::Channel> = channels.iter().collect();
        // The order 1.x listed them in.
        channels.sort_by_key(|channel| (channel.sort_order, channel.id));
        let mut taken: HashSet<String> = HashSet::new();
        for channel in channels {
            report.count_read(kind);
            if drafts.len() >= room {
                report.count_skipped(kind, channel.id, Reason::TooManyChannels);
                continue;
            }
            let (name, mut repairs) =
                repair_name(&channel.name, text::channel_name, MAX_NAME_CHARS, || {
                    format!("channel-{}", channel.id)
                });
            if channel.not_utf8 {
                repairs.push(Reason::NotUtf8);
            }
            let (name, renamed) = untaken(name, &taken);
            if renamed {
                repairs.push(Reason::NameTaken);
            }
            taken.insert(name.clone());
            let created_at = match channel.created_at.as_deref().and_then(parse_datetime) {
                Some(time) => not_after(time, now, &mut repairs),
                None => {
                    repairs.push(Reason::CreatedAtUnreadable);
                    now
                }
            };
            drafts.push(ChannelDraft {
                table,
                v1_id: Some(channel.id),
                v1_name: channel.name.clone(),
                name,
                user_limit: match table {
                    ChannelTable::Voice => user_limit(channel.max_users, config),
                    ChannelTable::Text => 0,
                },
                created_at,
                users_may_join: true,
                moderators_may_join: true,
                repairs,
            });
        }
    }
    drafts
}

/// Applies the rows of `channel_permissions` to the voice channels.
fn apply_channel_permissions(
    rows: &[v1::ChannelPermission],
    drafts: &mut [ChannelDraft],
    report: &mut Report,
) {
    const KIND: ItemKind = ItemKind::ChannelPermission;
    let voice: HashMap<i64, usize> = drafts
        .iter()
        .enumerate()
        .filter(|(_, draft)| draft.table == ChannelTable::Voice)
        .filter_map(|(index, draft)| draft.v1_id.map(|id| (id, index)))
        .collect();
    for row in rows {
        report.count_read(KIND);
        let Some(index) = voice.get(&row.channel_id) else {
            report.count_skipped(KIND, row.channel_id, Reason::UnknownChannel);
            continue;
        };
        // The C++ reads the column as a 32-bit integer.
        let mask = row.permission.cast_unsigned() as u32;
        let may_join = mask & permission::JOIN_CHANNEL != 0;
        let other_bits =
            (mask ^ v1::default_permissions(row.role)) & !permission::JOIN_CHANNEL != 0;
        let repairs: &[Reason] = if other_bits {
            &[Reason::OtherBitsIgnored]
        } else {
            &[]
        };
        match row.role {
            v1::ROLE_OWNER => {
                report.count_skipped(KIND, row.channel_id, Reason::PermissionForOwner)
            }
            v1::ROLE_ADMIN if !may_join => {
                report.count_skipped(KIND, row.channel_id, Reason::AdminCannotBeDenied);
            }
            v1::ROLE_ADMIN => report.count_imported(KIND, row.channel_id, repairs),
            v1::ROLE_MODERATOR => {
                drafts[*index].moderators_may_join = may_join;
                report.count_imported(KIND, row.channel_id, repairs);
            }
            v1::ROLE_USER => {
                drafts[*index].users_may_join = may_join;
                report.count_imported(KIND, row.channel_id, repairs);
            }
            role => report.count_skipped(
                KIND,
                row.channel_id,
                Reason::PermissionForUnknownRole { role },
            ),
        }
    }
}

/// The overwrites that keep out of a voice channel who 1.x kept out.
fn overwrites(draft: &ChannelDraft, everyone: RoleId, moderator: RoleId) -> Vec<Overwrite> {
    let mut overwrites = Vec::new();
    let mut add = |role: RoleId, allow: Permissions, deny: Permissions| {
        // The two masks never overlap: each call sets one of them.
        if let Ok(overwrite) = Overwrite::new(OverwriteTarget::Role(role), allow, deny) {
            overwrites.push(overwrite);
        }
    };
    if !draft.users_may_join {
        add(everyone, Permissions::EMPTY, Permissions::CONNECT);
    }
    if !draft.moderators_may_join {
        add(moderator, Permissions::EMPTY, Permissions::CONNECT);
    } else if !draft.users_may_join {
        // What is denied to everyone is denied to Moderators too, unless
        // their own role allows it.
        add(moderator, Permissions::CONNECT, Permissions::EMPTY);
    }
    overwrites.sort_by_key(Overwrite::target);
    overwrites
}

/// MiB that hold `bytes`, rounded up.
fn mib_ceil(bytes: i64) -> u32 {
    let bytes = u64::try_from(bytes).unwrap_or(0);
    u32::try_from(bytes.div_ceil(MIB)).unwrap_or(u32::MAX)
}

/// The runtime settings of the imported server and the limits of
/// `@everyone`, from the 1.x configuration.
fn settings_from(
    config: &v1::Config,
    defaults: &ServerDefaults,
    report: &mut Report,
) -> (Settings, RoleLimits) {
    let mut settings = Settings::new_server(defaults.new_members);
    let mut limits = defaults.everyone.limits;
    let mut mapped = |v1: &'static str, v2: &'static str, value: String| {
        report.settings.push(SettingMapping { v1, v2, value });
    };

    let (name, repairs) = repair_name(
        &config.server_name,
        text::server_name,
        MAX_NAME_CHARS,
        || "Parties".to_owned(),
    );
    let mut value = format!("\"{name}\"");
    for repair in repairs {
        value.push_str(&format!(" ({})", repair.label()));
    }
    settings.name = name;
    mapped("[server] name", "name", value);

    settings.join_policy = if config.server_password.is_empty() {
        JoinPolicy::Open
    } else {
        JoinPolicy::Password
    };
    mapped(
        "[server] password",
        "join_policy",
        if config.server_password.is_empty() {
            "open: no password was set, anyone who connects becomes a member, as in 1.x".to_owned()
        } else {
            "password, with the 1.x password; who is a member already needs none".to_owned()
        },
    );

    settings.max_sessions = u32::try_from(config.max_clients.max(0)).unwrap_or(u32::MAX);
    mapped(
        "[server] max_clients",
        "max_sessions",
        match settings.max_sessions {
            0 => "0: the ceiling of the host".to_owned(),
            sessions => sessions.to_string(),
        },
    );

    // 1.x answered the server query with its name, the number of users,
    // the capacity and whether a password is set.
    settings.query_visibility = QueryVisibility::Full;
    mapped(
        "the server query (always answered in full)",
        "query_visibility",
        "full".to_owned(),
    );

    mapped(
        "[voice] max_users_per_channel",
        "user_limit of each voice channel that set none",
        match user_limit(0, config) {
            0 => "no limit".to_owned(),
            limit => limit.to_string(),
        },
    );

    // 1.x counted bytes, 2.0 counts characters: a limit of as many
    // characters accepts everything 1.x accepted.
    let length = config.chat.max_message_length;
    settings.max_message_chars = if length <= 0 || length == 4000 {
        0
    } else {
        u32::try_from(length)
            .unwrap_or(u32::MAX)
            .min(MAX_MESSAGE_CHARS_CEILING)
    };
    mapped(
        "[chat] max_message_length",
        "max_message_chars",
        format!(
            "{} characters",
            text::max_message_chars(settings.max_message_chars)
        ),
    );

    limits.set(
        LimitKind::MaxUploadSize,
        mib_ceil(config.chat.max_file_size),
    );
    mapped(
        "[chat] max_file_size",
        "max_upload_size of @everyone",
        format!("{} MiB", limits.get(LimitKind::MaxUploadSize)),
    );

    let chat = &config.chat;
    settings.file_retention_days = if chat.file_retention == "time" {
        u32::try_from(chat.file_retention_days.max(0))
            .unwrap_or(u32::MAX)
            .min(MAX_RETENTION_DAYS)
    } else {
        0
    };
    mapped(
        "[chat] file_retention = \"time\", file_retention_days",
        "file_retention_days",
        match settings.file_retention_days {
            0 => "0: files are kept".to_owned(),
            days => format!("{days} days"),
        },
    );
    settings.file_storage_quota = if chat.file_retention == "ring" {
        mib_ceil(chat.max_total_file_storage)
    } else {
        0
    };
    mapped(
        "[chat] file_retention = \"ring\", max_total_file_storage",
        "file_storage_quota",
        match settings.file_storage_quota {
            0 => "0: no file is removed for the size of the store".to_owned(),
            quota => format!("{quota} MiB: the oldest files go while the store is over it"),
        },
    );
    settings.message_retention_days = u32::try_from(chat.message_retention_days.max(0))
        .unwrap_or(u32::MAX)
        .min(MAX_RETENTION_DAYS);
    mapped(
        "[chat] message_retention_days",
        "message_retention_days",
        match settings.message_retention_days {
            0 => "0: messages are kept".to_owned(),
            days => format!("{days} days"),
        },
    );
    (settings, limits)
}

/// Maps everything but the chat, and records it in the report.
/// `named_owner` is the 1.x user the host named as the owner, if it named
/// one.
///
/// # Errors
///
/// An [`OwnerQuestion`] when the rows do not say who owns the server and
/// the host did not, or when the host named a user that is not imported.
pub fn structure(
    rows: &Rows,
    config: &v1::Config,
    named_owner: Option<i64>,
    now: Timestamp,
    report: &mut Report,
) -> Result<Structure, OwnerQuestion> {
    let mut members = member_drafts(&rows.users, config, now, report);
    choose_owner(&mut members, named_owner)?;
    let mut channels = channel_drafts(rows, config, now, report);
    apply_channel_permissions(&rows.permissions, &mut channels, report);
    let defaults = ServerDefaults::new(Preset::Friends);
    let (mut settings, everyone_limits) = settings_from(config, &defaults, report);

    // Identifiers: members and channels in the order of their creation
    // times, then what the import creates.
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Slot {
        Member(usize),
        Channel(usize),
    }
    let mut order: Vec<(Timestamp, Slot)> = members
        .iter()
        .enumerate()
        .map(|(index, member)| (member.joined_at, Slot::Member(index)))
        .chain(
            channels
                .iter()
                .enumerate()
                .map(|(index, channel)| (channel.created_at, Slot::Channel(index))),
        )
        .collect();
    order.sort_unstable();
    let mut ids = IdGenerator::new();
    let mut taken = HashSet::new();
    let mut next = |at: Timestamp| {
        let id = ids.next(at);
        taken.insert(id);
        id
    };
    let mut member_ids = vec![UserId(0); members.len()];
    let mut channel_ids = vec![ChannelId(0); channels.len()];
    for (at, slot) in order {
        match slot {
            Slot::Member(index) => member_ids[index] = UserId(next(at)),
            Slot::Channel(index) => channel_ids[index] = ChannelId(next(at)),
        }
    }

    let roles: Vec<RoleState> = defaults
        .roles()
        .into_iter()
        .map(|template| RoleState {
            role: Role {
                id: RoleId(next(now)),
                position: template.position,
                permissions: template.permissions,
                limits: if template.position == 0 {
                    everyone_limits
                } else {
                    template.limits
                },
            },
            revision: 1,
            name: template.name.to_owned(),
            color: 0,
            hoisted: template.position != 0,
            mentionable: false,
            requires_hardware_key: false,
            created_at: now,
        })
        .collect();
    let (everyone, moderator, admin) = (roles[0].role.id, roles[1].role.id, roles[2].role.id);
    report.generated_roles = roles
        .iter()
        .map(|role| GeneratedRole {
            id: role.role.id,
            name: role.name.clone(),
            position: role.role.position,
            permissions: role.role.permissions,
        })
        .collect();

    // Members.
    let mut owner = None;
    let mut users = HashMap::new();
    let mut by_target: BTreeMap<u8, RoleMapping> = BTreeMap::new();
    let mut member_states = Vec::with_capacity(members.len());
    for (draft, id) in members.into_iter().zip(member_ids) {
        let (rank, role) = match draft.target {
            RoleTarget::Owner => (0, None),
            RoleTarget::Admin => (1, Some(admin)),
            RoleTarget::Moderator => (2, Some(moderator)),
            RoleTarget::Member => (3, None),
        };
        if draft.target == RoleTarget::Owner {
            owner = Some(id);
            report.owner = Some(OwnerMapping {
                v1_id: draft.v1_id,
                id,
                name: draft.name.clone(),
            });
        }
        let mapping = by_target.entry(rank).or_insert_with(|| RoleMapping {
            target: draft.target,
            members: 0,
            names: Vec::new(),
        });
        mapping.members += 1;
        if draft.target != RoleTarget::Member && mapping.names.len() < MAX_LISTED_NAMES {
            mapping.names.push(draft.name.clone());
        }
        report.count_imported(ItemKind::User, draft.v1_id, &draft.repairs);
        users.insert(draft.v1_id, id);
        member_states.push(MemberState {
            id,
            display_name: draft.name,
            nickname: String::new(),
            roles: role.into_iter().collect(),
            picture: None,
            joined_at: draft.joined_at,
            last_seen_at: draft.last_seen_at,
            timeout_until: None,
            server_muted: false,
            server_deafened: false,
            identity_level: 0,
            joined_with_code: None,
            invited_by: None,
            last_address: None,
            keys: vec![AccountKey {
                algorithm: KeyAlgorithm::Ed25519,
                key: draft.key,
                label: String::new(),
                added_at: draft.joined_at,
                last_used_at: draft.last_seen_at,
            }],
        });
    }
    report.roles = by_target.into_values().collect();

    // Channels, under a category per kind; a kind without a channel gets
    // no category.
    let mut channel_states = Vec::new();
    let mut text_channels = HashMap::new();
    let mut categories = 0u32;
    for (table, kind, category_name) in [
        (ChannelTable::Text, ChannelKind::Text, TEXT_CATEGORY),
        (ChannelTable::Voice, ChannelKind::Voice, VOICE_CATEGORY),
    ] {
        if !channels.iter().any(|draft| draft.table == table) {
            continue;
        }
        let category = ChannelId(next(now));
        channel_states.push(ChannelState {
            id: category,
            revision: 1,
            kind: ChannelKind::Category,
            parent: None,
            position: categories,
            name: category_name.to_owned(),
            topic: String::new(),
            overwrites: Vec::new(),
            user_limit: 0,
            limit_caps: RoleLimits::UNLIMITED,
            slow_mode_seconds: 0,
            created_at: now,
        });
        categories += 1;
        let mut position = 0u32;
        for (draft, id) in channels.iter().zip(&channel_ids) {
            if draft.table != table {
                continue;
            }
            let overwrites = overwrites(draft, everyone, moderator);
            if let Some(v1_id) = draft.v1_id {
                report.count_imported(ItemKind::from(table), v1_id, &draft.repairs);
                if table == ChannelTable::Text {
                    text_channels.insert(v1_id, *id);
                }
            }
            report.channels.push(ChannelMapping {
                table,
                v1_id: draft.v1_id,
                v1_name: draft.v1_name.clone(),
                id: *id,
                name: draft.name.clone(),
                category: category_name.to_owned(),
                position,
                user_limit: draft.user_limit,
                overwrites: overwrites
                    .iter()
                    .map(|overwrite| OverwriteMapping {
                        role: if overwrite.target() == OverwriteTarget::Role(everyone) {
                            defaults.everyone.name.to_owned()
                        } else {
                            defaults.moderator.name.to_owned()
                        },
                        allow: overwrite.allow(),
                        deny: overwrite.deny(),
                    })
                    .collect(),
            });
            channel_states.push(ChannelState {
                id: *id,
                revision: 1,
                kind,
                parent: Some(category),
                position,
                name: draft.name.clone(),
                topic: String::new(),
                overwrites,
                user_limit: draft.user_limit,
                limit_caps: RoleLimits::UNLIMITED,
                slow_mode_seconds: 0,
                created_at: draft.created_at,
            });
            position += 1;
        }
    }
    // The first text channel is where a new member lands, and where the
    // server says that they joined.
    settings.default_channel = channel_states
        .iter()
        .find(|channel| channel.kind == ChannelKind::Text)
        .map(|channel| channel.id);

    Ok(Structure {
        settings,
        owner,
        roles,
        channels: channel_states,
        members: member_states,
        users,
        text_channels,
        taken,
    })
}

// ----------------------------------------------------------------------
// The chat
// ----------------------------------------------------------------------

/// What the mapping of a message needs to know of the rest of the server.
#[derive(Clone, Debug, Default)]
pub struct ChatContext {
    /// The channel each imported 1.x text channel became.
    pub text_channels: HashMap<i64, ChannelId>,
    /// The member each imported 1.x user became.
    pub users: HashMap<i64, UserId>,
    /// Per 1.x text channel with more pins than 2.0 allows: the id of the
    /// oldest message that stays pinned.
    pub pin_floor: HashMap<i64, i64>,
    /// The identifiers that are assigned to something else.
    pub taken: HashSet<u64>,
    /// The import time.
    pub now: Timestamp,
}

/// How many of the newest pinned messages of a channel stay pinned.
pub const PINS_KEPT: usize = MAX_PINS_PER_CHANNEL;

/// Assigns the times and the identifiers of messages and attachments, in
/// the order it is asked.
#[derive(Clone, Debug, Default)]
pub struct MessageClock {
    ids: IdGenerator,
    /// The time of the last message, in milliseconds since the Unix epoch.
    last: u64,
}

impl MessageClock {
    /// The time a message with this `created_at` gets, and what had to be
    /// done to it: a time is at least 2026-01-01, at most the import time,
    /// and never before the time of the message stored before it.
    pub fn stamp(
        &mut self,
        created_at: Option<i64>,
        now: Timestamp,
    ) -> (Timestamp, Option<Reason>) {
        let stored = created_at
            .and_then(|seconds| u64::try_from(seconds).ok())
            .map(|seconds| seconds.saturating_mul(1000));
        let (mut time, mut repair) = match stored {
            Some(time) if time >= EPOCH_UNIX_MS => (time, None),
            _ => (EPOCH_UNIX_MS, Some(Reason::TimeBeforeEpoch)),
        };
        if time > now.0 {
            time = now.0;
            repair = Some(Reason::TimeAfterImport);
        }
        if time < self.last {
            time = self.last;
            repair = repair.or(Some(Reason::TimeOutOfOrder));
        }
        self.last = time;
        (Timestamp(time), repair)
    }

    /// The next identifier at `at` that nothing else has.
    pub fn next_id(&mut self, at: Timestamp, taken: &HashSet<u64>) -> u64 {
        loop {
            let id = self.ids.next(at);
            if !taken.contains(&id) {
                return id;
            }
        }
    }
}

/// An attachment that may be imported if its file is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentDraft {
    /// Its 1.x id.
    pub v1_id: i64,
    /// The file name, by the 2.0 rule.
    pub name: String,
    /// The media type.
    pub media_type: String,
    /// Where the file is, relative to the upload directory. It has only
    /// plain components.
    pub path: PathBuf,
    /// The size 1.x recorded.
    pub recorded_size: Option<i64>,
    /// What was repaired so far.
    pub repairs: Vec<Reason>,
}

/// A message that will be imported unless nothing is left of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageDraft {
    /// Its 1.x id.
    pub v1_id: i64,
    /// The 2.0 channel.
    pub channel: ChannelId,
    /// The author; `None` when the sender is not an imported member.
    pub author: Option<UserId>,
    /// The text, by the 2.0 rule.
    pub text: String,
    /// It stays pinned.
    pub pinned: bool,
    /// The 1.x time, in seconds since the Unix epoch.
    pub created_at: Option<i64>,
    /// What was repaired so far.
    pub repairs: Vec<Reason>,
    /// Its attachments whose files are to be looked for, in 1.x order.
    pub attachments: Vec<AttachmentDraft>,
}

/// A path of the 1.x database as a path below the upload directory: its
/// components, none of which leaves the directory. `None` for an empty or
/// absolute path, for one with a `..`, a drive or a stream (`:`), or a
/// character no file name has.
///
/// Both `/` and `\` separate components, whatever the platform: the
/// database may have been written on another one.
#[must_use]
pub fn path_inside(disk_path: &str) -> Option<PathBuf> {
    if disk_path.starts_with(['/', '\\']) {
        return None;
    }
    let mut path = PathBuf::new();
    for component in disk_path.split(['/', '\\']) {
        match component {
            "" | "." => {}
            ".." => return None,
            component => {
                if component
                    .chars()
                    .any(|character| character == ':' || character.is_control())
                {
                    return None;
                }
                path.push(component);
            }
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

/// The text of a message as 2.0 stores it: without U+0000 and at most 8000
/// characters long.
fn repair_text(input: &str, repairs: &mut Vec<Reason>) -> String {
    let mut text = Cow::Borrowed(input);
    if text.contains('\0') {
        text = Cow::Owned(text.replace('\0', ""));
        repairs.push(Reason::NulRemoved);
    }
    if text.chars().nth(MAX_STORED_MESSAGE_CHARS).is_some() {
        text = Cow::Owned(text.chars().take(MAX_STORED_MESSAGE_CHARS).collect());
        repairs.push(Reason::TextShortened);
    }
    text.into_owned()
}

/// The first half of the mapping of a message: everything that does not
/// need the disk. `None` when the message is not imported; the report then
/// says why, for the message and for its attachments.
pub fn draft_message(
    message: &v1::Message,
    attachments: &[v1::Attachment],
    context: &ChatContext,
    report: &mut Report,
) -> Option<MessageDraft> {
    report.count_read(ItemKind::Message);
    for _ in attachments {
        report.count_read(ItemKind::Attachment);
    }
    if message.deleted {
        report.count_skipped_unlisted(ItemKind::Message, Reason::Deleted);
        for _ in attachments {
            report.count_skipped_unlisted(ItemKind::Attachment, Reason::MessageDeleted);
        }
        return None;
    }
    let channel = message
        .channel_id
        .and_then(|channel| context.text_channels.get(&channel).copied());
    let Some(channel) = channel else {
        report.count_skipped(ItemKind::Message, message.id, Reason::UnknownChannel);
        for attachment in attachments {
            report.count_skipped(
                ItemKind::Attachment,
                attachment.id,
                Reason::MessageNotImported,
            );
        }
        return None;
    };

    let mut repairs = Vec::new();
    let author = message
        .sender_id
        .and_then(|sender| context.users.get(&sender).copied());
    if author.is_none() {
        repairs.push(Reason::AuthorUnknown);
    }
    if message.not_utf8 {
        repairs.push(Reason::NotUtf8);
    }
    let text = repair_text(&message.text, &mut repairs);
    let mut pinned = message.pinned;
    if pinned
        && message
            .channel_id
            .and_then(|channel| context.pin_floor.get(&channel))
            .is_some_and(|floor| message.id < *floor)
    {
        pinned = false;
        repairs.push(Reason::PinDropped);
    }

    let mut drafts = Vec::new();
    for attachment in attachments {
        let mut skip = |reason| report.count_skipped(ItemKind::Attachment, attachment.id, reason);
        if !attachment.uploaded {
            skip(Reason::NotUploaded);
            continue;
        }
        let Some(path) = path_inside(&attachment.disk_path) else {
            skip(Reason::PathOutside);
            continue;
        };
        let (name, mut repairs) = repair_name(
            &attachment.file_name,
            text::file_name,
            MAX_FILE_NAME_CHARS,
            || format!("file-{}", attachment.id),
        );
        if attachment.not_utf8 {
            repairs.push(Reason::NotUtf8);
        }
        let media_type = if text::media_type(&attachment.mime_type).is_ok() {
            attachment.mime_type.clone()
        } else {
            repairs.push(Reason::MediaTypeReplaced);
            UNKNOWN_MEDIA_TYPE.to_owned()
        };
        drafts.push(AttachmentDraft {
            v1_id: attachment.id,
            name,
            media_type,
            path,
            recorded_size: attachment.file_size,
            repairs,
        });
    }
    Some(MessageDraft {
        v1_id: message.id,
        channel,
        author,
        text,
        pinned,
        created_at: message.created_at,
        repairs,
        attachments: drafts,
    })
}

/// An attachment of an imported message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedAttachment {
    /// Its 1.x id.
    pub v1_id: i64,
    /// Its 2.0 id, which also names its file.
    pub id: AttachmentId,
    /// The file name.
    pub name: String,
    /// The media type.
    pub media_type: String,
    /// Where the 1.x file is, relative to the upload directory.
    pub path: PathBuf,
    /// The size of the file on disk.
    pub size: u64,
}

/// A message as it is written to the 2.0 database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedMessage {
    /// Its 1.x id.
    pub v1_id: i64,
    /// Its 2.0 id, which carries its time.
    pub id: MessageId,
    /// The channel.
    pub channel: ChannelId,
    /// The author.
    pub author: Option<UserId>,
    /// The text.
    pub text: String,
    /// It is pinned.
    pub pinned: bool,
    /// When it was sent.
    pub at: Timestamp,
    /// Its attachments, in order.
    pub attachments: Vec<PlannedAttachment>,
}

/// The second half of the mapping of a message. `found` says for each
/// attachment of the draft, in order, how long its file is or why there is
/// none. `None` when nothing is left of the message.
pub fn finish_message(
    draft: MessageDraft,
    found: Vec<Result<u64, Reason>>,
    context: &ChatContext,
    clock: &mut MessageClock,
    report: &mut Report,
) -> Option<PlannedMessage> {
    let mut kept: Vec<(AttachmentDraft, u64)> = Vec::new();
    for (mut attachment, found) in draft.attachments.into_iter().zip(found) {
        match found {
            Err(reason) => report.count_skipped(ItemKind::Attachment, attachment.v1_id, reason),
            Ok(_) if kept.len() >= MAX_ATTACHMENTS_PER_MESSAGE => report.count_skipped(
                ItemKind::Attachment,
                attachment.v1_id,
                Reason::TooManyAttachments,
            ),
            Ok(size) => {
                if attachment
                    .recorded_size
                    .and_then(|size| u64::try_from(size).ok())
                    != Some(size)
                {
                    attachment.repairs.push(Reason::SizeDiffers);
                }
                kept.push((attachment, size));
            }
        }
    }
    if kept.is_empty() && draft.text.chars().all(char::is_whitespace) {
        report.count_skipped(ItemKind::Message, draft.v1_id, Reason::Empty);
        return None;
    }
    let mut repairs = draft.repairs;
    let (at, repair) = clock.stamp(draft.created_at, context.now);
    repairs.extend(repair);
    let id = MessageId(clock.next_id(at, &context.taken));
    report.count_imported(ItemKind::Message, draft.v1_id, &repairs);
    let attachments = kept
        .into_iter()
        .map(|(attachment, size)| {
            report.count_imported(ItemKind::Attachment, attachment.v1_id, &attachment.repairs);
            PlannedAttachment {
                v1_id: attachment.v1_id,
                id: AttachmentId(clock.next_id(at, &context.taken)),
                name: attachment.name,
                media_type: attachment.media_type,
                path: attachment.path,
                size,
            }
        })
        .collect();
    Some(PlannedMessage {
        v1_id: draft.v1_id,
        id,
        channel: draft.channel,
        author: draft.author,
        text: draft.text,
        pinned: draft.pinned,
        at,
        attachments,
    })
}

#[cfg(test)]
mod tests;
