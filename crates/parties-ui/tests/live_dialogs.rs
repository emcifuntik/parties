//! The dialogs and lists of a party's settings, end to end: the dialog that
//! picks people or roles, the name in a party, the order of roles and
//! channels, a list behind a field, the recovery phrase. A scripted server,
//! commands through `ShellModel::dispatch`, assertions on
//! `ShellModel::snapshot`.

#![cfg(feature = "live")]

mod live_support;

use std::sync::Arc;

use live_support::{
    GENERAL, LOBBY, Live, ME, Peer, Setup, TestServer, channel, member, phrase_of, snapshot,
};
use parties_perm::Permissions;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, ChannelKind, event};
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::live::{ChooseFiles, Clipboard, LiveOptions};
use parties_ui::model::{
    AdminChannel, ChannelId, JoinPolicy, KeyDialog, ListField, PartyId, PartySettingsPage,
    PickPurpose, Prompt, RoleId, RoomId, SettingsPage, UserId, View,
};

const JONAS: u64 = 8;
const MODERATOR: u64 = 101;
const REGULAR: u64 = 102;

fn role(id: u64, name: &str, position: u32) -> v2::Role {
    v2::Role {
        id,
        revision: 1,
        name: name.to_owned(),
        position,
        ..v2::Role::default()
    }
}

/// A party the user owns, with two roles besides `everyone`.
fn owned_party() -> v2::Ready {
    let mut ready = snapshot("Night Shift");
    ready.owner_id = ME;
    ready.server_permissions = Permissions::ALL.bits();
    ready.roles.push(role(MODERATOR, "Moderator", 2));
    ready.roles.push(role(REGULAR, "Regular", 1));
    ready
}

async fn joined(ready: v2::Ready) -> (TestServer, Live, Peer) {
    let mut server = TestServer::start(1, ready);
    let live = Live::start().await;
    live.join(&server).await;
    let peer = server.peer().await;
    (server, live, peer)
}

fn party_of(live: &Live) -> PartyId {
    match live.state().switcher.view {
        View::Party(party) => party,
        other => panic!("the window is on {other:?}, not on a party"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_window_knows_what_its_shell_can_do() {
    let can = |live: &Live| {
        let model = &live.model;
        [model.copies_texts(), model.picks_files(), model.notifies()]
    };
    assert_eq!(can(&Live::start().await), [false; 3]);
    for only in 0..3 {
        let live = Live::with(Setup {
            options: LiveOptions {
                clipboard: (only == 0).then(|| -> Clipboard { Arc::new(|_text: &str| {}) }),
                files: (only == 1)
                    .then(|| -> ChooseFiles { Arc::new(|_request, _chosen| Vec::new()) }),
                notifies: only == 2,
                ..LiveOptions::default()
            },
            ..Setup::default()
        })
        .await;
        assert_eq!(can(&live), [0, 1, 2].map(|ability| ability == only));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_is_picked_for_a_role_and_their_roles_are_ticked() {
    let (_server, live, mut peer) = joined(owned_party()).await;
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    live.dispatch(Command::Admin(AdminCommand::SelectRole(RoleId(MODERATOR))));

    // "Add member": the dialog lists who does not hold the role.
    live.dispatch(Command::Admin(AdminCommand::AddRoleHolder));
    let state = live.state();
    let Some(Prompt::Pick(picker)) = &state.prompt else {
        panic!("the dialog that picks is open");
    };
    assert_eq!(
        picker.purpose,
        PickPurpose::RoleHolder {
            role: RoleId(MODERATOR),
            role_name: "Moderator".to_owned()
        }
    );
    let names: Vec<_> = picker.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["Jonas", "Mila"]);

    // The search field of the dialog is the toolkit's; a press on a row is
    // the pick.
    live.model.prompt_name_signal().set("jon".to_owned());
    let Some(Prompt::Pick(picker)) = live.state().prompt else {
        panic!("the dialog stays open");
    };
    assert_eq!(picker.visible().len(), 1);
    live.dispatch(Command::Pick(JONAS));
    assert_eq!(live.state().prompt, None);
    let (id, assign) = peer
        .expect(|body| match body {
            Body::AssignRole(assign) => Some(assign),
            _ => None,
        })
        .await;
    assert_eq!((assign.user_id, assign.role_id), (JONAS, MODERATOR));
    let mut jonas = member(JONAS, "Jonas");
    jonas.role_ids = vec![MODERATOR];
    peer.event(event::Body::MemberUpdated(v2::MemberUpdated {
        member: Some(jonas.clone()),
    }))
    .await;
    peer.ok(id, None).await;
    let state = live
        .until("Jonas among the holders", |state| {
            state
                .party_admin
                .roles
                .get(RoleId(MODERATOR))
                .is_some_and(|role| role.holders.iter().any(|holder| holder.name == "Jonas"))
        })
        .await;
    assert!(state.toasts.is_empty());

    // "Change roles" of Jonas: Moderator is ticked. Regular gets a tick
    // and Moderator loses its own; saving sends one request for each.
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Members));
    live.dispatch(Command::Admin(AdminCommand::ChangeMemberRoles(UserId(
        JONAS,
    ))));
    let Some(Prompt::Pick(picker)) = live.state().prompt else {
        panic!("the dialog of the roles is open");
    };
    let ticked: Vec<_> = picker
        .rows
        .iter()
        .map(|row| (row.name.as_str(), row.checked, row.locked))
        .collect();
    assert_eq!(
        ticked,
        [("Moderator", true, false), ("Regular", false, false)]
    );
    live.dispatch(Command::Pick(MODERATOR));
    live.dispatch(Command::Pick(REGULAR));
    live.dispatch(Command::AcceptPrompt);
    assert_eq!(live.state().prompt, None);
    // The two requests are under way at once: they arrive in either order.
    let mut seen = Vec::new();
    for _ in 0..2 {
        let frame = peer.request().await;
        match frame.body {
            Some(Body::RevokeRole(revoke)) => {
                assert_eq!((revoke.user_id, revoke.role_id), (JONAS, MODERATOR));
                seen.push("revoke");
            }
            Some(Body::AssignRole(assign)) => {
                assert_eq!((assign.user_id, assign.role_id), (JONAS, REGULAR));
                seen.push("assign");
            }
            other => panic!("the client sent another request: {other:?}"),
        }
        peer.ok(frame.request_id, None).await;
    }
    seen.sort_unstable();
    assert_eq!(seen, ["assign", "revoke"]);
    jonas.role_ids = vec![REGULAR];
    peer.event(event::Body::MemberUpdated(v2::MemberUpdated {
        member: Some(jonas),
    }))
    .await;
    let state = live
        .until("the row of Jonas with his new role", |state| {
            state
                .party_admin
                .members
                .rows
                .iter()
                .any(|row| row.name == "Jonas" && row.role == RoleId(REGULAR))
        })
        .await;
    assert!(state.toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_member_whose_permission_is_explained_is_picked() {
    let mut ready = owned_party();
    // Moderators may not speak in the lobby.
    ready.roles[0].permissions =
        (Permissions::VIEW_CHANNEL | Permissions::CONNECT | Permissions::SPEAK).bits();
    ready.channels[0].overwrites = vec![v2::Overwrite {
        target: Some(v2::overwrite::Target::RoleId(MODERATOR)),
        allow: 0,
        deny: Permissions::SPEAK.bits(),
    }];
    ready.members[1].role_ids = vec![MODERATOR];
    let (_server, live, _peer) = joined(ready).await;
    live.dispatch(Command::ShowChannelSettings(AdminChannel::Voice(RoomId(
        LOBBY,
    ))));
    let own = live.state().party_admin.channels.effective;
    assert_eq!(own.member, "Mila");
    assert!(own.allowed);
    assert_eq!(own.reason, "Decided by owning the party");

    live.dispatch(Command::Admin(AdminCommand::PickEffectiveMember));
    assert!(matches!(live.state().prompt, Some(Prompt::Pick(_))));
    live.dispatch(Command::Pick(JONAS));
    let state = live.state();
    assert_eq!(state.prompt, None);
    let check = state.party_admin.channels.effective;
    assert_eq!(check.member, "Jonas");
    assert_eq!(check.permission, "Speak");
    assert!(!check.allowed);
    assert_eq!(
        check.reason,
        "Decided by the Moderator override in this channel"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_in_a_party_is_changed_through_its_dialog() {
    let (_server, live, mut peer) = joined(owned_party()).await;
    let party = party_of(&live);

    // A member's, from the Members page.
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Members));
    live.dispatch(Command::Admin(AdminCommand::ChangeMemberNickname(UserId(
        JONAS,
    ))));
    let Some(Prompt::Nickname(dialog)) = live.state().prompt else {
        panic!("the dialog of the name is open");
    };
    assert_eq!(dialog.title(), "Nickname of Jonas");
    assert_eq!(dialog.name, "Jonas");
    live.model.prompt_name_signal().set("Jo".to_owned());
    live.dispatch(Command::AcceptPrompt);
    let (id, rename) = peer
        .expect(|body| match body {
            Body::SetNickname(rename) => Some(rename),
            _ => None,
        })
        .await;
    assert_eq!((rename.user_id, rename.nickname.as_str()), (JONAS, "Jo"));
    let mut jonas = member(JONAS, "Jonas");
    jonas.nickname = "Jo".to_owned();
    peer.event(event::Body::MemberUpdated(v2::MemberUpdated {
        member: Some(jonas),
    }))
    .await;
    peer.ok(id, None).await;
    live.until("the new name of Jonas", |state| {
        state
            .party_admin
            .members
            .rows
            .iter()
            .any(|row| row.name == "Jo")
    })
    .await;

    // The user's own, from the Profile page of Settings.
    live.dispatch(Command::ShowView(View::Settings));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Profile));
    live.dispatch(Command::EditPartyName(party));
    let Some(Prompt::Nickname(dialog)) = live.state().prompt else {
        panic!("the dialog of the name is open");
    };
    assert_eq!(dialog.title(), "Your name in Night Shift");
    assert_eq!(dialog.name, "Mila");
    live.model.prompt_name_signal().set("Night Owl".to_owned());
    live.dispatch(Command::AcceptPrompt);
    let (id, rename) = peer
        .expect(|body| match body {
            Body::SetNickname(rename) => Some(rename),
            _ => None,
        })
        .await;
    assert_eq!(
        (rename.user_id, rename.nickname.as_str()),
        (ME, "Night Owl")
    );
    let mut me = member(ME, "Mila");
    me.nickname = "Night Owl".to_owned();
    peer.event(event::Body::MemberUpdated(v2::MemberUpdated {
        member: Some(me),
    }))
    .await;
    peer.ok(id, None).await;
    let state = live
        .until("the name on the Profile page", |state| {
            state.profile.party_names[0].nickname.as_deref() == Some("Night Owl")
        })
        .await;
    assert!(state.toasts.is_empty());
    live.settled().await;
    let kept = live
        .store(|store| store.parties().expect("the list")[0].nickname.clone())
        .await;
    assert_eq!(kept.as_deref(), Some("Night Owl"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_name_in_a_party_without_a_session_is_kept_on_its_record() {
    let (_server, live, peer) = joined(snapshot("Night Shift")).await;
    let party = party_of(&live);
    // The party is given up: it stays in the list, without a session.
    peer.close(parties_proto::codes::CloseCode::Kicked);
    live.until("the party offline", |state| {
        state.switcher.view == View::Home && !state.home.parties[0].link.is_online()
    })
    .await;

    live.dispatch(Command::EditPartyName(party));
    live.model.prompt_name_signal().set("Old Mila".to_owned());
    live.dispatch(Command::AcceptPrompt);
    let state = live
        .until("the name on the Profile page", |state| {
            state.profile.party_names[0].nickname.as_deref() == Some("Old Mila")
        })
        .await;
    assert!(!state.profile.party_names[0].connected);
    live.settled().await;
    let kept = live
        .store(|store| store.parties().expect("the list")[0].nickname.clone())
        .await;
    assert_eq!(kept.as_deref(), Some("Old Mila"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_role_moves_up_and_the_list_follows_the_party() {
    let (_server, live, mut peer) = joined(owned_party()).await;
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    let order = |live: &Live| -> Vec<String> {
        live.state()
            .party_admin
            .roles
            .list
            .iter()
            .map(|role| role.name.clone())
            .collect()
    };
    assert_eq!(order(&live), ["Owner", "Moderator", "Regular", "@everyone"]);

    live.dispatch(Command::Admin(AdminCommand::SelectRole(RoleId(REGULAR))));
    live.dispatch(Command::Admin(AdminCommand::MoveRole { up: true }));
    let (id, reorder) = peer
        .expect(|body| match body {
            Body::ReorderRoles(reorder) => Some(reorder),
            _ => None,
        })
        .await;
    // Every role but `everyone`, lowest first.
    assert_eq!(reorder.role_ids, [MODERATOR, REGULAR]);
    // Nothing moved in the window before the party said so.
    assert_eq!(order(&live), ["Owner", "Moderator", "Regular", "@everyone"]);
    peer.event(event::Body::RoleUpdated(v2::RoleUpdated {
        roles: vec![role(MODERATOR, "Moderator", 1), role(REGULAR, "Regular", 2)],
    }))
    .await;
    peer.ok(id, None).await;
    live.until("the new order of the roles", |state| {
        state.party_admin.roles.list[1].name == "Regular"
    })
    .await;
    assert_eq!(order(&live), ["Owner", "Regular", "Moderator", "@everyone"]);
    // The role in the editor is still the one that moved; it is first now
    // and does not go further up.
    assert_eq!(live.state().party_admin.roles.draft.id, RoleId(REGULAR));
    live.dispatch(Command::Admin(AdminCommand::MoveRole { up: true }));
    live.settled().await;
    assert!(live.state().toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_channel_moves_down_and_the_list_follows_the_party() {
    let mut ready = owned_party();
    let at = |id, kind, name: &str, position| {
        let mut row = channel(id, kind, name);
        row.position = position;
        row
    };
    ready.channels = vec![
        at(LOBBY, ChannelKind::Voice, "Lobby", 0),
        at(GENERAL, ChannelKind::Text, "general", 1),
        at(60, ChannelKind::Text, "clips", 2),
    ];
    let (_server, live, mut peer) = joined(ready).await;
    let names = |live: &Live| -> Vec<String> {
        live.state()
            .text_channels
            .iter()
            .map(|channel| channel.name.clone())
            .collect()
    };
    assert_eq!(names(&live), ["general", "clips"]);

    live.dispatch(Command::MoveChannel {
        channel: AdminChannel::Text(ChannelId(GENERAL)),
        up: false,
    });
    let (id, reorder) = peer
        .expect(|body| match body {
            Body::ReorderChannels(reorder) => Some(reorder),
            _ => None,
        })
        .await;
    assert_eq!(reorder.parent_id, 0);
    // Every channel of the top level, with the two in each other's place.
    assert_eq!(reorder.channel_ids, [LOBBY, 60, GENERAL]);
    peer.event(event::Body::ChannelUpdated(v2::ChannelUpdated {
        channels: vec![
            at(60, ChannelKind::Text, "clips", 1),
            at(GENERAL, ChannelKind::Text, "general", 2),
        ],
    }))
    .await;
    peer.ok(id, None).await;
    live.until("the new order of the channels", |state| {
        state.text_channels[0].name == "clips"
    })
    .await;
    assert_eq!(names(&live), ["clips", "general"]);
    // The last of its list does not go further down.
    live.dispatch(Command::MoveChannel {
        channel: AdminChannel::Text(ChannelId(GENERAL)),
        up: false,
    });
    live.settled().await;
    assert!(live.state().toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_list_of_the_partys_settings_offers_its_choices_and_sends_the_choice() {
    let (_server, live, mut peer) = joined(owned_party()).await;
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Overview));
    // Overview asks for the statistics by itself.
    let (id, _) = peer
        .expect(|body| match body {
            Body::FetchServerStats(stats) => Some(stats),
            _ => None,
        })
        .await;
    peer.ok(
        id,
        Some(Payload::FetchServerStats(
            v2::FetchServerStatsResult::default(),
        )),
    )
    .await;
    assert_eq!(live.state().party_admin.join_policy, JoinPolicy::Open);

    live.dispatch(Command::OpenList(ListField::JoinPolicy));
    let list = live.state().open_list.expect("the list is open");
    assert_eq!(list.field, ListField::JoinPolicy);
    let shown: Vec<_> = list
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.selected))
        .collect();
    assert_eq!(
        shown,
        [
            ("Anyone", true),
            ("Password required", false),
            ("Join code required", false),
            ("Approval required", false)
        ]
    );
    live.dispatch(Command::ChooseListOption(2));
    assert_eq!(live.state().open_list, None, "a choice closes the list");
    let (id, update) = peer
        .expect(|body| match body {
            Body::UpdateServerSettings(update) => Some(update),
            _ => None,
        })
        .await;
    assert_eq!(update.join_policy, Some(v2::JoinPolicy::JoinCode as i32));
    assert_eq!(update.name, None);
    let settings = v2::ServerSettings {
        revision: 2,
        name: "Night Shift".to_owned(),
        join_policy: v2::JoinPolicy::JoinCode as i32,
        ..v2::ServerSettings::default()
    };
    peer.event(event::Body::ServerUpdated(v2::ServerUpdated {
        settings: Some(settings.clone()),
        owner_id: 0,
    }))
    .await;
    peer.ok(
        id,
        Some(Payload::UpdateServerSettings(
            v2::UpdateServerSettingsResult {
                settings: Some(settings),
                picture_wanted: false,
            },
        )),
    )
    .await;
    let state = live
        .until("the new join policy", |state| {
            state.party_admin.join_policy == JoinPolicy::JoinCode
        })
        .await;
    assert!(state.party.locked);

    // The toolkit closes a list by itself when the user presses outside
    // it.
    live.dispatch(Command::OpenList(ListField::JoinPolicy));
    assert!(live.state().open_list.is_some());
    live.model.list_open_signal().set(false);
    live.dispatch(Command::CloseMenus);
    assert_eq!(live.state().open_list, None);
    // A list without a source does not open.
    live.dispatch(Command::OpenList(ListField::PickerAudioScope));
    assert_eq!(live.state().open_list, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_recovery_phrase_of_this_devices_key_is_shown_and_gone() {
    let live = Live::start().await;
    live.dispatch(Command::ShowView(View::Settings));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    live.dispatch(Command::ShowRecoveryPhrase);
    let state = live
        .until("the recovery phrase", |state| state.key_dialog.is_some())
        .await;
    let Some(KeyDialog::RecoveryPhrase(words)) = state.key_dialog else {
        panic!("the dialog of the phrase is open");
    };
    assert_eq!(words.len(), 12);
    // The words of the identity the client has.
    assert_eq!(words.join(" "), phrase_of(9));
    live.dispatch(Command::KeyDialogAccept);
    assert_eq!(live.state().key_dialog, None);

    // A client on its first run has no key to show a phrase of.
    let fresh = Live::with(live_support::Setup {
        identity: None,
        ..live_support::Setup::default()
    })
    .await;
    fresh.dispatch(Command::ShowRecoveryPhrase);
    let state = fresh
        .until("that there is no phrase", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(state.key_dialog, None);
    assert_eq!(
        state.toasts[0].text,
        "There is no recovery phrase on this device for your key."
    );
}
