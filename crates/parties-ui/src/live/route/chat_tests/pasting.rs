//! What a paste asks of the engine, and what the window says about what was
//! not attached.

use std::path::PathBuf;

use parties_core::ConnectionState;

use super::super::super::effect::{Attached, NotAttached};
use super::*;
use crate::model::PastedPicture;

const PICTURE: &str = "Screenshot 2026-03-14 at 12.00.00.png";

fn picture() -> PastedPicture {
    PastedPicture::new(1, 1, &[1, 2, 3, 255]).expect("a picture")
}

fn failures(view: &ViewState) -> Vec<&str> {
    assert!(
        texts(view)
            .iter()
            .all(|(_, kind)| *kind == ToastKind::Failed)
    );
    texts(view).into_iter().map(|(text, _)| text).collect()
}

/// The number of the row the one call among `effects` is about.
fn the_row(effects: &[Effect]) -> u64 {
    the_call(effects).row().expect("something is attached")
}

fn became(number: u64, uploads: &[u64], refused: Vec<NotAttached>) -> ChatDone {
    ChatDone::Attached(Attached {
        number,
        uploads: uploads.to_vec(),
        refused,
    })
}

/// The chips of the composer: the name of each, and how far it is.
fn chips(view: &ViewState, sources: &Sources) -> Vec<(String, Transfer)> {
    shown(sources, view)
        .uploads
        .into_iter()
        .map(|chip| (chip.name, chip.state))
        .collect()
}

/// Puts an upload that has arrived at the party into the draft.
fn uploaded(sources: &mut Sources, id: u64) {
    let party = data(sources);
    let kind = TransferKind::Upload {
        channel_id: GENERAL,
    };
    let row = transfer(id, kind, TransferStatus::Done);
    party.transfers.insert(id, row);
    let chat = party.chats.get_mut(&GENERAL).expect("the chat");
    chat.uploads.push(id);
}

/// The transfers the message in the composer goes out with; `None` when it
/// does not go out.
fn sent_with(view: &mut ViewState, sources: &Sources) -> Option<Vec<u64>> {
    let effects = go(view, sources, Command::SendDraft);
    (!effects.is_empty()).then(|| match the_call(&effects) {
        ChatCall::Send { uploads, .. } => uploads.clone(),
        other => panic!("a message was expected, not {other:?}"),
    })
}

/// A chat with a text in its composer and what `pasted` attaches on the way
/// to being an upload, and the number of its row.
fn on_the_way(pasted: Pasted) -> (Sources, ViewState, u64) {
    let (sources, mut view) = talking(vec![message(1, JONAS, "hello")]);
    view.draft = "look".to_owned();
    let asked = go(&mut view, &sources, Command::AttachPasted(pasted));
    let row = the_row(&asked);
    assert_eq!(sent_with(&mut view, &sources), None, "it is held back");
    assert_eq!(view.draft, "look");
    (sources, view, row)
}

#[test]
fn a_message_does_not_go_out_without_what_was_just_pasted() {
    let files = |names: &[&str]| Pasted::Files(names.iter().map(PathBuf::from).collect());
    for (pasted, name) in [
        (Pasted::Picture(picture()), PICTURE),
        (files(&["folder/one.txt"]), "one.txt"),
        (files(&["one.txt", "two.txt"]), "2 files"),
    ] {
        let (mut sources, mut view, row) = on_the_way(pasted);
        let chip = (name.to_owned(), Transfer::Running(0));
        assert_eq!(chips(&view, &sources), std::slice::from_ref(&chip));
        let shown = shown(&sources, &view);
        assert_eq!(shown.uploads[0].id, row);
        assert!(!shown.uploads_ready());

        // The upload is there before the driver says so: still held back,
        // for there may be more of them.
        uploaded(&mut sources, 1);
        assert_eq!(chips(&view, &sources).last(), Some(&chip));
        assert_eq!(sent_with(&mut view, &sources), None);
        let ended = became(row, &[1], Vec::new());
        assert!(done(&mut view, &sources, ended).is_empty());
        assert_eq!(chips(&view, &sources).len(), 1);
        assert_eq!(sent_with(&mut view, &sources), Some(vec![1]));
        assert!(view.toasts.is_empty());
    }
}

#[test]
fn files_of_the_paperclip_hold_the_message_back_once_they_are_chosen() {
    let (sources, mut view) = talking(vec![message(1, JONAS, "hello")]);
    view.draft = "look".to_owned();
    go(&mut view, &sources, Command::AttachFile);
    // The dialog is open: nothing is chosen, and nothing waits for it.
    assert!(chips(&view, &sources).is_empty());
    let files: Vec<PathBuf> = vec!["one.txt".into()];
    let asked = done(&mut view, &sources, ChatDone::Chosen(files.clone()));
    let row = the_row(&asked);
    assert_eq!(
        the_call(&asked),
        &ChatCall::AttachFiles {
            number: row,
            files: files.clone(),
            room: 10
        }
    );
    assert_eq!(
        chips(&view, &sources),
        [("one.txt".to_owned(), Transfer::Running(0))]
    );
    assert_eq!(sent_with(&mut view, &sources), None);

    // The dialog was closed: nothing waits.
    view.attaching.clear();
    assert!(done(&mut view, &sources, ChatDone::Chosen(Vec::new())).is_empty());
    assert!(chips(&view, &sources).is_empty() && view.toasts.is_empty());

    // The window went to another chat while the dialog was open.
    go(&mut view, &sources, Command::SelectChannel(ChannelId(52)));
    view.leave_party_view();
    view.front = None;
    chat_upkeep(&mut view, &sources);
    assert!(done(&mut view, &sources, ChatDone::Chosen(files)).is_empty());
    assert!(view.attaching.is_empty());
    assert_eq!(failures(&view).len(), 1);
}

#[test]
fn a_chip_can_be_taken_off_before_it_is_an_upload() {
    let (mut sources, mut view, row) = on_the_way(Pasted::Picture(picture()));
    assert!(go(&mut view, &sources, Command::RemoveUpload(row)).is_empty());
    assert!(chips(&view, &sources).is_empty());
    // It became an upload in the last moment: that one is cancelled, and
    // nothing is said.
    uploaded(&mut sources, 1);
    let late = done(&mut view, &sources, became(row, &[1], Vec::new()));
    assert_eq!(the_call(&late), &ChatCall::CancelTransfer(1));
    data(&mut sources).chats.get_mut(&GENERAL).unwrap().uploads = Vec::new();
    assert!(view.toasts.is_empty());
    assert_eq!(sent_with(&mut view, &sources), Some(Vec::new()));
}

#[test]
fn whatever_ends_a_paste_leaves_a_composer_that_sends() {
    type End = fn(&mut Sources, &mut ViewState, u64);
    let refused: End = |sources, view, row| {
        let why = NotAttached::Refused(TransferError::TooMany);
        done(view, sources, became(row, &[], vec![why]));
        assert_eq!(failures(view).len(), 1);
    };
    let connection_lost: End = |sources, view, _| {
        let before = sources.sessions.clone();
        data(sources).connection = ConnectionState::Reconnecting {
            attempt: 1,
            retry_in: Duration::ZERO,
        };
        chat_changed(view, &before, sources, NOW);
        assert_eq!(
            failures(view),
            ["The file was not attached. The connection to the party ended."]
        );
    };
    let another_channel: End = |sources, view, _| {
        go(view, sources, Command::SelectChannel(ChannelId(52)));
        chat_upkeep(view, sources);
        assert!(view.attaching.is_empty());
        view.draft = "look".to_owned();
    };
    let party_left: End = |sources, view, _| {
        view.front = None;
        chat_upkeep(view, sources);
        assert!(view.attaching.is_empty());
        view.front = Some(1);
        chat_upkeep(view, sources);
    };
    let session_gone: End = |sources, view, _| {
        let sessions = core::mem::take(&mut sources.sessions);
        chat_upkeep(view, sources);
        assert!(view.attaching.is_empty());
        sources.sessions = sessions;
        chat_upkeep(view, sources);
    };
    let nobody_asked: End = |_, view, row| {
        let call = ChatCall::AttachPicture {
            number: row,
            name: PICTURE.to_owned(),
            picture: picture(),
        };
        view.attaching
            .not_asked(&[super::super::chat::call(KEY, call)]);
    };
    for (name, end) in [
        ("refused", refused),
        ("connection lost", connection_lost),
        ("another channel", another_channel),
        ("party left", party_left),
        ("session gone", session_gone),
        ("nobody asked", nobody_asked),
    ] {
        let (mut sources, mut view, row) = on_the_way(Pasted::Picture(picture()));
        let party = data(&mut sources);
        party.chats.insert(52, chat(52, Vec::new()));
        party.channels = table(
            vec![
                channel(GENERAL, ChannelKind::Text, "general"),
                channel(52, ChannelKind::Text, "clips"),
            ],
            |channel| channel.id,
        );
        end(&mut sources, &mut view, row);
        assert!(view.attaching.is_empty(), "{name}");
        let effects = go(&mut view, &sources, Command::SendDraft);
        assert!(
            matches!(
                effects.as_slice(),
                [Effect::Chat(ask)] if matches!(ask.call, ChatCall::Send { .. })
            ),
            "{name}: {effects:?}"
        );
    }
}

#[test]
fn a_paste_without_a_connection_waits_for_it_as_an_upload_does() {
    let (mut sources, mut view, _) = on_the_way(Pasted::Picture(picture()));
    data(&mut sources).connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::ZERO,
    };
    let before = sources.sessions.clone();
    chat_changed(&mut view, &before, &sources, NOW);
    assert_eq!(chips(&view, &sources).len(), 1);
    assert!(view.toasts.is_empty());
}

#[test]
fn a_paste_is_attached_as_the_paperclip_attaches() {
    let (mut sources, mut view) = talking(vec![message(1, JONAS, "hello")]);
    let files: Vec<PathBuf> = vec!["one.txt".into(), "two.txt".into()];
    let paste = |view: &mut ViewState, sources: &Sources, pasted| {
        go(view, sources, Command::AttachPasted(pasted))
    };
    data(&mut sources).chats.get_mut(&GENERAL).unwrap().uploads = vec![1, 2, 3];
    let asked = paste(&mut view, &sources, Pasted::Files(files.clone()));
    assert_eq!(
        the_call(&asked),
        &ChatCall::AttachFiles {
            number: the_row(&asked),
            files: files.clone(),
            room: 7
        }
    );
    let asked = paste(&mut view, &sources, Pasted::Picture(picture()));
    assert_eq!(
        the_call(&asked),
        &ChatCall::AttachPicture {
            number: the_row(&asked),
            name: PICTURE.to_owned(),
            picture: picture(),
        }
    );
    // What is no upload yet takes its places of the message as well.
    let asked = paste(&mut view, &sources, Pasted::Files(files.clone()));
    assert!(matches!(
        the_call(&asked),
        ChatCall::AttachFiles { room: 4, .. }
    ));
    assert!(
        view.toasts.is_empty(),
        "nothing is said about what is attached"
    );

    // A picture beyond the bounds is not a text: the user is told.
    assert!(paste(&mut view, &sources, Pasted::PictureTooLarge).is_empty());
    assert_eq!(
        failures(&view),
        [
            "The file was not attached. The picture has too many pixels to be pasted. \
             Save it as a file and attach the file."
        ]
    );
    view.toasts.clear();

    // Ten files and no more, whatever is pasted.
    data(&mut sources).chats.get_mut(&GENERAL).unwrap().uploads = (10..20).collect();
    for pasted in [Pasted::Files(files), Pasted::Picture(picture())] {
        assert!(paste(&mut view, &sources, pasted).is_empty());
        assert_eq!(failures(&view), ["A message takes ten files at most."]);
        view.toasts.clear();
    }
}

#[test]
fn who_may_not_attach_is_told_and_nothing_is_asked_for() {
    let (mut sources, mut view) = talking(vec![message(1, JONAS, "hello")]);
    let may = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES;
    let rights = |sources: &mut Sources, rights| {
        data(sources).channel_permissions = Arc::new(BTreeMap::from([(GENERAL, rights)]));
    };
    rights(&mut sources, may);
    let commands = || {
        [
            Command::AttachFile,
            Command::AttachPasted(Pasted::Files(vec!["one.txt".into()])),
            Command::AttachPasted(Pasted::Picture(picture())),
            Command::AttachPasted(Pasted::PictureTooLarge),
        ]
    };
    for command in commands() {
        assert!(go(&mut view, &sources, command).is_empty());
        assert_eq!(
            failures(&view),
            ["The file was not attached. You may not attach files in this channel."]
        );
        view.toasts.clear();
    }

    // In a timeout it is the timeout that says so, and only until it ends.
    let mut me = data(&mut sources).member(ME).expect("the user").clone();
    me.timeout_until_ms = NOW as u64 + 1;
    data(&mut sources).members = table(vec![me], |row| row.user_id);
    assert!(go(&mut view, &sources, Command::AttachFile).is_empty());
    assert_eq!(
        failures(&view),
        ["The file was not attached. You are in a timeout and cannot write until it ends."]
    );
    view.toasts.clear();

    // With the right it is asked for.
    rights(&mut sources, may | Permissions::ATTACH_FILES);
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::AttachFile)),
        &ChatCall::Attach {
            room: Chat::MAX_UPLOADS
        }
    );
    assert!(view.toasts.is_empty());
}

#[test]
fn everything_that_was_not_attached_has_its_reason() {
    let (sources, mut view) = talking(vec![message(1, JONAS, "hello")]);
    done(
        &mut view,
        &sources,
        became(
            1,
            &[],
            vec![
                NotAttached::NoFile,
                NotAttached::NoRoom,
                NotAttached::Picture,
            ],
        ),
    );
    assert_eq!(
        failures(&view),
        [
            "The file was not attached. Only files can be attached, not folders.",
            "A message takes ten files at most.",
            "The file was not attached. Nothing could be made of the picture. \
             Save it as a file and attach the file.",
        ]
    );
    view.toasts.clear();
    // A file on a share that dropped out.
    let unreadable = vec![NotAttached::Unreadable];
    done(&mut view, &sources, became(1, &[], unreadable));
    assert_eq!(
        failures(&view),
        ["The file was not attached. The file could not be read or written on this device."]
    );
    view.toasts.clear();
    // One the engine did not take.
    let refused = NotAttached::Refused(TransferError::TooMany);
    done(&mut view, &sources, became(1, &[], vec![refused]));
    assert_eq!(
        failures(&view),
        ["The file was not attached. Too many files are on their way already."]
    );
}
