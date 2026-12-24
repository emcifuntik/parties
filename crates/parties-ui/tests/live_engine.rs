//! The live core end to end, without a window: a scripted server, an engine
//! with a database and a keystore in memory, commands through
//! `ShellModel::dispatch` and assertions on `ShellModel::snapshot`.

#![cfg(feature = "live")]

mod live_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use live_support::{
    GENERAL, LOBBY, Live, ME, Peer, Setup, TestServer, channel, key, member, phrase_of, snapshot,
    soon,
};
use parties_identity::{JoinLink, PhraseV2};
use parties_perm::Permissions;
use parties_proto::bulk;
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, ChannelKind, StatusCode, event};
use parties_store::settings::Light;
use parties_store::{IdentitySecret, NewParty, Timestamp};
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::live::{ApplyOn, LiveOptions};
use parties_ui::model::{
    AdminChannel, CodeStatus, JoinHolds, JoinServer, NewJoinCode, Onboarding, PartyId, PartyLink,
    PartySettingsPage, Presence, Prompt, RoleId, RoomId, ToastKind, View,
};
use parties_ui::theme::LightId;

/// A server, a client that joined it by link, and the server's side of the
/// session.
async fn joined() -> (TestServer, Live, Peer) {
    joined_with(snapshot("Night Shift")).await
}

async fn joined_with(ready: v2::Ready) -> (TestServer, Live, Peer) {
    let mut server = TestServer::start(1, ready);
    let live = Live::start().await;
    live.join(&server).await;
    let peer = server.peer().await;
    (server, live, peer)
}

fn party_of(view: View) -> PartyId {
    match view {
        View::Party(party) => party,
        other => panic!("the window is on {other:?}, not on a party"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joining_by_link_shows_the_party() {
    let (_server, live, peer) = joined().await;
    let state = live.state();

    // The link vouched for the key: nobody was asked.
    assert_eq!(state.trust, None);
    assert_eq!(state.join, None);
    assert_eq!(peer.authenticate.display_name, "Mila");
    let party = party_of(state.switcher.view);
    assert_eq!(state.switcher.connected, Some(party));
    assert_eq!(state.party.name, "Night Shift");
    assert!(!state.party.owned);
    // The state after `Ready`: the rooms, the channels, the members and
    // the user.
    assert_eq!(state.voice_rooms.len(), 1);
    assert_eq!(state.voice_rooms[0].id, RoomId(LOBBY));
    assert_eq!(state.voice_rooms[0].name, "Lobby");
    assert_eq!(state.text_channels.len(), 1);
    assert_eq!(state.text_channels[0].name, "general");
    assert_eq!(state.selected_channel.0, GENERAL);
    assert_eq!(state.chat.name, "general");
    let listed: Vec<_> = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .map(|member| member.name.as_str())
        .collect();
    assert_eq!(listed, ["Jonas", "Mila"]);
    assert_eq!(state.me.name, "Mila");
    assert_eq!(state.me.user.0, ME);
    assert_eq!(state.me.presence, Presence::Online);
    assert_eq!(state.me.room, None);
    // Home lists the party as connected, and the database has it with its
    // pin.
    assert_eq!(state.home.parties.len(), 1);
    assert_eq!(state.home.parties[0].id, party);
    assert!(state.home.parties[0].link.is_connected());
    let pinned = live
        .store(|store| store.parties().expect("the list")[0].pin.is_some())
        .await;
    assert!(pinned);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_is_no_way_into_a_party_and_a_code_asks_about_no_key() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = Live::start().await;

    // An address, no code: nobody vouches for the key, and the dialog does
    // not go there. It says what is asked for, and nothing is sent.
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.address.to_string());
    live.dispatch(Command::ContinueJoin);
    live.settled().await;
    let state = live.state();
    assert_eq!(state.trust, None, "no key is offered to be trusted");
    let dialog = state.join.expect("the dialog stays");
    assert_eq!(
        dialog.holds,
        JoinHolds::Invalid {
            reason: "This looks like an address. A party is added with a join code, which holds its address: ask a member for one.".to_owned()
        }
    );
    assert_eq!((dialog.server, dialog.error), (JoinServer::Unknown, None));
    assert!(server.no_peer(), "nothing was sent to the address");
    assert!(
        live.store(|store| store.parties().expect("the list").is_empty())
            .await
    );

    // A code names the key: the party is joined without a question, and
    // the key of the code is the pin.
    live.model
        .join_code_dialog_signal()
        .set(server.link(None).to_code().to_string());
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("the party", |state| !state.party.name.is_empty())
        .await;
    assert_eq!((state.trust, state.join), (None, None));
    assert_eq!(state.party.name, "Night Shift");
    assert!(matches!(state.switcher.view, View::Party(_)));
    let peer = server.peer().await;
    assert_eq!(peer.authenticate.display_name, "Mila");
    let pin = live
        .store(|store| store.parties().expect("the list")[0].pin.map(|pin| pin.key))
        .await;
    assert_eq!(pin, Some(server.key));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_of_another_key_is_refused_before_anything_is_sent() {
    // The code names the address of this server and the key of another:
    // whoever made it, the server that answers is not the one it names.
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let forged = JoinLink::new(
        server.party_address().host().clone(),
        server.address.port(),
        Some("7KQ2M-9X01T".parse().expect("a secret")),
        key(2).public_key(),
    )
    .expect("a code");
    let live = Live::start().await;
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(forged.to_code().to_string());
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("why the join failed", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    // The user is told that it is the key, and no dialog offers to trust
    // the other one.
    assert_eq!(state.trust, None);
    let dialog = state.join.expect("the dialog stays");
    assert_eq!(
        dialog.error.as_deref(),
        Some(
            "The server at this address has another key than this join code names. Nothing was sent to it."
        )
    );
    // The server saw no sign-in: the secret of the code never left.
    assert!(server.no_peer(), "the server admitted nobody");
    assert!(
        live.store(|store| store.parties().expect("the list").is_empty())
            .await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_text_that_is_no_code_is_said_in_the_dialog_and_sent_nowhere() {
    let live = Live::start().await;
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set("not a code!".to_owned());
    live.dispatch(Command::ContinueJoin);
    live.settled().await;
    let dialog = live.state().join.expect("the dialog stays");
    assert!(
        matches!(dialog.holds, JoinHolds::Invalid { .. }),
        "what is wrong stands under the field: {:?}",
        dialog.holds
    );
    assert_eq!(dialog.error, None);
    assert_eq!(dialog.server, JoinServer::Unknown);
    assert_eq!(dialog.code, "not a code!");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_that_needs_a_code_asks_for_it_in_the_dialog() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    server.script(|script| script.refusal = Some(parties_transport::Refusal::JoinRequired));
    let live = Live::start().await;
    // A code that only says where the party is.
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.link(None).to_code().to_string());
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("that a code is needed", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    let dialog = state.join.expect("the dialog stays");
    assert_eq!(
        dialog.error.as_deref(),
        Some("This party needs a join code that admits you.")
    );
    assert_eq!(
        dialog.server,
        JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: None,
            needs_code: true,
        }
    );

    // With a code that admits, the party lets the user in.
    server.script(|script| script.refusal = None);
    live.model
        .join_code_dialog_signal()
        .set(server.link(Some("7KQ2M-9X01T")).to_code().to_string());
    live.dispatch(Command::ContinueJoin);
    live.until("the party", |state| !state.party.name.is_empty())
        .await;
    let peer = server.peer().await;
    assert!(peer.authenticate.join_credential.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_that_changes_a_channel_changes_the_list() {
    let (_server, live, mut peer) = joined().await;
    peer.event(event::Body::ChannelUpdated(v2::ChannelUpdated {
        channels: vec![channel(GENERAL, ChannelKind::Text, "lounge")],
    }))
    .await;
    let state = live
        .until("the new name of the channel", |state| {
            state.text_channels[0].name == "lounge"
        })
        .await;
    assert_eq!(state.chat.name, "lounge");

    peer.event(event::Body::ChannelCreated(v2::ChannelCreated {
        channel: Some(channel(60, ChannelKind::Voice, "Quiet")),
    }))
    .await;
    peer.event(event::Body::MemberJoined(v2::MemberJoined {
        member: Some(member(12, "Nadia")),
    }))
    .await;
    let state = live
        .until("the new room and the new member", |state| {
            state.voice_rooms.len() == 2
                && state
                    .members
                    .groups
                    .iter()
                    .flat_map(|group| &group.members)
                    .any(|member| member.name == "Nadia")
        })
        .await;
    assert_eq!(state.voice_rooms[1].name, "Quiet");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_request_becomes_a_toast() {
    // The owner's window offers the dialog; the party decides.
    let (_server, live, mut peer) = joined_with(owned_party()).await;
    live.dispatch(Command::AskCreateChannel { voice: true });
    live.model.prompt_name_signal().set("Late Night".to_owned());
    live.dispatch(Command::AcceptPrompt);
    assert_eq!(live.state().prompt, None, "the dialog closes at once");

    let (id, create) = peer
        .expect(|body| match body {
            Body::CreateChannel(create) => Some(create),
            _ => None,
        })
        .await;
    assert_eq!(create.name, "Late Night");
    assert_eq!(create.kind, ChannelKind::Voice as i32);
    peer.status(
        id,
        v2::Status {
            code: StatusCode::PermissionDenied as i32,
            message: "text of the server".to_owned(),
            missing_permissions: Permissions::MANAGE_CHANNELS.bits(),
            ..v2::Status::default()
        },
    )
    .await;

    let state = live
        .until("the notice of the refusal", |state| {
            !state.toasts.is_empty()
        })
        .await;
    let toast = &state.toasts[0];
    assert_eq!(toast.kind, ToastKind::Failed);
    assert!(
        toast
            .text
            .starts_with("Could not create the room. You need the permission"),
        "{}",
        toast.text
    );
    assert!(!toast.text.contains("text of the server"));
    assert_eq!(state.voice_rooms.len(), 1, "nothing was created");
    // The notice can be sent away.
    live.dispatch(Command::DismissToast(toast.id));
    assert!(live.state().toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_channel_is_created_renamed_and_deleted() {
    // The owner's window offers the dialog; the party decides.
    let (_server, live, mut peer) = joined_with(owned_party()).await;
    live.dispatch(Command::AskCreateChannel { voice: false });
    live.model
        .prompt_name_signal()
        .set("Movie Night".to_owned());
    live.dispatch(Command::AcceptPrompt);
    let (id, create) = peer
        .expect(|body| match body {
            Body::CreateChannel(create) => Some(create),
            _ => None,
        })
        .await;
    assert_eq!(create.name, "movie-night");
    let made = channel(61, ChannelKind::Text, "movie-night");
    peer.event(event::Body::ChannelCreated(v2::ChannelCreated {
        channel: Some(made.clone()),
    }))
    .await;
    peer.ok(
        id,
        Some(Payload::CreateChannel(v2::ChannelResult {
            channel: Some(made),
        })),
    )
    .await;
    live.until("the new channel", |state| state.text_channels.len() == 2)
        .await;

    let target = AdminChannel::Text(parties_ui::model::ChannelId(61));
    live.dispatch(Command::AskRenameChannel(target));
    assert_eq!(
        live.state().prompt.as_ref().and_then(Prompt::name),
        Some("movie-night")
    );
    live.model.prompt_name_signal().set("films".to_owned());
    live.dispatch(Command::AcceptPrompt);
    let (id, update) = peer
        .expect(|body| match body {
            Body::UpdateChannel(update) => Some(update),
            _ => None,
        })
        .await;
    assert_eq!(
        (update.channel_id, update.name.as_deref()),
        (61, Some("films"))
    );
    let renamed = channel(61, ChannelKind::Text, "films");
    peer.event(event::Body::ChannelUpdated(v2::ChannelUpdated {
        channels: vec![renamed.clone()],
    }))
    .await;
    peer.ok(
        id,
        Some(Payload::UpdateChannel(v2::ChannelResult {
            channel: Some(renamed),
        })),
    )
    .await;
    live.until("the new name", |state| {
        state
            .text_channels
            .iter()
            .any(|channel| channel.name == "films")
    })
    .await;

    live.dispatch(Command::AskDeleteChannel(target));
    assert!(matches!(live.state().prompt, Some(Prompt::Confirm(_))));
    live.dispatch(Command::AcceptPrompt);
    let (id, delete) = peer
        .expect(|body| match body {
            Body::DeleteChannel(delete) => Some(delete),
            _ => None,
        })
        .await;
    assert_eq!(delete.channel_id, 61);
    peer.event(event::Body::ChannelDeleted(v2::ChannelDeleted {
        channel_id: 61,
    }))
    .await;
    peer.ok(id, None).await;
    let state = live
        .until("the channel gone", |state| state.text_channels.len() == 1)
        .await;
    assert!(state.toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_connection_shows_the_banner_and_coming_back_removes_it() {
    let (mut server, live, peer) = joined().await;
    // Nobody is admitted while the banner is looked at.
    server.script(|script| script.refusal = Some(parties_transport::Refusal::ServerFull));
    peer.close(CloseCode::ServerShutdown);

    // The state is written part by part: the banner may come before the row.
    let state = live
        .until("the banner and the row of the party", |state| {
            let link = &state.home.parties[0].link;
            state.reconnecting.is_some() && matches!(link, PartyLink::Reconnecting { .. })
        })
        .await;
    let banner = state.reconnecting.expect("the banner");
    assert_eq!(banner.party, "Night Shift");
    assert!(banner.attempt >= 1);
    assert_eq!(banner.rejoin, None);
    // What the party was when it was lost stays on show.
    assert_eq!(state.party.name, "Night Shift");
    assert_eq!(state.text_channels.len(), 1);

    // The server is back, with a channel more.
    server.script(|script| {
        script.refusal = None;
        script
            .ready
            .channels
            .push(channel(62, ChannelKind::Text, "news"));
    });
    let state = live
        .until("the banner gone", |state| {
            state.reconnecting.is_none() && state.text_channels.len() == 2
        })
        .await;
    assert!(state.home.parties[0].link.is_connected());
    assert!(matches!(state.switcher.view, View::Party(_)));
    let _again = server.peer().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn giving_up_a_reconnect_leaves_the_party_offline() {
    let (server, live, peer) = joined().await;
    server.script(|script| script.refusal = Some(parties_transport::Refusal::ServerFull));
    peer.close(CloseCode::ServerShutdown);
    live.until("the banner", |state| state.reconnecting.is_some())
        .await;

    live.dispatch(Command::CancelReconnect);
    let state = live
        .until("the party offline", |state| {
            state.reconnecting.is_none()
                && matches!(state.home.parties[0].link, PartyLink::Offline { .. })
        })
        .await;
    assert_eq!(state.switcher.view, View::Home);
    assert_eq!(state.switcher.connected, None);
    assert!(state.toasts.is_empty(), "the user asked for it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn being_removed_is_said_and_the_window_goes_home() {
    let (_server, live, mut peer) = joined().await;
    peer.event(event::Body::Removed(v2::Removed {
        kind: v2::RemovalKind::Kicked as i32,
        reason: "text of the moderator".to_owned(),
        ban_expires_at_ms: 0,
    }))
    .await;
    // As the server does: the removal is delivered before the close.
    peer.close_after_delivery(CloseCode::Kicked).await;

    let state = live
        .until("the notice and Home", |state| {
            !state.toasts.is_empty() && state.switcher.view == View::Home
        })
        .await;
    assert_eq!(
        state.toasts[0].text,
        "You were removed from Night Shift. Reason: text of the moderator"
    );
    assert_eq!(state.toasts[0].kind, ToastKind::Failed);
    assert_eq!(state.reconnecting, None);
    let state = live
        .until("the party offline", |state| {
            matches!(state.home.parties[0].link, PartyLink::Offline { .. })
        })
        .await;
    assert!(!state.switcher.parties[0].reachable);
}

/// A snapshot in which the user owns the party and a role exists besides
/// `everyone`.
fn owned_party() -> v2::Ready {
    let mut ready = snapshot("Night Shift");
    ready.owner_id = ME;
    ready.server_permissions = Permissions::ALL.bits();
    ready.roles.push(v2::Role {
        id: 101,
        revision: 4,
        name: "Moderator".to_owned(),
        position: 1,
        permissions: Permissions::KICK_MEMBERS.bits(),
        ..v2::Role::default()
    });
    ready
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_role_is_edited_and_saved() {
    let (_server, live, mut peer) = joined_with(owned_party()).await;
    assert!(live.state().party.owned);
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    live.dispatch(Command::Admin(AdminCommand::SelectRole(RoleId(101))));
    live.dispatch(Command::Admin(AdminCommand::SetRolePermission(
        Permissions::BAN_MEMBERS,
        true,
    )));
    // The name field is the toolkit's: the user types into it.
    live.model
        .admin_texts()
        .role_name
        .set("Guardian".to_owned());

    let state = live.state();
    assert_eq!(state.party_settings, Some(PartySettingsPage::Roles));
    assert!(state.party_admin.roles.unsaved());
    assert_eq!(
        state.party_admin.roles.change_summary().as_deref(),
        Some("2 changes to Moderator")
    );

    live.dispatch(Command::Admin(AdminCommand::SaveRole));
    let (id, update) = peer
        .expect(|body| match body {
            Body::UpdateRole(update) => Some(update),
            _ => None,
        })
        .await;
    assert_eq!(update.role_id, 101);
    assert_eq!(update.base_revision, 4);
    assert_eq!(update.name.as_deref(), Some("Guardian"));
    assert_eq!(
        update.permissions,
        Some((Permissions::KICK_MEMBERS | Permissions::BAN_MEMBERS).bits())
    );
    assert_eq!(
        (update.color, update.hoisted, update.mentionable),
        (None, None, None)
    );

    let saved = v2::Role {
        id: 101,
        revision: 5,
        name: "Guardian".to_owned(),
        position: 1,
        permissions: (Permissions::KICK_MEMBERS | Permissions::BAN_MEMBERS).bits(),
        ..v2::Role::default()
    };
    peer.event(event::Body::RoleUpdated(v2::RoleUpdated {
        roles: vec![saved.clone()],
    }))
    .await;
    peer.ok(
        id,
        Some(Payload::UpdateRole(v2::RoleResult { role: Some(saved) })),
    )
    .await;

    let state = live
        .until("the role as it was saved", |state| {
            !state.party_admin.roles.unsaved()
                && state
                    .party_admin
                    .roles
                    .list
                    .iter()
                    .any(|role| role.name == "Guardian")
        })
        .await;
    let role = state.party_admin.roles.get(RoleId(101)).expect("the role");
    assert!(role.permissions.contains(Permissions::BAN_MEMBERS));
    assert_eq!(state.party_admin.roles.draft.name, "Guardian");
    assert!(state.toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_join_codes_page_lists_creates_and_revokes() {
    let (server, live, mut peer) = joined_with(owned_party()).await;
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::JoinCodes));

    let big = u64::from(u32::MAX) + 12;
    let listed = v2::JoinCode {
        id: big,
        label: "For Nadia".to_owned(),
        creator_id: ME,
        state: v2::JoinCodeState::Active as i32,
        ..v2::JoinCode::default()
    };
    let answer_list = |codes: Vec<v2::JoinCode>| {
        move |stream: live_support::BulkStream| async move {
            let mut stream = stream;
            let Some(Body::ListJoinCodes(list)) = &stream.request.body else {
                panic!("the stream carries another request: {:?}", stream.request);
            };
            assert!(list.include_inactive);
            let frames = bulk::split(
                stream.request.request_id,
                Payload::ListJoinCodes(v2::JoinCodePage {
                    join_codes: codes,
                    reached_end: true,
                }),
            )
            .expect("the page splits");
            stream.send(&frames).await;
            stream.finish();
        }
    };
    answer_list(vec![listed.clone()])(peer.bulk().await).await;
    let state = live
        .until("the code of the list", |state| {
            state.party_admin.join_codes.codes.len() == 1
        })
        .await;
    let row = &state.party_admin.join_codes.codes[0];
    assert_eq!(row.note, "For Nadia");
    assert_eq!(row.status, CodeStatus::Unused);
    assert!(row.mine);
    let handle = row.id;

    // A new code is shown once: the whole code the party made, which
    // holds its address and its key, and the link that spells the same.
    let whole = server.link(Some("7KQ2M-9X01T"));
    live.dispatch(Command::Admin(AdminCommand::CreateJoinCode));
    live.until("the panel that asks about the code", |state| {
        state
            .party_admin
            .join_codes
            .created
            .as_ref()
            .is_some_and(|code| !code.is_made())
    })
    .await;
    live.dispatch(Command::Admin(AdminCommand::MakeJoinCode));
    let (id, _) = peer
        .expect(|body| match body {
            Body::CreateJoinCode(create) => Some(create),
            _ => None,
        })
        .await;
    let made = v2::JoinCode {
        id: big + 1,
        creator_id: ME,
        state: v2::JoinCodeState::Active as i32,
        ..v2::JoinCode::default()
    };
    peer.ok(
        id,
        Some(Payload::CreateJoinCode(v2::CreateJoinCodeResult {
            join_code: Some(made.clone()),
            code: whole.to_code().to_string(),
        })),
    )
    .await;
    answer_list(vec![made, listed.clone()])(peer.bulk().await).await;
    let state = live
        .until("the new code", |state| {
            state
                .party_admin
                .join_codes
                .created
                .as_ref()
                .is_some_and(NewJoinCode::is_made)
                && state.party_admin.join_codes.codes.len() == 2
        })
        .await;
    let created = state.party_admin.join_codes.created.expect("the panel");
    assert_eq!(created.code, whole.to_code().as_str());
    assert_eq!(created.lines().concat(), created.code);
    assert_eq!(created.validity, "Works once.");
    assert_eq!(
        created.link,
        format!(
            "parties://{}/j/7KQ2M-9X01T#h={}",
            server.address,
            parties_identity::KeyHash::of(&server.key)
        )
    );

    // Revoking names the identifier the handle stands for.
    live.dispatch(Command::Admin(AdminCommand::RevokeJoinCode(handle)));
    let (id, revoke) = peer
        .expect(|body| match body {
            Body::RevokeJoinCode(revoke) => Some(revoke),
            _ => None,
        })
        .await;
    assert_eq!(revoke.join_code_id, big);
    peer.ok(id, None).await;
    let mut revoked = listed;
    revoked.state = v2::JoinCodeState::Revoked as i32;
    answer_list(vec![revoked])(peer.bulk().await).await;
    let state = live
        .until("the code revoked", |state| {
            state
                .party_admin
                .join_codes
                .codes
                .iter()
                .any(|code| code.status == CodeStatus::Revoked)
        })
        .await;
    assert_eq!(state.party_admin.join_codes.codes.len(), 1);
    assert!(state.toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joining_a_room_muting_and_leaving_follow_the_server() {
    let (_server, live, mut peer) = joined().await;
    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let (id, join) = peer
        .expect(|body| match body {
            Body::JoinVoice(join) => Some(join),
            _ => None,
        })
        .await;
    assert_eq!(join.channel_id, LOBBY);
    assert!(!join.self_muted);
    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(v2::VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id: LOBBY,
            ..v2::VoiceState::default()
        }),
    }))
    .await;
    peer.ok(id, None).await;
    let state = live
        .until("the user in the room", |state| state.me.room.is_some())
        .await;
    assert_eq!(
        state.me.room.as_ref().map(|room| room.name.as_str()),
        Some("Lobby")
    );
    assert_eq!(state.center, parties_ui::model::CenterView::Room);
    assert_eq!(state.voice_rooms[0].members.len(), 1);
    assert_eq!(state.voice_rooms[0].members[0].name, "Mila");

    live.dispatch(Command::ToggleMute);
    let (id, flags) = peer
        .expect(|body| match body {
            Body::SetVoiceState(flags) => Some(flags),
            _ => None,
        })
        .await;
    assert_eq!(flags.self_muted, Some(true));
    peer.ok(id, None).await;
    let state = live.until("the user muted", |state| state.me.muted).await;
    assert_eq!(
        state.voice_rooms[0].members[0].activity,
        parties_ui::model::RoomActivity::Muted
    );

    live.dispatch(Command::LeaveRoom);
    let (id, _) = peer
        .expect(|body| match body {
            Body::LeaveVoice(leave) => Some(leave),
            _ => None,
        })
        .await;
    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(v2::VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id: 0,
            ..v2::VoiceState::default()
        }),
    }))
    .await;
    peer.ok(id, None).await;
    let state = live
        .until("the user out of the room", |state| state.me.room.is_none())
        .await;
    assert!(state.me.muted, "the mute is the user's: it stays");
    assert!(state.voice_rooms[0].members.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_presence_and_a_nickname_are_requests() {
    let (_server, live, mut peer) = joined().await;
    live.dispatch(Command::SetPresence(Presence::Idle));
    let (id, presence) = peer
        .expect(|body| match body {
            Body::SetPresence(presence) => Some(presence),
            _ => None,
        })
        .await;
    assert_eq!(presence.presence, v2::Presence::Idle as i32);
    peer.event(event::Body::PresenceUpdated(v2::PresenceUpdated {
        user_id: ME,
        presence: v2::Presence::Idle as i32,
        last_seen_at_ms: 0,
    }))
    .await;
    peer.ok(id, None).await;
    live.until("the user idle", |state| state.me.presence == Presence::Idle)
        .await;

    // The name in this party, edited in place.
    live.dispatch(Command::StartRename);
    assert!(live.model.renaming());
    live.model.rename_signal().set("Night Owl".to_owned());
    live.dispatch(Command::CommitRename);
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
    let mut renamed = member(ME, "Mila");
    renamed.nickname = "Night Owl".to_owned();
    renamed.presence = v2::Presence::Idle as i32;
    peer.event(event::Body::MemberUpdated(v2::MemberUpdated {
        member: Some(renamed),
    }))
    .await;
    peer.ok(id, None).await;
    let state = live
        .until("the new name", |state| state.me.name == "Night Owl")
        .await;
    assert_eq!(state.renaming, None);
    live.settled().await;
    let kept = live
        .store(|store| store.parties().expect("the list")[0].nickname.clone())
        .await;
    assert_eq!(kept.as_deref(), Some("Night Owl"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_is_kicked_after_a_question() {
    let (_server, live, mut peer) = joined_with(owned_party()).await;
    live.dispatch(Command::ToggleProfileCard(parties_ui::model::UserId(8)));
    let card = live.state().profile_card.expect("the card is open");
    assert_eq!(card.name, "Jonas");
    assert!(card.actions.kick, "the owner may kick anybody else");

    live.dispatch(Command::Admin(AdminCommand::KickMember(
        parties_ui::model::UserId(8),
    )));
    let state = live.state();
    assert_eq!(state.profile_card, None);
    let Some(Prompt::Confirm(confirm)) = &state.prompt else {
        panic!("a question was expected");
    };
    assert_eq!(confirm.title, "Kick Jonas?");
    live.dispatch(Command::AcceptPrompt);
    let (id, kick) = peer
        .expect(|body| match body {
            Body::KickMember(kick) => Some(kick),
            _ => None,
        })
        .await;
    assert_eq!(kick.user_id, 8);
    peer.event(event::Body::MemberLeft(v2::MemberLeft { user_id: 8 }))
        .await;
    peer.ok(id, None).await;
    let state = live
        .until("Jonas gone", |state| {
            !state
                .members
                .groups
                .iter()
                .flat_map(|group| &group.members)
                .any(|member| member.name == "Jonas")
        })
        .await;
    assert!(state.toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_a_party_takes_it_out_of_the_list() {
    let (_server, live, mut peer) = joined().await;
    live.dispatch(Command::AskLeaveParty);
    assert!(matches!(live.state().prompt, Some(Prompt::Confirm(_))));
    live.dispatch(Command::AcceptPrompt);
    // The party is told first: the membership ends there, not only here.
    let (id, _) = peer
        .expect(|body| match body {
            Body::LeaveServer(leave) => Some(leave),
            _ => None,
        })
        .await;
    assert!(
        live.store(|store| store.parties().expect("the list").len() == 1)
            .await,
        "nothing is forgotten before the party answers"
    );
    peer.ok(id, None).await;
    let state = live
        .until("Home without the party", |state| {
            state.home.parties.is_empty() && state.switcher.view == View::Home
        })
        .await;
    assert!(state.switcher.parties.is_empty());
    assert_eq!(state.switcher.connected, None);
    assert!(
        live.store(|store| store.parties().expect("the list").is_empty())
            .await
    );
    // The connection is closed.
    let _ = peer.closed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_party_of_the_database_connects_when_it_is_opened() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let address = server.party_address();
    let server_key = server.key;
    let live = Live::with(Setup {
        prepare: Box::new(move |store| {
            let mut party = NewParty::new(address, "Night Shift (old name)");
            party.server_key = Some(server_key);
            store
                .add_party(&party, Timestamp::from_unix_millis(1_760_000_000_000))
                .expect("the party is added");
        }),
        ..Setup::default()
    })
    .await;

    let state = live.state();
    assert_eq!(state.switcher.view, View::Home);
    assert_eq!(state.home.parties.len(), 1);
    assert_eq!(state.home.parties[0].name, "Night Shift (old name)");
    assert_eq!(
        state.home.parties[0].link,
        PartyLink::Offline {
            last_seen: "never".to_owned()
        }
    );
    let party = state.home.parties[0].id;

    live.dispatch(Command::ShowView(View::Party(party)));
    let state = live
        .until("the party", |state| {
            state.switcher.view == View::Party(party)
        })
        .await;
    assert_eq!(state.trust, None, "the pin of the record is trusted");
    let state = if state.party.name.is_empty() {
        live.until("the state of the party", |state| {
            !state.party.name.is_empty()
        })
        .await
    } else {
        state
    };
    // The party's own name replaces the one on record.
    assert_eq!(state.party.name, "Night Shift");
    assert!(state.home.parties[0].link.is_connected());
    let _peer = server.peer().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_window_shows_one_of_two_parties_and_switches() {
    let mut night = TestServer::start(1, snapshot("Night Shift"));
    let mut cinema_ready = snapshot("Cinema Sunday");
    cinema_ready.channels = vec![channel(900, ChannelKind::Text, "films")];
    let mut cinema = TestServer::start(2, cinema_ready);
    let live = Live::start().await;

    let first = party_of(live.join(&night).await.switcher.view);
    let _night_peer = night.peer().await;
    live.dispatch(Command::ShowView(View::Home));
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(cinema.link(None).to_code().to_string());
    live.dispatch(Command::ContinueJoin);
    // The name, the channels and the cards come from separate answers:
    // what is shown is waited for whole, not read at the first of them.
    let state = live
        .until(
            "the second party with its channels, both connected",
            |state| {
                state.party.name == "Cinema Sunday"
                    && state
                        .text_channels
                        .first()
                        .is_some_and(|c| c.name == "films")
                    && state.home.parties.len() == 2
                    && state
                        .home
                        .parties
                        .iter()
                        .all(|card| card.link.is_connected())
            },
        )
        .await;
    let second = party_of(state.switcher.view);
    let _cinema_peer = cinema.peer().await;
    assert_ne!(first, second);

    live.dispatch(Command::ShowView(View::Party(first)));
    let state = live
        .until("the first party in front", |state| {
            state.party.name == "Night Shift"
                && state
                    .text_channels
                    .first()
                    .is_some_and(|c| c.name == "general")
        })
        .await;
    assert_eq!(state.switcher.connected, Some(first));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_run_makes_an_identity_and_a_second_device_restores_it() {
    let first = Live::with(Setup {
        identity: None,
        ..Setup::default()
    })
    .await;
    let state = first.state();
    assert!(matches!(state.onboarding, Some(Onboarding::Create(_))));
    assert_eq!(state.home.identity.fingerprint, "");

    first.model.onboarding_name_signal().set("Mila".to_owned());
    first.dispatch(Command::CreateIdentity);
    let state = first
        .until("the recovery phrase", |state| {
            matches!(state.onboarding, Some(Onboarding::Backup(_)))
        })
        .await;
    let Some(Onboarding::Backup(backup)) = state.onboarding else {
        unreachable!();
    };
    assert_eq!(backup.words.len(), 12);
    assert!(!backup.written);
    let fingerprint = state.home.identity.fingerprint.clone();
    assert_eq!(fingerprint.len(), 23);
    assert_eq!(state.me.name, "Mila");
    assert_eq!(state.profile.display_name, "Mila");

    // The phrase is left behind only once it is written down.
    first.dispatch(Command::FinishBackup);
    assert!(first.state().onboarding.is_some());
    first.dispatch(Command::SetPhraseWritten(true));
    first.dispatch(Command::FinishBackup);
    let state = first.state();
    assert_eq!(state.onboarding, None);
    assert_eq!(state.switcher.view, View::Home);
    let (keys, name) = first
        .store(|store| {
            (
                store.keys().expect("the keys").len(),
                store.account_settings().expect("the settings").display_name,
            )
        })
        .await;
    assert_eq!((keys, name.as_str()), (1, "Mila"));

    // Another device, the same words: the same identity.
    let second = Live::with(Setup {
        identity: None,
        ..Setup::default()
    })
    .await;
    second.dispatch(Command::ShowRestore);
    second
        .model
        .onboarding_phrase_signal()
        .set("amber vessel".to_owned());
    second.dispatch(Command::RestoreIdentity);
    assert!(matches!(
        second.state().onboarding,
        Some(Onboarding::Restore(restore))
            if restore.error.as_deref() == Some("A recovery phrase has 12 words.")
    ));
    second
        .model
        .onboarding_phrase_signal()
        .set(backup.words.join(" "));
    // The key of the words is shown before anything is stored.
    assert_eq!(found_key(&second).await, fingerprint);
    second.dispatch(Command::RestoreIdentity);
    let state = second
        .until("the identity restored", |state| state.onboarding.is_none())
        .await;
    assert_eq!(state.home.identity.fingerprint, fingerprint);
}

/// The fingerprint of the key `phrase` makes, as Settings shows it.
fn short_fingerprint(phrase: &str) -> String {
    let key = IdentitySecret::from_phrase(PhraseV2::parse(phrase).expect("a phrase")).public_key();
    key.fingerprint().as_bytes()[..8]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Presses "Restore" and waits for the fingerprint of the key the phrase
/// makes. Asserts that nothing was stored meanwhile.
async fn found_key(live: &Live) -> String {
    live.dispatch(Command::RestoreIdentity);
    let state = live
        .until("the key of the phrase", |state| {
            matches!(&state.onboarding, Some(Onboarding::Restore(restore)) if restore.found().is_some())
        })
        .await;
    assert!(
        live.store(|store| store.keys().expect("the keys").is_empty())
            .await,
        "nothing is stored before the user said the key is theirs"
    );
    let Some(Onboarding::Restore(restore)) = state.onboarding else {
        unreachable!();
    };
    restore.found().expect("found").to_owned()
}

/// A phrase with two words swapped can still be a phrase, of another key:
/// the step shows that key's fingerprint and stores nothing until the
/// user says it is theirs (C-4).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phrase_with_two_words_swapped_is_not_stored_without_the_question() {
    let live = Live::with(Setup {
        identity: None,
        ..Setup::default()
    })
    .await;
    live.dispatch(Command::ShowRestore);
    let words: Vec<String> = phrase_of(3).split(' ').map(str::to_owned).collect();
    // Two words swapped that the checksum of the phrase does not catch.
    let swapped = (0..words.len())
        .flat_map(|i| (i + 1..words.len()).map(move |j| (i, j)))
        .map(|(i, j)| {
            let mut swapped = words.clone();
            swapped.swap(i, j);
            swapped.join(" ")
        })
        .find(|swapped| *swapped != phrase_of(3) && PhraseV2::parse(swapped).is_ok())
        .expect("a swap the checksum lets through");
    live.model.onboarding_phrase_signal().set(swapped.clone());
    // The fingerprint is the one of the key the swapped words make, as
    // Settings shows one: the user can see that it is not theirs.
    assert_eq!(found_key(&live).await, short_fingerprint(&swapped));

    // The user puts the words right: the question comes again, for the
    // right key, and only then is it stored.
    live.model.onboarding_phrase_signal().set(phrase_of(3));
    let fixed = found_key(&live).await;
    assert_eq!(fixed, short_fingerprint(&phrase_of(3)));
    assert_ne!(fixed, short_fingerprint(&swapped));
    live.dispatch(Command::RestoreIdentity);
    let state = live
        .until("the identity restored", |state| state.onboarding.is_none())
        .await;
    assert_eq!(state.home.identity.fingerprint, fixed);
}

/// The identity is on record and its key is not in the keystore (the data
/// was copied to another computer): the window opens "Enter your recovery
/// phrase", refuses the phrase of another key and says so, and the right
/// phrase brings the key back (C-5).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_missing_from_the_keystore_is_brought_back_by_its_phrase() {
    let live = Live::with(Setup {
        identity: None,
        // The key went into another keystore than the one the client has.
        prepare: Box::new(|store| {
            let secret =
                IdentitySecret::from_phrase(PhraseV2::parse(&phrase_of(9)).expect("a phrase"));
            store
                .add_key(
                    &parties_store::MemoryKeystore::new(),
                    parties_store::NewKey::Device {
                        secret: &secret,
                        label: "This device",
                    },
                    Timestamp::from_unix_millis(1_760_000_000_000),
                )
                .expect("the identity is stored");
        }),
        ..Setup::default()
    })
    .await;
    let state = live.state();
    let Some(Onboarding::Restore(restore)) = &state.onboarding else {
        panic!("the phrase is asked for, not {:?}", state.onboarding);
    };
    assert_eq!(
        restore.missing.as_deref(),
        Some(short_fingerprint(&phrase_of(9)).as_str())
    );

    // The phrase of another key is refused, and the step says so.
    live.model.onboarding_phrase_signal().set(phrase_of(4));
    live.dispatch(Command::RestoreIdentity);
    let state = live
        .until("the refusal", |state| {
            matches!(&state.onboarding, Some(Onboarding::Restore(restore)) if restore.error.is_some())
        })
        .await;
    let Some(Onboarding::Restore(restore)) = state.onboarding else {
        unreachable!();
    };
    assert_eq!(
        restore.error.as_deref(),
        Some(
            "This phrase is of another key, not of your identity. Check the words, or use another identity."
        )
    );

    // The right phrase puts the key back: the client signs in with it.
    live.model.onboarding_phrase_signal().set(phrase_of(9));
    live.dispatch(Command::RestoreIdentity);
    let state = live
        .until("the key back", |state| state.onboarding.is_none())
        .await;
    assert_eq!(
        state.home.identity.fingerprint,
        short_fingerprint(&phrase_of(9))
    );
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    live.join(&server).await;
    let peer = server.peer().await;
    let key =
        IdentitySecret::from_phrase(PhraseV2::parse(&phrase_of(9)).expect("a phrase")).public_key();
    assert_eq!(
        peer.authenticate
            .user_key
            .as_ref()
            .map(|user_key| user_key.public_key.as_ref()),
        Some(key.as_bytes().as_slice())
    );
}

/// "Use another identity" in Settings asks first, ends the sessions,
/// removes the key from this device and opens the first run (C-4).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_identity_removes_the_key_after_a_question() {
    let (_server, live, _peer) = joined().await;
    live.dispatch(Command::UseAnotherIdentity);
    let state = live.state();
    let Some(Prompt::Confirm(confirm)) = state.prompt else {
        panic!("a question first");
    };
    assert_eq!(confirm.title, "Use another identity?");
    assert_eq!(
        confirm.body,
        "Your key is removed from this device. Unless you keep its recovery phrase, it is lost, and with it your membership of every party."
    );
    assert_eq!(
        live.store(|store| store.keys().expect("the keys").len())
            .await,
        1,
        "nothing is removed before the answer"
    );
    live.dispatch(Command::AcceptPrompt);
    let state = live
        .until("the first run", |state| {
            matches!(state.onboarding, Some(Onboarding::Create(_)))
        })
        .await;
    assert_eq!(state.switcher.view, View::Home);
    live.settled().await;
    assert!(
        live.store(|store| store.keys().expect("the keys").is_empty())
            .await
    );
    // The session ended before the key went.
    assert!(live.reader.engine().sessions.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn words_that_are_no_phrase_are_refused_in_the_step() {
    let live = Live::with(Setup {
        identity: None,
        ..Setup::default()
    })
    .await;
    live.dispatch(Command::ShowRestore);
    // Twelve words, the first of which is not in the list.
    let mut words: Vec<String> = phrase_of(3).split(' ').map(str::to_owned).collect();
    words[0] = "zzzzzz".to_owned();
    live.model.onboarding_phrase_signal().set(words.join(" "));
    live.dispatch(Command::RestoreIdentity);
    let state = live
        .until("why the phrase was refused", |state| {
            matches!(&state.onboarding, Some(Onboarding::Restore(restore)) if restore.error.is_some())
        })
        .await;
    let Some(Onboarding::Restore(restore)) = state.onboarding else {
        unreachable!();
    };
    assert_eq!(
        restore.error.as_deref(),
        Some("Word 1 is not a word of a recovery phrase. Check its spelling.")
    );
    assert!(
        live.store(|store| store.keys().expect("the keys").is_empty())
            .await
    );

    // The right words bring the identity of that phrase.
    live.model.onboarding_phrase_signal().set(phrase_of(3));
    found_key(&live).await;
    live.dispatch(Command::RestoreIdentity);
    live.until("the identity restored", |state| state.onboarding.is_none())
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_are_read_at_the_start_and_written_when_they_change() {
    let live = Live::with(Setup {
        prepare: Box::new(|store| {
            let mut appearance = store.appearance_settings().expect("the settings");
            appearance.light = Light::Ocean;
            appearance.backdrop_blur = false;
            store.set_appearance_settings(&appearance).expect("written");
            let mut voice = store.voice_settings().expect("the settings");
            voice.output_volume = 80;
            voice.noise_suppression = false;
            store.set_voice_settings(&voice).expect("written");
        }),
        ..Setup::default()
    })
    .await;
    let state = live.state();
    assert_eq!(state.light, LightId::Ocean);
    assert!(!state.backdrop_blur);
    assert_eq!(state.voice.output_volume, 80);
    assert!(!state.voice.noise_suppression);
    assert_eq!(state.profile.display_name, "Mila");

    live.dispatch(Command::SetLight(LightId::Ember));
    live.dispatch(Command::SetNoiseSuppression(true));
    assert_eq!(live.state().light, LightId::Ember, "shown at once");
    // A slider writes its value itself; the next turn keeps it.
    live.model.output_volume_signal().set(55);
    live.model.sensitivity_signal().set(-20);
    live.dispatch(Command::SetBackdropBlur(true));
    live.settled().await;
    let settings = live
        .store(|store| store.settings().expect("the settings"))
        .await;
    assert_eq!(settings.appearance.light, Light::Ember);
    assert!(settings.appearance.backdrop_blur);
    // The Voice and audio page is the engine's: the window shows the
    // change at once, and the engine writes its row a moment later.
    let state = live.state();
    assert!(state.voice.noise_suppression);
    assert_eq!(
        (state.voice.output_volume, state.voice.sensitivity_db),
        (55, -20)
    );
    let voice = soon(async {
        loop {
            let voice = live
                .store(|store| store.voice_settings().expect("the settings"))
                .await;
            if voice.output_volume == 55 {
                break voice;
            }
            tokio::time::sleep(live_support::POLL).await;
        }
    })
    .await;
    assert!(voice.noise_suppression);
    assert_eq!(voice.sensitivity_db, -20);

    // The display name of the profile.
    live.model.display_name_signal().set("Mila K".to_owned());
    live.dispatch(Command::CommitDisplayName);
    live.settled().await;
    let name = live
        .store(|store| store.account_settings().expect("the settings").display_name)
        .await;
    assert_eq!(name, "Mila K");
    assert_eq!(live.state().me.name, "Mila K");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_the_user_types_survives_an_event_of_the_server() {
    let (_server, live, mut peer) = joined().await;
    // The composer is the toolkit's: no command says that it changed.
    live.model.draft_signal().set("half a thought".to_owned());
    live.model.member_search_signal().set("jo".to_owned());
    peer.event(event::Body::ChannelCreated(v2::ChannelCreated {
        channel: Some(channel(63, ChannelKind::Text, "news")),
    }))
    .await;
    let state = live
        .until("the new channel", |state| state.text_channels.len() == 2)
        .await;
    assert_eq!(state.draft, "half a thought");
    assert_eq!(state.member_search, "jo");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_events_is_projected_from_the_latest_state() {
    let (_server, live, mut peer) = joined().await;
    // Far more events than the window takes states: whatever is skipped,
    // the last one is what stays.
    for n in 0..200_u32 {
        peer.event(event::Body::ChannelUpdated(v2::ChannelUpdated {
            channels: vec![channel(GENERAL, ChannelKind::Text, &format!("name-{n}"))],
        }))
        .await;
    }
    let state = live
        .until("the last name", |state| {
            state.text_channels[0].name == "name-199"
        })
        .await;
    assert_eq!(state.chat.name, "name-199");
    // Nothing comes after it.
    tokio::time::sleep(core::time::Duration::from_millis(50)).await;
    assert_eq!(live.state().text_channels[0].name, "name-199");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_a_pump_the_state_is_applied_on_the_callers_thread() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let wakes = Arc::new(AtomicUsize::new(0));
    let live = Live::with(Setup {
        options: LiveOptions {
            apply: ApplyOn::Pump,
            wake: Some({
                let wakes = Arc::clone(&wakes);
                Arc::new(move || {
                    wakes.fetch_add(1, Ordering::Relaxed);
                })
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;

    live.dispatch(Command::JoinWithCode);
    assert!(live.state().join.is_some(), "a command applies at once");
    live.model
        .join_code_dialog_signal()
        .set(server.link(None).to_code().to_string());
    live.dispatch(Command::ContinueJoin);
    let _peer = server.peer().await;
    live.settled().await;

    // The driver has the new state and has said so, and has written no
    // signal: the window still shows the join dialog.
    let before = wakes.load(Ordering::Relaxed);
    assert!(before > 0);
    let state = live.state();
    assert!(state.join.is_some());
    assert_eq!(state.party.name, "");

    // The window's thread applies it.
    let pumped = soon(async {
        loop {
            live.core.pump();
            let state = live.state();
            if state.party.name == "Night Shift" {
                break state;
            }
            tokio::time::sleep(live_support::POLL).await;
        }
    })
    .await;
    assert_eq!(pumped.join, None);
    assert!(matches!(pumped.switcher.view, View::Party(_)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_goes_to_the_clipboard_the_host_gave() {
    let copied = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let live = Live::with(Setup {
        options: LiveOptions {
            clipboard: Some({
                let copied = Arc::clone(&copied);
                Arc::new(move |text: &str| copied.lock().unwrap().push(text.to_owned()))
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    live.dispatch(Command::CopyFingerprint);
    let state = live
        .until("the notice of the copy", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(state.toasts[0].text, "Fingerprint copied");
    assert_eq!(state.toasts[0].kind, ToastKind::Done);
    let texts = copied.lock().unwrap().clone();
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].len(), 95);

    // Without a clipboard nothing is copied and nothing is said.
    let plain = Live::start().await;
    plain.dispatch(Command::CopyFingerprint);
    plain.settled().await;
    assert!(plain.state().toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_shell_sees_every_command_and_says_what_came_of_its_part() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Command>::new()));
    let live = Live::with(Setup {
        options: LiveOptions {
            observe: Some({
                let seen = Arc::clone(&seen);
                Arc::new(move |command: &Command| seen.lock().unwrap().push(command.clone()))
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;

    // A command that is the shell's alone and one the window carries out
    // itself: the shell is shown both, in the order they were sent.
    live.dispatch(Command::OpenLogsFolder);
    live.dispatch(Command::ShowView(View::Home));
    live.settled().await;
    assert_eq!(
        *seen.lock().unwrap(),
        [Command::OpenLogsFolder, Command::ShowView(View::Home)]
    );
    // The window has nothing to say about the shell's command.
    assert!(live.state().toasts.is_empty());

    // The shell says what it did, and what it could not do.
    live.core.notice(false, "Recovery phrase saved");
    let state = live
        .until("the notice of the shell", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(state.toasts[0].text, "Recovery phrase saved");
    assert_eq!(state.toasts[0].kind, ToastKind::Done);
    live.core.notice(true, "Could not open the logs folder");
    let state = live
        .until("the failure of the shell", |state| state.toasts.len() == 2)
        .await;
    assert!(state.toasts.iter().any(|toast| {
        toast.text == "Could not open the logs folder" && toast.kind == ToastKind::Failed
    }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_core_closes_its_sessions_and_ignores_commands() {
    let (_server, live, peer) = joined().await;
    let model = live.model.clone();
    live.core.stop().await;
    let _ = peer.closed().await;
    let before = model.snapshot();
    model.dispatch(Command::ShowView(View::Home));
    assert_eq!(model.snapshot(), before);
}

/// The owner's report: after the Overview page of a party's settings was
/// used, the row of another member on the Members page had no menu any
/// more. The party tells of new settings with an owner of 0, which says
/// "the owner did not change" and was read as "there is no owner".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_is_still_the_owner_after_the_settings_of_the_party_changed() {
    let (_server, live, mut peer) = joined_with(owned_party()).await;
    let may_kick = |state: &parties_ui::ShellState| {
        state
            .party_admin
            .members
            .rows
            .iter()
            .find(|member| member.name == "Jonas")
            .map(|member| member.actions.kick)
    };
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Members));
    let state = live
        .until("the members", |state| may_kick(state).is_some())
        .await;
    assert!(state.party.owned);
    assert_eq!(may_kick(&state), Some(true), "the row has its menu");

    // The settings of the party change: its name, as the Overview page
    // changes it.
    peer.event(event::Body::ServerUpdated(v2::ServerUpdated {
        settings: Some(v2::ServerSettings {
            revision: 9,
            name: "Late Shift".to_owned(),
            ..v2::ServerSettings::default()
        }),
        owner_id: 0,
    }))
    .await;
    let state = live
        .until("the new name", |state| state.party.name == "Late Shift")
        .await;
    assert!(state.party.owned, "the owner is still the owner");
    assert_eq!(
        may_kick(&state),
        Some(true),
        "and the row still has its menu"
    );
    // The card of the member says the same.
    live.dispatch(Command::ToggleProfileCard(parties_ui::model::UserId(8)));
    let card = live.state().profile_card.expect("the card is open");
    assert!(card.actions.kick);
}
