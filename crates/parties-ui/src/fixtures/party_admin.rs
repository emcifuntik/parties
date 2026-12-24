//! The party settings of the Glass design: Night Shift as its owner sees it.

use parties_perm::{Permissions, defaults};

use super::{FIXTURE_PARTY_ADDRESS, Pictures, ROOM_GENERAL};
use crate::model::{
    AdminChannel, AuditActor, AuditCategory, AuditEntry, AuditFilter, AuditLog, AuditPart, Avatar,
    Ban, ChannelOverride, ChannelSettings, CodeEnds, CodeFilter, CodeStatus, EffectiveCheck,
    JoinCodeRow, JoinCodes, JoinPolicy, MemberActions, MemberFilter, MemberKey, MemberRow,
    NewJoinCode, PartyAdmin, PartyMembers, PartyStats, Presence, Role, RoleColor, RoleHolder,
    RoleId, RoleKind, Roles, UserId,
};
use crate::msg;

pub const ROLE_OWNER: RoleId = RoleId(1);
pub const ROLE_ADMIN: RoleId = RoleId(2);
pub const ROLE_MODERATOR: RoleId = RoleId(3);
pub const ROLE_MEMBER: RoleId = RoleId(4);
pub const ROLE_EVERYONE: RoleId = RoleId(5);

/// The fingerprint of the party's key, in its short form.
pub(crate) const FIXTURE_PARTY_FINGERPRINT: &str = "71:08:BB:6E:20:91:4F:3A";

/// The secret of the code the Join codes frame shows as just created: the
/// part of a join code the party keeps a hash of, and whose first half a
/// row of the list shows.
pub(crate) const FIXTURE_NEW_CODE: &str = "K7QMD4XR2P";

/// That code, whole: the address of the fixture party, the hash of its
/// key and the secret. A real code, so that every reader of codes takes
/// it.
pub(crate) const FIXTURE_NEW_CODE_WHOLE: &str =
    "FRE0gYdOURcAw8sSU5EYeeJnvRpO4Fa7CXyM1aB2eUfPD6DyT27LMGiA";

/// The hash of the key of the fixture party, as a link writes it. The key
/// is `4v4qObcyZkKCfW2C1JdiLNbCl_54Jw6qQ2sB8Ia288s`.
pub(crate) const FIXTURE_PARTY_KEY_HASH: &str = "uwl8jNWgdnlHzw-g8k9uyw";

/// Where the secret stands in the characters of
/// [`FIXTURE_NEW_CODE_WHOLE`], more or less: a code is not written in the
/// alphabet of its secret.
const WHOLE_CODE_SECRET_AT: usize = 22;

/// The settings of Night Shift with nothing open and nothing unsaved.
pub(crate) fn party_admin(pictures: &Pictures) -> PartyAdmin {
    let roles = roles(pictures);
    let draft = roles
        .iter()
        .find(|role| role.id == ROLE_MODERATOR)
        .cloned()
        .expect("the fixture has a Moderator role");
    PartyAdmin {
        stats: PartyStats {
            members: 31,
            joined_this_month: 5,
            online: 12,
            in_voice: 7,
            voice_rooms: 3,
            voice_rooms_in_use: 2,
            text_channels: 3,
            storage_used: "48 GB".to_owned(),
            storage_total: "100 GB".to_owned(),
            storage_fraction: 0.48,
        },
        name: "Night Shift".to_owned(),
        description: "Late-evening voice hangout for friends. Streams welcome, no agenda."
            .to_owned(),
        address: FIXTURE_PARTY_ADDRESS.to_owned(),
        fingerprint: FIXTURE_PARTY_FINGERPRINT.to_owned(),
        join_policy: JoinPolicy::JoinCode,
        default_channel: "general".to_owned(),
        roles: Roles { list: roles, draft },
        members: members(pictures),
        join_codes: join_codes(pictures),
        audit: audit(pictures),
        bans: bans(),
        channels: channels(pictures),
    }
}

/// The code the Join codes frame shows right after it was created, for
/// the secret `secret`. The code of the frame is a real one; any other is
/// made up to look like one, with its secret where the eye expects a
/// difference.
pub(crate) fn new_join_code(id: u32, role: RoleId, secret: &str) -> NewJoinCode {
    let code = if secret == FIXTURE_NEW_CODE {
        FIXTURE_NEW_CODE_WHOLE.to_owned()
    } else {
        let (head, rest) = FIXTURE_NEW_CODE_WHOLE.split_at(WHOLE_CODE_SECRET_AT);
        let tail = rest.get(secret.len()..).unwrap_or_default();
        format!("{head}{secret}{tail}")
    };
    let (first, second) = secret.split_at(secret.len() / 2);
    let link =
        format!("parties://{FIXTURE_PARTY_ADDRESS}/j/{first}-{second}#h={FIXTURE_PARTY_KEY_HASH}");
    NewJoinCode {
        id,
        code: code.into(),
        link: link.into(),
        role,
        expires: msg::span_hours(24),
        note: "For Nadia".to_owned(),
        validity: NewJoinCode::validity_text(
            1,
            CodeEnds::Until(&msg::date_time(&msg::date(11, 11, 2026), "21:40")),
        ),
    }
}

fn holder(pictures: &Pictures, user: u64, name: &str) -> RoleHolder {
    RoleHolder {
        user: UserId(user),
        name: name.to_owned(),
        avatar: pictures.avatar(name),
    }
}

fn roles(pictures: &Pictures) -> Vec<Role> {
    let everyone = defaults::EVERYONE_PERMISSIONS;
    vec![
        Role {
            id: ROLE_OWNER,
            name: msg::role_owner().to_owned(),
            color: RoleColor::Amber,
            kind: RoleKind::Owner,
            member_count: 1,
            hoisted: true,
            mentionable: false,
            permissions: Permissions::KNOWN,
            holders: vec![holder(pictures, 1, "tuxick")],
        },
        Role {
            id: ROLE_ADMIN,
            name: "Admin".to_owned(),
            color: RoleColor::Pink,
            kind: RoleKind::Custom,
            member_count: 0,
            hoisted: true,
            mentionable: false,
            permissions: everyone | defaults::ADMIN_PERMISSIONS,
            holders: Vec::new(),
        },
        Role {
            id: ROLE_MODERATOR,
            name: "Moderator".to_owned(),
            color: RoleColor::Blue,
            kind: RoleKind::Custom,
            member_count: 2,
            hoisted: true,
            mentionable: false,
            permissions: everyone | defaults::MODERATOR_PERMISSIONS,
            holders: vec![holder(pictures, 2, "IceTroll"), holder(pictures, 3, "Sara")],
        },
        Role {
            id: ROLE_MEMBER,
            name: "Member".to_owned(),
            color: RoleColor::Violet,
            kind: RoleKind::Custom,
            member_count: 28,
            hoisted: false,
            mentionable: true,
            permissions: everyone,
            holders: [
                (4, "ivan"),
                (5, "Maks"),
                (6, "Maya"),
                (7, "Liam"),
                (8, "Nadia"),
                (9, "Oleg"),
                (10, "Kai"),
            ]
            .into_iter()
            .map(|(user, name)| holder(pictures, user, name))
            .collect(),
        },
        Role {
            id: ROLE_EVERYONE,
            name: "everyone".to_owned(),
            color: RoleColor::Grey,
            kind: RoleKind::Everyone,
            member_count: 31,
            hoisted: false,
            mentionable: false,
            permissions: everyone,
            holders: Vec::new(),
        },
    ]
}

#[expect(
    clippy::too_many_arguments,
    reason = "one row of a table, written as one line"
)]
fn member_row(
    pictures: &Pictures,
    user: u64,
    name: &str,
    presence: Presence,
    role: RoleId,
    joined: &str,
    last_seen: &str,
    key: MemberKey,
    fingerprint: &str,
) -> MemberRow {
    MemberRow {
        user: UserId(user),
        name: name.to_owned(),
        avatar: pictures.avatar(name),
        presence,
        is_self: user == 1,
        role,
        joined: joined.to_owned(),
        last_seen: last_seen.to_owned(),
        key,
        fingerprint: fingerprint.to_owned(),
        server_muted: false,
        // The fixture's user owns the party: everybody else is theirs to
        // moderate, and their own row offers their nickname.
        actions: if user == 1 {
            MemberActions {
                nickname: true,
                ..MemberActions::default()
            }
        } else {
            MemberActions::ALL
        },
    }
}

fn members(pictures: &Pictures) -> PartyMembers {
    use MemberKey::{Hardware, Software};
    use Presence::{Idle, Offline, Online};
    let row = |user, name, presence, role, joined, last_seen, key, fingerprint| {
        member_row(
            pictures,
            user,
            name,
            presence,
            role,
            joined,
            last_seen,
            key,
            fingerprint,
        )
    };
    let joined =
        |[day, month, year]: [u32; 3], how: &str| format!("{}, {how}", msg::date(day, month, year));
    let code_from = |date, who: &str| joined(date, &format!("join code from {who}"));
    PartyMembers {
        rows: vec![
            row(
                1,
                "tuxick",
                Online,
                ROLE_OWNER,
                &joined([14, 3, 2026], "claimed ownership"),
                msg::seen_online(),
                Hardware,
                "3F:A2:9C:11:D4:7E:08:B5",
            ),
            row(
                2,
                "IceTroll",
                Online,
                ROLE_MODERATOR,
                &code_from([14, 3, 2026], "tuxick"),
                msg::seen_online(),
                Hardware,
                "A8:14:6D:F0:52:C7:9B:23",
            ),
            row(
                3,
                "Sara",
                Online,
                ROLE_MODERATOR,
                &code_from([21, 3, 2026], "tuxick"),
                msg::seen_online(),
                Software,
                "0C:E9:41:7A:B6:38:D2:5F",
            ),
            row(
                4,
                "ivan",
                Online,
                ROLE_MEMBER,
                &code_from([2, 4, 2026], "IceTroll"),
                msg::seen_online(),
                Software,
                "D1:5B:83:2E:97:60:4C:AA",
            ),
            row(
                5,
                "Maks",
                Online,
                ROLE_MEMBER,
                &code_from([19, 5, 2026], "Sara"),
                msg::seen_online(),
                Hardware,
                "66:F3:1A:C8:0D:B9:E4:72",
            ),
            row(
                6,
                "Maya",
                Online,
                ROLE_MEMBER,
                &code_from([7, 7, 2026], "ivan"),
                msg::seen_online(),
                Software,
                "92:0E:D7:45:6B:1C:A3:F8",
            ),
            row(
                7,
                "Liam",
                Idle,
                ROLE_MEMBER,
                &code_from([30, 8, 2026], "Sara"),
                "Idle, 12 min",
                Software,
                "4D:B0:27:9F:E1:83:56:0C",
            ),
            row(
                8,
                "Nadia",
                Offline,
                ROLE_MEMBER,
                &code_from([10, 11, 2026], "Sara"),
                &msg::ago_hours(2),
                Software,
                "E7:39:C2:14:8A:D5:6F:B1",
            ),
            row(
                9,
                "Oleg",
                Offline,
                ROLE_MEMBER,
                &code_from([2, 11, 2026], "Sara"),
                msg::day_yesterday(),
                Hardware,
                "1B:C6:50:E8:3D:72:9A:04",
            ),
            row(
                10,
                "Kai",
                Offline,
                ROLE_MEMBER,
                &code_from([12, 10, 2026], "IceTroll"),
                &msg::ago_days(3),
                Software,
                "7A:2D:F4:06:B3:C9:18:E5",
            ),
        ],
        total: 31,
        online: 12,
        filter: MemberFilter::All,
        role_filter: None,
        search: String::new(),
        menu: None,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one row of a table, written as one line"
)]
fn code_row(
    pictures: &Pictures,
    id: u32,
    prefix: &str,
    creator: &str,
    role: RoleId,
    expires: &str,
    status: CodeStatus,
    note: &str,
) -> JoinCodeRow {
    JoinCodeRow {
        id,
        prefix: prefix.to_owned(),
        creator: creator.to_owned(),
        creator_avatar: pictures.avatar(creator),
        mine: creator == "tuxick",
        role,
        expires: expires.to_owned(),
        status,
        note: note.to_owned(),
    }
}

fn join_codes(pictures: &Pictures) -> JoinCodes {
    use CodeStatus::{Expired, Revoked, Unused, Used};
    let row = |id, prefix, creator, role, expires, status, note| {
        code_row(pictures, id, prefix, creator, role, expires, status, note)
    };
    JoinCodes {
        codes: vec![
            row(
                7,
                "K7QMD",
                "tuxick",
                ROLE_MEMBER,
                &msg::in_hours(24),
                Unused,
                "For Nadia, just now",
            ),
            row(
                6,
                "9WTRB",
                "Sara",
                ROLE_MEMBER,
                &msg::in_hours(23),
                Unused,
                "For Dana",
            ),
            row(
                5,
                "H3KXV",
                "tuxick",
                ROLE_MODERATOR,
                &msg::in_days(6),
                Unused,
                "For Alex",
            ),
            row(
                4,
                "P2NFC",
                "Sara",
                ROLE_MEMBER,
                "",
                Used,
                "by Nadia, 2 hours ago",
            ),
            row(
                3,
                "T8YLD",
                "Sara",
                ROLE_MEMBER,
                "",
                Used,
                "by Oleg, 8 days ago",
            ),
            row(
                2,
                "R6GZM",
                "ivan",
                ROLE_MEMBER,
                "5 Nov",
                Expired,
                msg::code_never_used(),
            ),
            row(
                1,
                "V4JQA",
                "Maks",
                ROLE_MEMBER,
                "",
                Revoked,
                "by Sara, 3 Nov",
            ),
        ],
        filter: CodeFilter::All,
        created: None,
        unused_per_member: msg::codes_count(5),
    }
}

fn audit(pictures: &Pictures) -> AuditLog {
    let entry = |actor: Option<&str>, action: &str, category, when: &str| AuditEntry {
        actor: actor.map_or(AuditActor::Server, |name| AuditActor::Member {
            name: name.to_owned(),
            avatar: pictures.avatar(name),
        }),
        action: vec![AuditPart::Text(action.to_owned())],
        category,
        when: when.to_owned(),
    };
    use AuditCategory::{Channels, JoinCodes, Members, Roles};
    AuditLog {
        entries: vec![
            entry(
                Some("tuxick"),
                "created a join code for role Member",
                JoinCodes,
                "Just now",
            ),
            entry(
                Some("Sara"),
                "created a join code for role Member",
                JoinCodes,
                &msg::ago_hours(1),
            ),
            entry(
                Some("IceTroll"),
                "muted Maks in General",
                Members,
                &msg::ago_hours(2),
            ),
            entry(
                Some("Nadia"),
                "joined with a join code from Sara",
                Members,
                &msg::ago_hours(2),
            ),
            entry(
                Some("tuxick"),
                "changed permissions of Moderator",
                Roles,
                "Yesterday 22:14",
            ),
            AuditEntry {
                action: vec![
                    AuditPart::Text("banned key".to_owned()),
                    AuditPart::Code("5C:21: ...".to_owned()),
                    AuditPart::Text("after 10 failed logins".to_owned()),
                ],
                ..entry(None, "", Members, "Yesterday 03:41")
            },
            entry(
                Some("Sara"),
                "renamed channel #links to #clips-and-links",
                Channels,
                "8 Nov 19:02",
            ),
            entry(
                Some("IceTroll"),
                "banned Rook, spam links in #general",
                Members,
                "6 Nov 23:30",
            ),
        ],
        filter: AuditFilter::All,
        has_older: true,
    }
}

fn bans() -> Vec<Ban> {
    let ban = |id, name: Option<&str>, fingerprint: &str, reason: &str, by: &str| Ban {
        id,
        name: name.map(str::to_owned),
        fingerprint: fingerprint.to_owned(),
        reason: reason.to_owned(),
        by: by.to_owned(),
    };
    vec![
        ban(
            3,
            None,
            "5C:21:9F:D0:3B:77:A1:64",
            "10 failed logins in one minute",
            &msg::ban_by_when(msg::audit_server(), &msg::date(9, 11, 2026)),
        ),
        ban(
            2,
            Some("Rook"),
            "9D:4E:02:AA:7C:15:E8:30",
            "Spam links in #general",
            &msg::ban_by_when("IceTroll", &msg::date(6, 11, 2026)),
        ),
        ban(
            1,
            Some("vex_"),
            "E2:60:1B:C9:58:0D:F4:12",
            &msg::ban_reason_until("Harassment in voice", &msg::date(21, 11, 2026)),
            &msg::ban_by_when("Sara", &msg::date(21, 10, 2026)),
        ),
    ]
}

/// The overrides of General: `everyone` may connect, speak and share a
/// screen, but not show a camera or play sounds.
fn channels(pictures: &Pictures) -> ChannelSettings {
    ChannelSettings {
        selected: AdminChannel::Voice(ROOM_GENERAL),
        name: "General".to_owned(),
        topic: "Hang out, no agenda. Streams welcome.".to_owned(),
        user_limit: msg::room_no_limit().to_owned(),
        people_now: 5,
        overrides: vec![
            ChannelOverride {
                role: ROLE_EVERYONE,
                allow: Permissions::STREAM_SCREEN | Permissions::CONNECT | Permissions::SPEAK,
                deny: Permissions::USE_AUX_AUDIO | Permissions::STREAM_CAMERA,
            },
            ChannelOverride {
                role: ROLE_MODERATOR,
                allow: Permissions::MOVE_MEMBERS | Permissions::MUTE_MEMBERS,
                deny: Permissions::EMPTY,
            },
            ChannelOverride {
                role: ROLE_MEMBER,
                allow: Permissions::EMPTY,
                deny: Permissions::EMPTY,
            },
        ],
        target: ROLE_EVERYONE,
        effective: effective_check(pictures.avatar("Maks")),
    }
}

/// What the fixture answers for the member it checks: Maks may speak.
pub(crate) fn effective_check(avatar: Avatar) -> EffectiveCheck {
    EffectiveCheck {
        member: "Maks".to_owned(),
        avatar,
        permission: msg::permission_speak().to_owned(),
        allowed: true,
        reason: msg::decided_by_everyone_override().to_owned(),
    }
}
