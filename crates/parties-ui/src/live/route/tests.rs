//! Routing and the handling of outcomes, on sources made by hand.

use core::time::Duration;
use std::sync::Arc;

use parties_core::{
    ConnectionState, DisconnectReason, KeyChange, NamedKey, Removal, RemovalKind, RequestError,
};
use parties_identity::KeyHash;
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, delete_overwrite, overwrite::Target};
use parties_store::Timestamp;

use super::super::effect::{Answer, Connected, Outcome, PageKind, Rows};
use super::super::project::project;
use super::super::source::SessionKey;
use super::super::testing::{
    EVERYONE, GENERAL, JONAS, LOBBY, ME, MY_SESSION, NOW, channel, created_code, data, join_code,
    key, member, one_party, party_data, role, sources, table, voice_state,
};
use super::*;
use crate::commands::AdminCommand;
use crate::model::{
    AuditFilter, CodeFilter, HotkeyAction, JoinHolds, KeyChord, KeyName, ListField, MemberFilter,
    NicknameOf, OverrideState, PickPurpose, Picture, RoleColor, RoleId, SettingsPage, ShareKind,
    StreamSource, ToastKind, UserId,
};
use crate::theme::LightId;

/// The window on the party with the id 1.
fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view
}

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

fn admin(view: &mut ViewState, sources: &Sources, command: AdminCommand) -> Vec<Effect> {
    go(view, sources, Command::Admin(command))
}

/// The one request an effect list holds.
fn request(effects: &[Effect]) -> &Ask {
    match effects {
        [Effect::Request(ask)] => ask,
        other => panic!("one request was expected, not {other:?}"),
    }
}

fn texts(view: &ViewState) -> Vec<(&str, ToastKind)> {
    view.toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect()
}

fn denied() -> RequestError {
    RequestError::PermissionDenied {
        missing: Permissions::MANAGE_CHANNELS,
        rule: None,
        message: "no".to_owned(),
    }
}

// --- Opening a party ---

#[test]
fn opening_a_connected_party_brings_it_to_the_front() {
    let sources = sources(vec![
        (1, "Night Shift", Some(party_data("Night Shift"))),
        (2, "Cinema Sunday", Some(party_data("Cinema Sunday"))),
    ]);
    let mut view = on_party();
    view.party_menu_open = true;
    view.party_settings = Some(PartySettingsPage::Roles);
    view.draft = "half a thought".to_owned();
    view.admin.pages.entry(1).or_default().codes_loaded = true;

    let effects = go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(2))),
    );

    assert!(effects.is_empty());
    assert_eq!(view.front, Some(2));
    assert_eq!(view.view, View::Party(PartyId(2)));
    // What was about the other party is put away; what was loaded stays.
    assert!(!view.party_menu_open);
    assert_eq!(view.party_settings, None);
    assert_eq!(view.draft, "");
    assert!(view.admin.pages[&1].codes_loaded);

    // Home and back: the same party is still in front.
    go(&mut view, &sources, Command::ShowView(View::Home));
    assert_eq!((view.view, view.front), (View::Home, Some(2)));
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(2))),
    );
    assert_eq!(view.view, View::Party(PartyId(2)));
}

#[test]
fn opening_a_party_without_a_session_connects_first() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");

    let effects = go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    assert_eq!(effects, [Effect::Connect { party: 1 }]);
    assert_eq!(view.view, View::Home, "the window waits where it is");
    assert!(view.connecting.contains(&1));
    // A second click does not start a second connect.
    assert!(
        go(
            &mut view,
            &sources,
            Command::ShowView(View::Party(PartyId(1)))
        )
        .is_empty()
    );
    // A party that is not in the list is nothing to connect to.
    assert!(
        go(
            &mut view,
            &sources,
            Command::ShowView(View::Party(PartyId(9)))
        )
        .is_empty()
    );

    // The session is there: the window enters.
    let connected = sources_connected();
    let more = settle(
        &mut view,
        &connected,
        Outcome::Connect {
            party: 1,
            result: Connected::Session { party: Some(1) },
        },
        NOW,
    );
    assert!(more.is_empty());
    assert_eq!(view.view, View::Party(PartyId(1)));
    assert_eq!(view.front, Some(1));
    assert!(view.connecting.is_empty());
}

fn sources_connected() -> Sources {
    one_party()
}

#[test]
fn a_connect_that_fails_says_why_and_dims_the_party() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::RetryParty(PartyId(1)));
    assert!(view.connecting.contains(&1));

    settle(
        &mut view,
        &sources,
        Outcome::Connect {
            party: 1,
            result: Connected::Failed("Nothing answers at that address.".to_owned()),
        },
        NOW,
    );
    assert!(view.connecting.is_empty());
    assert!(view.unreachable.contains(&1));
    assert_eq!(
        texts(&view),
        [(
            "Could not connect to Night Shift. Nothing answers at that address.",
            ToastKind::Failed
        )]
    );
    assert_eq!(view.view, View::Home);
    // Trying again forgets the failure.
    assert_eq!(
        go(&mut view, &sources, Command::RetryParty(PartyId(1))),
        [Effect::Connect { party: 1 }]
    );
    assert!(view.unreachable.is_empty());
}

#[test]
fn retrying_a_lost_session_asks_it_to_come_back_now() {
    let mut sources = one_party();
    let mut view = on_party();
    assert!(go(&mut view, &sources, Command::RetryParty(PartyId(1))).is_empty());
    data(&mut sources).connection = ConnectionState::Reconnecting {
        attempt: 3,
        retry_in: Duration::from_secs(8),
    };
    assert_eq!(
        go(&mut view, &sources, Command::RetryParty(PartyId(1))),
        [Effect::Reconnect {
            session: SessionKey(1)
        }]
    );
    // Giving up disconnects the session the banner is about.
    assert_eq!(
        go(&mut view, &sources, Command::CancelReconnect),
        [Effect::Disconnect {
            session: SessionKey(1)
        }]
    );
}

// --- The join dialog and the trust dialog ---

/// The join code of Night Shift as a person is handed it.
fn night_code() -> String {
    join_code(Some("K7QMD-4XR2P")).to_code().as_str().to_owned()
}

#[test]
fn the_join_dialog_takes_one_code_and_joins_with_it_alone() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    // Home has no field of its own: the dialog opens empty.
    go(&mut view, &sources, Command::JoinWithCode);
    let dialog = view.join.clone().expect("the dialog is open");
    assert_eq!((dialog.code.as_str(), dialog.name.as_str()), ("", "Mila"));
    assert_eq!(dialog.holds, JoinHolds::Nothing);

    // Less than a code joins nothing, and so does what is none: what is
    // wrong stands under the field, and nothing is sent.
    view.join.as_mut().unwrap().code = "FRE0g".to_owned();
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    assert_eq!(view.join.as_ref().unwrap().holds, JoinHolds::Unfinished);
    assert!(!view.joining);
    let other_start = format!("Q{}", &night_code()[1..]);
    for (text, said) in [
        ("night.example.org", target::an_address()),
        (other_start.as_str(), target::other_start()),
    ] {
        view.join.as_mut().unwrap().code = text.to_owned();
        assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
        assert_eq!(
            view.join.as_ref().unwrap().holds,
            JoinHolds::Invalid {
                reason: said.to_owned()
            }
        );
        assert!(!view.joining);
    }

    // Case is part of a code: typed back in lower case it is none.
    let code = night_code();
    view.join.as_mut().unwrap().code = code.to_lowercase();
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    assert!(matches!(
        view.join.as_ref().unwrap().holds,
        JoinHolds::Invalid { .. }
    ));

    // A whole code, as a message wrapped it and with a space around it:
    // it is all the dialog needs.
    let wrapped = format!("{}\n{}", &code[..25], &code[25..]);
    view.join.as_mut().unwrap().code = format!(" {wrapped} ");
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert_eq!(
        effects,
        [Effect::Join(JoinTarget {
            code: wrapped,
            name: None,
            new_key: false,
        })]
    );
    let dialog = view.join.as_ref().unwrap();
    assert_eq!(
        dialog.holds,
        JoinHolds::Party {
            address: "night.example.org:7800".to_owned(),
            admits: true,
        }
    );
    assert_eq!(
        (dialog.error.as_ref(), &dialog.server),
        (None, &JoinServer::Looking)
    );
    // One attempt at a time.
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    // The code is a credential: it is in no debug output of the effect.
    assert!(!format!("{effects:?}").contains(&code[..11]));

    go(&mut view, &sources, Command::CancelJoin);
    assert_eq!(view.join, None);
}

#[test]
fn a_name_for_this_party_only_goes_with_the_join() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    let dialog = view.join.as_mut().unwrap();
    dialog.code = night_code();
    dialog.name = " Night Owl ".to_owned();
    match &go(&mut view, &sources, Command::ContinueJoin)[..] {
        [Effect::Join(target)] => {
            assert_eq!(target.name.as_deref(), Some("Night Owl"));
            assert_eq!(target.code, night_code());
        }
        other => panic!("a join was expected, not {other:?}"),
    }
}

/// A join dialog that has just been sent off.
fn joining() -> (ViewState, Sources) {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    view.join.as_mut().unwrap().code = night_code();
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    (view, sources)
}

fn trust_needed() -> Connected {
    Connected::TrustNeeded {
        words: "amber vessel orbit lunar candle river".to_owned(),
        address: "night.example.org:7800".to_owned(),
        name: String::new(),
    }
}

#[test]
fn a_join_code_leads_into_its_party_without_a_question_about_the_key() {
    let (mut view, _) = joining();
    // The party admits the session: the window enters it. Nobody was
    // asked to compare anything.
    let connected = one_party();
    let effects = settle(
        &mut view,
        &connected,
        Outcome::Join {
            result: Connected::Session { party: Some(1) },
        },
        NOW,
    );
    assert!(effects.is_empty());
    assert_eq!(view.trust, None);
    assert_eq!(view.view, View::Party(PartyId(1)));
    assert_eq!(view.front, Some(1));
    assert_eq!(view.join, None);
}

/// The server at the address of the code presents another key than the
/// code names: the dialog says that it is the key, and that nothing was
/// sent. No dialog offers to trust the other key.
#[test]
fn a_server_with_another_key_than_the_code_names_is_refused_in_words() {
    let (mut view, sources) = joining();
    let change = KeyChange {
        // The key came with the code, named by its hash: the client had
        // no pin for it, and never held the key.
        trusted: NamedKey::Hash(KeyHash::of(&key(1))),
        presented_key: key(2),
        pinned_at: None,
    };
    assert!(change.came_with_the_code());
    assert_eq!(change.pinned_words(), None);
    let effects = settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::KeyChanged(change),
        },
        NOW,
    );
    assert!(effects.is_empty());
    assert_eq!(view.trust, None, "nothing to trust, and nothing to compare");
    let dialog = view.join.as_ref().expect("the join dialog stays");
    assert_eq!(dialog.error.as_deref(), Some(settle::other_key()));
    assert!(settle::other_key().contains("another key than this join code names"));
    assert!(settle::other_key().contains("Nothing was sent"));
    assert_eq!(dialog.server, JoinServer::Unknown);
    assert!(!view.joining);
    assert_eq!(view.view, View::Home);

    // The code names the key the client has pinned for a party of its
    // list, and the server presents another: that is the changed key of a
    // saved party, and has its own dialog.
    let (mut view, sources) = joining();
    let change = KeyChange {
        trusted: NamedKey::Key(key(1)),
        pinned_at: Some(Timestamp::from_unix_millis(1_773_446_400_000)),
        ..change
    };
    assert!(!change.came_with_the_code());
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::KeyChanged(change),
        },
        NOW,
    );
    let trust = view.trust.clone().expect("the dialog of a changed key");
    let TrustKind::KeyChanged { known, .. } = &trust.kind else {
        panic!("a changed key was expected, not {:?}", trust.kind);
    };
    assert_eq!(
        known,
        &key(1).fingerprint().words().to_string(),
        "the pin is a whole key, and has its words"
    );
    assert_eq!(trust.address, "night.example.org:7800");
    assert_eq!(view.join, None);
}

/// A join code pasted on purpose names another key than the one this
/// device trusts for the party at its address: both keys are shown, and
/// "Trust the new key" joins with the code again, letting the pin give
/// way. Cancel leaves the pin and the dialog as they were.
#[test]
fn a_code_that_names_a_new_key_offers_to_trust_it() {
    let (mut view, _) = joining();
    let sources = sources(vec![(1, "Night", None)]);
    let named = KeyHash::of(&key(2));
    let effects = settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::CodeNamesNewKey {
                known: key(1).fingerprint(),
                named: NamedKey::Hash(named),
            },
        },
        NOW,
    );
    assert!(effects.is_empty(), "nothing is trusted without the user");
    let trust = view.trust.clone().expect("the question");
    assert_eq!(trust.party_name, "Night");
    assert_eq!(trust.address, "night.example.org:7800");
    assert_eq!(
        trust.kind,
        TrustKind::NewKeyInCode {
            known: key(1).fingerprint().words().to_string(),
            named: named.to_string(),
        }
    );
    assert!(view.join.is_some(), "the join dialog stays under it");
    assert!(!view.joining);

    // Cancel: nothing is sent, and the code stays in the dialog.
    assert!(go(&mut view, &sources, Command::CancelTrust).is_empty());
    assert_eq!(view.trust, None);
    assert_eq!(view.join.as_ref().unwrap().code, night_code());

    // "Join" again, and yes: the same code, this time letting the pin
    // give way.
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::CodeNamesNewKey {
                known: key(1).fingerprint(),
                named: NamedKey::Hash(named),
            },
        },
        NOW,
    );
    assert_eq!(
        go(&mut view, &sources, Command::TrustParty),
        [Effect::Join(JoinTarget {
            code: night_code(),
            name: None,
            new_key: true,
        })]
    );
    assert_eq!(view.trust, None);
    assert!(view.joining);
}

/// A join code never leaves a key for the user to judge. Should the engine
/// ask all the same, the key is turned down and the dialog says so.
#[test]
fn a_question_about_a_key_is_never_put_to_someone_who_joins_with_a_code() {
    let (mut view, sources) = joining();
    let effects = settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: trust_needed(),
        },
        NOW,
    );
    assert_eq!(
        effects,
        [Effect::AnswerTrust {
            accept: false,
            remember: false
        }]
    );
    assert_eq!(view.trust, None);
    assert!(view.join.as_ref().expect("the dialog").error.is_some());
    assert!(!view.joining);
}

#[test]
fn a_code_the_party_refuses_is_said_in_the_dialog() {
    let (mut view, sources) = joining();
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::JoinRequired {
                server_key: key(1),
                name: "Night Shift".to_owned(),
            },
        },
        NOW,
    );
    let dialog = view.join.clone().expect("the join dialog stays");
    assert_eq!(dialog.code, night_code());
    assert_eq!(
        dialog.server,
        JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: None,
            needs_code: false,
        }
    );
    assert_eq!(
        dialog.error.as_deref(),
        Some("This code was already used or has expired.")
    );
    // Another code is another attempt.
    view.join.as_mut().unwrap().code = join_code(Some("B9RLC-5WD7N")).to_code().as_str().to_owned();
    assert!(matches!(
        &go(&mut view, &sources, Command::ContinueJoin)[..],
        [Effect::Join(_)]
    ));

    // A code that only says where the party is, at a party that asks new
    // people for a join code: the refusal says what is missing.
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    view.join.as_mut().unwrap().code = join_code(None).to_code().as_str().to_owned();
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    assert_eq!(
        view.join.as_ref().unwrap().holds,
        JoinHolds::Party {
            address: "night.example.org:7800".to_owned(),
            admits: false,
        }
    );
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::JoinRequired {
                server_key: key(1),
                name: "Night Shift".to_owned(),
            },
        },
        NOW,
    );
    let dialog = view.join.as_ref().expect("the join dialog stays");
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
}

#[test]
fn a_join_the_user_gave_up_opens_nothing_when_it_ends() {
    // The party lets the session in after the dialog was closed: it is in
    // the list, and the window stays where it is.
    let (mut view, sources) = joining();
    go(&mut view, &sources, Command::CancelJoin);
    let effects = settle(
        &mut view,
        &one_party(),
        Outcome::Join {
            result: Connected::Session { party: Some(1) },
        },
        NOW,
    );
    assert!(effects.is_empty());
    assert_eq!((view.view, view.front), (View::Home, None));

    // A key that turns up for a dialog that is gone is turned down.
    let (mut view, sources) = joining();
    go(&mut view, &sources, Command::CancelJoin);
    let effects = settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: trust_needed(),
        },
        NOW,
    );
    assert_eq!(
        effects,
        [Effect::AnswerTrust {
            accept: false,
            remember: false
        }]
    );
    assert_eq!((view.trust.as_ref(), view.join.as_ref()), (None, None));

    // And a failure is said nowhere.
    let (mut view, sources) = joining();
    go(&mut view, &sources, Command::CancelJoin);
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::Failed("Nothing answers at the address of this party.".to_owned()),
        },
        NOW,
    );
    assert_eq!(view.join, None);
    assert!(view.toasts.is_empty());
}

#[test]
fn a_join_that_fails_says_why_in_the_dialog() {
    let (mut view, sources) = joining();
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::Failed("Nothing answers at the address of this party.".to_owned()),
        },
        NOW,
    );
    let dialog = view.join.as_ref().unwrap();
    assert_eq!(
        dialog.error.as_deref(),
        Some("Nothing answers at the address of this party.")
    );
    assert_eq!(dialog.server, JoinServer::Unknown);
    assert!(view.toasts.is_empty());
}

#[test]
fn a_changed_key_is_shown_and_cannot_be_trusted_here() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    let change = KeyChange {
        trusted: NamedKey::Key(key(1)),
        presented_key: key(2),
        pinned_at: Some(Timestamp::from_unix_millis(1_773_446_400_000)),
    };
    settle(
        &mut view,
        &sources,
        Outcome::Connect {
            party: 1,
            result: Connected::KeyChanged(change),
        },
        NOW,
    );
    let trust = view.trust.clone().expect("the dialog is open");
    assert_eq!(trust.party_name, "Night Shift");
    match &trust.kind {
        TrustKind::KeyChanged {
            known,
            trusted_since,
            presented,
        } => {
            assert_eq!(
                Some(known.clone()),
                change.pinned_words().map(|words| words.to_string())
            );
            assert_eq!(presented, &change.presented_words().to_string());
            assert_ne!(known, presented);
            assert_eq!(trusted_since, "14 Mar 2026");
        }
        other => panic!("a changed key was expected, not {other:?}"),
    }
    assert!(view.unreachable.contains(&1));
    // There is no "trust it anyway".
    assert!(go(&mut view, &sources, Command::TrustParty).is_empty());
    assert!(view.trust.is_some());
    // Closing it answers no prompt: the engine waits with none.
    assert!(go(&mut view, &sources, Command::CancelTrust).is_empty());
    assert_eq!(view.trust, None);
}

#[test]
fn a_party_of_the_list_without_a_pin_asks_and_then_opens() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    settle(
        &mut view,
        &sources,
        Outcome::Connect {
            party: 1,
            result: trust_needed(),
        },
        NOW,
    );
    assert_eq!(view.trust.as_ref().unwrap().party_name, "Night Shift");
    go(&mut view, &sources, Command::TrustParty);
    settle(
        &mut view,
        &one_party(),
        Outcome::Connect {
            party: 1,
            result: Connected::Session { party: Some(1) },
        },
        NOW,
    );
    assert_eq!(view.view, View::Party(PartyId(1)));
}

// --- Channels and voice ---

#[test]
fn selecting_a_channel_is_remembered_and_drops_the_draft() {
    let mut sources = one_party();
    data(&mut sources).channels = table(
        vec![
            channel(GENERAL, ChannelKind::Text, "general"),
            channel(52, ChannelKind::Text, "clips"),
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
        ],
        |channel| channel.id,
    );
    let mut view = on_party();
    view.draft = "typed in general".to_owned();
    view.center = CenterView::Room;

    let effects = go(&mut view, &sources, Command::SelectChannel(ChannelId(52)));
    assert_eq!(
        effects,
        [Effect::SaveLastChannel {
            party: 1,
            channel: 52
        }]
    );
    assert_eq!(view.selected_channel[&1], 52);
    assert_eq!(view.center, CenterView::Chat);
    assert_eq!(view.draft, "");
    write_through(&mut sources, &effects);
    assert_eq!(sources.client.parties[0].last_channel, Some(52));

    // The same channel again, a voice room and a channel that is gone
    // change nothing.
    view.draft = "kept".to_owned();
    for channel in [52, LOBBY, 999] {
        assert!(
            go(
                &mut view,
                &sources,
                Command::SelectChannel(ChannelId(channel))
            )
            .is_empty()
        );
    }
    assert_eq!(
        (view.selected_channel[&1], view.draft.as_str()),
        (52, "kept")
    );
}

#[test]
fn joining_and_leaving_a_room_are_requests() {
    let mut sources = one_party();
    let mut view = on_party();

    let effects = go(&mut view, &sources, Command::JoinRoom(RoomId(LOBBY)));
    assert_eq!(
        effects,
        [Effect::JoinVoice {
            session: SessionKey(1),
            party: 1,
            channel: LOBBY
        }]
    );
    assert_eq!(view.center, CenterView::Room);
    assert!(go(&mut view, &sources, Command::JoinRoom(RoomId(GENERAL))).is_empty());
    // Leaving a room one is not in asks for nothing.
    assert!(go(&mut view, &sources, Command::LeaveRoom).is_empty());

    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    view.center = CenterView::Chat;
    // The room clicked again only comes into view.
    assert!(go(&mut view, &sources, Command::JoinRoom(RoomId(LOBBY))).is_empty());
    assert_eq!(view.center, CenterView::Room);
    go(&mut view, &sources, Command::ShowChat);
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(view.center, CenterView::Room);

    view.open_menu = Some(VoiceBlockMenu::Stream);
    assert_eq!(
        go(&mut view, &sources, Command::LeaveRoom),
        [Effect::LeaveVoice {
            session: SessionKey(1),
            party: 1
        }]
    );
    assert_eq!((view.center, view.open_menu), (CenterView::Chat, None));
}

#[test]
fn unmuting_while_deafened_turns_the_sound_back_on() {
    let mut sources = one_party();
    let mut view = on_party();
    assert_eq!(
        go(&mut view, &sources, Command::ToggleMute),
        [Effect::SetMuted {
            session: SessionKey(1),
            party: 1,
            muted: true
        }]
    );
    let voice = &mut data(&mut sources).voice;
    voice.muted = true;
    voice.deafened = true;
    assert_eq!(
        go(&mut view, &sources, Command::ToggleMute),
        [
            Effect::SetMuted {
                session: SessionKey(1),
                party: 1,
                muted: false
            },
            Effect::SetDeafened {
                session: SessionKey(1),
                party: 1,
                deafened: false
            }
        ]
    );
    assert_eq!(
        go(&mut view, &sources, Command::ToggleDeafen),
        [Effect::SetDeafened {
            session: SessionKey(1),
            party: 1,
            deafened: false
        }]
    );
    // Without a party in front there is nobody to mute.
    view.front = None;
    assert!(go(&mut view, &sources, Command::ToggleMute).is_empty());
}

#[test]
fn a_refused_voice_request_becomes_a_notice() {
    let sources = one_party();
    let mut view = on_party();
    settle(
        &mut view,
        &sources,
        Outcome::VoiceRefused {
            failed: "Could not join the room.".to_owned(),
            error: RequestError::LimitExceeded {
                message: String::new(),
            },
        },
        NOW,
    );
    assert_eq!(
        texts(&view),
        [(
            "Could not join the room. A limit of the party would be exceeded.",
            ToastKind::Failed
        )]
    );
}

// --- Menus ---

#[test]
fn one_menu_at_a_time() {
    let sources = one_party();
    let mut view = on_party();
    go(&mut view, &sources, Command::ToggleStreamMenu);
    assert_eq!(view.open_menu, Some(VoiceBlockMenu::Stream));
    go(&mut view, &sources, Command::TogglePartyMenu);
    assert!(view.party_menu_open);
    assert_eq!(view.open_menu, None);
    go(
        &mut view,
        &sources,
        Command::OpenChannelMenu(AdminChannel::Voice(RoomId(LOBBY))),
    );
    assert!(!view.party_menu_open);
    assert!(view.channel_menu.is_some());
    go(
        &mut view,
        &sources,
        Command::ToggleProfileCard(UserId(JONAS)),
    );
    assert_eq!((view.channel_menu, view.profile_card), (None, Some(JONAS)));
    go(&mut view, &sources, Command::TogglePresenceMenu);
    assert_eq!(
        (view.profile_card, view.open_menu),
        (None, Some(VoiceBlockMenu::Presence))
    );
    go(&mut view, &sources, Command::TogglePresenceMenu);
    assert_eq!(view.open_menu, None);
    // A card toggles, and one of a stranger does not open.
    go(
        &mut view,
        &sources,
        Command::ToggleProfileCard(UserId(JONAS)),
    );
    go(
        &mut view,
        &sources,
        Command::ToggleProfileCard(UserId(JONAS)),
    );
    assert_eq!(view.profile_card, None);
    go(
        &mut view,
        &sources,
        Command::ToggleProfileCard(UserId(4242)),
    );
    assert_eq!(view.profile_card, None);
    go(&mut view, &sources, Command::TogglePartyMenu);
    go(&mut view, &sources, Command::CloseMenus);
    assert!(!view.party_menu_open);
}

#[test]
fn the_card_keeps_how_a_member_is_heard() {
    let mut sources = one_party();
    let mut view = on_party();
    // No card is open: nobody to mute.
    assert!(go(&mut view, &sources, Command::SetMutedForMe(true)).is_empty());
    go(
        &mut view,
        &sources,
        Command::ToggleProfileCard(UserId(JONAS)),
    );
    let effects = go(&mut view, &sources, Command::SetMutedForMe(true));
    assert_eq!(
        effects,
        [Effect::SetUserMuted {
            session: SessionKey(1),
            user: JONAS,
            muted: true
        }]
    );
    // The engine takes it without waiting: the card shows it at once.
    write_through(&mut sources, &effects);
    let card = project(&sources, &view, NOW).profile_card.unwrap();
    assert!(card.muted_for_me);
    assert_eq!(card.volume, 100);

    // The slider of the card is the toolkit's: a value that is not the
    // engine's was moved.
    let mut owned = Owned::of(&project(&sources, &view, NOW));
    assert!(slider_settings(&sources, &view, &owned).is_empty());
    owned.card_volume = Some(150);
    let effects = slider_settings(&sources, &view, &owned);
    assert_eq!(
        effects,
        [Effect::SetUserVolume {
            session: SessionKey(1),
            user: JONAS,
            volume: 1.5
        }]
    );
    write_through(&mut sources, &effects);
    let card = project(&sources, &view, NOW).profile_card.unwrap();
    assert_eq!((card.volume, card.muted_for_me), (150, true));
    // Beyond the end of the slider is its end.
    owned.card_volume = Some(900);
    assert!(matches!(
        &slider_settings(&sources, &view, &owned)[..],
        [Effect::SetUserVolume { volume, .. }] if *volume == 2.0
    ));
}

// --- Prompts ---

/// The party of [`one_party`], where the user may manage channels.
fn managing() -> Sources {
    let mut sources = one_party();
    data(&mut sources).server_permissions = Permissions::MANAGE_CHANNELS;
    sources
}

#[test]
fn without_the_permission_no_channel_is_added_renamed_or_deleted() {
    let sources = one_party();
    let mut view = on_party();
    for command in [
        Command::AskCreateChannel { voice: true },
        Command::AskCreateChannel { voice: false },
        Command::AskRenameChannel(AdminChannel::Text(ChannelId(GENERAL))),
        Command::AskDeleteChannel(AdminChannel::Text(ChannelId(GENERAL))),
    ] {
        go(&mut view, &sources, command.clone());
        assert_eq!(view.prompt, None, "{command:?}");
    }
}

#[test]
fn creating_a_channel_asks_for_a_name_and_sends_it_clean() {
    let sources = managing();
    let mut view = on_party();
    view.party_menu_open = true;
    assert!(
        go(
            &mut view,
            &sources,
            Command::AskCreateChannel { voice: false }
        )
        .is_empty()
    );
    assert!(!view.party_menu_open);
    assert!(matches!(view.prompt, Some(Prompt::CreateChannel(_))));

    // Nothing to create yet: the dialog stays.
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());
    assert!(view.prompt.is_some());

    go(&mut view, &sources, Command::SetPromptPrivate(true));
    view.prompt
        .as_mut()
        .unwrap()
        .set_name("  Movie Night ".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::CreateChannel(v2::CreateChannel {
            kind: ChannelKind::Text as i32,
            name: "movie-night".to_owned(),
            // Private from its first moment: the request that makes it
            // hides it from everyone.
            overwrites: vec![v2::Overwrite {
                target: Some(Target::RoleId(EVERYONE)),
                allow: 0,
                deny: Permissions::VIEW_CHANNEL.bits(),
            }],
            ..v2::CreateChannel::default()
        })
    );
    assert_eq!(ask.then, Then::NewChannel);
    assert_eq!((ask.session, ask.party), (SessionKey(1), 1));
    assert_eq!(view.prompt, None, "the dialog closes at once");

    // The party made it: it goes into the editor, and nothing else is
    // asked.

    let mut created = channel(77, ChannelKind::Text, "movie-night");
    created.revision = 4;
    let more = settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::Channel(created)),
        },
        NOW,
    );
    assert_eq!(view.admin.channel, Some(AdminChannel::Text(ChannelId(77))));
    assert_eq!(view.admin.channel_name, "movie-night");
    assert!(more.is_empty(), "{more:?}");
}

#[test]
fn a_voice_room_keeps_its_name_as_typed() {
    let sources = managing();
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::AskCreateChannel { voice: true },
    );
    view.prompt
        .as_mut()
        .unwrap()
        .set_name(" Late Night ".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    match &ask.request {
        PartyRequest::CreateChannel(create) => {
            assert_eq!(create.name, "Late Night");
            assert_eq!(create.kind, ChannelKind::Voice as i32);
        }
        other => panic!("a new channel was expected, not {other:?}"),
    }
    assert_eq!(ask.failed, "Could not create the room.");
    assert_eq!(ask.then, Then::NewChannel);
}

#[test]
fn a_refused_request_becomes_a_notice_with_what_was_tried() {
    let sources = one_party();
    let mut view = on_party();
    settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: "Could not create the channel.".to_owned(),
            then: Then::NewChannel,
            result: Err(denied()),
        },
        NOW,
    );
    assert_eq!(view.toasts.len(), 1);
    let (text, kind) = texts(&view)[0].clone();
    assert_eq!(kind, ToastKind::Failed);
    assert!(text.starts_with("Could not create the channel. You need the permission"));
    assert!(!text.contains("no\""), "the server's message is not shown");

    // A page that only refreshes what it shows says nothing.
    settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: "Could not load the statistics.".to_owned(),
            then: Then::KeepStats,
            result: Err(denied()),
        },
        NOW,
    );
    assert_eq!(view.toasts.len(), 1);
}

#[test]
fn renaming_a_channel_names_the_revision_it_was_based_on() {
    let mut sources = managing();
    let mut general = channel(GENERAL, ChannelKind::Text, "general");
    general.revision = 9;
    data(&mut sources).channels = table(vec![general], |channel| channel.id);
    let mut view = on_party();
    let target = AdminChannel::Text(ChannelId(GENERAL));

    go(&mut view, &sources, Command::AskRenameChannel(target));
    assert_eq!(view.prompt.as_ref().and_then(Prompt::name), Some("general"));
    // The same name asks for nothing.
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());

    go(&mut view, &sources, Command::AskRenameChannel(target));
    view.prompt
        .as_mut()
        .unwrap()
        .set_name("Off Topic".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        request(&effects).request,
        PartyRequest::UpdateChannel(v2::UpdateChannel {
            channel_id: GENERAL,
            base_revision: 9,
            name: Some("off-topic".to_owned()),
            ..v2::UpdateChannel::default()
        })
    );
    // A channel that is gone has no dialog.
    go(
        &mut view,
        &sources,
        Command::AskRenameChannel(AdminChannel::Voice(RoomId(4040))),
    );
    assert_eq!(view.prompt, None);
}

#[test]
fn deleting_a_channel_asks_first() {
    let sources = managing();
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::AskDeleteChannel(AdminChannel::Voice(RoomId(LOBBY))),
    );
    match &view.prompt {
        Some(Prompt::Confirm(confirm)) => {
            assert_eq!(confirm.title, "Delete Lobby?");
            assert_eq!(confirm.accept, "Delete");
        }
        other => panic!("a question was expected, not {other:?}"),
    }
    go(&mut view, &sources, Command::CancelPrompt);
    assert_eq!(view.prompt, None);

    go(
        &mut view,
        &sources,
        Command::AskDeleteChannel(AdminChannel::Text(ChannelId(GENERAL))),
    );
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        request(&effects).request,
        PartyRequest::DeleteChannel(v2::DeleteChannel {
            channel_id: GENERAL
        })
    );
}

#[test]
fn an_owner_cannot_leave_and_a_member_leaves_to_home() {
    let mut sources = one_party();
    let mut view = on_party();
    data(&mut sources).owner_id = ME;
    go(&mut view, &sources, Command::AskLeaveParty);
    assert_eq!(view.prompt, None);

    data(&mut sources).owner_id = 1;
    go(&mut view, &sources, Command::AskLeaveParty);
    match &view.prompt {
        Some(Prompt::Confirm(confirm)) => assert_eq!(confirm.title, "Leave Night Shift?"),
        other => panic!("a question was expected, not {other:?}"),
    }
    let confirm = match &view.prompt {
        Some(Prompt::Confirm(confirm)) => confirm.clone(),
        other => panic!("a question was expected, not {other:?}"),
    };
    assert_eq!(confirm.action, ConfirmAction::LeaveParty);
    assert!(
        confirm.body.contains("ends your membership"),
        "{}",
        confirm.body
    );
    assert_eq!(confirm.accept, "Leave");
    // The party ends the membership: the effect asks it to.
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        effects,
        [Effect::LeaveParty {
            party: 1,
            session: SessionKey(1)
        }]
    );
    assert_eq!((view.view, view.front), (View::Home, None));

    // A refusal says so and forgets nothing.
    settle(
        &mut view,
        &sources,
        Outcome::LeaveRefused {
            party: 1,
            error: denied(),
        },
        NOW,
    );
    assert!(
        texts(&view)[0]
            .0
            .starts_with("Could not leave Night Shift.")
    );

    view.admin.pages.entry(1).or_default();
    view.selected_channel.insert(1, GENERAL);
    settle(&mut view, &sources, Outcome::PartyLeft { party: 1 }, NOW);
    assert!(view.admin.pages.is_empty() && view.selected_channel.is_empty());
}

#[test]
fn a_party_that_cannot_be_reached_is_only_forgotten_and_the_dialog_says_so() {
    let mut sources = one_party();
    let mut view = on_party();
    data(&mut sources).owner_id = 1;
    data(&mut sources).connection = ConnectionState::Reconnecting {
        attempt: 2,
        retry_in: Duration::from_secs(4),
    };
    go(&mut view, &sources, Command::AskLeaveParty);
    let confirm = match &view.prompt {
        Some(Prompt::Confirm(confirm)) => confirm.clone(),
        other => panic!("a question was expected, not {other:?}"),
    };
    assert_eq!(confirm.action, ConfirmAction::ForgetParty(PartyId(1)));
    assert_eq!(
        confirm.body,
        "Night Shift cannot be reached, so you stay a member there. The party is only \
         removed from this device."
    );
    assert_eq!(confirm.accept, "Remove from this device");
    // Nothing goes to the party.
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        effects,
        [Effect::ForgetParty {
            party: 1,
            session: Some(SessionKey(1))
        }]
    );
    assert_eq!((view.view, view.front), (View::Home, None));
}

#[test]
fn every_card_of_home_can_be_removed_from_this_device_alone() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Home;
    go(&mut view, &sources, Command::ToggleHomeMenu(PartyId(1)));
    assert_eq!(view.home_menu, Some(1));
    assert_eq!(project(&sources, &view, NOW).home_menu, Some(PartyId(1)));
    go(&mut view, &sources, Command::ToggleHomeMenu(PartyId(1)));
    assert_eq!(view.home_menu, None, "a second press closes it");

    go(&mut view, &sources, Command::ToggleHomeMenu(PartyId(1)));
    go(&mut view, &sources, Command::AskForgetParty(PartyId(1)));
    assert_eq!(view.home_menu, None);
    let confirm = match &view.prompt {
        Some(Prompt::Confirm(confirm)) => confirm.clone(),
        other => panic!("a question was expected, not {other:?}"),
    };
    assert_eq!(confirm.title, "Remove Night Shift from this device?");
    assert_eq!(
        confirm.body,
        "You stay a member of Night Shift: only this device forgets it. A join code brings \
         it back."
    );
    assert_eq!(confirm.accept, "Remove");
    // Connected or not, nothing is sent to the party.
    assert_eq!(
        go(&mut view, &sources, Command::AcceptPrompt),
        [Effect::ForgetParty {
            party: 1,
            session: Some(SessionKey(1))
        }]
    );
    // A party that is not on the list has no card to remove.
    go(&mut view, &sources, Command::AskForgetParty(PartyId(9)));
    assert_eq!(view.prompt, None);
}

#[test]
fn kicking_and_banning_ask_first_and_never_about_oneself() {
    let sources = one_party();
    let mut view = on_party();
    view.admin.member_menu = Some(JONAS);
    view.profile_card = Some(JONAS);

    admin(&mut view, &sources, AdminCommand::KickMember(UserId(JONAS)));
    assert_eq!(view.admin.member_menu, None);
    assert_eq!(
        view.profile_card, None,
        "the question takes the place of the card"
    );
    match &view.prompt {
        Some(Prompt::Confirm(confirm)) => {
            assert_eq!(confirm.title, "Kick Jonas?");
            assert_eq!(confirm.action, ConfirmAction::Kick(UserId(JONAS)));
        }
        other => panic!("a question was expected, not {other:?}"),
    }
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::KickMember(v2::KickMember { user_id: JONAS })
    );
    assert_eq!(ask.failed, "Could not kick Jonas.");

    admin(&mut view, &sources, AdminCommand::BanMember(UserId(JONAS)));
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert!(matches!(&ask.request, PartyRequest::BanMember(ban) if ban.user_id == JONAS));
    assert_eq!(ask.then, Then::Refetch(PageKind::Bans));

    admin(&mut view, &sources, AdminCommand::KickMember(UserId(ME)));
    admin(&mut view, &sources, AdminCommand::BanMember(UserId(ME)));
    assert_eq!(view.prompt, None);
}

#[test]
fn the_party_menu_shows_a_new_join_code_once_it_exists() {
    let sources = with_roles();
    let mut view = on_party();
    view.party_menu_open = true;
    assert!(go(&mut view, &sources, Command::CreatePartyJoinCode).is_empty());
    assert!(!view.party_menu_open);
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!(ask.then, Then::ShowCodeInPrompt);
    assert_eq!(view.prompt, None, "there is no code to show yet");

    let big = u64::from(u32::MAX) + 9;
    let more = settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::JoinCode(v2::CreateJoinCodeResult {
                join_code: Some(v2::JoinCode {
                    id: big,
                    creator_id: ME,
                    max_uses: 1,
                    expires_at_ms: u64::try_from(NOW + 7 * 86_400_000).unwrap(),
                    ..v2::JoinCode::default()
                }),
                code: created_code("K7QMD-4XR2P"),
            })),
        },
        NOW,
    );
    assert!(more.is_empty(), "the page of the codes is not open");
    let Some(Prompt::JoinCode(code)) = &view.prompt else {
        panic!("the code is shown");
    };
    // The whole code, as the party made it: its address, the hash of its
    // key and the secret. In one piece, on two lines of the same length.
    let whole = join_code(Some("K7QMD-4XR2P"));
    assert_eq!(code.code, whole.to_code().as_str());
    assert_eq!(code.code.len(), 56, "a name of 17 characters");
    assert_eq!(code.lines().len(), 2);
    assert!(code.lines().iter().all(|line| line.len() == 28));
    assert_eq!(code.lines().concat(), code.code);
    assert_eq!(code.expires, "7 days");
    // One sentence in ordinary words: how often, and until when.
    assert_eq!(code.validity, "Works once, until 21 Mar 2026 12:00.");
    assert_eq!(code.role, RoleId(EVERYONE));
    // The link is the same thing in another spelling, for the QR code.
    assert_eq!(code.link, whole.to_uri().as_str());
    assert!(
        code.link
            .starts_with("parties://night.example.org:7800/j/K7QMD-4XR2P#h=")
    );
    assert_eq!(view.admin.pages[&1].handles.id(code.id), Some(big));
    // Its text and its link can be copied from the dialog.
    assert!(matches!(
        &admin(&mut view, &sources, AdminCommand::CopyNewJoinCode)[..],
        [Effect::Copy { text, .. }] if text == whole.to_code().as_str()
    ));
    go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(view.prompt, None);
}

// --- The user's own state ---

#[test]
fn a_presence_goes_to_every_connected_party() {
    let mut lost = party_data("Old Guild");
    lost.connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::ZERO,
    };
    let sources = sources(vec![
        (1, "Night Shift", Some(party_data("Night Shift"))),
        (2, "Cinema Sunday", Some(party_data("Cinema Sunday"))),
        (3, "Old Guild", Some(lost)),
    ]);
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Presence);

    let effects = go(
        &mut view,
        &sources,
        Command::SetPresence(Presence::DoNotDisturb),
    );
    assert_eq!(view.open_menu, None);
    // "Do not disturb" is kept in the client database first.
    let Some((Effect::SaveSettings(saved), requests)) = effects.split_first() else {
        panic!("the choice is kept: {effects:?}");
    };
    assert!(saved.app.do_not_disturb);
    let sent = |requests: &[Effect]| -> Vec<(u64, PartyRequest)> {
        requests
            .iter()
            .map(|effect| match effect {
                Effect::Request(ask) => (ask.party, ask.request.clone()),
                other => panic!("a request was expected, not {other:?}"),
            })
            .collect()
    };
    let wanted = PartyRequest::SetPresence(v2::SetPresence {
        presence: v2::Presence::DoNotDisturb as i32,
    });
    assert_eq!(sent(requests), [(1, wanted.clone()), (2, wanted.clone())]);

    // Kept, it is told to a party each time the client is signed in to
    // it: the one that was reconnecting, and not the two that stayed.
    let mut kept = sources.clone();
    kept.client.settings.app.do_not_disturb = true;
    let mut back = kept.clone();
    let lost = back
        .sessions
        .iter_mut()
        .find(|session| session.party == Some(3))
        .expect("the third party");
    lost.data.connection = party_data("Old Guild").connection;
    let effects = sessions_changed(&mut view, &kept.sessions, &back, NOW);
    assert_eq!(sent(&effects), [(3, wanted)]);
    assert!(sessions_changed(&mut view, &back.sessions, &back, NOW).is_empty());
    // Without it, a connect tells nothing.
    assert!(
        sessions_changed(
            &mut view,
            &sources.sessions,
            &{
                let mut plain = back.clone();
                plain.client.settings.app.do_not_disturb = false;
                plain
            },
            NOW
        )
        .is_empty()
    );

    // "Online" takes it back.
    let effects = go(&mut view, &kept, Command::SetPresence(Presence::Online));
    assert!(matches!(
        effects.first(),
        Some(Effect::SaveSettings(saved)) if !saved.app.do_not_disturb
    ));
}

#[test]
fn renaming_in_place_sets_a_nickname_or_takes_it_away() {
    let mut sources = one_party();
    let mut view = on_party();
    view.party_menu_open = true;
    go(&mut view, &sources, Command::StartRename);
    assert_eq!(view.renaming.as_deref(), Some("Mila"));
    assert!(!view.party_menu_open);

    // The same name, and an empty one, keep the name.
    assert!(go(&mut view, &sources, Command::CommitRename).is_empty());
    assert_eq!(view.renaming, None);
    view.renaming = Some("   ".to_owned());
    assert!(go(&mut view, &sources, Command::CommitRename).is_empty());

    view.renaming = Some(" Night Owl ".to_owned());
    let effects = go(&mut view, &sources, Command::CommitRename);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::SetNickname(v2::SetNickname {
            user_id: ME,
            nickname: "Night Owl".to_owned()
        })
    );
    assert_eq!(ask.then, Then::KeepNickname(Some("Night Owl".to_owned())));
    // The party took it: the record of the party keeps a copy.
    let more = settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::Done),
        },
        NOW,
    );
    assert_eq!(
        more,
        [Effect::SaveNickname {
            party: 1,
            nickname: Some("Night Owl".to_owned())
        }]
    );
    write_through(&mut sources, &more);
    assert_eq!(
        sources.client.parties[0].nickname.as_deref(),
        Some("Night Owl")
    );

    // Going back to the display name takes the nickname away.
    let mut nicknamed = member(ME, "Mila");
    nicknamed.nickname = "Night Owl".to_owned();
    data(&mut sources).members = table(vec![nicknamed], |member| member.user_id);
    go(&mut view, &sources, Command::StartRename);
    assert_eq!(view.renaming.as_deref(), Some("Night Owl"));
    view.renaming = Some("Mila".to_owned());
    let effects = go(&mut view, &sources, Command::CommitRename);
    assert_eq!(
        request(&effects).request,
        PartyRequest::SetNickname(v2::SetNickname {
            user_id: ME,
            nickname: String::new()
        })
    );
    go(&mut view, &sources, Command::StartRename);
    go(&mut view, &sources, Command::CancelRename);
    assert_eq!(view.renaming, None);
}

// --- Settings ---

#[test]
fn a_setting_is_written_and_shown_at_once() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");

    let effects = go(&mut view, &sources, Command::SetLight(LightId::Ember));
    let [Effect::SaveSettings(saved)] = &effects[..] else {
        panic!("the settings are saved");
    };
    assert_eq!(saved.appearance.light, stored::Light::Ember);
    write_through(&mut sources, &effects);
    assert_eq!(project(&sources, &view, NOW).light, LightId::Ember);
    // The same value again writes nothing.
    assert!(go(&mut view, &sources, Command::SetLight(LightId::Ember)).is_empty());

    let effects = go(&mut view, &sources, Command::CycleLight);
    write_through(&mut sources, &effects);
    assert_eq!(project(&sources, &view, NOW).light, LightId::Ember.next());

    for (command, check) in [
        (
            Command::SetBackdropBlur(false),
            (|settings| !settings.appearance.backdrop_blur) as fn(&Settings) -> bool,
        ),
        (Command::SetPreferredCodec(CodecChoice::Av1), |settings| {
            settings.video.codec == stored::CodecChoice::Av1
        }),
        (Command::SetShareAudio(false), |settings| {
            !settings.video.share_audio
        }),
        (
            Command::SetAppSwitch(AppSwitch::StartWithSystem, true),
            |settings| settings.app.start_with_system,
        ),
        (Command::SetShowChatImages(false), |settings| {
            !settings.appearance.show_chat_images
        }),
        (Command::EmojiUsed("\u{1f525}".to_owned()), |settings| {
            settings.app.recent_emoji == ["\u{1f525}"]
        }),
    ] {
        let effects = go(&mut view, &sources, command.clone());
        assert_eq!(effects.len(), 1, "{command:?}");
        write_through(&mut sources, &effects);
        assert!(check(&sources.client.settings), "{command:?}");
    }
    go(
        &mut view,
        &sources,
        Command::ShowSettingsPage(SettingsPage::Keys),
    );
    assert_eq!(view.settings_page, SettingsPage::Keys);
}

#[test]
fn the_sliders_are_saved_when_they_moved() {
    let mut sources = one_party();
    let view = ViewState::new(true, "Mila");
    let shown = project(&sources, &view, NOW);
    let mut owned = Owned::of(&shown);
    assert!(slider_settings(&sources, &view, &owned).is_empty());

    owned.sensitivity_db = -20;
    owned.output_volume = 350;
    owned.share_bitrate_mbps = 12;
    let effects = slider_settings(&sources, &view, &owned);
    // The sensitivity and the output volume are the engine's, which keeps
    // them itself; the bitrate is a row of the database.
    let [Effect::SetAudio(audio), Effect::SaveSettings(saved)] = &effects[..] else {
        panic!("the engine's settings and the database's were expected, not {effects:?}");
    };
    assert_eq!(sensitivity_db(audio.sensitivity), -20);
    assert_eq!(audio.output_volume, 2.0, "brought into its range");
    assert_eq!(saved.video.share_bitrate_kbps, 12_000);
    assert_eq!(
        saved.voice, sources.client.settings.voice,
        "the window does not write the engine's settings as well"
    );
    write_through(&mut sources, &effects);
    let voice = project(&sources, &view, NOW).voice;
    assert_eq!((voice.sensitivity_db, voice.output_volume), (-20, 200));
    // What the sliders show now is what the engine has: nothing moved.
    let owned = Owned::of(&project(&sources, &view, NOW));
    assert!(slider_settings(&sources, &view, &owned).is_empty());
    // A bitrate the slider only rounds is left as it is on record.
    sources.client.settings.video.share_bitrate_kbps = 7400;
    let mut owned = Owned::of(&project(&sources, &view, NOW));
    owned.share_bitrate_mbps = 7;
    assert!(slider_settings(&sources, &view, &owned).is_empty());
}

#[test]
fn the_display_name_goes_to_the_database_and_to_every_party() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");

    // An empty field is not a name: it gets the current one back.
    view.display_name = "   ".to_owned();
    assert!(go(&mut view, &sources, Command::CommitDisplayName).is_empty());
    assert_eq!(view.display_name, "Mila");
    // The same name writes nothing.
    assert!(go(&mut view, &sources, Command::CommitDisplayName).is_empty());

    view.display_name = " Mila K ".to_owned();
    let effects = go(&mut view, &sources, Command::CommitDisplayName);
    assert_eq!(view.display_name, "Mila K");
    assert_eq!(effects.len(), 2);
    write_through(&mut sources, &effects);
    assert_eq!(sources.client.settings.account.display_name, "Mila K");
    match &effects[1] {
        Effect::Request(ask) => assert_eq!(
            ask.request,
            PartyRequest::UpdateProfile(v2::UpdateProfile {
                display_name: Some("Mila K".to_owned()),
                picture_sha512: None,
            })
        ),
        other => panic!("a request was expected, not {other:?}"),
    }
}

#[test]
fn hotkeys_stay_in_the_window() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    go(
        &mut view,
        &sources,
        Command::CaptureHotkey(HotkeyAction::ToggleMute),
    );
    assert_eq!(view.hotkeys.capturing, Some(HotkeyAction::ToggleMute));
    let effects = go(
        &mut view,
        &sources,
        Command::SetHotkey(
            HotkeyAction::ToggleMute,
            Some(KeyChord::new([KeyName::Function(9)])),
        ),
    );
    assert!(effects.is_empty());
    assert_eq!(
        view.hotkeys
            .shortcut(HotkeyAction::ToggleMute)
            .unwrap()
            .keys,
        Some(KeyChord::new([KeyName::Function(9)]))
    );
    go(
        &mut view,
        &sources,
        Command::CaptureHotkey(HotkeyAction::ToggleCamera),
    );
    go(&mut view, &sources, Command::CancelHotkeyCapture);
    assert_eq!(view.hotkeys.capturing, None);
    go(&mut view, &sources, Command::ResetHotkeys);
    assert_eq!(view.hotkeys, crate::model::Hotkeys::defaults());
}

#[test]
fn a_capture_ends_with_its_page_and_a_clash_is_asked() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Settings;
    view.settings_page = SettingsPage::Hotkeys;
    let capture = |view: &mut ViewState, command: Command| {
        let before = (view.view, view.settings_page);
        go(view, &sources, command);
        capture_upkeep(view, before);
    };

    // A turn that stays on the page leaves the capture alone.
    capture(&mut view, Command::CaptureHotkey(HotkeyAction::ToggleMute));
    capture(&mut view, Command::ShowSettingsPage(SettingsPage::Hotkeys));
    assert_eq!(view.hotkeys.capturing, Some(HotkeyAction::ToggleMute));
    // Another page of Settings ends it, and so does another view.
    capture(
        &mut view,
        Command::ShowSettingsPage(SettingsPage::VoiceAndAudio),
    );
    assert_eq!(view.hotkeys.capturing, None);
    capture(&mut view, Command::ShowSettingsPage(SettingsPage::Hotkeys));
    capture(&mut view, Command::CaptureHotkey(HotkeyAction::ToggleMute));
    capture(&mut view, Command::ShowView(View::Home));
    assert_eq!(view.hotkeys.capturing, None);

    // Keys another action has: the capture ends in a question, which an
    // answer or a new capture takes away.
    capture(&mut view, Command::ShowView(View::Settings));
    capture(
        &mut view,
        Command::CaptureHotkey(HotkeyAction::ToggleCamera),
    );
    let clash = Command::HotkeyClash {
        action: HotkeyAction::ToggleCamera,
        holder: HotkeyAction::ToggleMute,
        keys: KeyChord::new([KeyName::Ctrl, KeyName::Shift, KeyName::Printed('M')]),
    };
    assert!(go(&mut view, &sources, clash.clone()).is_empty());
    assert_eq!(view.hotkeys.capturing, None);
    assert_eq!(
        view.hotkeys.clash.as_ref().map(|clash| clash.holder),
        Some(HotkeyAction::ToggleMute)
    );
    assert!(
        go(
            &mut view,
            &sources,
            Command::KeepHotkeyFor(HotkeyAction::ToggleCamera)
        )
        .is_empty()
    );
    assert_eq!(view.hotkeys.clash, None);
    go(&mut view, &sources, clash);
    go(
        &mut view,
        &sources,
        Command::CaptureHotkey(HotkeyAction::PushToMute),
    );
    assert_eq!(view.hotkeys.clash, None);
}

// --- Party settings ---

fn with_roles() -> Sources {
    let mut sources = one_party();
    let party = data(&mut sources);
    let mut moderator = role(101, "Moderator", 2, Permissions::KICK_MEMBERS);
    moderator.revision = 6;
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::VIEW_CHANNEL),
            moderator,
            role(102, "Regular", 1, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    let mut jonas = member(JONAS, "Jonas");
    jonas.role_ids = vec![101];
    party.members = table(vec![member(ME, "Mila"), jonas], |member| member.user_id);
    party.server_permissions = Permissions::ALL;
    sources
}

#[test]
fn opening_the_party_settings_fills_the_fields_and_loads_the_page() {
    let mut sources = with_roles();
    Arc::make_mut(&mut data(&mut sources).settings).description = "Late hours".to_owned();
    let mut view = on_party();
    view.open_menu = Some(VoiceBlockMenu::Presence);

    // The settings belong to the party in view.
    view.view = View::Home;
    assert!(
        go(
            &mut view,
            &sources,
            Command::ShowPartySettings(PartySettingsPage::Overview)
        )
        .is_empty()
    );
    assert_eq!(view.party_settings, None);
    view.view = View::Party(PartyId(1));

    let effects = go(
        &mut view,
        &sources,
        Command::ShowPartySettings(PartySettingsPage::Overview),
    );
    assert_eq!(view.party_settings, Some(PartySettingsPage::Overview));
    assert_eq!(view.open_menu, None);
    assert_eq!(
        (view.admin.name.as_str(), view.admin.description.as_str()),
        ("Night Shift", "Late hours")
    );
    assert_eq!(view.admin.channel_name, "Lobby");
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::FetchServerStats(v2::FetchServerStats {})
    );
    assert_eq!(ask.then, Then::KeepStats);

    // What the user typed stays when they turn the page.
    view.admin.name = "Night Shift 2".to_owned();
    let fetch = |page| Effect::Fetch {
        session: SessionKey(1),
        party: 1,
        page,
    };
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ShowPartySettings(PartySettingsPage::JoinCodes)
        ),
        [fetch(Page::JoinCodes)]
    );
    assert_eq!(view.admin.name, "Night Shift 2");
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ShowPartySettings(PartySettingsPage::AuditLog)
        ),
        [fetch(Page::Audit { before: 0 }), fetch(Page::Bans)]
    );
    // A small party's members are all in the session's mirror.
    assert!(
        go(
            &mut view,
            &sources,
            Command::ShowPartySettings(PartySettingsPage::Members)
        )
        .is_empty()
    );
    data(&mut sources).members_partial = true;
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::ShowPartySettings(PartySettingsPage::Members)
        ),
        [fetch(Page::Members { after: 0 })]
    );
    go(&mut view, &sources, Command::ClosePartySettings);
    assert_eq!(view.party_settings, None);
}

#[test]
fn the_party_profile_sends_only_what_changed() {
    let sources = with_roles();
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ShowPartySettings(PartySettingsPage::Overview),
    );

    assert!(admin(&mut view, &sources, AdminCommand::CommitPartyProfile).is_empty());
    // A party keeps its name when the field is emptied.
    view.admin.name = "  ".to_owned();
    assert!(admin(&mut view, &sources, AdminCommand::CommitPartyProfile).is_empty());
    assert_eq!(view.admin.name, "Night Shift");

    // The bound is the protocol's: what the party takes is what is sent.
    let longest = parties_proto::limits::MAX_DESCRIPTION_CHARS;
    view.admin.description = "x".repeat(longest + 60);
    let effects = admin(&mut view, &sources, AdminCommand::CommitPartyProfile);
    match &request(&effects).request {
        PartyRequest::UpdateServerSettings(update) => {
            assert_eq!(update.base_revision, 3);
            assert_eq!(update.name, None);
            assert_eq!(update.description.as_ref().map(String::len), Some(longest));
        }
        other => panic!("an update of the settings was expected, not {other:?}"),
    }
    assert_eq!(view.admin.description.len(), longest);
}

#[test]
fn a_role_is_edited_as_a_draft_and_saved_as_what_changed() {
    let sources = with_roles();
    let mut view = on_party();

    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(101)));
    admin(
        &mut view,
        &sources,
        AdminCommand::SetRolePermission(Permissions::BAN_MEMBERS, true),
    );
    admin(
        &mut view,
        &sources,
        AdminCommand::SetRoleColor(RoleColor::Teal),
    );
    admin(&mut view, &sources, AdminCommand::SetRoleHoisted(true));
    // The name field edits the draft too.
    view.admin.role_name_typed = Some(" Guardian ".to_owned());
    assert!(project(&sources, &view, NOW).party_admin.roles.unsaved());

    let effects = admin(&mut view, &sources, AdminCommand::SaveRole);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::UpdateRole(v2::UpdateRole {
            role_id: 101,
            base_revision: 6,
            name: Some("Guardian".to_owned()),
            color: Some(0x002B_B5A8),
            permissions: Some((Permissions::KICK_MEMBERS | Permissions::BAN_MEMBERS).bits()),
            limits: None,
            hoisted: Some(true),
            mentionable: None,
            requires_hardware_key: None,
        })
    );
    assert_eq!(ask.failed, "Could not save the role Moderator.");
    assert_eq!(view.admin.role_draft.as_ref().unwrap().name, "Guardian");

    // Dropping the changes puts the role back as the party has it.
    admin(&mut view, &sources, AdminCommand::ResetRole);
    assert!(!project(&sources, &view, NOW).party_admin.roles.unsaved());
    assert!(admin(&mut view, &sources, AdminCommand::SaveRole).is_empty());
}

#[test]
fn everyone_keeps_its_name_and_its_looks() {
    let sources = with_roles();
    let mut view = on_party();
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectRole(RoleId(EVERYONE)),
    );
    admin(
        &mut view,
        &sources,
        AdminCommand::SetRoleColor(RoleColor::Red),
    );
    admin(&mut view, &sources, AdminCommand::SetRoleMentionable(true));
    view.admin.role_name_typed = Some("nobody".to_owned());
    admin(
        &mut view,
        &sources,
        AdminCommand::SetRolePermission(Permissions::VIEW_CHANNEL, false),
    );
    let effects = admin(&mut view, &sources, AdminCommand::SaveRole);
    match &request(&effects).request {
        PartyRequest::UpdateRole(update) => {
            assert_eq!(update.role_id, EVERYONE);
            assert_eq!(
                (update.name.as_ref(), update.color, update.mentionable),
                (None, None, None)
            );
            assert_eq!(update.permissions, Some(0));
        }
        other => panic!("an update of the role was expected, not {other:?}"),
    }
    // The owner's row is not a role anyone edits.
    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(0)));
    assert_eq!(view.admin.role_draft.as_ref().unwrap().id, RoleId(EVERYONE));
}

#[test]
fn a_new_role_goes_into_the_editor_and_a_role_is_deleted_after_a_question() {
    let sources = with_roles();
    let mut view = on_party();
    let effects = admin(&mut view, &sources, AdminCommand::NewRole);
    let ask = request(&effects);
    assert!(matches!(&ask.request, PartyRequest::CreateRole(create) if create.name == "New role"));
    settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::Role(role(103, "New role", 1, Permissions::EMPTY))),
        },
        NOW,
    );
    assert_eq!(view.admin.role_draft.as_ref().unwrap().id, RoleId(103));

    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(101)));
    admin(&mut view, &sources, AdminCommand::DeleteRole);
    match &view.prompt {
        Some(Prompt::Confirm(confirm)) => {
            assert_eq!(confirm.title, "Delete Moderator?");
            assert_eq!(
                confirm.body,
                "Its 1 holder keeps Regular. Channels lose the overrides they have for it."
            );
        }
        other => panic!("a question was expected, not {other:?}"),
    }
    view.admin.role_filter = Some(RoleId(101));
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        request(&effects).request,
        PartyRequest::DeleteRole(v2::DeleteRole { role_id: 101 })
    );
    assert_eq!(
        (view.admin.role_draft.as_ref(), view.admin.role_filter),
        (None, None)
    );

    // `everyone` is never deleted.
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectRole(RoleId(EVERYONE)),
    );
    admin(&mut view, &sources, AdminCommand::DeleteRole);
    assert_eq!(view.prompt, None);
}

#[test]
fn taking_a_role_from_a_holder_is_a_request() {
    let sources = with_roles();
    let mut view = on_party();
    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(101)));
    let effects = admin(
        &mut view,
        &sources,
        AdminCommand::RemoveRoleHolder(UserId(JONAS)),
    );
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::RevokeRole(v2::RevokeRole {
            user_id: JONAS,
            role_id: 101
        })
    );
    assert_eq!(ask.failed, "Could not take the role Moderator from Jonas.");
    // Someone who does not hold it has nothing taken.
    assert!(
        admin(
            &mut view,
            &sources,
            AdminCommand::RemoveRoleHolder(UserId(ME))
        )
        .is_empty()
    );
}

#[test]
fn the_filters_of_the_members_page_are_the_windows() {
    let sources = with_roles();
    let mut view = on_party();
    admin(
        &mut view,
        &sources,
        AdminCommand::ToggleMemberMenu(UserId(JONAS)),
    );
    assert_eq!(view.admin.member_menu, Some(JONAS));
    admin(
        &mut view,
        &sources,
        AdminCommand::SetMemberFilter(MemberFilter::Offline),
    );
    assert_eq!(
        (view.admin.member_filter, view.admin.member_menu),
        (MemberFilter::Offline, None)
    );

    // Role after role, then back to any role.
    let mut seen = Vec::new();
    for _ in 0..3 {
        admin(&mut view, &sources, AdminCommand::CycleMemberRoleFilter);
        seen.push(view.admin.role_filter);
    }
    assert_eq!(seen, [Some(RoleId(101)), Some(RoleId(102)), None]);

    admin(
        &mut view,
        &sources,
        AdminCommand::ToggleMemberMenu(UserId(JONAS)),
    );
    let effects = admin(
        &mut view,
        &sources,
        AdminCommand::SetServerMute(UserId(JONAS), true),
    );
    assert_eq!(view.admin.member_menu, None);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::ServerMute(v2::ServerMute {
            user_id: JONAS,
            muted: true
        })
    );
    assert_eq!(ask.failed, "Could not mute Jonas.");
    admin(
        &mut view,
        &sources,
        AdminCommand::SetCodeFilter(CodeFilter::Mine),
    );
    admin(
        &mut view,
        &sources,
        AdminCommand::SetAuditFilter(AuditFilter::Only(crate::model::AuditCategory::Roles)),
    );
    assert_eq!(view.admin.code_filter, CodeFilter::Mine);
}

#[test]
fn members_are_loaded_page_by_page() {
    let mut sources = with_roles();
    data(&mut sources).members_partial = true;
    let mut view = on_party();
    let fetch = |after| Effect::Fetch {
        session: SessionKey(1),
        party: 1,
        page: Page::Members { after },
    };
    assert_eq!(
        admin(&mut view, &sources, AdminCommand::LoadMoreMembers),
        [fetch(0)]
    );

    let page = |ids: &[u64], reached_end| Outcome::Fetched {
        party: 1,
        kind: PageKind::Members,
        result: Ok(Rows::Members {
            after: 0,
            page: v2::MemberPage {
                members: ids.iter().map(|id| member(*id, "Paged")).collect(),
                reached_end,
            },
        }),
    };
    settle(&mut view, &sources, page(&[20, 21, 25], false), NOW);
    assert_eq!(view.admin.pages[&1].members.len(), 3);
    assert_eq!(
        admin(&mut view, &sources, AdminCommand::LoadMoreMembers),
        [fetch(25)]
    );
    settle(&mut view, &sources, page(&[26], true), NOW);
    assert_eq!(view.admin.pages[&1].members.len(), 4);
    // The last page has arrived.
    assert!(admin(&mut view, &sources, AdminCommand::LoadMoreMembers).is_empty());
}

#[test]
fn a_list_the_party_refused_is_said_to_be_refused_until_it_comes() {
    let sources = with_roles();
    let mut view = on_party();
    let refused = |view: &ViewState| project(&sources, view, NOW).party.access.refused;
    settle(
        &mut view,
        &sources,
        Outcome::Fetched {
            party: 1,
            kind: PageKind::Bans,
            result: Err(denied()),
        },
        NOW,
    );
    assert_eq!(refused(&view), [PartySettingsPage::Bans]);
    assert!(view.toasts.is_empty(), "a refused list is no error");
    settle(
        &mut view,
        &sources,
        Outcome::Fetched {
            party: 1,
            kind: PageKind::Bans,
            result: Ok(Rows::Bans(v2::BanPage::default())),
        },
        NOW,
    );
    assert!(refused(&view).is_empty());
}

#[test]
fn the_settings_open_only_a_page_the_permissions_open() {
    let mut sources = with_roles();
    data(&mut sources).server_permissions = Permissions::VIEW_AUDIT_LOG;
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ShowPartySettings(PartySettingsPage::Roles),
    );
    assert_eq!(view.party_settings, Some(PartySettingsPage::AuditLog));
    // A page whose permission goes while it is open gives way.
    data(&mut sources).server_permissions = Permissions::EMPTY;
    assert_eq!(project(&sources, &view, NOW).party_settings, None);
    // Without a page there are no settings.
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::ShowPartySettings(PartySettingsPage::Overview),
    );
    assert_eq!(view.party_settings, None);
}
#[test]
fn a_join_code_is_revoked_by_the_identifier_its_handle_stands_for() {
    let sources = with_roles();
    let mut view = on_party();
    let big = u64::from(u32::MAX) + 77;
    settle(
        &mut view,
        &sources,
        Outcome::Fetched {
            party: 1,
            kind: PageKind::JoinCodes,
            result: Ok(Rows::JoinCodes(v2::JoinCodePage {
                join_codes: vec![
                    v2::JoinCode {
                        id: 5,
                        ..v2::JoinCode::default()
                    },
                    v2::JoinCode {
                        id: big,
                        ..v2::JoinCode::default()
                    },
                ],
                reached_end: true,
            })),
        },
        NOW,
    );
    let rows = project(&sources, &view, NOW).party_admin.join_codes.codes;
    assert_eq!(rows.len(), 2);
    // Newest first, whatever order the page had.
    let handle = rows[0].id;
    assert_eq!(view.admin.pages[&1].handles.id(handle), Some(big));

    let effects = admin(&mut view, &sources, AdminCommand::RevokeJoinCode(handle));
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::RevokeJoinCode(v2::RevokeJoinCode { join_code_id: big })
    );
    assert_eq!(ask.then, Then::Refetch(PageKind::JoinCodes));
    let more = settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::Done),
        },
        NOW,
    );
    assert_eq!(
        more,
        [Effect::Fetch {
            session: SessionKey(1),
            party: 1,
            page: Page::JoinCodes
        }]
    );
    // A handle nobody gave out revokes nothing.
    assert!(admin(&mut view, &sources, AdminCommand::RevokeJoinCode(9999)).is_empty());
    assert!(admin(&mut view, &sources, AdminCommand::Unban(9999)).is_empty());
}

#[test]
fn a_code_made_on_the_page_is_shown_in_its_panel() {
    let sources = with_roles();
    let mut view = on_party();
    admin(&mut view, &sources, AdminCommand::CreateJoinCode);
    let effects = admin(&mut view, &sources, AdminCommand::MakeJoinCode);
    let ask = request(&effects);
    let more = settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::JoinCode(v2::CreateJoinCodeResult {
                join_code: Some(v2::JoinCode {
                    id: 31,
                    role_ids: vec![102],
                    max_uses: 3,
                    ..v2::JoinCode::default()
                }),
                code: created_code("B9RLC-5WD7N"),
            })),
        },
        NOW,
    );
    assert_eq!(more.len(), 1, "the list is read again");
    let created = view.admin.created.clone().expect("the panel is open");
    assert_eq!(created.role, RoleId(102));
    // A code that is not single-use says what holds for it: how often.
    assert_eq!(created.validity, "Works 3 times.");
    assert_eq!(view.prompt, None);
    // Revoking it closes its panel.
    admin(
        &mut view,
        &sources,
        AdminCommand::RevokeJoinCode(created.id),
    );
    assert_eq!(view.admin.created, None);
}

#[test]
fn the_audit_log_grows_towards_the_past() {
    let sources = with_roles();
    let mut view = on_party();
    let entry = |id| v2::AuditEntry {
        id,
        ..v2::AuditEntry::default()
    };
    let page = |before, ids: &[u64], reached_end| Outcome::Fetched {
        party: 1,
        kind: PageKind::Audit,
        result: Ok(Rows::Audit {
            before,
            page: v2::AuditPage {
                entries: ids.iter().map(|id| entry(*id)).collect(),
                reached_end,
            },
        }),
    };
    assert!(admin(&mut view, &sources, AdminCommand::LoadOlderAudit).is_empty());
    settle(&mut view, &sources, page(0, &[90, 80, 70], false), NOW);
    assert_eq!(
        admin(&mut view, &sources, AdminCommand::LoadOlderAudit),
        [Effect::Fetch {
            session: SessionKey(1),
            party: 1,
            page: Page::Audit { before: 70 }
        }]
    );
    settle(&mut view, &sources, page(70, &[60, 50], true), NOW);
    let ids: Vec<_> = view.admin.pages[&1]
        .audit
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, [90, 80, 70, 60, 50]);
    assert!(admin(&mut view, &sources, AdminCommand::LoadOlderAudit).is_empty());
    // The newest page again replaces what was loaded.
    settle(&mut view, &sources, page(0, &[95, 90], false), NOW);
    assert_eq!(view.admin.pages[&1].audit.len(), 2);
}

#[test]
fn a_list_the_user_may_not_read_is_empty_and_another_failure_is_said() {
    let sources = with_roles();
    let mut view = on_party();
    let failed = |error| Outcome::Fetched {
        party: 1,
        kind: PageKind::Bans,
        result: Err(error),
    };
    settle(&mut view, &sources, failed(denied()), NOW);
    assert!(view.toasts.is_empty());
    assert!(view.admin.pages[&1].bans_loaded);
    settle(&mut view, &sources, failed(RequestError::TimedOut), NOW);
    assert_eq!(
        texts(&view),
        [(
            "Could not load the bans. The party did not answer in time.",
            ToastKind::Failed
        )]
    );
}

#[test]
fn a_ban_is_lifted_by_its_identifier() {
    let sources = with_roles();
    let mut view = on_party();
    let big = u64::from(u32::MAX) + 3;
    settle(
        &mut view,
        &sources,
        Outcome::Fetched {
            party: 1,
            kind: PageKind::Bans,
            result: Ok(Rows::Bans(v2::BanPage {
                bans: vec![v2::Ban {
                    id: big,
                    ..v2::Ban::default()
                }],
                reached_end: true,
            })),
        },
        NOW,
    );
    let handle = project(&sources, &view, NOW).party_admin.bans[0].id;
    let effects = admin(&mut view, &sources, AdminCommand::Unban(handle));
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::UnbanMember(v2::UnbanMember { ban_id: big })
    );
    assert_eq!(ask.then, Then::Refetch(PageKind::Bans));
}

#[test]
fn the_channel_editor_follows_the_channel_and_saves_what_changed() {
    let mut sources = with_roles();
    let mut lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    lobby.topic = "Come in".to_owned();
    lobby.revision = 5;
    data(&mut sources).channels = table(
        vec![lobby, channel(GENERAL, ChannelKind::Text, "general")],
        |channel| channel.id,
    );
    let mut view = on_party();

    // From the menu of a channel straight to its settings.
    view.channel_menu = Some(AdminChannel::Text(ChannelId(GENERAL)));
    go(
        &mut view,
        &sources,
        Command::ShowChannelSettings(AdminChannel::Text(ChannelId(GENERAL))),
    );
    assert_eq!(view.channel_menu, None);
    assert_eq!(view.party_settings, Some(PartySettingsPage::Channels));
    assert_eq!(
        view.admin.channel,
        Some(AdminChannel::Text(ChannelId(GENERAL)))
    );
    assert_eq!(view.admin.channel_name, "general");

    view.admin.override_target = Some(RoleId(101));
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectAdminChannel(AdminChannel::Voice(RoomId(LOBBY))),
    );
    assert_eq!(
        (
            view.admin.channel_name.as_str(),
            view.admin.channel_topic.as_str()
        ),
        ("Lobby", "Come in")
    );
    assert_eq!(view.admin.override_target, None);
    // A channel that is gone is not selected.
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectAdminChannel(AdminChannel::Voice(RoomId(4040))),
    );
    assert_eq!(view.admin.channel, Some(AdminChannel::Voice(RoomId(LOBBY))));

    assert!(admin(&mut view, &sources, AdminCommand::CommitChannel).is_empty());
    view.admin.channel_name = "  ".to_owned();
    view.admin.channel_topic = " Doors open ".to_owned();
    let effects = admin(&mut view, &sources, AdminCommand::CommitChannel);
    assert_eq!(
        view.admin.channel_name, "Lobby",
        "an empty name gets the name back"
    );
    assert_eq!(
        request(&effects).request,
        PartyRequest::UpdateChannel(v2::UpdateChannel {
            channel_id: LOBBY,
            base_revision: 5,
            name: None,
            topic: Some("Doors open".to_owned()),
            ..v2::UpdateChannel::default()
        })
    );
}

#[test]
fn an_override_is_sent_as_it_is_set_and_deleted_when_nothing_is_left() {
    let mut sources = with_roles();
    let mut view = on_party();
    view.admin.channel = Some(AdminChannel::Voice(RoomId(LOBBY)));

    // A role is added to the overrides of the channel through the dialog
    // that picks one, and shown.
    admin(&mut view, &sources, AdminCommand::AddOverrideRole);
    assert!(go(&mut view, &sources, Command::Pick(101)).is_empty());
    assert_eq!(view.admin.override_target, Some(RoleId(101)));
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectOverrideRole(RoleId(EVERYONE)),
    );
    assert_eq!(view.admin.override_target, Some(RoleId(EVERYONE)));
    // A role that has no overrides there cannot be shown.
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectOverrideRole(RoleId(102)),
    );
    assert_eq!(view.admin.override_target, Some(RoleId(EVERYONE)));
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectOverrideRole(RoleId(101)),
    );

    let effects = admin(
        &mut view,
        &sources,
        AdminCommand::SetOverride(Permissions::SPEAK, OverrideState::Deny),
    );
    assert_eq!(
        request(&effects).request,
        PartyRequest::SetOverwrite(v2::SetOverwrite {
            channel_id: LOBBY,
            base_revision: 1,
            overwrite: Some(v2::Overwrite {
                target: Some(Target::RoleId(101)),
                allow: 0,
                deny: Permissions::SPEAK.bits(),
            }),
        })
    );
    // Leaving something to the role that already is left to it sends
    // nothing.
    assert!(
        admin(
            &mut view,
            &sources,
            AdminCommand::SetOverride(Permissions::CONNECT, OverrideState::Inherit)
        )
        .is_empty()
    );

    // The party has the override now; taking its last bit away deletes it.
    let mut lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    lobby.revision = 2;
    lobby.overwrites = vec![v2::Overwrite {
        target: Some(Target::RoleId(101)),
        allow: 0,
        deny: Permissions::SPEAK.bits(),
    }];
    data(&mut sources).channels = table(vec![lobby], |channel| channel.id);
    let effects = admin(
        &mut view,
        &sources,
        AdminCommand::SetOverride(Permissions::SPEAK, OverrideState::Inherit),
    );
    assert_eq!(
        request(&effects).request,
        PartyRequest::DeleteOverwrite(v2::DeleteOverwrite {
            channel_id: LOBBY,
            base_revision: 2,
            target: Some(delete_overwrite::Target::RoleId(101)),
        })
    );
    // The role stays in the list with nothing overridden.
    assert!(view.admin.extra_overrides.contains(&RoleId(101)));
}

// --- Sessions that change ---

#[test]
fn a_session_the_party_ended_is_said_once_and_the_window_goes_home() {
    let before = one_party();
    let mut after = one_party();
    data(&mut after).connection =
        ConnectionState::Disconnected(DisconnectReason::Removed(Removal {
            kind: RemovalKind::Kicked,
            reason: "bye".to_owned(),
            ban_expires_at_ms: 0,
        }));
    let mut view = on_party();
    view.party_settings = Some(PartySettingsPage::Roles);

    let effects = sessions_changed(&mut view, &before.sessions, &after, NOW);
    assert_eq!(
        effects,
        [Effect::Disconnect {
            session: SessionKey(1)
        }]
    );
    assert_eq!(
        texts(&view),
        // The reason the party gave is said to the member it removed.
        [(
            "You were removed from Night Shift. Reason: bye",
            ToastKind::Failed
        )]
    );
    assert_eq!((view.view, view.front), (View::Home, None));
    assert_eq!(view.party_settings, None);
    assert!(view.unreachable.contains(&1));

    // Seen again in the same state, it is not said again.
    assert!(sessions_changed(&mut view, &after.sessions, &after, NOW).is_empty());
    assert_eq!(view.toasts.len(), 1);
}

#[test]
fn a_key_that_changed_while_reconnecting_opens_its_dialog() {
    let before = one_party();
    let mut after = one_party();
    data(&mut after).connection = ConnectionState::Disconnected(DisconnectReason::KeyChanged {
        presented: key(2).fingerprint(),
    });
    // The party is a saved one: its key was pinned on a day.
    after.client.parties[0].pinned_ms = Some(1_773_446_400_000);
    let mut view = on_party();
    sessions_changed(&mut view, &before.sessions, &after, NOW);
    assert!(view.toasts.is_empty());
    match &view.trust.as_ref().expect("the dialog is open").kind {
        TrustKind::KeyChanged {
            known,
            trusted_since,
            presented,
        } => {
            assert_eq!(known, &key(1).fingerprint().words().to_string());
            assert_eq!(presented, &key(2).fingerprint().words().to_string());
            assert_eq!(trusted_since, "14 Mar 2026");
        }
        other => panic!("a changed key was expected, not {other:?}"),
    }
}

#[test]
fn a_session_the_user_ended_says_nothing() {
    let before = one_party();
    let mut after = one_party();
    data(&mut after).connection = ConnectionState::Disconnected(DisconnectReason::Local);
    let mut view = on_party();
    sessions_changed(&mut view, &before.sessions, &after, NOW);
    assert!(view.toasts.is_empty());
    assert_eq!(view.view, View::Home);

    // A session that is simply gone leaves the party view as well.
    let mut view = on_party();
    let gone = sources(vec![(1, "Night Shift", None)]);
    assert!(sessions_changed(&mut view, &before.sessions, &gone, NOW).is_empty());
    assert_eq!((view.view, view.front), (View::Home, None));
}

#[test]
fn a_session_that_reconnects_changes_nothing_in_the_view() {
    let mut before = one_party();
    data(&mut before).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::ZERO,
    };
    let after = one_party();
    let mut view = on_party();
    let was = view.clone();
    assert!(sessions_changed(&mut view, &before.sessions, &after, NOW).is_empty());
    assert_eq!(view, was);
}

// --- The first run ---

#[test]
fn the_first_run_makes_a_key_on_this_device() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(false, "");
    assert_eq!(view.onboarding, Some(first_step()));

    // A name is needed.
    assert!(go(&mut view, &sources, Command::CreateIdentity).is_empty());
    let Some(Onboarding::Create(create)) = &mut view.onboarding else {
        panic!("the first step is open");
    };
    create.name = " Mila ".to_owned();
    assert_eq!(
        go(&mut view, &sources, Command::CreateIdentity),
        [Effect::CreateIdentity {
            name: "Mila".to_owned()
        }]
    );

    let words: Vec<String> = (0..12).map(|n| format!("word{n}")).collect();
    settle(
        &mut view,
        &sources,
        Outcome::IdentityCreated {
            words: words.clone(),
        },
        NOW,
    );
    assert_eq!(
        view.onboarding,
        Some(Onboarding::Backup(crate::model::BackupPhrase {
            words: words.clone(),
            written: false,
            in_passkey: false,
        }))
    );
    assert!(matches!(
        &go(&mut view, &sources, Command::CopyRecoveryPhrase)[..],
        [Effect::Copy { text, .. }] if *text == words.join(" ")
    ));
    // The phrase is left behind only once the user says they wrote it down.
    go(&mut view, &sources, Command::FinishBackup);
    assert!(view.onboarding.is_some());
    go(&mut view, &sources, Command::SetPhraseWritten(true));
    go(&mut view, &sources, Command::FinishBackup);
    assert_eq!((view.onboarding.as_ref(), view.view), (None, View::Home));
}

#[test]
fn an_identity_comes_back_from_its_phrase() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(false, "");
    go(&mut view, &sources, Command::ShowRestore);
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        panic!("the restore step is open");
    };
    restore.phrase = "amber vessel".to_owned();
    assert!(go(&mut view, &sources, Command::RestoreIdentity).is_empty());
    assert!(matches!(
        &view.onboarding,
        Some(Onboarding::Restore(restore))
            if restore.error.as_deref() == Some("A recovery phrase has 12 words.")
    ));

    let phrase = "a b c d e f g h i j k l";
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        unreachable!();
    };
    restore.phrase = phrase.to_owned();
    // The phrase is read first; nothing is stored.
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        [Effect::CheckPhrase {
            phrase: phrase.to_owned()
        }]
    );
    // The words are not a key: the step says so.
    let words: Vec<String> = phrase.split(' ').map(str::to_owned).collect();
    settle(
        &mut view,
        &sources,
        Outcome::PhraseChecked {
            words: words.clone(),
            read: Err("Word 1 is not a word of a recovery phrase.".to_owned()),
        },
        NOW,
    );
    assert!(matches!(
        &view.onboarding,
        Some(Onboarding::Restore(restore)) if restore.error.is_some()
    ));
    assert!(view.toasts.is_empty());

    // A key file is chosen in a dialog of the shell: it asks for nothing
    // here. The passkey and the hardware key have tests of their own
    // (`key_tests`).
    go(
        &mut view,
        &sources,
        Command::SetRestoreMethod(RestoreMethod::KeyFile),
    );
    assert!(go(&mut view, &sources, Command::RestoreIdentity).is_empty());
    go(
        &mut view,
        &sources,
        Command::SetRestoreMethod(RestoreMethod::Phrase),
    );

    // The words make a key: its fingerprint is shown, and the next press
    // stores it.
    settle(
        &mut view,
        &sources,
        Outcome::PhraseChecked {
            words,
            read: Ok("71:08:BB:6E:20:91:4F:3A".to_owned()),
        },
        NOW,
    );
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        unreachable!();
    };
    assert_eq!(restore.found(), Some("71:08:BB:6E:20:91:4F:3A"));
    // Two words swapped are another phrase: it is read again.
    restore.phrase = "b a c d e f g h i j k l".to_owned();
    assert!(matches!(
        go(&mut view, &sources, Command::RestoreIdentity).as_slice(),
        [Effect::CheckPhrase { .. }]
    ));
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        unreachable!();
    };
    restore.phrase = phrase.to_owned();
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        [Effect::RestoreIdentity {
            phrase: phrase.to_owned()
        }]
    );

    settle(&mut view, &sources, Outcome::IdentityRestored, NOW);
    assert_eq!((view.onboarding.as_ref(), view.view), (None, View::Home));
    // Back and forth between the two first steps.
    let mut view = ViewState::new(false, "");
    go(&mut view, &sources, Command::ShowRestore);
    go(&mut view, &sources, Command::BackToCreate);
    assert_eq!(view.onboarding, Some(first_step()));
}

/// "Enter your recovery phrase": the key on record is missing from the
/// keystore. The phrase goes to the key on record, with no other question;
/// "Use another identity" asks first and says what is lost.
#[test]
fn a_missing_key_takes_its_phrase_and_another_identity_asks_first() {
    let sources = one_party();
    let mut view = on_party();
    view.onboarding = Some(Onboarding::Restore(RestoreIdentity::missing(
        "71:08:BB:6E:20:91:4F:3A".to_owned(),
    )));
    let phrase = "a b c d e f g h i j k l";
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        unreachable!();
    };
    restore.phrase = phrase.to_owned();
    assert_eq!(
        go(&mut view, &sources, Command::RestoreIdentity),
        [Effect::RestoreSecret {
            phrase: phrase.to_owned()
        }]
    );
    settle(
        &mut view,
        &sources,
        Outcome::IdentityFailed("This phrase is of another key.".to_owned()),
        NOW,
    );
    assert!(matches!(
        &view.onboarding,
        Some(Onboarding::Restore(restore)) if restore.error.as_deref() == Some("This phrase is of another key.")
    ));

    // "Use another identity" asks, and says what is lost.
    assert!(go(&mut view, &sources, Command::UseAnotherIdentity).is_empty());
    let Some(Prompt::Confirm(confirm)) = view.prompt.clone() else {
        panic!("a question, not {:?}", view.prompt);
    };
    assert_eq!(confirm.action, ConfirmAction::RemoveIdentity);
    assert_eq!(confirm.title, "Use another identity?");
    assert!(confirm.body.contains("removed from this device"));
    assert!(confirm.body.contains("membership of every party"));
    assert!(confirm.body.contains("recovery phrase"));
    assert_eq!(confirm.accept, "Remove my key");
    assert_eq!(
        go(&mut view, &sources, Command::AcceptPrompt),
        [Effect::RemoveIdentity]
    );
    settle(&mut view, &sources, Outcome::IdentityRemoved(Ok(())), NOW);
    assert_eq!(view.onboarding, Some(first_step()));
    assert_eq!((view.view, view.front), (View::Home, None));

    // Without an identity there is nothing to remove.
    let mut view = ViewState::new(false, "");
    let mut none = one_party();
    none.client.identity = None;
    assert!(go(&mut view, &none, Command::UseAnotherIdentity).is_empty());
    assert_eq!(view.prompt, None);
}

// --- What the toolkit holds ---

#[test]
fn what_the_user_typed_is_taken_and_what_routing_changed_is_kept() {
    let sources = one_party();
    let mut view = on_party();
    let mut seen = Owned::of(&project(&sources, &view, NOW));

    // The user types into the composer and the search field.
    let mut now = seen.clone();
    now.draft = "hello".to_owned();
    now.member_search = "jo".to_owned();
    view.absorb(&mut seen, now.clone());
    assert_eq!(
        (view.draft.as_str(), view.member_search.as_str()),
        ("hello", "jo")
    );
    assert_eq!(seen, now);

    // Routing clears a field; the window has not been given the state yet.
    // The old text of the field does not come back.
    view.member_search.clear();
    view.draft.clear();
    view.absorb(&mut seen, now.clone());
    assert_eq!((view.member_search.as_str(), view.draft.as_str()), ("", ""));

    // The user typed on in the meantime: what they typed stands.
    let mut later = now.clone();
    later.draft = "hello there".to_owned();
    view.absorb(&mut seen, later);
    assert_eq!(view.draft, "hello there");
}

#[test]
fn a_popup_the_toolkit_closed_is_closed() {
    let sources = one_party();
    let mut view = on_party();
    go(&mut view, &sources, Command::TogglePartyMenu);
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    assert!(seen.party_menu_open);

    // A press outside the menu: the toolkit writes `false` itself.
    let mut now = seen.clone();
    now.party_menu_open = false;
    view.absorb(&mut seen, now);
    assert!(!view.party_menu_open);

    // A menu routing just opened is not closed by the state the window
    // still shows.
    go(&mut view, &sources, Command::ToggleStreamMenu);
    let stale = seen.clone();
    view.absorb(&mut seen, stale);
    assert_eq!(view.open_menu, Some(VoiceBlockMenu::Stream));
}

#[test]
fn the_fields_of_a_dialog_are_taken_while_it_is_open() {
    let sources = managing();
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::AskCreateChannel { voice: true },
    );
    go(
        &mut view,
        &sources,
        Command::ToggleProfileCard(UserId(JONAS)),
    );
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    let mut now = seen.clone();
    now.prompt_name = Some("Late Night".to_owned());
    now.role_name = "Guardian".to_owned();
    view.absorb(&mut seen, now);
    assert_eq!(
        view.prompt.as_ref().and_then(Prompt::name),
        Some("Late Night")
    );
    assert_eq!(view.admin.role_name_typed.as_deref(), Some("Guardian"));
}

// --- No source yet ---

#[test]
fn commands_without_a_source_change_nothing() {
    let mut sources = one_party();
    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    let mut view = on_party();
    view.draft = "kept".to_owned();
    let before = view.clone();
    for command in [
        // Nobody shares music, and the music menu is not open.
        Command::SelectMusicSource(1),
        Command::RefreshMusicSources,
        Command::StartMusic,
        Command::CloseMusicMenu,
        Command::SetMusicMuted(UserId(JONAS), true),
        Command::SetMusicVolume(UserId(JONAS), 50),
        // Nobody shares, so nothing can fill the screen or go to a window
        // of its own, there is no camera to put away, and neither the
        // share dialog nor the camera menu is open.
        Command::WatchStream(UserId(JONAS), StreamSource::Screen),
        Command::SetStreamFullscreen(true),
        Command::SetStreamDiagnostics(true),
        Command::PopOutStream,
        Command::ReturnStream,
        Command::CloseStream,
        Command::SetStreamCameraShown(false),
        Command::SetShareKind(ShareKind::Window),
        Command::SelectCamera(1),
        Command::RefreshCameras,
        Command::StartCamera,
        Command::CloseCameraMenu,
        Command::SelectShareSource(1),
        Command::SetShareWithAudio(false),
        Command::RefreshShareSources,
        Command::StartSharing,
        Command::CancelShare,
        Command::CopyMemberFingerprint,
        // The identity has no such key.
        Command::RemoveKey(1),
        // The test of the microphone and the camera preview belong to
        // their pages, which are not in view.
        Command::TestMicrophone,
        Command::SetCameraPreview(true),
        Command::ChooseKeyFile,
        Command::SaveRecoveryPhrase,
        Command::OpenLogsFolder,
        // There is no updater, and so no update to restart into.
        Command::CheckForUpdates,
        Command::RestartToUpdate,
        Command::NudgeCropZoom(20),
        Command::ResetCrop,
        Command::CancelCrop,
        Command::ChooseListOption(0),
        Command::Pick(8),
        // The list of cameras opens on its page, once the engine has
        // listed them.
        Command::OpenList(ListField::Camera),
        // The lists that have no source do not open.
        Command::OpenList(ListField::PickerAudioScope),
        // Neither do the lists of a dialog that is not open.
        Command::OpenList(ListField::PickerResolution),
        Command::OpenList(ListField::PickerFrameRate),
        Command::OpenList(ListField::PickerCodec),
        Command::OpenList(ListField::NewRoomUserLimit),
        Command::OpenList(ListField::NewCodeRole),
        Command::OpenList(ListField::PromptCodeExpires),
        // There is no code whose link could be shown.
        Command::Admin(AdminCommand::ShowJoinQr),
    ] {
        let effects = go(&mut view, &sources, command.clone());
        assert!(effects.is_empty(), "{command:?}");
        assert_eq!(view, before, "{command:?}");
    }
    // What is the window's own still follows the command.
    go(&mut view, &sources, Command::AddPasskey);
    assert_eq!(view.key_dialog, Some(KeyDialog::PasskeyIntro));
    go(&mut view, &sources, Command::KeyDialogCancel);
    assert_eq!(view.key_dialog, None);
    view.open_menu = Some(VoiceBlockMenu::Presence);
    go(&mut view, &sources, Command::ChangePicture);
    assert_eq!(view.open_menu, None);
}

// --- Notices and the clipboard ---

#[test]
fn a_copy_says_so_once_the_text_is_on_the_clipboard() {
    let sources = one_party();
    let mut view = on_party();
    let effects = go(&mut view, &sources, Command::CopyFingerprint);
    let [Effect::Copy { text, said }] = &effects[..] else {
        panic!("a copy was expected");
    };
    assert_eq!(text.len(), 95, "the whole fingerprint");
    assert!(view.toasts.is_empty(), "nothing is said before it is done");
    settle(
        &mut view,
        &sources,
        Outcome::Copied { said: said.clone() },
        NOW,
    );
    assert_eq!(texts(&view), [("Fingerprint copied", ToastKind::Done)]);

    assert_eq!(
        admin(&mut view, &sources, AdminCommand::CopyPartyAddress),
        [Effect::Copy {
            text: "night.example.org:7800".to_owned(),
            said: "Address copied".to_owned()
        }]
    );
    // There is no code to copy.
    assert!(admin(&mut view, &sources, AdminCommand::CopyJoinLink).is_empty());
}

#[test]
fn notices_leave_by_themselves_and_can_be_sent_away() {
    let sources = one_party();
    let mut view = on_party();
    settle(&mut view, &sources, Outcome::Busy, NOW);
    settle(
        &mut view,
        &sources,
        Outcome::NotSaved("It could not be saved.".to_owned()),
        NOW + 1000,
    );
    assert_eq!(view.toasts.len(), 2);
    let first = view.toasts[0].toast.id;
    go(&mut view, &sources, Command::DismissToast(first));
    assert_eq!(view.toasts.len(), 1);
    settle(&mut view, &sources, Outcome::Tick, NOW + 2000);
    assert_eq!(view.toasts.len(), 1, "its time is not up yet");
    let expiry = view.next_expiry().unwrap();
    assert_eq!(route_at(&mut view, &sources, expiry), 0);
}

/// Lets the clock reach `now_ms` and returns how many notices are left.
fn route_at(view: &mut ViewState, sources: &Sources, now_ms: i64) -> usize {
    settle(view, sources, Outcome::Tick, now_ms);
    view.toasts.len()
}

// --- The dialog that picks people or roles ---

/// The dialog that is open, which must be one that picks.
fn picker(view: &ViewState) -> &crate::model::Picker {
    match &view.prompt {
        Some(Prompt::Pick(picker)) => picker,
        other => panic!("a dialog that picks was expected, not {other:?}"),
    }
}

fn row_names(view: &ViewState) -> Vec<&str> {
    picker(view)
        .rows
        .iter()
        .map(|row| row.name.as_str())
        .collect()
}

#[test]
fn adding_a_holder_picks_from_the_members_without_the_role() {
    let mut sources = with_roles();
    data(&mut sources).members = table(
        vec![
            member(ME, "Mila"),
            {
                let mut jonas = member(JONAS, "Jonas");
                jonas.role_ids = vec![101];
                jonas
            },
            member(9, "Anna"),
        ],
        |member| member.user_id,
    );
    let mut view = on_party();
    // A member of a page the user loaded is someone to pick as well.
    view.admin
        .pages
        .entry(1)
        .or_default()
        .members
        .insert(30, member(30, "Bea"));

    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(101)));
    assert!(admin(&mut view, &sources, AdminCommand::AddRoleHolder).is_empty());
    assert_eq!(
        picker(&view).purpose,
        PickPurpose::RoleHolder {
            role: RoleId(101),
            role_name: "Moderator".to_owned()
        }
    );
    // Jonas holds it already.
    assert_eq!(row_names(&view), ["Anna", "Bea", "Mila"]);

    // A press on someone who is not listed picks nobody.
    assert!(go(&mut view, &sources, Command::Pick(JONAS)).is_empty());
    assert!(view.prompt.is_some());

    let effects = go(&mut view, &sources, Command::Pick(30));
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::AssignRole(v2::AssignRole {
            user_id: 30,
            role_id: 101
        })
    );
    assert_eq!(ask.failed, "Could not give the role Moderator to Bea.");
    assert_eq!(view.prompt, None, "the pick closes the dialog");

    // `everyone` has no holders to add.
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectRole(RoleId(EVERYONE)),
    );
    admin(&mut view, &sources, AdminCommand::AddRoleHolder);
    assert_eq!(view.prompt, None);
}

#[test]
fn enter_in_the_search_of_a_pick_takes_the_one_row_that_is_left() {
    let sources = with_roles();
    let mut view = on_party();
    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(102)));
    admin(&mut view, &sources, AdminCommand::AddRoleHolder);
    assert_eq!(row_names(&view), ["Jonas", "Mila"]);

    // Two rows are left: the dialog stays.
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());
    assert!(view.prompt.is_some());
    // The search field is the name field of the dialog.
    view.prompt.as_mut().unwrap().set_name("jo".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        request(&effects).request,
        PartyRequest::AssignRole(v2::AssignRole {
            user_id: JONAS,
            role_id: 102
        })
    );
    assert_eq!(view.prompt, None);
}

#[test]
fn the_roles_of_a_member_are_ticked_and_saved_as_requests() {
    let mut sources = with_roles();
    // The user holds Moderator: Regular is under it, Moderator is not.
    let mut me = member(ME, "Mila");
    me.role_ids = vec![101];
    let mut jonas = member(JONAS, "Jonas");
    jonas.role_ids = vec![101];
    data(&mut sources).members = table(vec![me, jonas], |member| member.user_id);
    let mut view = on_party();
    view.admin.member_menu = Some(JONAS);

    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberRoles(UserId(JONAS)),
    );
    assert_eq!(view.admin.member_menu, None);
    assert_eq!(
        picker(&view).purpose,
        PickPurpose::MemberRoles {
            user: UserId(JONAS),
            name: "Jonas".to_owned()
        }
    );
    let rows: Vec<_> = picker(&view)
        .rows
        .iter()
        .map(|row| {
            (
                row.name.as_str(),
                row.detail.as_str(),
                row.checked,
                row.locked,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("Moderator", "2 members", true, true),
            ("Regular", "0 members", false, false)
        ]
    );

    // A press ticks; a locked row keeps what it has.
    assert!(go(&mut view, &sources, Command::Pick(102)).is_empty());
    assert!(go(&mut view, &sources, Command::Pick(101)).is_empty());
    assert_eq!(picker(&view).checked(), [101, 102]);

    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::AssignRole(v2::AssignRole {
            user_id: JONAS,
            role_id: 102
        })
    );
    assert_eq!(ask.failed, "Could not give the role Regular to Jonas.");
    assert_eq!(view.prompt, None);

    // The owner is under no role: nothing is locked, and unticking takes
    // a role away.
    data(&mut sources).owner_id = ME;
    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberRoles(UserId(JONAS)),
    );
    assert!(picker(&view).rows.iter().all(|row| !row.locked));
    go(&mut view, &sources, Command::Pick(101));
    go(&mut view, &sources, Command::Pick(102));
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let sent: Vec<_> = effects
        .iter()
        .map(|effect| match effect {
            Effect::Request(ask) => ask.request.clone(),
            other => panic!("a request was expected, not {other:?}"),
        })
        .collect();
    assert_eq!(
        sent,
        [
            PartyRequest::RevokeRole(v2::RevokeRole {
                user_id: JONAS,
                role_id: 101
            }),
            PartyRequest::AssignRole(v2::AssignRole {
                user_id: JONAS,
                role_id: 102
            }),
        ]
    );

    // Saving what is as it was asks for nothing; a stranger has no dialog.
    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberRoles(UserId(JONAS)),
    );
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());
    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberRoles(UserId(4242)),
    );
    assert_eq!(view.prompt, None);
}

#[test]
fn a_role_to_override_is_picked_from_those_without_overrides() {
    let mut sources = with_roles();
    let mut view = on_party();
    view.admin.channel = Some(AdminChannel::Voice(RoomId(LOBBY)));

    admin(&mut view, &sources, AdminCommand::AddOverrideRole);
    assert_eq!(
        picker(&view).purpose,
        PickPurpose::OverrideRole {
            channel: "Lobby".to_owned()
        }
    );
    // `everyone` is always listed on the page, so it is not offered.
    assert_eq!(row_names(&view), ["Moderator", "Regular"]);
    go(&mut view, &sources, Command::Pick(102));
    assert_eq!(view.prompt, None);
    assert_eq!(view.admin.override_target, Some(RoleId(102)));
    let listed: Vec<_> = project(&sources, &view, NOW)
        .party_admin
        .channels
        .overrides
        .iter()
        .map(|entry| entry.role)
        .collect();
    assert_eq!(listed, [RoleId(EVERYONE), RoleId(102)]);

    // Once every role has overrides there, nothing opens.
    let mut lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    lobby.overwrites = vec![v2::Overwrite {
        target: Some(Target::RoleId(101)),
        allow: Permissions::SPEAK.bits(),
        deny: 0,
    }];
    data(&mut sources).channels = table(vec![lobby], |channel| channel.id);
    admin(&mut view, &sources, AdminCommand::AddOverrideRole);
    assert_eq!(view.prompt, None);
}

#[test]
fn the_member_to_check_is_picked_and_checked() {
    let sources = with_roles();
    let mut view = on_party();
    admin(&mut view, &sources, AdminCommand::PickEffectiveMember);
    assert_eq!(picker(&view).purpose, PickPurpose::EffectiveMember);
    assert_eq!(row_names(&view), ["Jonas", "Mila"]);
    assert_eq!(picker(&view).rows[0].detail, "Moderator");

    assert!(go(&mut view, &sources, Command::Pick(JONAS)).is_empty());
    assert_eq!(view.prompt, None);
    assert_eq!(view.admin.effective_member, Some(JONAS));
    let check = project(&sources, &view, NOW).party_admin.channels.effective;
    assert_eq!(check.member, "Jonas");
}

// --- A name in a party ---

#[test]
fn a_members_nickname_is_changed_through_its_dialog() {
    let sources = with_roles();
    let mut view = on_party();
    view.admin.member_menu = Some(JONAS);
    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberNickname(UserId(JONAS)),
    );
    assert_eq!(view.admin.member_menu, None);
    let Some(Prompt::Nickname(dialog)) = &view.prompt else {
        panic!("the dialog of the name is open");
    };
    assert_eq!(dialog.title(), "Nickname of Jonas");
    assert_eq!(dialog.name, "Jonas");

    // The same name, and an empty field, keep the name they have.
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());
    assert_eq!(view.prompt, None);
    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberNickname(UserId(JONAS)),
    );
    view.prompt.as_mut().unwrap().set_name("   ".to_owned());
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());

    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberNickname(UserId(JONAS)),
    );
    view.prompt.as_mut().unwrap().set_name(" Jo ".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::SetNickname(v2::SetNickname {
            user_id: JONAS,
            nickname: "Jo".to_owned()
        })
    );
    assert_eq!(ask.failed, "Could not change the nickname of Jonas.");
    assert_eq!(ask.then, Then::Nothing);

    // Someone the window does not know has no dialog.
    admin(
        &mut view,
        &sources,
        AdminCommand::ChangeMemberNickname(UserId(4242)),
    );
    assert_eq!(view.prompt, None);
}

#[test]
fn the_users_name_in_a_party_goes_to_its_session_or_to_its_record() {
    let mut sources = sources(vec![
        (1, "Night Shift", Some(party_data("Night Shift"))),
        (2, "Old Guild", None),
    ]);
    sources.client.parties[1].nickname = Some("Old Mila".to_owned());
    // From the Profile page: no party needs to be in front.
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Settings;

    go(&mut view, &sources, Command::EditPartyName(PartyId(1)));
    let Some(Prompt::Nickname(dialog)) = &view.prompt else {
        panic!("the dialog of the name is open");
    };
    assert_eq!(dialog.title(), "Your name in Night Shift");
    assert_eq!(dialog.name, "Mila", "without a nickname, the display name");
    // The display name itself is no name of its own.
    assert!(go(&mut view, &sources, Command::AcceptPrompt).is_empty());

    go(&mut view, &sources, Command::EditPartyName(PartyId(1)));
    view.prompt
        .as_mut()
        .unwrap()
        .set_name("Night Owl".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!((ask.party, ask.session), (1, SessionKey(1)));
    assert_eq!(
        ask.request,
        PartyRequest::SetNickname(v2::SetNickname {
            user_id: ME,
            nickname: "Night Owl".to_owned()
        })
    );
    assert_eq!(ask.then, Then::KeepNickname(Some("Night Owl".to_owned())));
    assert_eq!(ask.failed, "Could not change your name in Night Shift.");

    // A party without a session: the record is all there is to change.
    go(&mut view, &sources, Command::EditPartyName(PartyId(2)));
    assert_eq!(
        view.prompt.as_ref().and_then(Prompt::name),
        Some("Old Mila")
    );
    view.prompt.as_mut().unwrap().set_name(String::new());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        effects,
        [Effect::SaveNickname {
            party: 2,
            nickname: None
        }]
    );
    write_through(&mut sources, &effects);
    assert_eq!(sources.client.parties[1].nickname, None);

    // A session that has ended, before the engine drops it, is nobody to
    // tell either: the record keeps the name.
    sources.sessions[0].data.connection =
        parties_core::ConnectionState::Disconnected(parties_core::DisconnectReason::Local);
    go(&mut view, &sources, Command::EditPartyName(PartyId(1)));
    view.prompt
        .as_mut()
        .unwrap()
        .set_name("Night Owl".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(
        effects,
        [Effect::SaveNickname {
            party: 1,
            nickname: Some("Night Owl".to_owned())
        }]
    );

    // A party that is not in the list has no name to change.
    go(&mut view, &sources, Command::EditPartyName(PartyId(9)));
    assert_eq!(view.prompt, None);
    assert!(matches!(
        NicknameOf::Own {
            party: PartyId(1),
            party_name: String::new()
        },
        NicknameOf::Own { .. }
    ));
}

// --- The order of roles and channels ---

#[test]
fn a_role_moves_one_place_and_the_party_gets_the_whole_order() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    let mut roles: Vec<_> = party.roles.values().map(|role| (**role).clone()).collect();
    roles.push(role(103, "Newcomer", 3, Permissions::EMPTY));
    party.roles = table(roles, |role| role.id);
    let mut view = on_party();
    // The list, highest first: Newcomer (3), Moderator (2), Regular (1).

    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(101)));
    let effects = admin(&mut view, &sources, AdminCommand::MoveRole { up: true });
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        // Every role but `everyone`, lowest first.
        PartyRequest::ReorderRoles(v2::ReorderRoles {
            role_ids: vec![102, 103, 101]
        })
    );
    assert_eq!(ask.failed, "Could not move the role Moderator.");
    let effects = admin(&mut view, &sources, AdminCommand::MoveRole { up: false });
    assert_eq!(
        request(&effects).request,
        PartyRequest::ReorderRoles(v2::ReorderRoles {
            role_ids: vec![101, 102, 103]
        })
    );

    // The first role does not go up, the last does not go down, and
    // `everyone` stays where it is.
    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(103)));
    assert!(admin(&mut view, &sources, AdminCommand::MoveRole { up: true }).is_empty());
    admin(&mut view, &sources, AdminCommand::SelectRole(RoleId(102)));
    assert!(admin(&mut view, &sources, AdminCommand::MoveRole { up: false }).is_empty());
    admin(
        &mut view,
        &sources,
        AdminCommand::SelectRole(RoleId(EVERYONE)),
    );
    assert!(admin(&mut view, &sources, AdminCommand::MoveRole { up: true }).is_empty());
}

#[test]
fn a_channel_moves_among_its_kind_and_the_party_gets_the_order_of_its_parent() {
    let mut sources = one_party();
    let at = |id, kind, name: &str, position| {
        let mut row = channel(id, kind, name);
        row.position = position;
        row
    };
    data(&mut sources).channels = table(
        vec![
            at(LOBBY, ChannelKind::Voice, "Lobby", 0),
            at(GENERAL, ChannelKind::Text, "general", 1),
            at(52, ChannelKind::Voice, "Quiet", 2),
            at(53, ChannelKind::Text, "clips", 3),
            at(54, ChannelKind::Voice, "Late", 4),
        ],
        |channel| channel.id,
    );
    let mut view = on_party();
    let room = |id| AdminChannel::Voice(RoomId(id));

    // Quiet goes above Lobby: the two swap places among all the channels
    // of the top level.
    let effects = go(
        &mut view,
        &sources,
        Command::MoveChannel {
            channel: room(52),
            up: true,
        },
    );
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::ReorderChannels(v2::ReorderChannels {
            parent_id: 0,
            channel_ids: vec![52, GENERAL, LOBBY, 53, 54]
        })
    );
    assert_eq!(ask.failed, "Could not move the room.");
    let effects = go(
        &mut view,
        &sources,
        Command::MoveChannel {
            channel: AdminChannel::Text(ChannelId(GENERAL)),
            up: false,
        },
    );
    assert_eq!(
        request(&effects).request,
        PartyRequest::ReorderChannels(v2::ReorderChannels {
            parent_id: 0,
            channel_ids: vec![LOBBY, 53, 52, GENERAL, 54]
        })
    );

    // At the end of its list nothing moves, and a channel that is gone
    // does not either.
    for (channel, up) in [
        (room(LOBBY), true),
        (room(54), false),
        (AdminChannel::Text(ChannelId(53)), false),
        (room(4040), true),
    ] {
        assert!(go(&mut view, &sources, Command::MoveChannel { channel, up }).is_empty());
    }

    // The neighbour is in another category: one request cannot swap them.
    let mut sorted = at(54, ChannelKind::Voice, "Late", 4);
    sorted.parent_id = 900;
    let mut rows: Vec<_> = data(&mut sources)
        .channels
        .values()
        .filter(|row| row.id != 54)
        .map(|row| (**row).clone())
        .collect();
    rows.push(sorted);
    data(&mut sources).channels = table(rows, |channel| channel.id);
    assert!(
        go(
            &mut view,
            &sources,
            Command::MoveChannel {
                channel: room(52),
                up: false
            }
        )
        .is_empty()
    );
}

// --- The lists behind the fields ---

fn options(sources: &Sources, view: &ViewState) -> Vec<String> {
    project(sources, view, NOW)
        .open_list
        .expect("the list is open")
        .options
        .into_iter()
        .map(|option| option.label)
        .collect()
}

#[test]
fn a_list_of_settings_offers_what_the_database_keeps_and_saves_the_choice() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.open_menu = Some(VoiceBlockMenu::Presence);

    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::CameraResolution),
    );
    assert_eq!(view.open_menu, None, "a list is never open with a menu");
    assert_eq!(
        options(&sources, &view),
        [
            "640 \u{d7} 480 (480p)",
            "1280 \u{d7} 720 (720p)",
            "1920 \u{d7} 1080 (1080p)"
        ]
    );
    let effects = go(&mut view, &sources, Command::ChooseListOption(2));
    assert_eq!(view.open_list, None, "a choice closes the list");
    write_through(&mut sources, &effects);
    assert_eq!(
        sources.client.settings.video.camera_resolution,
        stored::CameraResolution::P1080
    );
    assert_eq!(
        project(&sources, &view, NOW).video.camera_resolution,
        "1920 \u{d7} 1080 (1080p)"
    );

    for (field, index, check) in [
        (
            ListField::CameraFrameRate,
            0,
            (|settings| settings.video.camera_frame_rate == stored::FrameRate::Fps15)
                as fn(&Settings) -> bool,
        ),
        (ListField::ShareFrameRate, 1, |settings| {
            settings.video.share_frame_rate == stored::FrameRate::Fps30
        }),
        (ListField::ShareResolution, 2, |settings| {
            settings.video.share_scale == stored::ShareScale::Half
        }),
        (ListField::NotificationSound, 1, |settings| {
            settings.app.notification_sound == stored::defaults::NO_SOUND
        }),
    ] {
        go(&mut view, &sources, Command::OpenList(field));
        assert_eq!(view.open_list, Some(field));
        let effects = go(&mut view, &sources, Command::ChooseListOption(index));
        assert_eq!(effects.len(), 1, "{field:?}");
        write_through(&mut sources, &effects);
        assert!(check(&sources.client.settings), "{field:?}");
    }

    // The choice in use again writes nothing; a place the list does not
    // have chooses nothing; both close the list.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NotificationSound),
    );
    assert!(go(&mut view, &sources, Command::ChooseListOption(1)).is_empty());
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::ShareFrameRate),
    );
    assert!(go(&mut view, &sources, Command::ChooseListOption(99)).is_empty());
    assert_eq!(view.open_list, None);
}

#[test]
fn a_frame_rate_or_bitrate_above_the_limit_of_the_roles_is_marked() {
    let mut sources = one_party();
    let view = on_party();
    let listed = |sources: &Sources, field| {
        super::super::lists::listed(field, sources, &view).expect("the list opens")
    };
    // The defaults of `everyone`: 60 fps and 12 Mbit/s.
    for field in [ListField::ShareFrameRate, ListField::CameraFrameRate] {
        assert_eq!(
            listed(&sources, field).options,
            [
                "15 fps",
                "30 fps",
                "60 fps",
                "120 fps (your roles allow 60)"
            ],
            "{field:?}"
        );
    }
    assert_eq!(
        project(&sources, &view, NOW).video.share_bitrate_limit_mbps,
        Some(12)
    );
    assert_eq!(
        project(&sources, &view, NOW).video.share_height_limit,
        Some(1440)
    );

    // The default chosen above the limit is marked where it is in use.
    sources.client.settings.video.share_frame_rate = stored::FrameRate::Fps120;
    assert_eq!(
        listed(&sources, ListField::ShareFrameRate).current,
        "120 fps (your roles allow 60)"
    );

    // Lower limits where the user is, such as the caps of the channel of
    // the room, mark lower rates.
    data(&mut sources).video_limits = parties_perm::RoleLimits {
        max_video_fps: 30,
        max_video_bitrate: 60_000,
        ..parties_perm::RoleLimits::EVERYONE_DEFAULT
    };
    assert_eq!(
        listed(&sources, ListField::ShareFrameRate).options[2],
        "60 fps (your roles allow 30)"
    );
    // A limit the slider does not reach is not said.
    assert_eq!(
        project(&sources, &view, NOW).video.share_bitrate_limit_mbps,
        None
    );
    // And no limit at all is no number: an administrator has none.
    data(&mut sources).video_limits = parties_perm::RoleLimits::UNLIMITED;
    let unlimited = project(&sources, &view, NOW).video;
    assert_eq!(unlimited.share_bitrate_limit_mbps, None);
    assert_eq!(unlimited.share_height_limit, None);

    // A party that is not connected knows no limit.
    data(&mut sources).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::from_secs(1),
    };
    assert_eq!(
        listed(&sources, ListField::ShareFrameRate).options[3],
        "120 fps"
    );
}

#[test]
fn the_sound_list_turns_the_sounds_off_and_the_slider_sets_their_volume() {
    let mut sources = one_party();
    let mut view = on_party();
    let offered = super::super::lists::listed(ListField::NotificationSound, &sources, &view)
        .expect("the list opens");
    assert_eq!(offered.options, ["Soft chime", "Off"]);
    assert_eq!(offered.current, "Soft chime");
    let app = project(&sources, &view, NOW).app;
    assert!(app.sounds && !app.do_not_disturb);
    assert_eq!(
        (app.notification_sound.as_str(), app.sound_volume),
        ("Soft chime", 100)
    );

    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NotificationSound),
    );
    let effects = go(&mut view, &sources, Command::ChooseListOption(1));
    write_through(&mut sources, &effects);
    let app = project(&sources, &view, NOW).app;
    assert_eq!(app.notification_sound, "Off");
    assert!(!app.sounds, "no sound plays");

    // The slider of the volume is saved, within its range.
    let state = project(&sources, &view, NOW);
    let mut owned = Owned::of(&state);
    owned.sound_volume = 35;
    let effects = slider_settings(&sources, &view, &owned);
    let [Effect::SaveSettings(saved)] = &effects[..] else {
        panic!("the volume is saved: {effects:?}");
    };
    assert_eq!(saved.app.notification_volume, 35);
    owned.sound_volume = 900;
    let effects = slider_settings(&sources, &view, &owned);
    let [Effect::SaveSettings(saved)] = &effects[..] else {
        panic!("the volume is saved: {effects:?}");
    };
    assert_eq!(saved.app.notification_volume, *stored::VOLUME_RANGE.end());
    owned.sound_volume = 100;
    assert!(slider_settings(&sources, &view, &owned).is_empty());

    // "Do not disturb" kept: the page says so, and so does the user's
    // presence while no party is in front.
    sources.client.settings.app.do_not_disturb = true;
    assert!(project(&sources, &view, NOW).app.do_not_disturb);
    let home = ViewState::new(true, "Mila");
    assert_eq!(
        project(&sources, &home, NOW).me.presence,
        Presence::DoNotDisturb
    );
}

#[test]
fn a_list_the_toolkit_closed_is_closed() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::ShareFrameRate),
    );
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    assert!(seen.list_open);
    let mut now = seen.clone();
    now.list_open = false;
    view.absorb(&mut seen, now);
    assert_eq!(view.open_list, None);
    // Opening one list closes a menu, and a menu closes the list.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::ShareFrameRate),
    );
    go(&mut view, &sources, Command::CloseMenus);
    assert_eq!(view.open_list, None);
}

#[test]
fn the_lists_of_a_partys_settings_are_requests() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    party.channels = table(
        vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            channel(52, ChannelKind::Voice, "Quiet"),
            channel(GENERAL, ChannelKind::Text, "general"),
            channel(56, ChannelKind::Text, "welcome"),
        ],
        |channel| channel.id,
    );
    let mut view = on_party();
    let update = |effects: &[Effect]| match &request(effects).request {
        PartyRequest::UpdateServerSettings(update) => (**update).clone(),
        other => panic!("an update of the settings was expected, not {other:?}"),
    };

    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::JoinPolicy),
    );
    assert_eq!(
        options(&sources, &view),
        [
            "Anyone",
            "Password required",
            "Join code required",
            "Approval required"
        ]
    );
    let sent = update(&go(&mut view, &sources, Command::ChooseListOption(2)));
    assert_eq!(sent.base_revision, 3);
    assert_eq!(sent.join_policy, Some(v2::JoinPolicy::JoinCode as i32));

    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::DefaultChannel),
    );
    // The text channels: where the party says who joined.
    assert_eq!(options(&sources, &view), ["general", "welcome"]);
    let sent = update(&go(&mut view, &sources, Command::ChooseListOption(1)));
    assert_eq!(sent.default_channel_id, Some(56));

    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::CodesPerMember),
    );
    let sent = update(&go(&mut view, &sources, Command::ChooseListOption(4)));
    assert_eq!(sent.max_unused_join_codes_per_member, Some(0));

    // How many people fit the room in the editor.
    view.admin.channel = Some(AdminChannel::Voice(RoomId(LOBBY)));
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::ChannelUserLimit),
    );
    assert_eq!(
        options(&sources, &view),
        ["No limit", "2", "5", "10", "25", "50"]
    );
    let effects = go(&mut view, &sources, Command::ChooseListOption(3));
    assert_eq!(
        request(&effects).request,
        PartyRequest::UpdateChannel(v2::UpdateChannel {
            channel_id: LOBBY,
            base_revision: 1,
            user_limit: Some(10),
            ..v2::UpdateChannel::default()
        })
    );
    // The limit it has asks for nothing, and a text channel has no limit
    // to choose.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::ChannelUserLimit),
    );
    assert!(go(&mut view, &sources, Command::ChooseListOption(0)).is_empty());
    view.admin.channel = Some(AdminChannel::Text(ChannelId(GENERAL)));
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::ChannelUserLimit),
    );
    assert_eq!(view.open_list, None);
}

#[test]
fn a_new_room_takes_the_limit_its_dialog_lists() {
    let sources = managing();
    let mut view = on_party();
    go(
        &mut view,
        &sources,
        Command::AskCreateChannel { voice: true },
    );
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NewRoomUserLimit),
    );
    assert_eq!(view.open_list, Some(ListField::NewRoomUserLimit));
    assert!(go(&mut view, &sources, Command::ChooseListOption(2)).is_empty());
    let Some(Prompt::CreateChannel(create)) = &view.prompt else {
        panic!("the dialog stays open");
    };
    assert_eq!(create.user_limit, "5");
    view.prompt
        .as_mut()
        .unwrap()
        .set_name("Late Night".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    match &request(&effects).request {
        PartyRequest::CreateChannel(create) => assert_eq!(create.user_limit, 5),
        other => panic!("a new channel was expected, not {other:?}"),
    }
    // The dialog of a text channel has no such list.
    go(
        &mut view,
        &sources,
        Command::AskCreateChannel { voice: false },
    );
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NewRoomUserLimit),
    );
    assert_eq!(view.open_list, None);
}

/// A view with a join code that was just made on the Join codes page.
fn with_new_code(sources: &Sources) -> (ViewState, u64) {
    let mut view = on_party();
    let old = u64::from(u32::MAX) + 40;
    assert!(admin(&mut view, sources, AdminCommand::CreateJoinCode).is_empty());
    let effects = admin(&mut view, sources, AdminCommand::MakeJoinCode);
    let ask = request(&effects);
    settle(
        &mut view,
        sources,
        Outcome::Request {
            party: 1,
            failed: ask.failed.clone(),
            then: ask.then.clone(),
            result: Ok(Answer::JoinCode(v2::CreateJoinCodeResult {
                join_code: Some(v2::JoinCode {
                    id: old,
                    label: "For Nadia".to_owned(),
                    expires_at_ms: u64::try_from(NOW + 7 * 86_400_000 - 900).unwrap(),
                    ..v2::JoinCode::default()
                }),
                code: created_code("K7QMD-4XR2P"),
            })),
        },
        NOW,
    );
    (view, old)
}

#[test]
fn a_code_is_asked_about_first_and_made_with_one_request() {
    let mut sources = with_roles();
    let mut view = on_party();

    // The panel asks; nothing goes to the party yet.
    assert!(admin(&mut view, &sources, AdminCommand::CreateJoinCode).is_empty());
    let draft = view.admin.created.clone().expect("the panel is open");
    assert!(!draft.is_made());
    assert_eq!(
        (draft.role, draft.expires.as_str()),
        (RoleId(EVERYONE), "7 days")
    );

    // The role and the lifetime are chosen without a request.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NewCodeRole),
    );
    assert_eq!(
        options(&sources, &view),
        ["Moderator", "Regular", "everyone"]
    );
    assert!(go(&mut view, &sources, Command::ChooseListOption(1)).is_empty());
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NewCodeExpires),
    );
    assert_eq!(
        options(&sources, &view),
        ["1 hour", "24 hours", "7 days", "30 days"]
    );
    assert!(go(&mut view, &sources, Command::ChooseListOption(1)).is_empty());
    view.admin.created.as_mut().unwrap().note = " For Nadia ".to_owned();

    // One request, with what was chosen.
    let effects = admin(&mut view, &sources, AdminCommand::MakeJoinCode);
    assert_eq!(effects.len(), 1);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::CreateJoinCode(v2::CreateJoinCode {
            label: "For Nadia".to_owned(),
            max_uses: 0,
            lifetime_seconds: 86_400,
            role_ids: vec![102],
        })
    );
    assert_eq!(ask.then, Then::ShowCodeOnPage);
    assert_eq!(view.admin.created, None, "the panel waits for the code");

    // Once made, the code is shown and its lists do not open: another
    // role or lifetime is another code, made on purpose. Nothing is
    // revoked behind the user's back.
    let (mut view, _) = with_new_code(&sources);
    assert!(view.admin.created.as_ref().unwrap().is_made());
    for field in [ListField::NewCodeRole, ListField::NewCodeExpires] {
        go(&mut view, &sources, Command::OpenList(field));
        assert_eq!(view.open_list, None, "{field:?}");
    }
    assert!(admin(&mut view, &sources, AdminCommand::MakeJoinCode).is_empty());

    // The lifetimes follow the party's longest: what is longer is not
    // offered, and the longest itself is.
    Arc::make_mut(&mut data(&mut sources).settings).max_join_code_lifetime_seconds = 3 * 86_400;
    let mut view = on_party();
    admin(&mut view, &sources, AdminCommand::CreateJoinCode);
    assert_eq!(view.admin.created.as_ref().unwrap().expires, "3 days");
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::NewCodeExpires),
    );
    assert_eq!(options(&sources, &view), ["1 hour", "24 hours", "3 days"]);
    go(&mut view, &sources, Command::ChooseListOption(2));
    match &request(&admin(&mut view, &sources, AdminCommand::MakeJoinCode)).request {
        PartyRequest::CreateJoinCode(create) => assert_eq!(create.lifetime_seconds, 3 * 86_400),
        other => panic!("a new code was expected, not {other:?}"),
    }
}

#[test]
fn the_party_menu_asks_before_it_makes_a_code_and_needs_the_permission() {
    let mut sources = with_roles();
    let mut view = on_party();
    assert!(go(&mut view, &sources, Command::CreatePartyJoinCode).is_empty());
    let Some(Prompt::JoinCode(draft)) = view.prompt.clone() else {
        panic!("the dialog asks about the code");
    };
    assert!(!draft.is_made());
    // Its field is the note.
    view.prompt
        .as_mut()
        .unwrap()
        .set_name("for the band".to_owned());
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    match &request(&effects).request {
        PartyRequest::CreateJoinCode(create) => {
            assert_eq!(create.label, "for the band");
            assert_eq!(create.lifetime_seconds, 7 * 86_400);
            assert!(create.role_ids.is_empty());
        }
        other => panic!("a new code was expected, not {other:?}"),
    }
    assert_eq!(request(&effects).then, Then::ShowCodeInPrompt);

    // Without the permission there is no dialog.
    data(&mut sources).server_permissions =
        Permissions::ALL - Permissions::CREATE_JOIN_CODES - Permissions::ADMINISTRATOR;
    let mut view = on_party();
    go(&mut view, &sources, Command::CreatePartyJoinCode);
    assert_eq!(view.prompt, None);
}
#[test]
fn the_link_of_a_new_code_is_shown_as_a_picture() {
    let sources = with_roles();
    let (mut view, _) = with_new_code(&sources);
    let link = view.admin.created.as_ref().unwrap().link.clone();
    assert!(admin(&mut view, &sources, AdminCommand::ShowJoinQr).is_empty());
    assert_eq!(
        view.prompt,
        Some(Prompt::JoinQr(crate::model::JoinQr {
            link,
            party: "Night Shift".to_owned(),
            validity: view.admin.created.as_ref().unwrap().validity.clone(),
        }))
    );
    go(&mut view, &sources, Command::AcceptPrompt);
    assert_eq!(view.prompt, None);
}

// --- The recovery phrase, the picture, the header of the chat ---

#[test]
fn the_recovery_phrase_is_read_shown_and_gone_with_its_dialog() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(
        go(&mut view, &sources, Command::ShowRecoveryPhrase),
        [Effect::ReadRecoveryPhrase]
    );
    assert_eq!(view.key_dialog, None, "nothing is shown before it is read");

    let words: Vec<String> = (0..12).map(|n| format!("word{n}")).collect();
    settle(
        &mut view,
        &sources,
        Outcome::RecoveryPhrase(Ok(words.clone())),
        NOW,
    );
    assert_eq!(
        view.key_dialog,
        Some(KeyDialog::RecoveryPhrase(words.clone()))
    );
    assert!(matches!(
        &go(&mut view, &sources, Command::CopyRecoveryPhrase)[..],
        [Effect::Copy { text, .. }] if *text == words.join(" ")
    ));
    go(&mut view, &sources, Command::KeyDialogAccept);
    assert_eq!(view.key_dialog, None);

    // A key without a phrase on this device says so.
    settle(
        &mut view,
        &sources,
        Outcome::RecoveryPhrase(Err(
            "There is no recovery phrase on this device for your key.".to_owned(),
        )),
        NOW,
    );
    assert_eq!(view.key_dialog, None);
    assert_eq!(
        texts(&view),
        [(
            "There is no recovery phrase on this device for your key.",
            ToastKind::Failed
        )]
    );
}

#[test]
fn the_dialog_of_a_picture_is_the_windows_own() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    // The shell chooses the file: the row of the menu closes the menu and
    // asks for one. The dialog opens once the file was read.
    view.open_menu = Some(VoiceBlockMenu::Presence);
    assert_eq!(
        go(&mut view, &sources, Command::ChangePicture),
        [Effect::ChoosePicture]
    );
    assert_eq!((view.open_menu, view.crop.as_ref()), (None, None));

    // With a picture in it, the dialog zooms, moves and closes.
    view.crop = Some(crate::model::PictureCrop::new(
        Picture::from_bytes(vec![1, 2, 3]),
        (400, 300),
    ));
    go(&mut view, &sources, Command::NudgeCropZoom(60));
    assert_eq!(view.crop.as_ref().unwrap().zoom, 160);
    go(&mut view, &sources, Command::NudgeCropZoom(10_000));
    assert_eq!(view.crop.as_ref().unwrap().zoom, 400);
    // The slider and the drag are the toolkit's.
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    let mut now = seen.clone();
    now.crop = Some((200, (0.4, 0.5)));
    view.absorb(&mut seen, now);
    let crop = view.crop.clone().unwrap();
    assert_eq!((crop.zoom, crop.center), (200, (0.4, 0.5)));
    go(&mut view, &sources, Command::ResetCrop);
    let crop = view.crop.clone().unwrap();
    assert_eq!((crop.zoom, crop.center), (100, (0.5, 0.5)));

    // Saving closes it at once; what is in the frame goes to the engine.
    let kept = view.crop.clone().unwrap();
    let effects = go(&mut view, &sources, Command::SaveCrop);
    assert_eq!(effects, [Effect::SavePicture(Box::new(kept))]);
    assert_eq!(view.crop, None);
    assert!(view.toasts.is_empty());
    // Nothing is the user's picture before the engine has stored it.
    assert_eq!(project(&sources, &view, NOW).profile.picture, None);
    // Without a dialog there is nothing to save or to replace.
    assert!(go(&mut view, &sources, Command::SaveCrop).is_empty());
    assert!(go(&mut view, &sources, Command::ChooseAnotherPicture).is_empty());
    // And no picture to remove.
    assert!(go(&mut view, &sources, Command::RemovePicture).is_empty());
}

#[test]
fn the_lists_of_the_chats_header_open_and_close() {
    let mut sources = one_party();
    data(&mut sources).channels = table(
        vec![
            channel(GENERAL, ChannelKind::Text, "general"),
            channel(52, ChannelKind::Text, "clips"),
        ],
        |channel| channel.id,
    );
    let mut view = on_party();
    use crate::live::view::Drawer;

    go(&mut view, &sources, Command::TogglePinned);
    assert_eq!(view.chat_drawer, Some(Drawer::Pinned));
    go(&mut view, &sources, Command::ToggleSearch);
    assert_eq!(view.chat_drawer, Some(Drawer::Search));
    // The search field is the toolkit's.
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    let mut now = seen.clone();
    now.chat_search = Some("  camera ".to_owned());
    view.absorb(&mut seen, now);
    assert_eq!(go(&mut view, &sources, Command::RunSearch).len(), 1);
    assert_eq!(view.chat_search, "camera");
    go(&mut view, &sources, Command::ToggleSearch);
    assert_eq!(view.chat_drawer, None);
    // A search starts with an empty field.
    go(&mut view, &sources, Command::ToggleSearch);
    assert_eq!(view.chat_search, "");

    // Another channel has its own header.
    go(&mut view, &sources, Command::SelectChannel(ChannelId(52)));
    assert_eq!(view.chat_drawer, None);
    go(&mut view, &sources, Command::TogglePinned);
    go(&mut view, &sources, Command::CloseChatDrawer);
    assert_eq!(view.chat_drawer, None);

    // Without a party there is no chat to open a list on.
    view.front = None;
    go(&mut view, &sources, Command::TogglePinned);
    assert_eq!(view.chat_drawer, None);
}

// --- Voice and audio: the engine's settings, devices and meter ---

#[test]
fn the_voice_settings_are_set_of_the_engine_and_not_written_twice() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");

    let effects = go(&mut view, &sources, Command::SetNoiseSuppression(false));
    let [Effect::SetAudio(audio)] = &effects[..] else {
        panic!("the engine's settings were expected, not {effects:?}");
    };
    assert!(!audio.noise_suppression);
    assert!(effects.iter().all(Effect::in_order));
    write_through(&mut sources, &effects);
    assert!(!project(&sources, &view, NOW).voice.noise_suppression);
    // The same value again sets nothing.
    assert!(go(&mut view, &sources, Command::SetNoiseSuppression(false)).is_empty());

    let effects = go(
        &mut view,
        &sources,
        Command::SetInputMode(InputMode::PushToTalk),
    );
    write_through(&mut sources, &effects);
    assert_eq!(
        sources.audio.settings.input_mode,
        stored::InputMode::PushToTalk
    );
    assert_eq!(
        project(&sources, &view, NOW).voice.input_mode,
        InputMode::PushToTalk
    );
    // The row of the database is as it was: the engine writes it.
    assert_eq!(
        sources.client.settings.voice.input_mode,
        stored::InputMode::VoiceActivity
    );
}

#[test]
fn the_meter_runs_while_its_page_is_in_view() {
    let sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(meter_effect(false, &view), None);

    // Settings opens on the page it was on: Voice and audio.
    go(&mut view, &sources, Command::ShowView(View::Settings));
    assert_eq!(
        meter_effect(false, &view),
        Some(Effect::SetMonitoring(true))
    );
    assert_eq!(meter_effect(true, &view), None);
    go(
        &mut view,
        &sources,
        Command::ShowSettingsPage(SettingsPage::Keys),
    );
    assert_eq!(
        meter_effect(true, &view),
        Some(Effect::SetMonitoring(false))
    );
    go(
        &mut view,
        &sources,
        Command::ShowSettingsPage(SettingsPage::VoiceAndAudio),
    );
    assert_eq!(
        meter_effect(false, &view),
        Some(Effect::SetMonitoring(true))
    );
    go(&mut view, &sources, Command::ShowView(View::Home));
    assert_eq!(
        meter_effect(true, &view),
        Some(Effect::SetMonitoring(false))
    );
    // The first run is over every view: no page is in view under it.
    let mut first_run = ViewState::new(false, "");
    first_run.view = View::Settings;
    assert_eq!(meter_effect(false, &first_run), None);
}

#[test]
fn a_device_is_chosen_from_the_list_of_the_engines_devices() {
    use parties_core::{DeviceChoice, DeviceId, DeviceInfo};
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");

    // Without a device there is nothing to choose from; the engine is
    // asked to look again all the same.
    assert_eq!(
        go(
            &mut view,
            &sources,
            Command::OpenList(ListField::InputDevice)
        ),
        [Effect::RefreshDevices]
    );
    assert_eq!(view.open_list, None);

    sources.audio.input.devices = vec![
        DeviceInfo::new("mic-1", "Desk microphone"),
        DeviceInfo::new("mic-2", "Headset"),
        // Two devices of one name are two choices.
        DeviceInfo::new("mic-3", "Headset"),
    ];
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::InputDevice),
    );
    assert_eq!(view.open_list, Some(ListField::InputDevice));
    let list = project(&sources, &view, NOW).open_list.expect("the list");
    let shown: Vec<_> = list
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.selected))
        .collect();
    assert_eq!(
        shown,
        [
            ("System default", true),
            ("Desk microphone", false),
            ("Headset", false),
            ("Headset", false)
        ]
    );

    let effects = go(&mut view, &sources, Command::ChooseListOption(3));
    assert_eq!(
        effects,
        [Effect::SetDevice {
            input: true,
            device: Some("mic-3".to_owned())
        }]
    );
    assert_eq!(view.open_list, None);
    write_through(&mut sources, &effects);
    assert_eq!(
        sources.audio.input.choice,
        DeviceChoice::Specific(DeviceId::new("mic-3"))
    );
    assert_eq!(project(&sources, &view, NOW).voice.input_device, "Headset");

    // Back to whatever the system uses.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::InputDevice),
    );
    let effects = go(&mut view, &sources, Command::ChooseListOption(0));
    assert_eq!(
        effects,
        [Effect::SetDevice {
            input: true,
            device: None
        }]
    );
    // The speakers have their own list.
    sources.audio.output.devices = vec![DeviceInfo::new("spk", "Speakers")];
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::OutputDevice),
    );
    assert_eq!(
        go(&mut view, &sources, Command::ChooseListOption(1)),
        [Effect::SetDevice {
            input: false,
            device: Some("spk".to_owned())
        }]
    );
    // A place the list does not have chooses nothing.
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::OutputDevice),
    );
    assert!(go(&mut view, &sources, Command::ChooseListOption(7)).is_empty());
}

#[test]
fn a_device_that_is_not_there_is_said_once() {
    use parties_core::DeviceProblem;
    let before = one_party().audio;
    let mut after = before.clone();
    after.input.problem = Some(DeviceProblem::FellBack {
        wanted: "Blue Yeti".to_owned(),
        error: None,
    });
    let mut view = ViewState::new(true, "Mila");
    audio_changed(&mut view, &before, &after, NOW);
    assert_eq!(
        texts(&view),
        [(
            "Blue Yeti is not there. The default microphone is used instead.",
            ToastKind::Failed
        )]
    );
    // The same problem, seen again, is not said again; its end is not
    // news either.
    audio_changed(&mut view, &after, &after, NOW);
    audio_changed(&mut view, &after, &before, NOW);
    assert_eq!(view.toasts.len(), 1);
}

#[test]
fn a_microphone_the_system_withholds_is_said_and_one_it_asks_for_is_not() {
    use parties_core::{DeviceError, DeviceProblem};
    let before = one_party().audio;
    let with = |error| {
        let mut after = before.clone();
        after.input.problem = Some(DeviceProblem::Unavailable(error));
        after
    };
    let mut view = ViewState::new(true, "Mila");
    // The question of the system is on the screen: nothing to add to it.
    let asked = with(DeviceError::NotAnswered);
    audio_changed(&mut view, &before, &asked, NOW);
    assert!(view.toasts.is_empty());
    // "Don't allow": the way back is said.
    audio_changed(&mut view, &asked, &with(DeviceError::NotAllowed), NOW);
    let said = if crate::ON_A_MAC {
        "Parties may not use the microphone. Allow it in System Settings, under Privacy & Security, Microphone."
    } else {
        "Parties may not use the microphone. Allow it in the privacy settings of your system."
    };
    assert_eq!(texts(&view), [(said, ToastKind::Failed)]);
}

#[test]
fn what_was_set_of_the_audio_is_kept_until_the_engine_was_told() {
    use parties_core::{DeviceChoice, DeviceId, DeviceInfo, DeviceProblem};
    let mut sources = one_party();
    sources.audio.input.devices = vec![DeviceInfo::new("mic-1", "Desk microphone")];
    let mut view = ViewState::new(true, "Mila");

    // The window sets three things; the engine has been told none yet.
    let engine = sources.audio.clone();
    let mut asked = go(&mut view, &sources, Command::SetNoiseSuppression(false));
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::InputDevice),
    );
    asked.extend(go(&mut view, &sources, Command::ChooseListOption(1)));
    asked.push(Effect::SetUserMuted {
        session: SessionKey(1),
        user: JONAS,
        muted: true,
    });
    assert_eq!(asked.len(), 3);
    assert!(asked.iter().all(Effect::sets_audio));
    assert!(asked.iter().all(Effect::in_order));
    write_through(&mut sources, &asked);

    // Meanwhile the engine says something of its own: a device came, and
    // the speakers the user chose are gone. Its settings are from before.
    let mut said = engine;
    said.input.devices.push(DeviceInfo::new("mic-2", "Headset"));
    said.output.problem = Some(DeviceProblem::FellBack {
        wanted: "Speakers".to_owned(),
        error: None,
    });
    assert!(said.settings.noise_suppression);

    let kept = said.clone().keeping_what_was_set(&sources.audio);
    assert!(!kept.settings.noise_suppression, "what the window set");
    assert_eq!(
        kept.input.choice,
        DeviceChoice::Specific(DeviceId::new("mic-1"))
    );
    assert!(kept.user(SessionKey(1), JONAS).muted);
    assert_eq!(kept.input.devices.len(), 2, "what only the engine knows");
    assert_eq!(kept.output.problem, said.output.problem);

    // A slider that moves now builds on what the window set, not on what
    // the engine still says: nothing set before is taken back.
    sources.audio = kept;
    let mut owned = Owned::of(&project(&sources, &view, NOW));
    owned.output_volume = 50;
    let effects = slider_settings(&sources, &view, &owned);
    let [Effect::SetAudio(audio)] = &effects[..] else {
        panic!("the volume is set of the engine: {effects:?}");
    };
    assert!(!audio.noise_suppression);
    assert!((audio.output_volume - 0.5).abs() < f32::EPSILON);

    // What does not set the audio is not waited for.
    assert!(!Effect::RefreshDevices.sets_audio());
    assert!(!Effect::SetMonitoring(true).sets_audio());
}

#[test]
fn a_restart_into_an_update_asks_first_in_a_call() {
    let ready = || Some(UpdateState::Ready("2.0.1".to_owned()));
    // Outside a call the button is all it takes.
    let sources = one_party();
    let mut view = on_party();
    view.updates = ready();
    assert_eq!(
        go(&mut view, &sources, Command::RestartToUpdate),
        [Effect::RestartToUpdate]
    );
    // An update that is not there yet restarts nothing.
    view.updates = Some(UpdateState::Downloading("2.0.1".to_owned()));
    assert!(go(&mut view, &sources, Command::RestartToUpdate).is_empty());

    // In a voice room it takes a second word, whichever view is in front.
    let mut sources = one_party();
    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    sources.microphone = Some(SessionKey(1));
    let mut view = on_party();
    view.view = View::Home;
    view.updates = ready();
    assert!(go(&mut view, &sources, Command::RestartToUpdate).is_empty());
    assert_eq!(
        view.prompt,
        Some(Prompt::Confirm(Confirm::restart_in_a_call("2.0.1")))
    );
    assert!(go(&mut view, &sources, Command::CancelPrompt).is_empty());
    assert_eq!(view.prompt, None);
    go(&mut view, &sources, Command::RestartToUpdate);
    assert_eq!(
        go(&mut view, &sources, Command::AcceptPrompt),
        [Effect::RestartToUpdate]
    );
}

#[test]
fn the_update_channel_is_a_setting() {
    let sources = one_party();
    let mut view = on_party();
    let effects = go(
        &mut view,
        &sources,
        Command::SetUpdateChannel(UpdateChannel::Beta),
    );
    let [Effect::SaveSettings(settings)] = &effects[..] else {
        panic!("it is saved: {effects:?}");
    };
    assert_eq!(settings.app.update_channel, stored::UpdateChannel::Beta);
    assert!(
        go(
            &mut view,
            &sources,
            Command::SetUpdateChannel(UpdateChannel::Stable)
        )
        .is_empty(),
        "it is the channel already"
    );
}
