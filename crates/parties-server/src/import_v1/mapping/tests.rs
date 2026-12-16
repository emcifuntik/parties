//! Table tests of the mapping. No database and no file: rows in, rows
//! out.

use parties_identity::SigningKey;
use parties_perm::{ChannelView, MemberView, ServerView, effective};
use parties_proto::ids::TimeSortableId;

use super::*;
use crate::import_v1::report::Action;

const NOW: Timestamp = Timestamp(1_780_000_000_000);

fn key(seed: u8) -> Vec<u8> {
    SigningKey::from_seed(&[seed; 32])
        .public_key()
        .to_bytes()
        .to_vec()
}

fn user(id: i64, role: i64) -> v1::User {
    v1::User {
        id,
        public_key: Some(key(u8::try_from(id).expect("a small id"))),
        display_name: format!("User{id}"),
        fingerprint: format!("fingerprint-{id}"),
        role: Some(role),
        created_at: Some("2026-03-01 10:00:00".to_owned()),
        last_login: None,
        is_bot: false,
        not_utf8: false,
    }
}

fn channel(table: ChannelTable, id: i64, name: &str) -> v1::Channel {
    v1::Channel {
        table,
        id,
        name: name.to_owned(),
        max_users: 0,
        sort_order: 0,
        created_at: Some("2026-03-01 09:00:00".to_owned()),
        not_utf8: false,
    }
}

fn voice(id: i64, name: &str) -> v1::Channel {
    channel(ChannelTable::Voice, id, name)
}

fn text_channel(id: i64, name: &str) -> v1::Channel {
    channel(ChannelTable::Text, id, name)
}

fn map(rows: &Rows) -> (Structure, Report) {
    let mut report = Report::default();
    let structure = structure(rows, &v1::Config::default(), None, NOW, &mut report)
        .expect("the rows say who the owner is");
    (structure, report)
}

/// What a member holds, in a channel or server-wide, by the permission
/// engine.
fn held(structure: &Structure, user: UserId, channel: Option<ChannelId>) -> Permissions {
    let server = ServerView {
        owner_id: structure.owner.unwrap_or(UserId(u64::MAX)),
        everyone: &structure.roles[0].role,
        limit_caps: structure.settings.limit_caps,
        new_members: structure.settings.new_members,
    };
    let member = structure
        .members
        .iter()
        .find(|member| member.id == user)
        .expect("the member");
    let roles: Vec<&Role> = member
        .roles
        .iter()
        .map(|id| {
            &structure
                .roles
                .iter()
                .find(|role| role.role.id == *id)
                .expect("the role")
                .role
        })
        .collect();
    let view = MemberView {
        user_id: user,
        roles: &roles,
        joined_at: member.joined_at,
        timeout_until: None,
        speak_grant: None,
    };
    let channel = channel.map(|id| {
        structure
            .channels
            .iter()
            .find(|channel| channel.id == id)
            .expect("the channel")
    });
    let channel = channel.map(|channel| ChannelView::new(channel.id, &channel.overwrites));
    effective(&view, &server, channel.as_ref(), NOW)
}

fn voice_channel(structure: &Structure, name: &str) -> ChannelId {
    structure
        .channels
        .iter()
        .find(|channel| channel.kind == ChannelKind::Voice && channel.name == name)
        .expect("the voice channel")
        .id
}

// ----------------------------------------------------------------------
// Roles and permissions
// ----------------------------------------------------------------------

#[test]
fn every_1x_bit_has_its_2_0_bits() {
    let table = [
        (permission::JOIN_CHANNEL, Permissions::CONNECT),
        (permission::SPEAK, Permissions::SPEAK),
        (permission::MUTE_OTHERS, Permissions::MUTE_MEMBERS),
        (permission::DEAFEN_OTHERS, Permissions::DEAFEN_MEMBERS),
        (
            permission::KICK_FROM_CHANNEL,
            Permissions::DISCONNECT_MEMBERS | Permissions::MANAGE_MESSAGES,
        ),
        (permission::KICK_FROM_SERVER, Permissions::KICK_MEMBERS),
        (permission::CREATE_CHANNEL, Permissions::MANAGE_CHANNELS),
        (permission::DELETE_CHANNEL, Permissions::MANAGE_CHANNELS),
        (permission::MANAGE_PERMISSIONS, Permissions::MANAGE_ROLES),
        (permission::MANAGE_ROLES, Permissions::MANAGE_ROLES),
        (permission::MANAGE_SERVER, Permissions::MANAGE_SERVER),
        (permission::SEND_TEXT, Permissions::SEND_MESSAGES),
        (permission::UPLOAD_FILES, Permissions::ATTACH_FILES),
        (permission::SHARE_SCREEN, Permissions::STREAM_SCREEN),
        (permission::SHARE_WEBCAM, Permissions::STREAM_CAMERA),
    ];
    assert_eq!(table.len(), permission::ALL.len());
    for ((bit, expected), (listed, name)) in table.into_iter().zip(permission::ALL) {
        assert_eq!(bit, listed);
        assert_eq!(permissions_for(bit), expected, "{name}");
        assert!(!expected.is_empty());
    }
    // Not one bit of 1.x: nothing.
    assert_eq!(permissions_for(0), Permissions::EMPTY);
    assert_eq!(permissions_for(0x3), Permissions::EMPTY);
    assert_eq!(permissions_for(1 << 15), Permissions::EMPTY);
}

#[test]
fn the_role_numbers_become_the_roles_of_a_new_server() {
    assert_eq!(role_target(Some(0)), RoleTarget::Owner);
    assert_eq!(role_target(Some(1)), RoleTarget::Admin);
    assert_eq!(role_target(Some(2)), RoleTarget::Moderator);
    assert_eq!(role_target(Some(3)), RoleTarget::Member);
    assert_eq!(role_target(Some(4)), RoleTarget::Member);
    assert_eq!(role_target(Some(-1)), RoleTarget::Member);
    assert_eq!(role_target(None), RoleTarget::Member);

    let (structure, report) = map(&Rows::default());
    let defaults = ServerDefaults::new(Preset::Friends);
    let roles: Vec<(&str, u32, Permissions)> = structure
        .roles
        .iter()
        .map(|role| {
            (
                role.name.as_str(),
                role.role.position,
                role.role.permissions,
            )
        })
        .collect();
    assert_eq!(
        roles,
        [
            ("@everyone", 0, defaults.everyone.permissions),
            ("Moderator", 1, defaults.moderator.permissions),
            ("Admin", 2, Permissions::ADMINISTRATOR),
        ]
    );
    assert_eq!(report.generated_roles.len(), 3);
    assert_eq!(structure.owner, None);
    assert_eq!(report.owner, None);
}

#[test]
fn every_role_can_do_in_2_0_what_it_could_do_in_1x() {
    let roles = [
        (1, v1::ROLE_OWNER),
        (2, v1::ROLE_ADMIN),
        (3, v1::ROLE_MODERATOR),
        (4, v1::ROLE_USER),
    ];
    let rows = Rows {
        users: roles.iter().map(|(id, role)| user(*id, *role)).collect(),
        voice_channels: vec![voice(1, "General")],
        text_channels: Some(vec![text_channel(1, "general")]),
        permissions: Vec::new(),
    };
    let (structure, report) = map(&rows);
    assert_eq!(structure.owner, Some(structure.users[&1]));
    assert_eq!(report.owner.as_ref().map(|owner| owner.v1_id), Some(1));
    let general = voice_channel(&structure, "General");

    for (id, role) in roles {
        let member = structure.users[&id];
        for scope in [None, Some(general)] {
            let held = held(&structure, member, scope);
            for (bit, name) in permission::ALL {
                // What the mask of the role gave, and what the server never
                // asked a mask for.
                let could = v1::has_permission(role, bit, None) || bit & permission::UNGATED != 0;
                if could {
                    assert!(
                        held.contains(permissions_for(bit)),
                        "role {role} had {name} and holds {held} in {scope:?}"
                    );
                }
            }
        }
    }

    // And what 2.0 does not hand out with it. The Owner and the Admin hold
    // everything; a User manages nothing; a Moderator moderates.
    let all = |id: i64| held(&structure, structure.users[&id], None);
    assert_eq!(all(1), Permissions::ALL);
    assert_eq!(all(2), Permissions::ALL);
    let management = Permissions::MANAGE_CHANNELS
        | Permissions::MANAGE_ROLES
        | Permissions::MANAGE_SERVER
        | Permissions::ADMINISTRATOR;
    assert!(!all(3).intersects(management));
    assert!(all(3).contains(Permissions::MANAGE_MESSAGES | Permissions::KICK_MEMBERS));
    let moderation = management
        | Permissions::KICK_MEMBERS
        | Permissions::BAN_MEMBERS
        | Permissions::MANAGE_MESSAGES
        | Permissions::MUTE_MEMBERS
        | Permissions::DEAFEN_MEMBERS
        | Permissions::DISCONNECT_MEMBERS
        | Permissions::MOVE_MEMBERS;
    assert!(!all(4).intersects(moderation));
    assert_eq!(
        all(4),
        ServerDefaults::new(Preset::Friends).everyone.permissions
    );

    // The members' own role lists: one role at most, `@everyone` implied.
    let role_of = |id: i64| {
        let member = structure
            .members
            .iter()
            .find(|member| member.id == structure.users[&id])
            .expect("the member");
        member.roles.clone()
    };
    assert_eq!(role_of(1), []);
    assert_eq!(role_of(2), [structure.roles[2].role.id]);
    assert_eq!(role_of(3), [structure.roles[1].role.id]);
    assert_eq!(role_of(4), []);
}

#[test]
fn a_role_number_1x_had_no_name_for_becomes_a_plain_member_and_is_reported() {
    let mut nobody = user(3, 0);
    nobody.role = None;
    let rows = Rows {
        users: vec![user(1, 9), user(2, -4), nobody],
        ..Rows::default()
    };
    let (structure, report) = map(&rows);
    assert_eq!(structure.members.len(), 3);
    assert!(
        structure
            .members
            .iter()
            .all(|member| member.roles.is_empty())
    );
    assert_eq!(structure.owner, None);
    assert!(report.repaired(ItemKind::User, 1, Reason::UnknownRole { role: 9 }));
    assert!(report.repaired(ItemKind::User, 2, Reason::UnknownRole { role: -4 }));
    assert!(report.repaired(ItemKind::User, 3, Reason::NoRole));
    let tally = report.tally(ItemKind::User);
    assert_eq!((tally.read, tally.imported, tally.repaired), (3, 3, 3));
    assert_eq!(report.roles.len(), 1);
    assert_eq!(report.roles[0].target, RoleTarget::Member);
    assert_eq!(report.roles[0].members, 3);
    assert!(report.roles[0].names.is_empty());
}

/// The fingerprint of a user's key as 1.x wrote it: `SHA-256(public key)`
/// in colon-separated hex.
fn fingerprint_of(seed: u8) -> String {
    SigningKey::from_seed(&[seed; 32])
        .public_key()
        .fingerprint()
        .to_string()
}

/// The roles of the member a 1.x user became.
fn roles_of(structure: &Structure, id: i64) -> Vec<RoleId> {
    structure
        .members
        .iter()
        .find(|member| member.id == structure.users[&id])
        .expect("the member")
        .roles
        .clone()
}

/// The 1.x host named the root key in its configuration; a row with the
/// role Owner may be anybody an Owner promoted. The root key wins, also
/// over an Owner with a lower id.
#[test]
fn the_user_with_the_root_key_is_the_owner_and_the_others_are_admins() {
    let rooted = user(4, v1::ROLE_USER);
    let rows = Rows {
        // Not in the order of their ids.
        users: vec![user(7, 0), rooted, user(2, 0), user(5, 3)],
        ..Rows::default()
    };
    let config = v1::Config {
        // As an operator may have pasted it: in upper case.
        root_fingerprints: vec![fingerprint_of(4).to_ascii_uppercase()],
        ..v1::Config::default()
    };
    let mut report = Report::default();
    let structure = structure(&rows, &config, None, NOW, &mut report).expect("one root key");

    assert_eq!(structure.owner, Some(structure.users[&4]));
    let admin = structure.roles[2].role.id;
    assert_eq!(roles_of(&structure, 4), []);
    assert_eq!(
        roles_of(&structure, 2),
        [admin],
        "an Owner without the root key"
    );
    assert_eq!(roles_of(&structure, 7), [admin]);
    assert_eq!(roles_of(&structure, 5), []);
    assert!(report.repaired(ItemKind::User, 4, Reason::RootFingerprint));
    assert!(!report.repaired(ItemKind::User, 4, Reason::SecondOwner));
    assert!(report.repaired(ItemKind::User, 2, Reason::SecondOwner));
    assert!(report.repaired(ItemKind::User, 7, Reason::SecondOwner));
    let targets: Vec<(RoleTarget, u64)> = report
        .roles
        .iter()
        .map(|mapping| (mapping.target, mapping.members))
        .collect();
    assert_eq!(
        targets,
        [
            (RoleTarget::Owner, 1),
            (RoleTarget::Admin, 2),
            (RoleTarget::Member, 1)
        ]
    );
    assert_eq!(report.roles[1].names, ["User2", "User7"]);
}

/// Without a root key, the one Owner is the owner, and nobody is asked.
#[test]
fn the_only_owner_is_the_owner() {
    let rows = Rows {
        users: vec![user(7, 1), user(3, 0), user(5, 3)],
        ..Rows::default()
    };
    let (structure, report) = map(&rows);
    assert_eq!(structure.owner, Some(structure.users[&3]));
    assert!(report.notes_about(ItemKind::User, 3).next().is_none());
}

/// Several Owners and no root key: the lowest id is no answer. The import
/// stops, names the candidates and says how the host answers.
#[test]
fn several_owners_without_a_root_key_stop_the_import_with_a_question() {
    let rows = Rows {
        users: vec![user(7, 0), user(2, 0), user(5, 3)],
        ..Rows::default()
    };
    let mut report = Report::default();
    let question = structure(&rows, &v1::Config::default(), None, NOW, &mut report)
        .expect_err("nothing tells the two apart");
    assert_eq!(
        question,
        OwnerQuestion::Several {
            candidates: vec![
                OwnerCandidate {
                    v1_id: 2,
                    name: "User2".to_owned()
                },
                OwnerCandidate {
                    v1_id: 7,
                    name: "User7".to_owned()
                },
            ],
            by_root_fingerprint: false,
        }
    );
    let said = question.to_string();
    assert!(said.contains("--owner"), "{said}");
    assert!(said.contains("2 \"User2\", 7 \"User7\""), "{said}");

    // A root key that matches nobody changes nothing about that.
    let config = v1::Config {
        root_fingerprints: vec![fingerprint_of(9)],
        ..v1::Config::default()
    };
    assert!(structure(&rows, &config, None, NOW, &mut Report::default()).is_err());
}

/// Two root keys are two candidates as well, whatever their roles.
#[test]
fn several_root_keys_stop_the_import_with_a_question() {
    let rows = Rows {
        users: vec![user(2, 0), user(4, 3), user(6, 2)],
        ..Rows::default()
    };
    let config = v1::Config {
        root_fingerprints: vec![fingerprint_of(4), fingerprint_of(6)],
        ..v1::Config::default()
    };
    let question =
        structure(&rows, &config, None, NOW, &mut Report::default()).expect_err("two root keys");
    let OwnerQuestion::Several {
        candidates,
        by_root_fingerprint,
    } = question
    else {
        panic!("{question:?}");
    };
    assert!(by_root_fingerprint);
    assert_eq!(
        candidates.iter().map(|c| c.v1_id).collect::<Vec<_>>(),
        [4, 6],
        "the Owner without a root key is no candidate"
    );
}

/// The host's answer decides: the named user is the owner, whatever role
/// and key they have, and every Owner beside them is an Admin.
#[test]
fn the_user_the_host_names_is_the_owner() {
    let rows = Rows {
        users: vec![user(7, 0), user(2, 0), user(5, 3)],
        ..Rows::default()
    };
    let config = v1::Config {
        root_fingerprints: vec![fingerprint_of(2)],
        ..v1::Config::default()
    };
    for named in [7, 5] {
        let mut report = Report::default();
        let structure =
            structure(&rows, &config, Some(named), NOW, &mut report).expect("the host named one");
        assert_eq!(structure.owner, Some(structure.users[&named]));
        let admin = structure.roles[2].role.id;
        assert_eq!(roles_of(&structure, named), []);
        assert_eq!(roles_of(&structure, 2), [admin], "the root key, not named");
        assert!(report.repaired(ItemKind::User, 2, Reason::SecondOwner));
        assert_eq!(
            report.repaired(ItemKind::User, named, Reason::NamedOwner),
            named == 5,
            "said of a user who was no Owner in 1.x"
        );
    }
}

/// A name the import does not take is an error, not a server without an
/// owner: a user that is not there, and one that is left out for its key.
#[test]
fn naming_a_user_that_is_not_imported_stops_the_import() {
    let keyless = v1::User {
        public_key: None,
        ..user(3, 0)
    };
    let rows = Rows {
        users: vec![user(2, 0), keyless],
        ..Rows::default()
    };
    for named in [3, 99] {
        let question = structure(
            &rows,
            &v1::Config::default(),
            Some(named),
            NOW,
            &mut Report::default(),
        )
        .expect_err("not imported");
        assert_eq!(question, OwnerQuestion::NotImported { v1_id: named });
        assert!(question.to_string().contains("--owner"));
    }
}

// ----------------------------------------------------------------------
// Keys
// ----------------------------------------------------------------------

/// Who a root fingerprint names is decided on the key of the row, not on
/// the text 1.x stored beside it: a row that only claims the fingerprint
/// in its `fingerprint` column is no owner, and a row whose column says
/// something else is one when its key has the fingerprint.
#[test]
fn a_root_fingerprint_names_the_key_and_not_the_stored_text() {
    let root = fingerprint_of(4);
    // Claims the root fingerprint in its column; its key is another.
    let mut claims = user(3, v1::ROLE_USER);
    claims.fingerprint.clone_from(&root);
    // Has the root's key; its column says nothing of it.
    let mut holds = user(4, v1::ROLE_USER);
    holds.fingerprint = "00:11".to_owned();
    let rows = Rows {
        users: vec![claims, holds, user(5, v1::ROLE_USER)],
        ..Rows::default()
    };
    let config = v1::Config {
        root_fingerprints: vec![root],
        ..v1::Config::default()
    };
    let mut report = Report::default();
    let structure = structure(&rows, &config, None, NOW, &mut report).expect("an owner or none");
    assert_eq!(structure.owner, Some(structure.users[&4]));
    assert!(report.repaired(ItemKind::User, 4, Reason::RootFingerprint));
    assert!(!report.repaired(ItemKind::User, 3, Reason::RootFingerprint));
}

/// A part of a fingerprint names nobody, however much of it is right: a
/// short hash can be searched for, a key cannot.
#[test]
fn a_shortened_root_fingerprint_names_nobody() {
    let whole = fingerprint_of(4);
    for root in [
        // The first eight bytes, the last eight, and all but one.
        whole[..23].to_owned(),
        whole[whole.len() - 23..].to_owned(),
        whole[..whole.len() - 3].to_owned(),
        // Not a fingerprint at all, and the text a row stores.
        "root-fingerprint".to_owned(),
        "fingerprint-4".to_owned(),
        String::new(),
    ] {
        let mut stored = user(4, v1::ROLE_USER);
        stored.fingerprint.clone_from(&root);
        let rows = Rows {
            users: vec![stored, user(5, v1::ROLE_USER)],
            ..Rows::default()
        };
        let config = v1::Config {
            root_fingerprints: vec![root.clone()],
            ..v1::Config::default()
        };
        let mut report = Report::default();
        let structure =
            structure(&rows, &config, None, NOW, &mut report).expect("an owner or none");
        assert_eq!(structure.owner, None, "{root:?}");
        assert!(!report.repaired(ItemKind::User, 4, Reason::RootFingerprint));
    }
}

#[test]
fn a_user_without_a_usable_key_is_left_out_with_the_reason() {
    let with_key = |id: i64, key: Option<Vec<u8>>| v1::User {
        public_key: key,
        ..user(id, 3)
    };
    let mut bot = user(8, 3);
    bot.is_bot = true;
    let rows = Rows {
        users: vec![
            user(1, 3),
            with_key(2, None),
            with_key(3, Some(Vec::new())),
            with_key(4, Some(key(4)[..31].to_vec())),
            with_key(5, Some([key(5), vec![0]].concat())),
            // 32 bytes that are not a key: the identity point.
            with_key(6, Some([[1u8].as_slice(), &[0u8; 31]].concat())),
            with_key(7, Some(key(1))),
            bot,
        ],
        ..Rows::default()
    };
    let (structure, report) = map(&rows);
    assert_eq!(structure.members.len(), 1);
    assert_eq!(
        structure.members[0].keys[0].key.to_bytes().as_slice(),
        key(1)
    );
    let expected = [
        (2, Reason::NoPublicKey),
        (3, Reason::KeyLength { bytes: 0 }),
        (4, Reason::KeyLength { bytes: 31 }),
        (5, Reason::KeyLength { bytes: 33 }),
        (6, Reason::KeyInvalid),
        (7, Reason::KeyTaken { by: 1 }),
        (8, Reason::BotAccount),
    ];
    for (id, reason) in expected {
        assert!(report.skipped(ItemKind::User, id, reason), "{id}: {reason}");
        assert!(!structure.users.contains_key(&id));
    }
    let tally = report.tally(ItemKind::User);
    assert_eq!((tally.read, tally.imported), (8, 1));
    assert_eq!(tally.skipped_total(), 7);
    assert_eq!(tally.skipped[Reason::KeyLength { bytes: 0 }.label()], 3);
    // The report names no key.
    let text = report.to_string();
    for seed in 1..=8 {
        let hex: String = key(seed).iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(!text.contains(&hex[..16]));
    }
}

// ----------------------------------------------------------------------
// Names
// ----------------------------------------------------------------------

#[test]
fn a_name_the_rules_reject_is_repaired_in_the_stated_order() {
    let long = "x".repeat(40);
    let cases: [(&str, &str, &[Reason]); 9] = [
        ("Ada", "Ada", &[]),
        // Normal form and trimming are what the rule itself does.
        ("  Ada  ", "Ada", &[]),
        ("E\u{301}ve", "\u{c9}ve", &[]),
        // A right-to-left override.
        ("Ada\u{202E}", "Ada", &[Reason::NameCleaned]),
        ("A\0d\u{200B}a", "Ada", &[Reason::NameCleaned]),
        (&long, &long[..32], &[Reason::NameShortened]),
        ("", "User 5", &[Reason::NameReplaced]),
        ("   ", "User 5", &[Reason::NameReplaced]),
        ("\u{200B}\u{FEFF}", "User 5", &[Reason::NameReplaced]),
    ];
    for (input, expected, repairs) in cases {
        let (name, found) = repair_name(input, text::display_name, MAX_DISPLAY_NAME_CHARS, || {
            "User 5".to_owned()
        });
        assert_eq!(name, expected, "{input:?}");
        assert_eq!(found, repairs, "{input:?}");
        assert_eq!(text::display_name(&name).as_deref(), Ok(name.as_str()));
    }

    // Both steps at once, and a cut that leaves white space at the end.
    let input = format!("{}\u{202E} {}", "a".repeat(31), "b".repeat(10));
    let (name, found) = repair_name(
        &input,
        text::display_name,
        MAX_DISPLAY_NAME_CHARS,
        || unreachable!(),
    );
    assert_eq!(name, "a".repeat(31));
    assert_eq!(found, [Reason::NameCleaned, Reason::NameShortened]);

    // A file name is cleaned by its own rule, which also takes the path
    // separators out; only its length needs a repair.
    let (name, found) = repair_name(
        "..\\..\\etc/pass\u{202E}wd",
        text::file_name,
        MAX_FILE_NAME_CHARS,
        || unreachable!(),
    );
    assert_eq!(
        (name.as_str(), found.as_slice()),
        ("....etcpasswd", &[][..])
    );
    let (name, found) = repair_name(
        &"n".repeat(300),
        text::file_name,
        MAX_FILE_NAME_CHARS,
        || unreachable!(),
    );
    assert_eq!(name.chars().count(), 255);
    assert_eq!(found, [Reason::NameShortened]);
    let (name, found) = repair_name("///", text::file_name, MAX_FILE_NAME_CHARS, || {
        "file-9".to_owned()
    });
    assert_eq!(
        (name.as_str(), found.as_slice()),
        ("file-9", &[Reason::NameReplaced][..])
    );
}

#[test]
fn users_keep_their_names_by_the_2_0_rules() {
    let named = |id: i64, name: &str| v1::User {
        display_name: name.to_owned(),
        ..user(id, 3)
    };
    let rows = Rows {
        users: vec![
            named(1, "Ada"),
            named(2, "Ada"),
            named(3, ""),
            named(4, &"y".repeat(33)),
        ],
        ..Rows::default()
    };
    let (structure, report) = map(&rows);
    let names: Vec<&str> = structure
        .members
        .iter()
        .map(|member| member.display_name.as_str())
        .collect();
    // Two members may have the same name, in 1.x and in 2.0.
    assert_eq!(names, ["Ada", "Ada", "User 3", &"y".repeat(32)]);
    assert!(report.repaired(ItemKind::User, 3, Reason::NameReplaced));
    assert!(report.repaired(ItemKind::User, 4, Reason::NameShortened));
    assert_eq!(report.tally(ItemKind::User).repaired, 2);
}

#[test]
fn channels_that_end_up_with_the_same_name_are_numbered() {
    let long = "c".repeat(64);
    let rows = Rows {
        users: Vec::new(),
        voice_channels: vec![
            v1::Channel {
                sort_order: 2,
                ..voice(1, "Lobby")
            },
            // The same after trimming; 1.x compared the bytes.
            v1::Channel {
                sort_order: 3,
                ..voice(2, "Lobby ")
            },
            v1::Channel {
                sort_order: 3,
                ..voice(3, "Lobby\u{200B}")
            },
            v1::Channel {
                sort_order: 0,
                ..voice(4, "")
            },
            v1::Channel {
                sort_order: 5,
                ..voice(5, &long)
            },
            v1::Channel {
                sort_order: 6,
                ..voice(6, &format!("{long}d"))
            },
        ],
        // A text channel may share a name with a voice channel.
        text_channels: Some(vec![text_channel(1, "Lobby")]),
        permissions: Vec::new(),
    };
    let (structure, report) = map(&rows);
    let names = |kind: ChannelKind| -> Vec<(u32, &str)> {
        structure
            .channels
            .iter()
            .filter(|channel| channel.kind == kind)
            .map(|channel| (channel.position, channel.name.as_str()))
            .collect()
    };
    let numbered = format!("{} (2)", "c".repeat(60));
    assert_eq!(
        names(ChannelKind::Voice),
        [
            (0, "channel-4"),
            (1, "Lobby"),
            (2, "Lobby (2)"),
            (3, "Lobby (3)"),
            (4, long.as_str()),
            (5, numbered.as_str()),
        ]
    );
    assert_eq!(names(ChannelKind::Text), [(0, "Lobby")]);
    assert_eq!(
        names(ChannelKind::Category),
        [(0, TEXT_CATEGORY), (1, VOICE_CATEGORY)]
    );
    for channel in &structure.channels {
        assert_eq!(
            text::channel_name(&channel.name).as_deref(),
            Ok(channel.name.as_str())
        );
    }
    assert!(report.repaired(ItemKind::VoiceChannel, 2, Reason::NameTaken));
    assert!(report.repaired(ItemKind::VoiceChannel, 3, Reason::NameCleaned));
    assert!(report.repaired(ItemKind::VoiceChannel, 3, Reason::NameTaken));
    assert!(report.repaired(ItemKind::VoiceChannel, 4, Reason::NameReplaced));
    assert!(report.repaired(ItemKind::VoiceChannel, 6, Reason::NameShortened));
    assert!(report.repaired(ItemKind::VoiceChannel, 6, Reason::NameTaken));
    assert!(
        report
            .notes_about(ItemKind::VoiceChannel, 1)
            .next()
            .is_none()
    );
    assert!(
        report
            .notes_about(ItemKind::TextChannel, 1)
            .next()
            .is_none()
    );
    // The mapping lists the channels in 2.0 order, with what they were.
    let listed: Vec<(Option<i64>, &str)> = report
        .channels
        .iter()
        .map(|channel| (channel.v1_id, channel.name.as_str()))
        .collect();
    assert_eq!(listed[0], (Some(1), "Lobby"));
    assert_eq!(listed[1], (Some(4), "channel-4"));
    assert_eq!(report.channels[1].category, VOICE_CATEGORY);
}

#[test]
fn channels_keep_their_order_their_limit_and_their_parent() {
    let config = v1::Config {
        max_users_per_channel: 12,
        ..v1::Config::default()
    };
    let rows = Rows {
        users: Vec::new(),
        voice_channels: vec![
            v1::Channel {
                sort_order: 1,
                max_users: 5,
                ..voice(1, "Small")
            },
            v1::Channel {
                sort_order: 0,
                max_users: 0,
                ..voice(2, "Default")
            },
            v1::Channel {
                sort_order: 0,
                max_users: -3,
                ..voice(3, "Negative")
            },
        ],
        text_channels: Some(vec![text_channel(7, "second"), text_channel(3, "first")]),
        permissions: Vec::new(),
    };
    let mut report = Report::default();
    let structure = structure(&rows, &config, None, NOW, &mut report).expect("an owner or none");
    let children = |category: &str| -> Vec<(&str, u32, u32)> {
        let parent = structure
            .channels
            .iter()
            .find(|channel| channel.name == category)
            .expect("the category");
        assert_eq!((parent.kind, parent.parent), (ChannelKind::Category, None));
        structure
            .channels
            .iter()
            .filter(|channel| channel.parent == Some(parent.id))
            .map(|channel| (channel.name.as_str(), channel.position, channel.user_limit))
            .collect()
    };
    // `ORDER BY sort_order, id`, and 0 or less stands for the default.
    assert_eq!(
        children(VOICE_CATEGORY),
        [("Default", 0, 12), ("Negative", 1, 12), ("Small", 2, 5)]
    );
    assert_eq!(children(TEXT_CATEGORY), [("first", 0, 0), ("second", 1, 0)]);
    assert_eq!(
        structure.settings.default_channel,
        Some(structure.text_channels[&3]),
        "the first text channel is where a new member lands"
    );
    // A category is written before what is in it.
    for (index, channel) in structure.channels.iter().enumerate() {
        if let Some(parent) = channel.parent {
            let before = structure.channels[..index]
                .iter()
                .any(|other| other.id == parent);
            assert!(before);
        }
    }
}

#[test]
fn a_database_from_before_the_chat_gets_the_general_text_channel() {
    let rows = Rows {
        voice_channels: vec![voice(1, "General")],
        text_channels: None,
        ..Rows::default()
    };
    let (structure, report) = map(&rows);
    let text: Vec<&str> = structure
        .channels
        .iter()
        .filter(|channel| channel.kind == ChannelKind::Text)
        .map(|channel| channel.name.as_str())
        .collect();
    assert_eq!(text, [GENERAL_CHANNEL]);
    assert!(structure.settings.default_channel.is_some());
    assert!(structure.text_channels.is_empty());
    assert_eq!(report.shape, [ShapeNote::GeneralCreated]);
    assert_eq!(report.tally(ItemKind::TextChannel).read, 0);
    assert_eq!(report.channels[0].v1_id, None);

    // A server whose text channels were all deleted has none, and no
    // category for them.
    let rows = Rows {
        text_channels: Some(Vec::new()),
        ..Rows::default()
    };
    let (structure, report) = map(&rows);
    assert!(structure.channels.is_empty());
    assert_eq!(structure.settings.default_channel, None);
    assert!(report.shape.is_empty());
}

// ----------------------------------------------------------------------
// Channel permissions
// ----------------------------------------------------------------------

#[test]
fn a_row_of_channel_permissions_decides_who_may_connect() {
    let join = i64::from(permission::JOIN_CHANNEL);
    let row = |channel_id: i64, role: i64, permission: i64| v1::ChannelPermission {
        channel_id,
        role,
        permission,
    };
    // For every way the rows of Users and Moderators can read: who 1.x let
    // into the channel is who 2.0 lets in.
    let cases: [(Option<i64>, Option<i64>); 9] = [
        (None, None),
        (Some(0), None),
        (Some(join), None),
        (None, Some(0)),
        (None, Some(join)),
        (Some(0), Some(0)),
        (Some(0), Some(0x1F)),
        (Some(0x3), Some(0x1E)),
        (Some(0x7FFE), Some(0x7FFF)),
    ];
    for (users, moderators) in cases {
        let mut permissions = Vec::new();
        permissions.extend(users.map(|mask| row(1, v1::ROLE_USER, mask)));
        permissions.extend(moderators.map(|mask| row(1, v1::ROLE_MODERATOR, mask)));
        let rows = Rows {
            users: vec![user(1, 0), user(2, 1), user(3, 2), user(4, 3)],
            voice_channels: vec![voice(1, "Room"), voice(2, "Other")],
            text_channels: Some(Vec::new()),
            permissions,
        };
        let (structure, _) = map(&rows);
        let room = voice_channel(&structure, "Room");
        let other = voice_channel(&structure, "Other");
        for (id, role, mask) in [
            (1, v1::ROLE_OWNER, None),
            (2, v1::ROLE_ADMIN, None),
            (3, v1::ROLE_MODERATOR, moderators),
            (4, v1::ROLE_USER, users),
        ] {
            let mask = mask.map(|mask| u32::try_from(mask).expect("a mask"));
            let expected = v1::has_permission(role, permission::JOIN_CHANNEL, mask);
            let held_here = held(&structure, structure.users[&id], Some(room));
            assert_eq!(
                held_here.contains(Permissions::CONNECT),
                expected,
                "role {role} with {users:?} and {moderators:?}"
            );
            // Nothing else changes there, and nothing at all elsewhere:
            // the channel stays visible, and who may not connect loses
            // what needs a connection and nothing more.
            let held_elsewhere = held(&structure, structure.users[&id], Some(other));
            if expected {
                assert_eq!(held_here, held_elsewhere);
            } else {
                assert_eq!(held_here, held_elsewhere - Permissions::VOICE_VIDEO);
            }
            assert!(held_here.contains(Permissions::VIEW_CHANNEL));
        }
        for channel in &structure.channels {
            assert!(channel.overwrites.is_sorted_by_key(Overwrite::target));
            assert!(
                channel
                    .overwrites
                    .iter()
                    .all(|overwrite| !overwrite.is_empty())
            );
        }
    }
}

#[test]
fn rows_that_2_0_cannot_express_are_reported() {
    let row = |channel_id: i64, role: i64, permission: i64| v1::ChannelPermission {
        channel_id,
        role,
        permission,
    };
    let rows = Rows {
        users: vec![user(2, 1)],
        voice_channels: vec![voice(1, "Room"), voice(2, "Staff")],
        text_channels: Some(Vec::new()),
        permissions: vec![
            // The Owner was never checked.
            row(1, v1::ROLE_OWNER, 0),
            // Admins kept out: not possible in 2.0.
            row(1, v1::ROLE_ADMIN, 0),
            // Admins let in, with other bits than their default.
            row(2, v1::ROLE_ADMIN, 0x1),
            // The default of a User, exactly.
            row(2, v1::ROLE_USER, 0x3),
            // A role 1.x had no name for, and a channel that is not there.
            row(2, 6, 0x1),
            row(9, v1::ROLE_USER, 0),
        ],
    };
    let (structure, report) = map(&rows);
    const KIND: ItemKind = ItemKind::ChannelPermission;
    assert!(report.skipped(KIND, 1, Reason::PermissionForOwner));
    assert!(report.skipped(KIND, 1, Reason::AdminCannotBeDenied));
    assert!(report.repaired(KIND, 2, Reason::OtherBitsIgnored));
    assert!(report.skipped(KIND, 2, Reason::PermissionForUnknownRole { role: 6 }));
    assert!(report.skipped(KIND, 9, Reason::UnknownChannel));
    let tally = report.tally(KIND);
    assert_eq!((tally.read, tally.imported, tally.repaired), (6, 2, 1));
    assert_eq!(tally.skipped_total(), 4);
    // No overwrite came of any of them, and the Admin connects.
    assert!(
        structure
            .channels
            .iter()
            .all(|channel| channel.overwrites.is_empty())
    );
    let room = voice_channel(&structure, "Room");
    assert!(held(&structure, structure.users[&2], Some(room)).contains(Permissions::CONNECT));
    assert!(
        report
            .channels
            .iter()
            .all(|channel| channel.overwrites.is_empty())
    );
}

// ----------------------------------------------------------------------
// Settings
// ----------------------------------------------------------------------

#[test]
fn the_configuration_becomes_runtime_settings() {
    // The defaults of 1.x.
    let (structure, report) = map(&Rows::default());
    let settings = &structure.settings;
    assert_eq!(settings.name, "Parties Server");
    assert_eq!(settings.join_policy, JoinPolicy::Open);
    assert_eq!(settings.join_password, None);
    assert_eq!(settings.max_sessions, 64);
    assert_eq!(settings.query_visibility, QueryVisibility::Full);
    assert_eq!(settings.max_message_chars, 0, "4000, the default of both");
    assert_eq!(settings.file_retention_days, 30);
    assert_eq!(settings.file_storage_quota, 0);
    assert_eq!(settings.message_retention_days, 0);
    assert_eq!(settings.revision, 1);
    assert_eq!(
        structure.roles[0].role.limits,
        RoleLimits::EVERYONE_DEFAULT,
        "50 MiB in 1.x and in 2.0"
    );
    assert_eq!(report.settings.len(), 10);

    let config = v1::Config {
        server_name: format!("  The\u{202E} Den {}", "!".repeat(80)),
        server_password: "open sesame".to_owned(),
        max_clients: -1,
        root_fingerprints: Vec::new(),
        max_users_per_channel: 0,
        chat: v1::ChatConfig {
            max_message_length: 20_000,
            max_file_size: 10 * 1024 * 1024 + 1,
            max_total_file_storage: 3 * 1024 * 1024 * 1024,
            file_retention: "ring".to_owned(),
            file_retention_days: 7,
            message_retention_days: 99_999,
        },
    };
    let mut report = Report::default();
    let structure = super::structure(
        &Rows {
            voice_channels: vec![voice(1, "Room")],
            ..Rows::default()
        },
        &config,
        None,
        NOW,
        &mut report,
    )
    .expect("no owner to choose");
    let settings = &structure.settings;
    assert_eq!(settings.name.chars().count(), 64);
    assert!(settings.name.starts_with("The Den !"));
    assert_eq!(settings.join_policy, JoinPolicy::Password);
    assert_eq!(settings.max_sessions, 0, "the ceiling of the host");
    assert_eq!(settings.max_message_chars, 8000);
    assert_eq!(settings.file_retention_days, 0, "only under \"time\"");
    assert_eq!(settings.file_storage_quota, 3072);
    assert_eq!(settings.message_retention_days, MAX_RETENTION_DAYS);
    assert_eq!(
        structure.roles[0].role.limits.get(LimitKind::MaxUploadSize),
        11,
        "rounded up to whole MiB"
    );
    let room = structure
        .channels
        .iter()
        .find(|channel| channel.name == "Room")
        .expect("the channel");
    assert_eq!(room.user_limit, 0, "no default limit, no limit");
    // The password is in no line of the report.
    let text = report.to_string();
    assert!(!text.contains("sesame"));
    assert!(text.contains("[server] password -> join_policy: password"));
}

// ----------------------------------------------------------------------
// Times and identifiers
// ----------------------------------------------------------------------

#[test]
fn a_time_is_read_as_sqlite_writes_it() {
    let cases = [
        ("1970-01-01 00:00:00", Some(0)),
        ("2026-01-01 00:00:00", Some(EPOCH_UNIX_MS)),
        ("2026-03-19 12:34:56", Some(1_773_923_696_000)),
        ("2024-02-29 23:59:59", Some(1_709_251_199_000)),
        ("2026-03-19T12:34:56", Some(1_773_923_696_000)),
        ("2026-03-19 12:34:56.789", Some(1_773_923_696_000)),
        ("2026-03-19 12:34:56Z", Some(1_773_923_696_000)),
        (" 2026-03-19 12:34:56 ", Some(1_773_923_696_000)),
        ("2026-02-29 00:00:00", None),
        ("2026-13-01 00:00:00", None),
        ("2026-00-10 00:00:00", None),
        ("2026-03-19 24:00:00", None),
        ("2026-03-19 12:60:00", None),
        ("2026-03-19", None),
        ("2026/03/19 12:34:56", None),
        ("2026-03-19 12:34:56 and more", None),
        ("1773923696", None),
        ("", None),
        ("yesterday at noon!!", None),
        ("２０２６-03-19 12:34:56", None),
    ];
    for (text, expected) in cases {
        assert_eq!(parse_datetime(text), expected, "{text:?}");
    }
}

#[test]
fn members_and_channels_carry_their_1x_times() {
    let at = |id: i64, created: Option<&str>, login: Option<&str>| v1::User {
        created_at: created.map(str::to_owned),
        last_login: login.map(str::to_owned),
        ..user(id, 3)
    };
    let rows = Rows {
        users: vec![
            at(1, Some("2026-03-01 10:00:00"), Some("2026-04-01 10:00:00")),
            at(2, Some("2026-02-01 10:00:00"), None),
            at(3, None, Some("soon")),
            // After the import: a clock that was wrong.
            at(4, Some("2030-01-01 00:00:00"), Some("2030-01-02 00:00:00")),
            at(5, Some("2025-06-01 00:00:00"), None),
        ],
        voice_channels: vec![v1::Channel {
            created_at: None,
            ..voice(1, "Room")
        }],
        text_channels: Some(vec![text_channel(1, "general")]),
        permissions: Vec::new(),
    };
    let (structure, report) = map(&rows);
    let member = |id: i64| {
        structure
            .members
            .iter()
            .find(|member| member.id == structure.users[&id])
            .expect("the member")
    };
    assert_eq!(member(1).joined_at, Timestamp(1_772_359_200_000));
    assert_eq!(member(1).last_seen_at, Some(Timestamp(1_775_037_600_000)));
    assert_eq!(member(1).keys[0].added_at, member(1).joined_at);
    assert_eq!(member(1).keys[0].last_used_at, member(1).last_seen_at);
    assert_eq!(member(2).last_seen_at, None);
    assert_eq!((member(3).joined_at, member(3).last_seen_at), (NOW, None));
    assert_eq!(
        (member(4).joined_at, member(4).last_seen_at),
        (NOW, Some(NOW))
    );
    assert!(report.notes_about(ItemKind::User, 1).next().is_none());
    assert!(report.repaired(ItemKind::User, 3, Reason::CreatedAtUnreadable));
    assert!(report.repaired(ItemKind::User, 3, Reason::LastLoginUnreadable));
    assert!(report.repaired(ItemKind::User, 4, Reason::TimeAfterImport));
    assert_eq!(report.notes_about(ItemKind::User, 4).count(), 1);
    assert!(report.repaired(ItemKind::VoiceChannel, 1, Reason::CreatedAtUnreadable));

    // An identifier says when its row was made, where 2.0 identifiers can:
    // from 2026 on. They are assigned in the order of those times.
    let unix_ms = |raw: u64| TimeSortableId::from_raw(raw).expect("not zero").unix_ms();
    assert_eq!(unix_ms(member(1).id.0), 1_772_359_200_000);
    assert_eq!(unix_ms(member(2).id.0), 1_769_940_000_000);
    assert_eq!(unix_ms(member(5).id.0), EPOCH_UNIX_MS, "before 2026");
    assert!(member(5).id < member(2).id && member(2).id < member(1).id);
    assert_eq!(member(5).joined_at, Timestamp(1_748_736_000_000));
    // What the import creates is made at the import.
    for role in &structure.roles {
        assert_eq!(unix_ms(role.role.id.0), NOW.0);
        assert_eq!(role.created_at, NOW);
    }
    // No identifier twice, whatever the kind, and all of them recorded.
    let mut all: Vec<u64> = structure
        .members
        .iter()
        .map(|member| member.id.0)
        .chain(structure.channels.iter().map(|channel| channel.id.0))
        .chain(structure.roles.iter().map(|role| role.role.id.0))
        .collect();
    let count = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), count);
    assert_eq!(structure.taken, all.into_iter().collect());
}

// ----------------------------------------------------------------------
// Messages
// ----------------------------------------------------------------------

/// The 1.x time of the first message of the tests, in seconds.
const T: i64 = 1_779_000_000;

fn context() -> ChatContext {
    ChatContext {
        text_channels: HashMap::from([(1, ChannelId(1000)), (2, ChannelId(2000))]),
        users: HashMap::from([(4, UserId(4000)), (5, UserId(5000))]),
        pin_floor: HashMap::new(),
        taken: HashSet::new(),
        now: NOW,
    }
}

fn message(id: i64, text: &str) -> v1::Message {
    v1::Message {
        id,
        channel_id: Some(1),
        sender_id: Some(4),
        text: text.to_owned(),
        pinned: false,
        created_at: Some(T + id),
        deleted: false,
        not_utf8: false,
    }
}

fn attachment(id: i64, message_id: i64) -> v1::Attachment {
    v1::Attachment {
        id,
        message_id: Some(message_id),
        file_name: format!("file{id}.png"),
        file_size: Some(100),
        mime_type: "image/png".to_owned(),
        disk_path: format!("2026-05/{message_id}_{id}.png"),
        uploaded: true,
        not_utf8: false,
    }
}

/// Maps one message whose files are all there, 100 bytes each.
fn mapped(
    message: &v1::Message,
    attachments: &[v1::Attachment],
    context: &ChatContext,
    clock: &mut MessageClock,
    report: &mut Report,
) -> Option<PlannedMessage> {
    let draft = draft_message(message, attachments, context, report)?;
    let found = draft.attachments.iter().map(|_| Ok(100)).collect();
    finish_message(draft, found, context, clock, report)
}

#[test]
fn a_message_keeps_its_author_its_text_its_pin_and_its_time() {
    let context = context();
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    let mut pinned = message(7, "  kept\nas written  ");
    pinned.pinned = true;
    let planned = mapped(&pinned, &[], &context, &mut clock, &mut report).expect("it is imported");
    assert_eq!(planned.channel, ChannelId(1000));
    assert_eq!(planned.author, Some(UserId(4000)));
    assert_eq!(
        planned.text, "  kept\nas written  ",
        "not trimmed, not normalised"
    );
    assert!(planned.pinned);
    let at = u64::try_from(T + 7).expect("positive") * 1000;
    assert_eq!(planned.at, Timestamp(at));
    let id = TimeSortableId::from_raw(planned.id.0).expect("not zero");
    assert_eq!(id.unix_ms(), at, "the id carries the time");
    assert!(report.notes.is_empty());
    let tally = report.tally(ItemKind::Message);
    assert_eq!((tally.read, tally.imported, tally.repaired), (1, 1, 0));
}

#[test]
fn a_text_the_rules_reject_is_repaired_or_the_message_is_left_out() {
    let context = context();
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    let long = "\u{e9}".repeat(MAX_STORED_MESSAGE_CHARS + 1);
    let cases: [(i64, &str, Option<&str>, &[Reason]); 6] = [
        (1, "plain", Some("plain"), &[]),
        (2, "nul\0inside\0", Some("nulinside"), &[Reason::NulRemoved]),
        (
            3,
            &long,
            Some(&long[..2 * MAX_STORED_MESSAGE_CHARS]),
            &[Reason::TextShortened],
        ),
        (4, "", None, &[]),
        (5, " \n\t ", None, &[]),
        (6, "\0", None, &[]),
    ];
    for (id, text, expected, repairs) in cases {
        let planned = mapped(&message(id, text), &[], &context, &mut clock, &mut report);
        assert_eq!(
            planned.as_ref().map(|planned| planned.text.as_str()),
            expected
        );
        match expected {
            Some(stored) => {
                assert!(text::message(stored, MAX_MESSAGE_CHARS_CEILING, 0).is_ok());
                let found: Vec<Reason> = report
                    .notes_about(ItemKind::Message, id)
                    .map(|note| note.reason)
                    .collect();
                assert_eq!(found, repairs);
            }
            None => assert!(report.skipped(ItemKind::Message, id, Reason::Empty)),
        }
    }
    let tally = report.tally(ItemKind::Message);
    assert_eq!((tally.read, tally.imported, tally.repaired), (6, 3, 2));
    assert_eq!(tally.skipped[Reason::Empty.label()], 3);
    // The report holds no text of a message.
    let printed = report.to_string();
    assert!(!printed.contains("plain") && !printed.contains("nulinside"));
}

#[test]
fn a_message_without_its_channel_or_its_author_and_a_deleted_one() {
    let context = context();
    let mut clock = MessageClock::default();
    let mut report = Report::default();

    let mut deleted = message(1, "");
    deleted.deleted = true;
    let files = [attachment(10, 1), attachment(11, 1)];
    assert_eq!(
        mapped(&deleted, &files, &context, &mut clock, &mut report),
        None
    );
    assert!(report.notes.is_empty(), "counted, not listed");
    assert_eq!(
        report.tally(ItemKind::Message).skipped[Reason::Deleted.label()],
        1
    );
    assert_eq!(
        report.tally(ItemKind::Attachment).skipped[Reason::MessageDeleted.label()],
        2
    );

    let mut elsewhere = message(2, "lost");
    elsewhere.channel_id = Some(77);
    let files = [attachment(12, 2)];
    assert_eq!(
        mapped(&elsewhere, &files, &context, &mut clock, &mut report),
        None
    );
    assert!(report.skipped(ItemKind::Message, 2, Reason::UnknownChannel));
    assert!(report.skipped(ItemKind::Attachment, 12, Reason::MessageNotImported));
    let mut nowhere = message(3, "lost");
    nowhere.channel_id = None;
    assert_eq!(
        mapped(&nowhere, &[], &context, &mut clock, &mut report),
        None
    );

    for (id, sender) in [(4, Some(99)), (5, None)] {
        let mut orphan = message(id, "still here");
        orphan.sender_id = sender;
        let planned = mapped(&orphan, &[], &context, &mut clock, &mut report).expect("imported");
        assert_eq!(planned.author, None);
        assert!(report.repaired(ItemKind::Message, id, Reason::AuthorUnknown));
    }
    let tally = report.tally(ItemKind::Message);
    assert_eq!((tally.read, tally.imported, tally.repaired), (5, 2, 2));
}

#[test]
fn message_times_never_go_back_and_stay_between_2026_and_the_import() {
    let context = context();
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    let now_seconds = i64::try_from(NOW.0 / 1000).expect("fits");
    let cases: [(i64, Option<i64>, u64, Option<Reason>); 9] = [
        // Before 2026, in several ways.
        (
            1,
            Some(1_700_000_000),
            EPOCH_UNIX_MS,
            Some(Reason::TimeBeforeEpoch),
        ),
        (2, Some(-5), EPOCH_UNIX_MS, Some(Reason::TimeBeforeEpoch)),
        (3, None, EPOCH_UNIX_MS, Some(Reason::TimeBeforeEpoch)),
        (4, Some(T), 1_779_000_000_000, None),
        (5, Some(T), 1_779_000_000_000, None),
        (6, Some(T + 60), 1_779_000_060_000, None),
        // The clock was set back by half a minute.
        (
            7,
            Some(T + 30),
            1_779_000_060_000,
            Some(Reason::TimeOutOfOrder),
        ),
        // The clock was wrong by years.
        (
            8,
            Some(now_seconds + 1),
            NOW.0,
            Some(Reason::TimeAfterImport),
        ),
        (9, Some(i64::MAX), NOW.0, Some(Reason::TimeAfterImport)),
    ];
    let mut last = 0;
    for (id, created_at, expected, repair) in cases {
        let mut row = message(id, "tick");
        row.created_at = created_at;
        let planned = mapped(&row, &[], &context, &mut clock, &mut report).expect("imported");
        assert_eq!(planned.at, Timestamp(expected), "message {id}");
        let found: Vec<Reason> = report
            .notes_about(ItemKind::Message, id)
            .map(|note| note.reason)
            .collect();
        assert_eq!(
            found,
            repair.into_iter().collect::<Vec<_>>(),
            "message {id}"
        );
        // The order of the 1.x ids is the order of the 2.0 ids.
        assert!(planned.id.0 > last, "message {id}");
        last = planned.id.0;
        let carried = TimeSortableId::from_raw(planned.id.0).expect("not zero");
        assert_eq!(carried.unix_ms(), expected);
    }
}

#[test]
fn a_message_never_gets_an_identifier_something_else_has() {
    let mut context = context();
    // Everything the first three identifiers of that instant would be.
    let at = Timestamp(u64::try_from(T + 1).expect("positive") * 1000);
    let mut probe = IdGenerator::new();
    let taken: Vec<u64> = (0..3).map(|_| probe.next(at)).collect();
    context.taken = HashSet::from([taken[0], taken[2]]);
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    let files = [attachment(1, 1), attachment(2, 1)];
    let planned = mapped(
        &message(1, "one"),
        &files,
        &context,
        &mut clock,
        &mut report,
    )
    .expect("imported");
    let mut ids = vec![planned.id.0];
    ids.extend(planned.attachments.iter().map(|attachment| attachment.id.0));
    assert_eq!(ids[0], taken[1]);
    assert!(ids.iter().all(|id| !context.taken.contains(id)));
    assert!(ids.is_sorted(), "the attachments follow their message");
    assert_eq!(ids.len(), 3);
    assert!(ids[1] != ids[2]);
}

#[test]
fn the_newest_pins_of_a_channel_stay() {
    let mut context = context();
    context.pin_floor = HashMap::from([(1, 40)]);
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    for (id, channel, pinned, stays) in [
        (39, 1, true, false),
        (40, 1, true, true),
        (41, 1, true, true),
        (38, 1, false, false),
        // Another channel has no floor.
        (5, 2, true, true),
    ] {
        let mut row = message(id, "pin");
        row.channel_id = Some(channel);
        row.pinned = pinned;
        // The clock is not what this test is about.
        row.created_at = Some(T);
        let planned = mapped(&row, &[], &context, &mut clock, &mut report).expect("imported");
        assert_eq!(planned.pinned, stays, "message {id}");
        assert_eq!(
            report.repaired(ItemKind::Message, id, Reason::PinDropped),
            pinned && !stays
        );
    }
}

// ----------------------------------------------------------------------
// Attachments
// ----------------------------------------------------------------------

#[test]
fn a_path_of_the_database_stays_inside_the_upload_directory() {
    let inside = [
        ("2026-05/12_0.png", "2026-05/12_0.png"),
        ("2026-05\\12_0.png", "2026-05/12_0.png"),
        ("a//b/./c", "a/b/c"),
        ("file", "file"),
        ("dir/", "dir"),
        ("...", "..."),
        ("a/..b/c", "a/..b/c"),
    ];
    for (path, expected) in inside {
        let expected: PathBuf = expected.split('/').collect();
        assert_eq!(path_inside(path), Some(expected), "{path:?}");
    }
    let outside = [
        "",
        ".",
        "./",
        "/",
        "/etc/passwd",
        "\\Windows\\win.ini",
        "\\\\server\\share\\file",
        "..",
        "../outside.txt",
        "2026-05/../../outside.txt",
        "a/..",
        "a\\..\\..\\b",
        "C:\\Windows\\win.ini",
        "C:relative",
        "c:/x",
        "file.txt:stream",
        "a/b\0c",
        "a/\n",
    ];
    for path in outside {
        assert_eq!(path_inside(path), None, "{path:?}");
    }
}

#[test]
fn attachments_are_imported_when_their_file_is_there() {
    let context = context();
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    let mut not_uploaded = attachment(2, 1);
    not_uploaded.uploaded = false;
    let mut escaping = attachment(3, 1);
    escaping.disk_path = "../../secret".to_owned();
    let mut odd = attachment(5, 1);
    odd.file_name = "..\\up/\u{202E}gnp.exe".to_owned();
    odd.mime_type = "image/png; charset=x".to_owned();
    odd.file_size = None;
    let mut unnamed = attachment(6, 1);
    unnamed.file_name = String::new();
    unnamed.mime_type = String::new();
    unnamed.file_size = Some(-1);
    let files = [
        attachment(1, 1),
        not_uploaded,
        escaping,
        attachment(4, 1),
        odd,
        unnamed,
    ];
    let draft = draft_message(&message(1, ""), &files, &context, &mut report).expect("a draft");
    let drafted: Vec<i64> = draft.attachments.iter().map(|file| file.v1_id).collect();
    assert_eq!(
        drafted,
        [1, 4, 5, 6],
        "the others are settled without the disk"
    );
    assert!(report.skipped(ItemKind::Attachment, 2, Reason::NotUploaded));
    assert!(report.skipped(ItemKind::Attachment, 3, Reason::PathOutside));

    let found = vec![
        Ok(100),
        Err(Reason::FileMissing),
        Ok(64),
        Err(Reason::NotAFile),
    ];
    let planned =
        finish_message(draft, found, &context, &mut clock, &mut report).expect("imported");
    assert_eq!(planned.text, "", "a message of attachments alone");
    let kept: Vec<(i64, &str, &str, u64)> = planned
        .attachments
        .iter()
        .map(|file| {
            (
                file.v1_id,
                file.name.as_str(),
                file.media_type.as_str(),
                file.size,
            )
        })
        .collect();
    assert_eq!(
        kept,
        [
            (1, "file1.png", "image/png", 100),
            (5, "..upgnp.exe", UNKNOWN_MEDIA_TYPE, 64),
        ]
    );
    assert_eq!(
        planned.attachments[0].path,
        path_inside("2026-05/1_1.png").expect("inside")
    );
    assert!(report.skipped(ItemKind::Attachment, 4, Reason::FileMissing));
    assert!(report.skipped(ItemKind::Attachment, 6, Reason::NotAFile));
    assert!(report.notes_about(ItemKind::Attachment, 1).next().is_none());
    assert!(report.repaired(ItemKind::Attachment, 5, Reason::MediaTypeReplaced));
    assert!(report.repaired(ItemKind::Attachment, 5, Reason::SizeDiffers));
    let tally = report.tally(ItemKind::Attachment);
    assert_eq!((tally.read, tally.imported, tally.repaired), (6, 2, 1));
    assert_eq!(tally.skipped_total(), 4);
    // No file name and no path in the report.
    let printed = report.to_string();
    assert!(
        !printed.contains("gnp") && !printed.contains("secret") && !printed.contains("2026-05")
    );

    // The files were all that was left of this one.
    let mut report = Report::default();
    let lone = [attachment(9, 2)];
    let draft = draft_message(&message(2, " "), &lone, &context, &mut report).expect("a draft");
    let planned = finish_message(
        draft,
        vec![Err(Reason::FileMissing)],
        &context,
        &mut clock,
        &mut report,
    );
    assert_eq!(planned, None);
    assert!(report.skipped(ItemKind::Message, 2, Reason::Empty));
}

#[test]
fn a_message_keeps_its_first_ten_attachments() {
    let context = context();
    let mut clock = MessageClock::default();
    let mut report = Report::default();
    let files: Vec<v1::Attachment> = (1..=13).map(|id| attachment(id, 1)).collect();
    let draft = draft_message(&message(1, "many"), &files, &context, &mut report).expect("a draft");
    // The second is missing: it does not use up a place.
    let found = (1..=13)
        .map(|id| {
            if id == 2 {
                Err(Reason::FileMissing)
            } else {
                Ok(100)
            }
        })
        .collect();
    let planned =
        finish_message(draft, found, &context, &mut clock, &mut report).expect("imported");
    let kept: Vec<i64> = planned.attachments.iter().map(|file| file.v1_id).collect();
    assert_eq!(kept, [1, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(kept.len(), MAX_ATTACHMENTS_PER_MESSAGE);
    for id in [12, 13] {
        assert!(report.skipped(ItemKind::Attachment, id, Reason::TooManyAttachments));
    }
    assert!(planned.attachments.is_sorted_by_key(|file| file.id));
}

#[test]
fn a_note_says_what_happened_in_both_directions() {
    let mut report = Report::default();
    report.count_imported(ItemKind::User, 1, &[Reason::NameCleaned]);
    report.count_skipped(ItemKind::User, 2, Reason::NoPublicKey);
    assert_eq!(report.notes[0].action, Action::Repaired);
    assert_eq!(report.notes[1].action, Action::Skipped);
    assert!(!report.skipped(ItemKind::User, 1, Reason::NameCleaned));
    assert!(!report.repaired(ItemKind::User, 2, Reason::NoPublicKey));
}
