//! The sound of a mention, in the whole client against a real server: once
//! for each message that mentions the user, and none in the chat they look
//! at, for what waited while they were away, with "Do not disturb", with
//! the sound "Off" or with its switch off.
//!
//! The owner of the server writes on the wire. That nothing played is
//! proved by a sound that must play after it: the user's own mute, which
//! the shell hears of in order.

mod support;

use std::time::Duration;

use parties_audio::sounds::Cue;
use parties_desktop::services::fake::Fakes;
use parties_proto::v2::{self, ChannelKind, client_frame::Body, response::Payload};
use parties_server::net::wall_clock;
use parties_ui::model::{
    AppSwitch, CenterView, ChannelId, ChatItem, ListField, Presence, RoomId, ShellState, View,
};
use parties_ui::{Command, ShellModel};
use support::{TestServer, Wire, join_party, make_identity, setup, shows, soon, start, until};

/// Longer than the shell takes to notice that the user went elsewhere.
const LOOKS_AGAIN: Duration = Duration::from_millis(1200);

/// The owner writes one message in `channel`.
async fn write(owner: &mut Wire, channel: u64, mentions: v2::Mentions) {
    let message = v2::SendMessage {
        channel_id: channel,
        text: "have a look".to_owned(),
        mentions: Some(mentions),
        ..v2::SendMessage::default()
    };
    owner.ok(Body::SendMessage(message)).await;
}

/// The owner writes one message in `channel` that mentions `user`.
async fn mention(owner: &mut Wire, channel: u64, user: u64) {
    let mentions = v2::Mentions {
        user_ids: vec![user],
        ..v2::Mentions::default()
    };
    write(owner, channel, mentions).await;
}

/// The owner writes one message in `channel` that mentions everyone.
async fn mention_everyone(owner: &mut Wire, channel: u64) {
    let mentions = v2::Mentions {
        everyone: true,
        ..v2::Mentions::default()
    };
    write(owner, channel, mentions).await;
}

/// The text channel every new server has.
fn general(owner: &Wire) -> u64 {
    let mut channels = owner.session.ready.channels.iter();
    let text = channels.find(|channel| channel.kind == ChannelKind::Text as i32);
    text.expect("a text channel").id
}

/// Every sound of a mention so far.
fn mentions_played(fakes: &Fakes) -> usize {
    let cues = fakes.cues.cues();
    cues.iter().filter(|cue| **cue == Cue::Mentioned).count()
}

/// How many times the sound of a mention has played, once the shell has gone
/// through everything that happened so far.
///
/// The shell and the window read the engine each at its own pace, so what
/// the window shows the shell may not have heard of yet. The user mutes and
/// unmutes: with the sound of the first the shell is at the mute, and with
/// that of the second it is done with all that came along with the first.
async fn heard(model: &ShellModel, fakes: &Fakes) -> usize {
    for own in [Cue::Mute, Cue::Unmute] {
        let played = fakes.cues.cues().len();
        model.dispatch(Command::ToggleMute);
        until("the sound of the user's own mute", || {
            fakes.cues.cues()[played..].contains(&own)
        })
        .await;
    }
    mentions_played(fakes)
}

/// The list shows `mentions` unread mentions in `channel`.
fn waiting(channel: u64, mentions: u32) -> impl Fn(&ShellState) -> bool {
    move |state| {
        let mut rows = state.text_channels.iter();
        rows.any(|row| row.id == ChannelId(channel) && row.mentions == mentions)
    }
}

/// The user selected `channel`, and the middle of the window is its chat.
async fn read(model: &ShellModel, channel: u64) {
    model.dispatch(Command::SelectChannel(ChannelId(channel)));
    model.dispatch(Command::ShowChat);
    shows(model, "the chat, read", |state| {
        state.selected_channel == ChannelId(channel)
            && state.center == CenterView::Chat
            && waiting(channel, 0)(state)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mention_sounds_once_and_never_in_the_chat_the_user_looks_at() {
    let dir = tempfile::tempdir().expect("a directory");
    let server = TestServer::start(dir.path());
    let mut owner = Wire::claim(&server, 1).await;
    let code = owner.create_code().await;
    let room = RoomId(owner.voice_room());
    let general = general(&owner);
    let create = v2::CreateChannel {
        kind: ChannelKind::Text as i32,
        name: "random".to_owned(),
        ..v2::CreateChannel::default()
    };
    let random = match owner.ok(Body::CreateChannel(create)).await {
        Some(Payload::CreateChannel(made)) => made.channel.expect("the channel").id,
        other => panic!("a channel: {other:?}"),
    };

    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    make_identity(&shell).await;
    let party = join_party(&shell, code).await;
    let user = model.snapshot().me.user.0;
    model.dispatch(Command::JoinRoom(room));
    shows(&model, "the user in the room", |state| {
        state.me.room.as_ref().is_some_and(|own| own.id == room)
    })
    .await;

    // 1. The window in front, with the chat of #general in its middle.
    // Nothing sounds there, and nothing is left unread. In #random, which
    // the window does not show, it does.
    read(&model, general).await;
    mention(&mut owner, general, user).await;
    mention(&mut owner, random, user).await;
    shows(&model, "one in the other", waiting(random, 1)).await;
    shows(&model, "read as it came", waiting(general, 0)).await;
    assert_eq!(heard(&model, &fakes).await, 1);

    // 2. Once for each message, and none for one that mentions nobody.
    mention(&mut owner, random, user).await;
    shows(&model, "two", waiting(random, 2)).await;
    assert_eq!(heard(&model, &fakes).await, 2);
    write(&mut owner, random, v2::Mentions::default()).await;
    mention(&mut owner, random, user).await;
    shows(&model, "three", waiting(random, 3)).await;
    assert_eq!(heard(&model, &fakes).await, 3);
    // Reading them takes the count back, which is no news.
    read(&model, random).await;
    assert_eq!(heard(&model, &fakes).await, 3);

    // 3. The window in front on something else: a page of Settings, and
    // the voice room. The chat is not there to be seen.
    model.dispatch(Command::ShowView(View::Settings));
    shows(&model, "Settings", |state| {
        state.switcher.view == View::Settings
    })
    .await;
    mention(&mut owner, random, user).await;
    shows(&model, "one", waiting(random, 1)).await;
    assert_eq!(heard(&model, &fakes).await, 4);
    model.dispatch(Command::ShowView(View::Party(party)));
    read(&model, random).await;
    model.dispatch(Command::ShowRoom);
    shows(&model, "the room", |state| state.center == CenterView::Room).await;
    mention(&mut owner, random, user).await;
    shows(&model, "one", waiting(random, 1)).await;
    assert_eq!(heard(&model, &fakes).await, 5);
    assert!(
        fakes.notifier.shown().is_empty(),
        "the window is in front, and nobody asked for a notification"
    );

    // 4. The chat is in the middle, and the user is in another program.
    read(&model, random).await;
    fakes.window.set_in_front(false);
    // The shell asks the system twice a second which window is in front.
    // Until it has, what comes in is read, as if the user were there.
    tokio::time::sleep(LOOKS_AGAIN).await;
    mention(&mut owner, random, user).await;
    until("the sound", || mentions_played(&fakes) == 6).await;
    assert!(fakes.notifier.shown().is_empty(), "a new client");
    // With its switch the system shows it, by the name of the channel.
    model.dispatch(Command::SetAppSwitch(AppSwitch::NoticeMentions, true));
    shows(&model, "the notifications on", |state| {
        state.app.is_on(AppSwitch::NoticeMentions)
    })
    .await;
    mention(&mut owner, random, user).await;
    assert_eq!(heard(&model, &fakes).await, 7);
    let shown = fakes.notifier.shown();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].body.contains("random"), "{shown:?}");
    model.dispatch(Command::SetAppSwitch(AppSwitch::NoticeMentions, false));

    // 5. No sound with "Do not disturb", with the switch off, with the
    // sound "Off". Each alone, and each taken back again.
    let settle = |on: bool, what: &'static str, is: fn(&ShellState) -> bool| {
        let model = model.clone();
        async move {
            shows(&model, what, |state| is(state) == on).await;
        }
    };
    model.dispatch(Command::SetPresence(Presence::DoNotDisturb));
    settle(true, "do not disturb", |state| state.app.do_not_disturb).await;
    mention(&mut owner, general, user).await;
    shows(&model, "one", waiting(general, 1)).await;
    assert_eq!(heard(&model, &fakes).await, 7);
    model.dispatch(Command::SetPresence(Presence::Online));
    settle(false, "online", |state| state.app.do_not_disturb).await;

    let mentions_sound = |state: &ShellState| state.app.is_on(AppSwitch::SoundMentions);
    model.dispatch(Command::SetAppSwitch(AppSwitch::SoundMentions, false));
    settle(false, "the switch off", mentions_sound).await;
    mention(&mut owner, general, user).await;
    shows(&model, "two", waiting(general, 2)).await;
    assert_eq!(heard(&model, &fakes).await, 7);
    model.dispatch(Command::SetAppSwitch(AppSwitch::SoundMentions, true));
    settle(true, "the switch on", mentions_sound).await;

    // With "Off" the user's own mute has no sound either, so the shell says
    // by a notification that it heard of the mention. "Off" is about sounds.
    model.dispatch(Command::SetAppSwitch(AppSwitch::NoticeMentions, true));
    let notice = |state: &ShellState| state.app.is_on(AppSwitch::NoticeMentions);
    settle(true, "the notifications on", notice).await;
    let choose = |option| {
        model.dispatch(Command::OpenList(ListField::NotificationSound));
        model.dispatch(Command::ChooseListOption(option));
    };
    let played = fakes.cues.played().len();
    choose(1);
    settle(false, "the sound off", |state| state.app.sounds).await;
    mention(&mut owner, general, user).await;
    until("the second notification", || {
        fakes.notifier.shown().len() == 2
    })
    .await;
    shows(&model, "three", waiting(general, 3)).await;
    assert_eq!(fakes.cues.played().len(), played);
    choose(0);
    settle(true, "the sound on", |state| state.app.sounds).await;
    assert_eq!(heard(&model, &fakes).await, 7);
    mention(&mut owner, general, user).await;
    shows(&model, "four", waiting(general, 4)).await;
    assert_eq!(heard(&model, &fakes).await, 8);
    soon(shell.stop()).await;

    // 6. A mention while the user was away, and those they left unread:
    // the next sign-in finds them waiting, and none of them sounds.
    mention(&mut owner, general, user).await;
    let again = Fakes::new();
    again.window.set_in_front(false);
    let shell = start(setup(data.path(), false), &again).await;
    let model = shell.model();
    model.dispatch(Command::ShowView(View::Party(party)));
    shows(&model, "what waits", waiting(general, 5)).await;
    assert_eq!(heard(&model, &again).await, 0);
    mention(&mut owner, general, user).await;
    shows(&model, "one more", waiting(general, 6)).await;
    assert_eq!(heard(&model, &again).await, 1, "and what is new does");

    soon(shell.stop()).await;
    drop(owner);
    server.shutdown().await;
}

/// The chat in the middle of the window holds `count` messages of members.
fn written(count: usize) -> impl Fn(&ShellState) -> bool {
    move |state| {
        let items = state.chat.items.iter();
        let messages = items.filter(|item| matches!(item, ChatItem::Message(_)));
        messages.count() == count
    }
}

/// A server says which ids its channels have, so two parties may well have
/// one with the same id. The user looks at the chat of one of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_chat_of_one_party_does_not_silence_the_other() {
    let dirs = [(); 2].map(|()| tempfile::tempdir().expect("a directory"));
    let now = wall_clock().0;
    let server_a = TestServer::start_at(dirs[0].path(), 200, now);
    let server_b = TestServer::start_at(dirs[1].path(), 201, now);
    let mut owner_a = Wire::claim(&server_a, 1).await;
    let mut owner_b = Wire::claim(&server_b, 2).await;
    let channel = general(&owner_a);
    assert_eq!(channel, general(&owner_b), "the same id in both");
    let room = RoomId(owner_a.voice_room());

    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    make_identity(&shell).await;
    let party_a = join_party(&shell, owner_a.create_code().await).await;
    // In a room, so that the user's own mute sounds.
    model.dispatch(Command::JoinRoom(room));
    shows(&model, "the user in the room", |state| {
        state.me.room.as_ref().is_some_and(|own| own.id == room)
    })
    .await;
    let party_b = join_party(&shell, owner_b.create_code().await).await;

    // The user reads the chat of the second party: a mention in the first
    // sounds, one in the second does not.
    read(&model, channel).await;
    mention_everyone(&mut owner_a, channel).await;
    until("the sound of the first party", || {
        mentions_played(&fakes) == 1
    })
    .await;
    mention_everyone(&mut owner_b, channel).await;
    shows(&model, "the message of the second", written(1)).await;
    assert_eq!(heard(&model, &fakes).await, 1);

    // And the other way round.
    model.dispatch(Command::ShowView(View::Party(party_a)));
    shows(&model, "the first party", |state| {
        state.switcher.view == View::Party(party_a)
    })
    .await;
    read(&model, channel).await;
    mention_everyone(&mut owner_b, channel).await;
    until("the sound of the second party", || {
        mentions_played(&fakes) == 2
    })
    .await;
    mention_everyone(&mut owner_a, channel).await;
    shows(&model, "the messages of the first", written(2)).await;
    assert_eq!(heard(&model, &fakes).await, 2);
    assert_ne!(party_a, party_b);

    soon(shell.stop()).await;
    drop((owner_a, owner_b));
    server_a.shutdown().await;
    server_b.shutdown().await;
}
