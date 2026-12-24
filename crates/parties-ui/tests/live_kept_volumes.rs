//! What the client database has about how a member is heard, behind the
//! window: the card of the member, the sliders of their stream and of
//! their music show it from the start, before the user touched anything.

#![cfg(feature = "live")]

mod live_support;

use std::sync::Arc;

use live_support::real::RealServer;
use live_support::video::{claim, client_on, host, invite, join, share, stream_of};
use live_support::{Live, Setup};
use parties_identity::Host;
use parties_store::{Heard, MemberAudio, NewParty, PartyAddress, Timestamp};
use parties_ui::Command;
use parties_ui::model::{MusicHeard, StreamSource};
use parties_video::stream_audio::SyntheticStreamAudio;

const fn heard(volume: u16, muted: bool) -> Heard {
    Heard { volume, muted }
}

/// What an earlier run left: a value of its own for each slider.
const KEPT: MemberAudio = MemberAudio {
    voice: heard(140, true),
    stream: heard(35, false),
    music: heard(60, true),
};

/// Jonas, with a database in which the party of `server` is on the list
/// and the member `user_id` is heard as in [`KEPT`].
async fn jonas(server: &RealServer, user_id: u64) -> Live {
    let ip = Host::from_ip(server.address.ip()).expect("an address of one host");
    let address = PartyAddress::new(ip, server.address.port()).expect("a port");
    let mut party = NewParty::new(address, "Night Shift");
    party.server_key = Some(server.key.public_key());
    Live::with(Setup {
        identity: Some(173),
        name: "Jonas",
        video: Some(host()),
        prepare: Box::new(move |store| {
            let added = Timestamp::from_unix_millis(1_760_000_000_000);
            let party = store.add_party(&party, added).expect("the party");
            store
                .set_member_audio(party, &[(user_id, KEPT)])
                .expect("the row");
        }),
        ..Setup::default()
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_card_and_the_sliders_show_what_was_kept() {
    let server = RealServer::start(171);
    let sound = SyntheticStreamAudio::default();
    let mila = client_on(172, "Mila", host().with_stream_audio(Arc::new(sound))).await;
    claim(&mila, &server).await;
    let mila_id = mila.state().me.user;
    let link = invite(&mila).await;
    let jonas = jonas(&server, mila_id.0).await;
    join(&jonas, &link).await;
    let room = mila
        .until("a voice room", |state| !state.voice_rooms.is_empty())
        .await
        .voice_rooms[0]
        .id;
    for live in [&mila, &jonas] {
        live.dispatch(Command::JoinRoom(room));
        live.until("the room", |state| {
            state.me.room.as_ref().is_some_and(|own| own.id == room)
        })
        .await;
    }

    // ----- The card, before she shares anything -----
    jonas.dispatch(Command::ToggleProfileCard(mila_id));
    let card = jonas.state().profile_card.expect("the card is open");
    assert_eq!((card.user, card.volume), (mila_id, 140));
    assert!(card.muted_for_me);
    jonas.dispatch(Command::CloseMenus);

    // ----- The bar of her stream -----
    share(&mila, StreamSource::Screen).await;
    jonas
        .until("her screen with its sound", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some_and(|stream| stream.sound)
        })
        .await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let view = jonas
        .until("the stream on show", |state| state.stream_view.is_some())
        .await
        .stream_view
        .expect("the stream is on show");
    assert_eq!((view.owner, view.volume, view.muted), (mila_id, 35, false));

    // ----- The tile of her music -----
    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    mila.until("what plays sound", |state| {
        state
            .music_menu
            .as_ref()
            .is_some_and(|menu| menu.chosen().is_some())
    })
    .await;
    mila.dispatch(Command::StartMusic);
    let state = jonas
        .until("her music", |state| !state.music_heard.is_empty())
        .await;
    let music = MusicHeard {
        volume: 60,
        muted: true,
        ..MusicHeard::untouched(mila_id)
    };
    assert_eq!(state.music_heard, [music]);

    // Nothing the window did on the way has changed the row.
    jonas.settled().await;
    let kept = jonas
        .store(|store| {
            let party = store.parties().expect("the list")[0].id;
            store.member_audio(party).expect("the rows")
        })
        .await;
    assert_eq!(kept, [(mila_id.0, KEPT)].into());

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}
