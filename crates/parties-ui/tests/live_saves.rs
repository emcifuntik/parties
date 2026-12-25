//! The saves of the party settings against a scripted server: what ends
//! them. A save that never ended would leave its button dead.

#![cfg(feature = "live")]

mod live_support;

use live_support::{Live, ME, Peer, TestServer, snapshot};
use parties_perm::Permissions;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, UpdateServerSettingsResult};
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::live::limits::{EFFECT_QUEUE_CAPACITY, MAX_EFFECTS_IN_FLIGHT};
use parties_ui::model::{PartySettingsPage, RoleId, ShellState};

const MODERATOR: u64 = 101;

/// A client whose user owns the party, which has a role besides
/// `everyone`.
async fn owner() -> (TestServer, Live, Peer) {
    let mut ready = snapshot("Night Shift");
    ready.owner_id = ME;
    ready.server_permissions = Permissions::ALL.bits();
    ready.roles.push(moderator());
    let mut server = TestServer::start(1, ready);
    let live = Live::start().await;
    live.join(&server).await;
    let peer = server.peer().await;
    (server, live, peer)
}

fn moderator() -> v2::Role {
    v2::Role {
        id: MODERATOR,
        revision: 4,
        name: "Moderator".to_owned(),
        position: 1,
        ..v2::Role::default()
    }
}

fn save_profile(live: &Live, name: &str) {
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Overview));
    live.model.admin_texts().name.set(name.to_owned());
    live.dispatch(Command::Admin(AdminCommand::CommitPartyProfile));
}

fn save_role(live: &Live, name: &str) {
    live.dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    let role = AdminCommand::SelectRole(RoleId(MODERATOR));
    live.dispatch(Command::Admin(role));
    live.model.admin_texts().role_name.set(name.to_owned());
    live.dispatch(Command::Admin(AdminCommand::SaveRole));
}

fn saving(state: &ShellState) -> (bool, bool) {
    (
        state.party_admin.profile_saving,
        state.party_admin.role_saving,
    )
}

/// The queue of what the window asks for is full: the save is not made, the
/// user is told, and the button is there to be pressed again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_save_that_finds_no_place_in_the_queue_is_not_under_way() {
    let (_server, live, _peer) = owner().await;
    // Lists the server does not send: each keeps its place.
    for _ in 0..=(EFFECT_QUEUE_CAPACITY + MAX_EFFECTS_IN_FLIGHT) / 2 {
        for page in [PartySettingsPage::Bans, PartySettingsPage::JoinCodes] {
            live.dispatch(Command::ShowPartySettings(page));
        }
    }
    assert!(!live.state().toasts.is_empty(), "the queue is full");

    save_role(&live, "Guardian");
    let state = live.state();
    assert!(state.party_admin.roles.unsaved());
    assert_eq!(saving(&state), (false, false));
    save_profile(&live, "Day Shift");
    let state = live.state();
    assert!(state.party_admin.profile_change().is_some());
    assert_eq!(saving(&state), (false, false));
}

/// The party finds nothing to change: it answers with the revision it had,
/// and no event follows. The next save is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_save_that_changes_nothing_for_the_party_is_over_with_its_answer() {
    let (_server, live, mut peer) = owner().await;
    let settings = snapshot("Night Shift").settings.expect("the settings");
    for name in ["Day Shift", "Twilight Shift"] {
        save_profile(&live, name);
        assert_eq!(saving(&live.state()), (true, false));
        let id = loop {
            let frame = peer.request().await;
            match frame.body {
                // The page asks for its numbers when it opens.
                Some(Body::FetchServerStats(_)) => {}
                Some(Body::UpdateServerSettings(update)) => {
                    assert_eq!(update.name.as_deref(), Some(name));
                    break frame.request_id;
                }
                other => panic!("a save of the settings was expected, not {other:?}"),
            }
        };
        let result = UpdateServerSettingsResult {
            settings: Some(settings.clone()),
            picture_wanted: false,
        };
        peer.ok(id, Some(Payload::UpdateServerSettings(result)))
            .await;
        live.until("the profile is saved", |state| {
            !state.party_admin.profile_saving
        })
        .await;
    }
    for name in ["Guardian", "Warden"] {
        save_role(&live, name);
        assert_eq!(saving(&live.state()), (false, true));
        let (id, update) = peer
            .expect(|body| match body {
                Body::UpdateRole(update) => Some(update),
                _ => None,
            })
            .await;
        assert_eq!(update.name.as_deref(), Some(name));
        let role = Some(moderator());
        peer.ok(id, Some(Payload::UpdateRole(v2::RoleResult { role })))
            .await;
        live.until("the role is saved", |state| !state.party_admin.role_saving)
            .await;
    }
}
