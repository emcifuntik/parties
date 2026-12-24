//! The files of the chat: attached from the dialog of the shell and from a
//! paste, sent, and saved by somebody else.

use lurq::app::events::{ClipboardContent, ClipboardImage};
use lurq::app::{App, SyntheticInput, Tree};
use parties_ui::model::{Pasted, PastedPicture};
use parties_ui::{Shell, theme};

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_draft_keeps_its_text_and_its_files_while_another_channel_is_open() {
    let dir = TempDir::new("live-chat-kept");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        channel,
        ..
    } = kitchen().await;
    let other = text_channel(&mila, "garden").await;
    open(&mila, channel).await;

    let source = dir.file("plan.txt");
    std::fs::write(&source, b"half a plan").expect("the file is written");
    milas.lock().unwrap().attach = vec![source];
    mila.dispatch(Command::AttachFile);
    mila.until("the upload", |state| {
        state
            .chat
            .uploads
            .first()
            .is_some_and(|upload| upload.state == Transfer::Done)
    })
    .await;
    mila.model.draft_signal().set("the plan".to_owned());
    mila.settled().await;

    // Another channel: an empty composer.
    open(&mila, other).await;
    let state = mila.state();
    assert!(state.chat.uploads.is_empty());
    assert_eq!(state.draft, "");

    // Back: the text and the file are there, and the message goes out
    // with both.
    open(&mila, channel).await;
    let state = mila
        .until("the draft again", |state| {
            state.draft == "the plan" && state.chat.uploads.len() == 1
        })
        .await;
    assert_eq!(state.chat.uploads[0].name, "plan.txt");
    mila.dispatch(Command::SendDraft);
    jonas
        .until("the message with its file", |state| {
            messages(state)
                .iter()
                .any(|row| row.text == "the plan" && row.attachments.len() == 1)
        })
        .await;

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_is_uploaded_by_one_window_and_saved_by_the_other() {
    let dir = TempDir::new("live-chat-files");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        jonas_s,
        ..
    } = kitchen().await;

    // Without a file from the shell nothing is attached.
    mila.dispatch(Command::AttachFile);
    mila.settled().await;
    assert!(mila.state().chat.uploads.is_empty());

    // 200 KiB that no two places of the file share.
    let content: Vec<u8> = (0..200 * 1024_u32)
        .map(|at| (at.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let source = dir.file("notes.bin");
    std::fs::write(&source, &content).expect("the file is written");
    milas.lock().unwrap().attach = vec![source];
    mila.dispatch(Command::AttachFile);
    let state = mila
        .until("the upload", |state| {
            state
                .chat
                .uploads
                .first()
                .is_some_and(|upload| upload.state == Transfer::Done)
        })
        .await;
    assert_eq!(
        (
            state.chat.uploads[0].name.as_str(),
            state.chat.uploads[0].size.as_str()
        ),
        ("notes.bin", "200.0 KB")
    );
    // The message goes out with its file, and the draft has none left.
    say(&mila, "the notes").await;
    let state = jonas
        .until("the message with the file", |state| {
            messages(state)
                .iter()
                .any(|row| row.text == "the notes" && !row.attachments.is_empty())
        })
        .await;
    mila.until("an empty draft", |state| state.chat.uploads.is_empty())
        .await;
    let Attachment::File {
        id,
        name,
        size,
        download,
        can_show,
        ..
    } = message(&state, "the notes").attachments[0].clone()
    else {
        panic!("a file card");
    };
    assert!(!can_show, "a file that is no image offers no picture");
    assert_eq!(
        (name.as_str(), size.as_str(), download),
        ("notes.bin", "200.0 KB", Transfer::Idle)
    );

    // Jonas saves it where his shell says. The name of the file is shown
    // to the shell and names no path.
    let saved = dir.file("saved by jonas.bin");
    jonas_s.lock().unwrap().save = Some(saved.clone());
    jonas.dispatch(Command::DownloadAttachment(id));
    let state = jonas
        .until("the saved file", |state| {
            matches!(
                message(state, "the notes").attachments.first(),
                Some(Attachment::File {
                    download: Transfer::Done,
                    ..
                })
            )
        })
        .await;
    assert_eq!(jonas_s.lock().unwrap().asked_to_save, ["notes.bin"]);
    assert_eq!(std::fs::read(&saved).expect("the file is there"), content);
    let state = if state.toasts.is_empty() {
        jonas
            .until("the notice", |state| !state.toasts.is_empty())
            .await
    } else {
        state
    };
    assert_eq!(notices(&state), ["File saved"]);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// The names of the files in the composer, once `count` of them are there
/// and at the party.
async fn attached(live: &Live, count: usize) -> Vec<String> {
    let state = live
        .until("the uploads", |state| {
            let uploads = &state.chat.uploads;
            uploads.len() == count && uploads.iter().all(|file| file.state == Transfer::Done)
        })
        .await;
    let names = state.chat.uploads.into_iter().map(|file| file.name);
    names.collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_pasted_into_the_window_arrives_as_it_was() {
    let dir = TempDir::new("live-chat-pasted");
    let Kitchen {
        server,
        mila,
        jonas,
        jonas_s,
        ..
    } = kitchen().await;
    // The window of Mila, as it is drawn, with the caret in the composer.
    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = Tree::new();
    tree.resize(1440, 900);
    tree.mount_root::<Shell>(&mut app, mila.model.clone());
    tree.pass_headless(&mut app);

    let pixels: Vec<u8> = (0..96 * 40_u32)
        .flat_map(|at| [at as u8, (at >> 4) as u8, (at >> 8) as u8, 255])
        .collect();
    let picture = ClipboardImage::from_rgba(96, 40, pixels.clone()).expect("a picture");
    // As a driven client is given a paste: the clipboard of the computer
    // is not read.
    lurq::app::synthetic_input::apply(
        &mut tree,
        &SyntheticInput::paste(ClipboardContent::image(picture)),
    );
    let names = attached(&mila, 1).await;
    assert!(
        names[0].starts_with("Screenshot 20") && names[0].ends_with(".png"),
        "{names:?}"
    );
    let state = mila
        .until("the small copy of the picture", |state| {
            state.chat.uploads[0].picture.is_some()
        })
        .await;
    assert_eq!(state.chat.uploads[0].kind, FileKind::Image);
    // It waits for the user to send it.
    assert!(messages(&state).is_empty());
    say(&mila, "look").await;
    let state = jonas
        .until("the message with the picture", |state| {
            messages(state)
                .iter()
                .any(|row| row.text == "look" && !row.attachments.is_empty())
        })
        .await;
    let Attachment::Image { id, name, .. } = message(&state, "look").attachments[0].clone() else {
        panic!("a picture");
    };
    assert_eq!(name, names[0]);

    let saved = dir.file("saved.png");
    jonas_s.lock().unwrap().save = Some(saved.clone());
    jonas.dispatch(Command::DownloadAttachment(id));
    jonas
        .until("the saved file", |state| {
            notices(state).contains(&"File saved")
        })
        .await;
    let file = std::fs::read(&saved).expect("the file is there");
    let shown = image::load_from_memory(&file)
        .expect("a picture")
        .into_rgba8();
    assert_eq!(shown.dimensions(), (96, 40));
    assert_eq!(shown.into_raw(), pixels);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// The files `live` gets with the message that says `text`.
async fn files_with(live: &Live, text: &str) -> usize {
    let state = live
        .until("the message", |state| {
            texts(state).iter().any(|row| row == text)
        })
        .await;
    message(&state, text).attachments.len()
}

/// Enter is pressed at once, while the engine knows nothing yet of the
/// picture: a screenshot of a 4K screen takes a while to be made a file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_sent_right_after_a_picture_was_pasted_has_the_picture() {
    let Kitchen {
        server,
        mila,
        jonas,
        ..
    } = kitchen().await;
    let pixels = vec![200; 3840 * 2160 * 4];
    let screen = PastedPicture::new(3840, 2160, &pixels).expect("a picture");
    let paste = || Command::AttachPasted(Pasted::Picture(screen.clone()));
    mila.dispatch(paste());
    say(&mila, "the screen").await;
    assert_eq!(files_with(&jonas, "the screen").await, 1);

    // A chip that is taken off at once: nothing of it is sent.
    mila.dispatch(paste());
    let chip = mila.state().chat.uploads[0].clone();
    assert_eq!(
        (chip.state, chip.kind),
        (Transfer::Running(0), FileKind::Image)
    );
    mila.dispatch(Command::RemoveUpload(chip.id));
    assert!(mila.state().chat.uploads.is_empty());
    say(&mila, "only words").await;
    assert_eq!(files_with(&jonas, "only words").await, 0);
    assert!(mila.state().toasts.is_empty(), "{:?}", mila.state().toasts);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_sent_right_after_a_file_was_pasted_or_chosen_has_the_file() {
    let dir = TempDir::new("live-chat-at-once");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;
    let file = dir.file("one.txt");
    std::fs::write(&file, b"content").expect("the file is written");
    mila.dispatch(Command::AttachPasted(Pasted::Files(vec![file.clone()])));
    say(&mila, "pasted").await;
    assert_eq!(files_with(&jonas, "pasted").await, 1);

    // From the paperclip: as soon as the file is in the composer.
    milas.lock().unwrap().attach = vec![file];
    mila.dispatch(Command::AttachFile);
    mila.until("a chip", |state| !state.chat.uploads.is_empty())
        .await;
    say(&mila, "chosen").await;
    assert_eq!(files_with(&jonas, "chosen").await, 1);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// The window goes to another channel while the picture is being made a
/// file: the user is told, and both composers are free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_is_given_up_with_the_chat_it_was_pasted_into() {
    let Kitchen {
        server,
        mila,
        jonas,
        channel,
        ..
    } = kitchen().await;
    let other = text_channel(&mila, "garden").await;
    open(&mila, channel).await;
    let pixels = vec![200; 3840 * 2160 * 4];
    let screen = PastedPicture::new(3840, 2160, &pixels).expect("a picture");
    mila.dispatch(Command::AttachPasted(Pasted::Picture(screen)));
    mila.dispatch(Command::SelectChannel(other));
    let state = mila
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(
        notices(&state),
        ["The file was not attached. The chat is not open any more."]
    );
    open(&mila, other).await;
    assert!(mila.state().chat.uploads.is_empty());
    say(&mila, "in the garden").await;
    open(&mila, channel).await;
    assert!(mila.state().chat.uploads.is_empty());
    say(&mila, "in the kitchen").await;
    assert_eq!(files_with(&jonas, "in the kitchen").await, 0);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// A key that is held down pastes the same screen again and again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fourth_picture_is_refused_while_three_are_made_files() {
    let Kitchen {
        server,
        mila,
        jonas,
        ..
    } = kitchen().await;
    // Noise, which takes longest to make a file of.
    let pixels: Vec<u8> = (0..3840 * 2160_u32)
        .flat_map(|at| (at.wrapping_mul(2_654_435_761) | 0xff).to_be_bytes())
        .collect();
    let picture = PastedPicture::new(3840, 2160, &pixels).expect("a picture");
    for _ in 0..4 {
        mila.dispatch(Command::AttachPasted(Pasted::Picture(picture.clone())));
    }
    let state = mila
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(
        notices(&state),
        ["The file was not attached. Too many files are on their way already."]
    );
    assert_eq!(attached(&mila, 3).await.len(), 3);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_what_was_pasted_the_files_that_fit_are_attached() {
    let dir = TempDir::new("live-chat-pasted-files");
    let Kitchen {
        server,
        mila,
        jonas,
        ..
    } = kitchen().await;
    let folder = dir.file("a folder");
    std::fs::create_dir(&folder).expect("a folder");
    let mut files = vec![folder];
    for number in 0..11 {
        let file = dir.file(&format!("{number:02}.txt"));
        std::fs::write(&file, format!("file {number}")).expect("the file is written");
        files.push(file);
    }
    mila.dispatch(Command::AttachPasted(Pasted::Files(files)));
    let wanted: Vec<String> = (0..10).map(|number| format!("{number:02}.txt")).collect();
    assert_eq!(attached(&mila, 10).await, wanted);
    let state = mila
        .until("both reasons", |state| state.toasts.len() == 2)
        .await;
    assert_eq!(
        notices(&state),
        [
            "The file was not attached. Only files can be attached, not folders.",
            "A message takes ten files at most.",
        ]
    );
    // The message goes out at once: its files took nothing of what the
    // party allows for messages.
    say(&mila, "ten files").await;
    jonas
        .until("the message with its files", |state| {
            messages(state)
                .iter()
                .any(|row| row.text == "ten files" && row.attachments.len() == 10)
        })
        .await;

    // One file beyond what a member may upload, beside one that is not.
    let large = dir.file("large.bin");
    let file = std::fs::File::create(&large).expect("a file");
    file.set_len(51 * 1024 * 1024).expect("a long file");
    let pasted = Pasted::Files(vec![large, dir.file("00.txt")]);
    jonas.dispatch(Command::AttachPasted(pasted));
    let state = jonas
        .until("what became of both", |state| {
            let uploads = &state.chat.uploads;
            let states: Vec<_> = uploads.iter().map(|file| file.state).collect();
            states == [Transfer::Failed, Transfer::Done]
        })
        .await;
    assert_eq!(
        notices(&state),
        ["A file was not uploaded. The file has 51.0 MB; you may upload 50.0 MB at most here."]
    );

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// The right to attach was taken away and the window does not know yet: the
/// party says no, and the user is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paste_the_party_refuses_says_which_right_is_missing() {
    let mut ready = snapshot("Night Shift");
    let rights = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES;
    ready.channel_permissions.push(v2::ChannelPermissions {
        channel_id: GENERAL,
        permissions: rights.bits(),
    });
    let mut server = TestServer::start(1, ready);
    let live = Live::start().await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    let hello = v2::Message {
        id: 400,
        channel_id: GENERAL,
        author_id: 8,
        text: "hello".to_owned(),
        ..v2::Message::default()
    };
    peer.any_bulk().await.history(vec![hello], true).await;
    live.until("the first page", |state| messages(state).len() == 1)
        .await;

    let picture = PastedPicture::new(1, 1, &[1, 2, 3, 255]).expect("a picture");
    live.dispatch(Command::AttachPasted(Pasted::Picture(picture)));
    let (id, begin) = peer
        .expect(|body| match body {
            Body::BeginUpload(begin) => Some(begin),
            _ => None,
        })
        .await;
    assert!(begin.name.starts_with("Screenshot "), "{}", begin.name);
    assert_eq!((begin.width, begin.height), (1, 1));
    peer.status(
        id,
        v2::Status {
            code: StatusCode::PermissionDenied as i32,
            missing_permissions: Permissions::ATTACH_FILES.bits(),
            ..v2::Status::default()
        },
    )
    .await;
    let state = live
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(
        notices(&state),
        ["A file was not uploaded. You need the permission \"Attach files\" for that."]
    );
    assert_eq!(state.chat.uploads[0].state, Transfer::Failed);

    live.core.stop().await;
    server.shutdown().await;
}
