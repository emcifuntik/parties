//! The viewer of a picture and the menu of a picture: the commands, the
//! wish for the full picture, and what closes them, on sources made by
//! hand.

use std::collections::BTreeMap;
use std::sync::Arc;

use parties_core::{
    ChatMessage, ConnectionState, Delivery as Sent, DisconnectReason, PictureHash, RequestError,
    TransferKind, TransferStatus,
};
use parties_proto::codes::CloseCode;
use parties_proto::v2;

use super::super::effect::ChatCall;
use super::super::limits::{MAX_PREVIEW_FILE_BYTES, MAX_SHOWN_PREVIEWS};
use super::super::pictures::{FullNews, WantedFull};
use super::super::project::project;
use super::super::source::SessionKey;
use super::super::testing::{
    GENERAL, JONAS, ME, NOW, chat, data, image, message, one_party, transfer,
};
use super::*;
use crate::model::{Attachment, Chat, ChatItem, FullPicture, PictureStep, Transfer};

/// The first and the last picture of the message of [`window`].
const FIRST: u64 = 11;
const LAST: u64 = 13;

/// A window on #general with one message: three pictures, a file that is
/// none between them, and one that is too long to be shown.
fn window() -> (Sources, ViewState) {
    let mut row = message(1, JONAS, "look");
    let mut notes = image(20, "text/plain", 1000);
    notes.name = "notes.txt".to_owned();
    row.attachments = vec![
        image(FIRST, "image/png", 1000),
        notes,
        image(12, "image/png", 1000),
        image(21, "image/png", MAX_PREVIEW_FILE_BYTES + 1),
        image(LAST, "image/png", 1000),
    ];
    on_chat(vec![row])
}

fn on_chat(rows: Vec<ChatMessage>) -> (Sources, ViewState) {
    let mut sources = one_party();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, rows));
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    chat_upkeep(&mut view, &sources);
    (sources, view)
}

fn go(view: &mut ViewState, sources: &mut Sources, command: Command) {
    let effects = route(view, sources, command, NOW);
    assert!(effects.is_empty(), "{effects:?}");
}

fn shown(sources: &Sources, view: &ViewState) -> Chat {
    project(sources, view, NOW).chat
}

fn looked_at(view: &ViewState) -> Option<u64> {
    view.pictures.viewer.map(|viewer| viewer.attachment)
}

fn full(view: &ViewState) -> FullPicture {
    view.pictures.viewer.expect("the viewer is open").full
}

/// The hash of the picture with this id of [`window`].
fn hash_of(id: u64) -> PictureHash {
    let sha512 = image(id, "image/png", 1000).sha512;
    PictureHash::from_slice(&sha512).expect("a hash")
}

/// The number of the start the viewer is at.
fn turn(view: &ViewState) -> u64 {
    view.pictures.viewer.expect("the viewer is open").turn
}

fn news(turn: u64, full: FullPicture) -> FullNews {
    FullNews {
        turn,
        full,
        pixels: None,
    }
}

/// What the driver says about the picture in view.
fn say(view: &mut ViewState, full: FullPicture) {
    let turn = turn(view);
    full_news(view, news(turn, full));
}

#[test]
fn an_open_viewer_wants_its_picture_whole_and_a_closed_one_nothing() {
    let (mut sources, mut view) = window();
    assert_eq!(wanted_full(&view, &sources), None);
    go(&mut view, &mut sources, Command::OpenPictureMenu(FIRST));
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    // The menu it was opened from is gone.
    assert_eq!(view.pictures.menu, None);
    let wanted = WantedFull {
        session: SessionKey(1),
        picture: FIRST,
        file: image(FIRST, "image/png", 1000),
        turn: turn(&view),
        again: false,
    };
    assert_eq!(wanted_full(&view, &sources), Some(wanted));
    let viewer = shown(&sources, &view).viewer.expect("the viewer");
    assert_eq!((viewer.place, viewer.count), (0, 3));
    assert_eq!(viewer.full, FullPicture::Coming(0));

    go(&mut view, &mut sources, Command::ClosePicture);
    assert_eq!(wanted_full(&view, &sources), None);
    assert_eq!(shown(&sources, &view).viewer, None);
}

#[test]
fn what_is_in_no_message_opens_nothing() {
    let (mut sources, mut view) = window();
    go(&mut view, &mut sources, Command::OpenPicture(999));
    go(&mut view, &mut sources, Command::OpenPictureMenu(999));
    assert_eq!((looked_at(&view), view.pictures.menu), (None, None));
    // Of a file card there is no viewer and no menu to draw.
    go(&mut view, &mut sources, Command::OpenPictureMenu(20));
    assert_eq!(shown(&sources, &view).picture_menu, None);
    // Without a viewer these change nothing.
    let step = Command::StepPicture(PictureStep::Next);
    for command in [step, Command::RetryPicture, Command::ClosePicture] {
        go(&mut view, &mut sources, command);
        assert_eq!(looked_at(&view), None);
    }
}

#[test]
fn the_steps_go_over_the_pictures_of_the_message_and_stop_at_its_ends() {
    let (mut sources, mut view) = window();
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let mut step = |view: &mut ViewState, step| {
        go(view, &mut sources, Command::StepPicture(step));
        looked_at(view)
    };
    assert_eq!(step(&mut view, PictureStep::Previous), Some(FIRST));
    assert_eq!(step(&mut view, PictureStep::Next), Some(12));
    say(&mut view, FullPicture::Ready);
    // The file that is too long is a card in the message: it is passed.
    assert_eq!(step(&mut view, PictureStep::Next), Some(LAST));
    // Nothing of the picture before is taken along.
    assert_eq!(full(&view), FullPicture::Coming(0));
    assert_eq!(step(&mut view, PictureStep::Next), Some(LAST));
}

#[test]
fn news_that_comes_too_late_is_not_taken() {
    let (mut sources, mut view) = window();
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let opened = turn(&view);
    say(&mut view, FullPicture::Coming(42));
    assert_eq!(full(&view), FullPicture::Coming(42));
    // Only a picture that did not come is asked for again.
    go(&mut view, &mut sources, Command::RetryPicture);
    assert_eq!(turn(&view), opened);

    say(&mut view, FullPicture::Failed);
    go(&mut view, &mut sources, Command::RetryPicture);
    assert_eq!(full(&view), FullPicture::Coming(0));
    let retried = turn(&view);
    let wanted = wanted_full(&view, &sources).expect("it is wanted");
    assert_eq!((wanted.turn, wanted.again), (retried, true));
    // The attempt before says once more how it ended.
    full_news(&mut view, news(opened, FullPicture::Failed));
    assert_eq!(full(&view), FullPicture::Coming(0));

    // The picture that was left arrives.
    go(
        &mut view,
        &mut sources,
        Command::StepPicture(PictureStep::Next),
    );
    let stepped = turn(&view);
    full_news(&mut view, news(retried, FullPicture::Ready));
    assert_eq!(full(&view), FullPicture::Coming(0));
    // And after the viewer was closed.
    go(&mut view, &mut sources, Command::ClosePicture);
    full_news(&mut view, news(stepped, FullPicture::Ready));
    assert_eq!(looked_at(&view), None);
}

#[test]
fn the_size_is_the_decoded_one_and_until_then_what_the_party_says() {
    let mut row = message(1, JONAS, "");
    let stated = v2::Attachment {
        width: 4000,
        height: 3000,
        ..image(FIRST, "image/png", 1000)
    };
    row.attachments = vec![stated];
    let (mut sources, mut view) = on_chat(vec![row]);
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let pixels = |sources: &Sources, view: &ViewState| {
        shown(sources, view).viewer.expect("the viewer").pixels
    };
    assert_eq!(pixels(&sources, &view), Some((4000, 3000)));
    let decoded = FullNews {
        pixels: Some((640, 480)),
        ..news(turn(&view), FullPicture::Ready)
    };
    full_news(&mut view, decoded);
    assert_eq!(pixels(&sources, &view), Some((640, 480)));
}

#[test]
fn each_page_has_the_size_its_picture_will_have() {
    let mut row = message(1, JONAS, "");
    let stated = v2::Attachment {
        width: 4000,
        height: 3000,
        ..image(FIRST, "image/png", 1000)
    };
    row.attachments = vec![stated, image(FIRST + 1, "image/png", 1000)];
    let (mut sources, mut view) = on_chat(vec![row]);
    go(&mut view, &mut sources, Command::OpenPicture(FIRST + 1));
    let viewer = shown(&sources, &view).viewer.expect("the viewer");
    let pages: Vec<_> = (viewer.pages.iter())
        .map(|page| (page.attachment, page.pixels))
        .collect();
    let first = (FIRST, Some((4000, 3000)));
    // One whose size nobody said stands at that of its small copy.
    assert_eq!(pages, [first, (FIRST + 1, None)]);
}

#[test]
fn the_viewer_and_the_menu_go_with_their_message_and_with_the_chat() {
    let open = || {
        let (mut sources, mut view) = window();
        go(&mut view, &mut sources, Command::OpenPicture(FIRST));
        go(&mut view, &mut sources, Command::OpenPictureMenu(FIRST));
        (sources, view)
    };
    let closed = |mut view: ViewState, sources: &Sources| {
        chat_upkeep(&mut view, sources);
        (looked_at(&view), view.pictures.menu) == (None, None)
    };
    let (sources, view) = open();
    assert!(!closed(view, &sources), "nothing happened");

    let (mut sources, view) = open();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, Vec::new()));
    assert!(closed(view, &sources), "the message was deleted");

    let (sources, mut view) = open();
    view.view = View::Home;
    assert!(closed(view, &sources), "the window is on Home");

    let (mut sources, view) = open();
    data(&mut sources).chats.clear();
    assert!(closed(view, &sources), "the chat is gone");
}

#[test]
fn a_picture_the_party_does_not_have_yet_is_not_asked_for() {
    let mut row = message(1, JONAS, "");
    row.attachments = vec![image(FIRST, "image/png", 1000)];
    row.delivery = Sent::Sending;
    let (mut sources, mut view) = on_chat(vec![row.clone()]);
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    assert_eq!(looked_at(&view), Some(FIRST));
    assert_eq!(wanted_full(&view, &sources), None);
    row.delivery = Sent::Sent;
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, vec![row]));
    assert!(wanted_full(&view, &sources).is_some());
}

#[test]
fn the_picture_that_is_looked_at_stays_one_whatever_becomes_of_the_chat() {
    let mut row = message(1, JONAS, "");
    row.attachments = vec![image(1, "image/png", 1000)];
    let (mut sources, mut view) = on_chat(vec![row.clone()]);
    go(&mut view, &mut sources, Command::OpenPicture(1));

    // Its small copy turns out to be none.
    let hash = PictureHash::from_slice(&row.attachments[0].sha512).expect("a hash");
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash, None)]));
    chat_upkeep(&mut view, &sources);
    assert!(shown(&sources, &view).viewer.is_some());
    // Its menu opens in the viewer as before.
    go(&mut view, &mut sources, Command::OpenPictureMenu(1));
    assert_eq!(shown(&sources, &view).picture_menu, Some(1));

    // More images come than are drawn as pictures.
    let more = u64::try_from(MAX_SHOWN_PREVIEWS).expect("a small number");
    let newer = (2..=more + 1).map(|id| {
        let mut newer = message(id, JONAS, "");
        newer.attachments = vec![image(id, "image/png", 1000)];
        newer
    });
    let rows = std::iter::once(row).chain(newer).collect();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, rows));
    chat_upkeep(&mut view, &sources);
    assert!(shown(&sources, &view).viewer.is_some());
}

/// The chat behind the viewer is drawn as it is without it: a file card
/// that became a frame would move the rows below, there and back.
#[test]
fn a_file_that_is_no_picture_keeps_its_card_behind_the_viewer() {
    let (mut sources, mut view) = window();
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash_of(12), None)]));
    let before = shown(&sources, &view).items;
    let is_card = |items: &[ChatItem]| {
        items.iter().any(|item| match item {
            ChatItem::Message(row) => row
                .attachments
                .iter()
                .any(|file| matches!(file, Attachment::File { id: 12, .. })),
            _ => false,
        })
    };
    assert!(is_card(&before));
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    assert_eq!(shown(&sources, &view).items, before);
    // Nor when the viewer is on that very file.
    go(
        &mut view,
        &mut sources,
        Command::StepPicture(PictureStep::Next),
    );
    let chat = shown(&sources, &view);
    assert_eq!(chat.viewer.expect("the viewer").attachment, 12);
    assert_eq!(chat.items, before);
}

/// A message of the user with one picture, `file`, at `delivery`.
fn own(id: u64, file: &v2::Attachment, delivery: Sent) -> ChatMessage {
    let mut row = message(id, ME, "");
    row.attachments = vec![file.clone()];
    row.delivery = delivery;
    row
}

fn unsent() -> Sent {
    Sent::Failed(RequestError::Disconnected.into())
}

/// The picture of a message that was not sent is drawn while another
/// message delivered the same file. The party hands out the file under the
/// id that message gave it.
#[test]
fn a_picture_that_was_not_sent_is_fetched_as_the_delivered_one() {
    let failed = image(FIRST, "image/png", 1000);
    let delivered = v2::Attachment {
        id: LAST,
        ..failed.clone()
    };
    let rows = vec![own(1, &failed, unsent()), own(2, &delivered, Sent::Sent)];
    let (mut sources, mut view) = on_chat(rows);
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    chat_upkeep(&mut view, &sources);
    assert_eq!(looked_at(&view), Some(FIRST));
    let wanted = wanted_full(&view, &sources).expect("the file is wanted");
    assert_eq!((wanted.picture, wanted.file), (FIRST, delivered));
}

/// The party hands out that file by the record of the delivered message, so
/// it is saved by it, and the viewer, its menu and the row say how far that
/// is.
#[test]
fn a_picture_that_was_not_sent_is_saved_as_the_delivered_one() {
    let failed = image(FIRST, "image/png", 1000);
    let delivered = v2::Attachment {
        id: LAST,
        ..failed.clone()
    };
    let rows = vec![own(1, &failed, unsent()), own(2, &delivered, Sent::Sent)];
    let (mut sources, mut view) = on_chat(rows);
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let asked = |view: &mut ViewState, sources: &Sources, command: Command| {
        let effects = route(view, sources, command, NOW);
        effects
            .into_iter()
            .map(|effect| match effect {
                Effect::Chat(ask) => ask.call,
                other => panic!("a call of the chat was expected: {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let save = |again| {
        vec![ChatCall::Download {
            attachment: Box::new(delivered.clone()),
            again,
        }]
    };
    let calls = asked(&mut view, &sources, Command::DownloadAttachment(FIRST));
    assert_eq!(calls, save(None));

    let kind = TransferKind::Download {
        attachment_id: LAST,
    };
    for (status, says) in [
        (TransferStatus::Active, Transfer::Running(25)),
        (TransferStatus::Done, Transfer::Done),
    ] {
        let row = transfer(30, kind, status);
        data(&mut sources).transfers.insert(30, row);
        let chat = shown(&sources, &view);
        let in_row = chat.picture(FIRST).map(Attachment::download);
        assert_eq!(in_row, Some(says));
        assert_eq!(chat.viewer.expect("the viewer").download, says);
        let stop = asked(&mut view, &sources, Command::CancelDownload(FIRST));
        let save_again = asked(&mut view, &sources, Command::DownloadAttachment(FIRST));
        if says == Transfer::Done {
            assert_eq!((stop, save_again), (vec![], save(Some(30))));
        } else {
            assert_eq!(stop, [ChatCall::CancelTransfer(30)]);
            assert_eq!(save_again, []);
        }
    }
}

/// The picture of a message on its way is open when the sending fails.
#[test]
fn a_viewer_that_lost_its_picture_does_not_come_back() {
    let file = image(FIRST, "image/png", 1000);
    let (mut sources, mut view) = on_chat(vec![own(1, &file, Sent::Sending)]);
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    for delivery in [unsent(), Sent::Sent] {
        data(&mut sources)
            .chats
            .insert(GENERAL, chat(GENERAL, vec![own(1, &file, delivery)]));
        chat_upkeep(&mut view, &sources);
        assert_eq!(looked_at(&view), None);
        assert_eq!(shown(&sources, &view).viewer, None);
    }
}

/// Every reset of the viewer is another wish: the driver says nothing more
/// about a wish it is done with.
#[test]
fn what_starts_the_viewer_anew_is_a_wish_of_its_own() {
    let (mut sources, mut view) = window();
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let first = wanted_full(&view, &sources);
    say(&mut view, FullPicture::Ready);
    // It is in view already: nothing is asked and nothing is lost.
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    assert_eq!(full(&view), FullPicture::Ready);
    assert_eq!(wanted_full(&view, &sources), first);
    // There and back before the driver looked.
    for step in [PictureStep::Next, PictureStep::Previous] {
        go(&mut view, &mut sources, Command::StepPicture(step));
    }
    assert_eq!(looked_at(&view), Some(FIRST));
    assert_eq!(full(&view), FullPicture::Coming(0));
    let again = wanted_full(&view, &sources);
    assert_ne!(again, first);
    // So is opening it anew, and in another chat.
    go(&mut view, &mut sources, Command::ClosePicture);
    view.leave_chat();
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let anew = wanted_full(&view, &sources);
    assert!(anew.is_some() && anew != first && anew != again);
}

#[test]
fn a_picture_without_a_small_copy_keeps_its_place_among_the_others() {
    let (mut sources, mut view) = window();
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash_of(12), None)]));
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let place = |sources: &Sources, view: &ViewState| {
        let viewer = shown(sources, view).viewer.expect("the viewer");
        (viewer.place, viewer.count)
    };
    assert_eq!(place(&sources, &view), (0, 3));
    for (step, stands) in [
        (PictureStep::Next, 1),
        (PictureStep::Next, 2),
        (PictureStep::Previous, 1),
        (PictureStep::Previous, 0),
    ] {
        go(&mut view, &mut sources, Command::StepPicture(step));
        chat_upkeep(&mut view, &sources);
        assert_eq!(place(&sources, &view), (stands, 3));
    }
}

/// Two parties may give two files the same id: what comes late of the one
/// is not taken for the other.
#[test]
fn a_file_of_another_party_with_the_same_id_is_another_picture() {
    let (mut sources, mut view) = window();
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let there = turn(&view);
    view.leave_chat();
    let (mut other, _) = window();
    go(&mut view, &mut other, Command::OpenPicture(FIRST));
    full_news(&mut view, news(there, FullPicture::Ready));
    assert_eq!(full(&view), FullPicture::Coming(0));
}

/// The chat stays on show while the client connects again, and so does what
/// is looked at in it. A session that is over takes the viewer along.
#[test]
fn a_connection_that_is_lost_does_not_close_the_viewer() {
    let (mut sources, mut view) = window();
    go(&mut view, &mut sources, Command::OpenPicture(FIRST));
    let opened = turn(&view);
    let mut lose = |view: &mut ViewState, connection: ConnectionState| {
        let before = sources.sessions.clone();
        data(&mut sources).connection = connection;
        let effects = sessions_changed(view, &before, &sources, NOW);
        chat_upkeep(view, &sources);
        (effects.len(), wanted_full(view, &sources).map(|it| it.turn))
    };
    let away = ConnectionState::Reconnecting {
        attempt: 3,
        retry_in: core::time::Duration::from_secs(5),
    };
    assert_eq!(lose(&mut view, away), (0, Some(opened)));
    assert_eq!(looked_at(&view), Some(FIRST));

    let over = ConnectionState::Disconnected(DisconnectReason::Closed(CloseCode::Kicked));
    assert_eq!(lose(&mut view, over), (1, None));
    assert_eq!(looked_at(&view), None);
}
