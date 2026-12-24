//! The chat, its files, profile pictures and the first join code behind the
//! window, end to end.
//!
//! Most of it runs against the real server in process: what
//! `parties-server` answers, not what a script says it answers. Two windows
//! (their view models, without a window) sit in one party and see each
//! other. Paging back through history and a send the party refuses run
//! against the scripted server, which answers what the test tells it.

#![cfg(feature = "live")]

mod live_support;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use live_support::real::{RealServer, TempDir};
use live_support::{GENERAL, Live, ME, POLL, Setup, TestServer, snapshot, soon};
use parties_identity::JoinLink;
use parties_perm::Permissions;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, StatusCode, fetch_history, response};
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::live::{FileRequest, LiveOptions};
use parties_ui::model::{
    Attachment, ChannelId, ChatDrawer, ChatItem, Delivery, FileKind, MentionQuery, MentionTarget,
    Message, MessageId, Prompt, ShellState, ToastKind, Transfer, View,
};

/// The files a test hands to the hooks of the shell, in place of dialogs.
#[derive(Default)]
struct Chosen {
    /// What "attach a file" returns.
    attach: Vec<PathBuf>,
    /// Where "save as" puts a file.
    save: Option<PathBuf>,
    /// What "choose a picture" returns.
    picture: Option<PathBuf>,
    /// What was put on the clipboard.
    copied: Vec<String>,
    /// The names "save as" was asked with.
    asked_to_save: Vec<String>,
}

/// A client with the identity of `seed` and the name `name`, whose shell
/// answers from `chosen`.
async fn client(seed: u8, name: &'static str) -> (Live, Arc<Mutex<Chosen>>) {
    let chosen = Arc::new(Mutex::new(Chosen::default()));
    let live = Live::with(Setup {
        identity: Some(seed),
        name,
        options: LiveOptions {
            files: Some({
                let chosen = Arc::clone(&chosen);
                Arc::new(move |request: &FileRequest| {
                    let mut chosen = chosen.lock().unwrap();
                    match request {
                        FileRequest::Attach => chosen.attach.clone(),
                        FileRequest::Picture => chosen.picture.iter().cloned().collect(),
                        FileRequest::Save { name } => {
                            chosen.asked_to_save.push(name.clone());
                            chosen.save.iter().cloned().collect()
                        }
                    }
                })
            }),
            clipboard: Some({
                let chosen = Arc::clone(&chosen);
                Arc::new(move |text: &str| chosen.lock().unwrap().copied.push(text.to_owned()))
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    (live, chosen)
}

/// Pastes `code` into the join dialog and goes on.
fn present_code(live: &Live, code: &str) {
    live.dispatch(Command::JoinWithCode);
    live.model.join_code_dialog_signal().set(code.to_owned());
    live.dispatch(Command::ContinueJoin);
}

/// Comes into a new server as its owner, with the first join code of the
/// server pasted into the join dialog.
async fn claim(live: &Live, server: &RealServer) {
    present_code(live, &server.first_code());
    live.until("the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
}

/// The owner makes a join code through the party menu; this is its link.
async fn invite(owner: &Live) -> JoinLink {
    owner.dispatch(Command::CreatePartyJoinCode);
    owner
        .until(
            "the dialog of a new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if !code.is_made()),
        )
        .await;
    owner.dispatch(Command::AcceptPrompt);
    let state = owner
        .until(
            "the new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if code.is_made()),
        )
        .await;
    let Some(Prompt::JoinCode(code)) = state.prompt else {
        unreachable!("the dialog shows the code");
    };
    owner.dispatch(Command::CancelPrompt);
    code.link.parse().expect("a join link")
}

/// Joins through a link pasted into the join dialog.
async fn join(live: &Live, link: &JoinLink) {
    present_code(live, link.to_uri().as_str());
    live.until("the party it joined", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.me.user.0 != 0
    })
    .await;
}

/// Makes a text channel through its dialog.
async fn text_channel(owner: &Live, name: &'static str) -> ChannelId {
    owner.dispatch(Command::AskCreateChannel { voice: false });
    owner.model.prompt_name_signal().set(name.to_owned());
    owner.dispatch(Command::AcceptPrompt);
    let state = owner
        .until("the new channel", |state| {
            state
                .text_channels
                .iter()
                .any(|channel| channel.name == name)
        })
        .await;
    state
        .text_channels
        .iter()
        .find(|channel| channel.name == name)
        .map(|channel| channel.id)
        .expect("the channel is listed")
}

/// Opens a channel and waits until the window is on it. The engine opens
/// the chat a moment later, and a file attached before that is not taken:
/// the owner, whose window says so by what they may do there, waits for it.
async fn open(live: &Live, channel: ChannelId) {
    live.dispatch(Command::SelectChannel(channel));
    live.until("the channel", |state| {
        state.chat.channel == channel && (state.chat.can_moderate || !state.party.owned)
    })
    .await;
}

/// A server with an owner and a second member, both on the text channel
/// "kitchen".
struct Kitchen {
    server: RealServer,
    mila: Live,
    milas: Arc<Mutex<Chosen>>,
    jonas: Live,
    jonas_s: Arc<Mutex<Chosen>>,
    channel: ChannelId,
}

async fn kitchen() -> Kitchen {
    let server = RealServer::start(200);
    let (mila, milas) = client(9, "Mila").await;
    claim(&mila, &server).await;
    let channel = text_channel(&mila, "kitchen").await;
    let link = invite(&mila).await;
    let (jonas, jonas_s) = client(10, "Jonas").await;
    join(&jonas, &link).await;
    jonas
        .until("the channel of the owner", |state| {
            state
                .text_channels
                .iter()
                .any(|listed| listed.id == channel)
        })
        .await;
    open(&mila, channel).await;
    open(&jonas, channel).await;
    Kitchen {
        server,
        mila,
        milas,
        jonas,
        jonas_s,
        channel,
    }
}

fn messages(state: &ShellState) -> Vec<Message> {
    state
        .chat
        .items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(message) => Some((**message).clone()),
            _ => None,
        })
        .collect()
}

fn texts(state: &ShellState) -> Vec<String> {
    messages(state)
        .into_iter()
        .map(|message| message.text)
        .collect()
}

fn message(state: &ShellState, text: &str) -> Message {
    messages(state)
        .into_iter()
        .find(|message| message.text == text)
        .unwrap_or_else(|| panic!("no message says {text:?}"))
}

/// Writes `text` into the composer and sends it. A chat that was opened
/// a moment ago takes nothing until its first page is there: the draft
/// stays in the composer then, and is sent again.
async fn say(live: &Live, text: &str) {
    soon(async {
        loop {
            live.model.draft_signal().set(text.to_owned());
            live.dispatch(Command::SendDraft);
            if live.state().draft.is_empty() {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

fn notices(state: &ShellState) -> Vec<&str> {
    state
        .toasts
        .iter()
        .map(|toast| toast.text.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_join_code_pasted_into_the_join_dialog_makes_the_user_the_owner() {
    let server = RealServer::start(201);
    let (live, _) = client(9, "Mila").await;

    // A code of this server whose secret is not the server's is refused
    // as any wrong join code is. It stays in the field, to be compared
    // with the one that was given.
    let wrong = server.link(Some("7KQ2M-9X01T")).to_code().to_string();
    present_code(&live, &wrong);
    let state = live
        .until("the refusal", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    let dialog = state.join.expect("the dialog is open");
    assert_eq!(
        dialog.error.as_deref(),
        Some("This code was already used or has expired.")
    );
    assert_eq!(dialog.code, wrong);
    assert!(
        state.switcher.parties.is_empty(),
        "a refused code leaves no party"
    );
    live.dispatch(Command::CancelJoin);

    // The first code of the server admits its bearer, as the owner. The
    // code alone was typed: the address and the key came out of it.
    let code = server.first_code();
    present_code(&live, &code);
    let state = live
        .until("the party it owns", |state| {
            matches!(state.switcher.view, View::Party(_)) && state.party.owned
        })
        .await;
    assert_eq!(state.join, None);
    assert_eq!(state.switcher.parties.len(), 1);
    // Nothing the window holds repeats the code or its secret.
    let secret = server
        .claim
        .clone()
        .expect("a first code")
        .expose()
        .to_string();
    let shown = format!("{state:?}");
    assert!(!shown.contains(&code) && !shown.contains(&secret));
    assert_eq!(live.model.join_code_dialog_signal().get_untracked(), "");
    // Nor does the client database: the party is there, without a
    // credential.
    let stored = live
        .store(|store| format!("{:?}", store.parties().expect("the parties")))
        .await;
    assert!(!stored.contains(&code) && !stored.contains(&secret));

    // Spent: the same code admits nobody else.
    let (second, _) = client(10, "Jonas").await;
    present_code(&second, &code);
    let state = second
        .until("the refusal", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    assert!(state.switcher.parties.is_empty());
    assert_eq!(
        state.join.and_then(|dialog| dialog.error),
        Some("This code was already used or has expired.".to_owned())
    );

    live.core.stop().await;
    second.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_windows_in_one_channel_see_each_others_messages() {
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;

    // A message: a row at once for who wrote it, and the other sees it.
    say(&mila, "hello").await;
    assert_eq!(mila.state().draft, "", "the composer is empty at once");
    let state = jonas
        .until("the message of Mila", |state| {
            texts(state).contains(&"hello".to_owned())
        })
        .await;
    let hello = message(&state, "hello");
    assert_eq!((hello.author.as_str(), hello.mine), ("Mila", false));
    assert!(matches!(state.chat.items.first(), Some(ChatItem::DayDivider(day)) if day == "Today"));
    let state = mila
        .until("that it was delivered", |state| {
            messages(state)
                .iter()
                .any(|row| row.text == "hello" && row.delivery == Delivery::Sent)
        })
        .await;
    let own = message(&state, "hello");
    assert!(own.mine);
    assert_eq!(own.id, hello.id, "one message, one id");

    // Jonas types: Mila sees who.
    jonas.model.draft_signal().set("h".to_owned());
    mila.until("that Jonas types", |state| state.chat.typing == ["Jonas"])
        .await;
    // An answer refers to its message, and ends the typing.
    jonas.dispatch(Command::ReplyTo(hello.id));
    assert_eq!(
        jonas.state().chat.replying.map(|reply| reply.author),
        Some("Mila".to_owned())
    );
    say(&jonas, "hi there").await;
    let state = mila
        .until("the answer", |state| {
            texts(state).contains(&"hi there".to_owned())
        })
        .await;
    let answer = message(&state, "hi there");
    let above = answer.reply_to.expect("it answers a message");
    assert_eq!(
        (above.author.as_str(), above.excerpt.as_str()),
        ("Mila", "hello")
    );
    mila.until("that nobody types", |state| state.chat.typing.is_empty())
        .await;

    // An edit: the composer holds the text, what is sent replaces it, in his window maybe before hers.
    mila.dispatch(Command::EditMessage(hello.id));
    let state = mila.state();
    assert_eq!(
        (state.chat.editing, state.draft.as_str()),
        (Some(hello.id), "hello")
    );
    say(&mila, "hello, kitchen").await;
    let edited = ["hello, kitchen", "hi there"];
    for window in [&jonas, &mila] {
        let state = window
            .until("the edit", |state| texts(state) == edited)
            .await;
        assert!(message(&state, "hello, kitchen").edited);
    }

    // A reaction: counted for both, and the one who reacted sees it as
    // their own. Pressing the chip takes it back. Any emoji is one: this
    // is none of the two the menu of a message offers.
    const PARTY_POPPER: &str = "\u{1f389}";
    jonas.dispatch(Command::React {
        message: hello.id,
        emoji: PARTY_POPPER.to_owned(),
    });
    let state = mila
        .until("the reaction", |state| {
            !message(state, "hello, kitchen").reactions.is_empty()
        })
        .await;
    let reaction = &message(&state, "hello, kitchen").reactions[0];
    assert_eq!(
        (reaction.emoji.as_str(), reaction.count, reaction.mine),
        (PARTY_POPPER, 1, false)
    );
    let state = jonas
        .until("his own reaction", |state| {
            !message(state, "hello, kitchen").reactions.is_empty()
        })
        .await;
    assert!(message(&state, "hello, kitchen").reactions[0].mine);
    jonas.dispatch(Command::ToggleReaction {
        message: hello.id,
        index: 0,
    });
    mila.until("no reaction", |state| {
        message(state, "hello, kitchen").reactions.is_empty()
    })
    .await;

    // A pin: the owner may, the party says when it is done, and the list
    // of the header has it for the other.
    assert!(mila.state().chat.can_moderate);
    assert!(!jonas.state().chat.can_moderate);
    mila.dispatch(Command::TogglePin(hello.id));
    let state = mila
        .until("the notice of the pin", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(notices(&state), ["Message pinned"]);
    jonas
        .until("the pin", |state| message(state, "hello, kitchen").pinned)
        .await;
    jonas.dispatch(Command::TogglePinned);
    let state = jonas
        .until("the list of the pins", |state| {
            matches!(&state.chat.drawer, Some(ChatDrawer::Pinned(pins)) if !pins.is_empty())
        })
        .await;
    let Some(ChatDrawer::Pinned(pins)) = &state.chat.drawer else {
        unreachable!()
    };
    assert_eq!(
        (
            pins[0].message,
            pins[0].author.as_str(),
            pins[0].excerpt.as_str()
        ),
        (hello.id, "Mila", "hello, kitchen")
    );
    // The message of the list is lit in the chat.
    jonas.dispatch(Command::JumpToMessage(hello.id));
    let state = jonas.state();
    assert_eq!(
        (state.chat.drawer.clone(), state.chat.highlighted),
        (None, Some(hello.id))
    );

    // The search asks the party.
    jonas.dispatch(Command::ToggleSearch);
    jonas.model.chat_search_signal().set("kitchen".to_owned());
    jonas.dispatch(Command::RunSearch);
    let state = jonas
        .until("what the search found", |state| {
            matches!(
                &state.chat.drawer,
                Some(ChatDrawer::Search(search)) if search.results.is_some()
            )
        })
        .await;
    let Some(ChatDrawer::Search(search)) = &state.chat.drawer else {
        unreachable!()
    };
    let found: Vec<MessageId> = search
        .results
        .iter()
        .flatten()
        .map(|row| row.message)
        .collect();
    assert_eq!(found, [hello.id]);
    jonas.dispatch(Command::CloseChatDrawer);

    // Copying a message goes through the clipboard of the shell.
    mila.dispatch(Command::CopyMessage(answer.id));
    soon(async {
        while milas.lock().unwrap().copied.is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!(milas.lock().unwrap().copied, ["hi there"]);

    // A delete: asked first, then gone for everybody. The owner may delete
    // the message of somebody else.
    mila.dispatch(Command::AskDeleteMessage(answer.id));
    assert!(matches!(mila.state().prompt, Some(Prompt::Confirm(_))));
    mila.dispatch(Command::AcceptPrompt);
    for live in [&mila, &jonas] {
        let state = live
            .until("that the answer is gone", |state| {
                !texts(state).contains(&"hi there".to_owned())
            })
            .await;
        assert!(texts(&state).contains(&"hello, kitchen".to_owned()));
    }
    // Nothing went wrong on the way.
    for live in [&mila, &jonas] {
        assert!(
            live.state()
                .toasts
                .iter()
                .all(|toast| toast.kind != ToastKind::Failed),
            "{:?}",
            live.state().toasts
        );
    }

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_unread_dot_of_another_channel_appears_and_clears() {
    let Kitchen {
        server,
        mila,
        jonas,
        channel: kitchen,
        ..
    } = kitchen().await;
    let lounge = text_channel(&mila, "lounge").await;
    jonas
        .until("the second channel", |state| {
            state.text_channels.iter().any(|listed| listed.id == lounge)
        })
        .await;
    let unread = |state: &ShellState, channel: ChannelId| {
        state
            .text_channels
            .iter()
            .find(|listed| listed.id == channel)
            .is_some_and(|listed| listed.unread)
    };
    assert!(!unread(&jonas.state(), lounge));

    // Mila writes where Jonas is not looking.
    open(&mila, lounge).await;
    say(&mila, "over here").await;
    let state = jonas.until("the dot", |state| unread(state, lounge)).await;
    assert_eq!(state.chat.channel, kitchen, "the window stays where it is");
    assert!(!unread(&state, kitchen));
    // For who wrote it, nothing is unread.
    mila.until("her own message", |state| {
        texts(state).contains(&"over here".to_owned())
    })
    .await;
    assert!(!unread(&mila.state(), lounge));

    // Jonas goes there: the message is on show, and the dot goes.
    open(&jonas, lounge).await;
    let state = jonas
        .until("the message, read", |state| {
            texts(state).contains(&"over here".to_owned()) && !unread(state, lounge)
        })
        .await;
    assert!(!state.chat.items.contains(&ChatItem::NewMessages));

    // A message that arrives while he looks at the chat is read at once.
    say(&mila, "still here").await;
    jonas
        .until("the next message", |state| {
            texts(state).contains(&"still here".to_owned())
        })
        .await;
    for _ in 0..20 {
        tokio::time::sleep(POLL).await;
        assert!(!unread(&jonas.state(), lounge));
    }

    // Nobody looks at the window: what arrives stays unread, though the
    // chat is open. Looking again reads it, under the "new messages" rule.
    jonas.core.set_attended(false);
    say(&mila, "anybody?").await;
    jonas
        .until("the dot of the open channel", |state| unread(state, lounge))
        .await;
    jonas.core.set_attended(true);
    let state = jonas
        .until("that it is read", |state| !unread(state, lounge))
        .await;
    let rule = state
        .chat
        .items
        .iter()
        .position(|item| *item == ChatItem::NewMessages)
        .expect("the rule of the new messages");
    assert!(
        matches!(&state.chat.items[rule + 1], ChatItem::Message(row) if row.text == "anybody?"),
        "{:?}",
        state.chat.items
    );

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_picture_appears_after_it_was_set() {
    let dir = TempDir::new("live-chat-picture");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;
    let picture_of = |state: &ShellState, name: &str| {
        state
            .members
            .groups
            .iter()
            .flat_map(|group| &group.members)
            .find(|member| member.name == name)
            .and_then(|member| member.avatar.picture.clone())
    };
    assert_eq!(picture_of(&jonas.state(), "Mila"), None);
    assert_eq!(mila.state().profile.picture, None);

    // A picture file, wider than high.
    let file = dir.file("me.png");
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(300, 200, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
    }))
    .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
    .expect("a PNG");
    std::fs::write(&file, png).expect("the file is written");
    milas.lock().unwrap().picture = Some(file);

    // The row of the menu opens the dialog on the file of the shell.
    mila.dispatch(Command::ChangePicture);
    let state = mila.until("the dialog", |state| state.crop.is_some()).await;
    let crop = state.crop.expect("the dialog is open");
    assert_eq!((crop.width, crop.height), (300, 200));
    // What is in the frame is stored, and every party is told.
    mila.dispatch(Command::NudgeCropZoom(40));
    mila.dispatch(Command::SaveCrop);
    assert_eq!(mila.state().crop, None, "the dialog closes at once");
    let state = mila
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(notices(&state), ["Picture saved"]);
    let state = mila
        .until("her picture on her profile", |state| {
            state.profile.picture.is_some() && state.me.avatar.picture.is_some()
        })
        .await;
    let said = state.profile.picture.expect("the picture is described");
    assert!(said.starts_with("256 \u{d7} 256, JPEG, "), "{said}");

    // The other member sees it, without asking for anything.
    let state = jonas
        .until("the picture of Mila", |state| {
            picture_of(state, "Mila").is_some()
        })
        .await;
    let shown = picture_of(&state, "Mila").expect("a picture");
    let decoded = image::load_from_memory(&shown.bytes).expect("a picture file");
    assert_eq!((decoded.width(), decoded.height()), (256, 256));
    assert_eq!(picture_of(&state, "Jonas"), None);

    // Gone again.
    mila.dispatch(Command::RemovePicture);
    jonas
        .until("no picture of Mila", |state| {
            picture_of(state, "Mila").is_none()
        })
        .await;
    mila.until("no picture on her profile", |state| {
        state.profile.picture.is_none()
    })
    .await;

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// The copy button beside the fingerprint of a party's key, on the Overview
/// page of its settings: it puts the fingerprint the page shows on the
/// clipboard and says so. It was wired to the command of the trust dialog
/// and did nothing while no such dialog was open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fingerprint_of_a_partys_key_is_copied_from_its_overview_page() {
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;
    mila.dispatch(Command::ShowPartySettings(
        parties_ui::model::PartySettingsPage::Overview,
    ));
    let state = mila
        .until("the page", |state| {
            !state.party_admin.fingerprint.is_empty()
        })
        .await;
    let shown = state.party_admin.fingerprint;

    mila.dispatch(Command::Admin(AdminCommand::CopyPartyKey));
    let state = mila
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(notices(&state), ["Key fingerprint copied"]);
    assert_eq!(milas.lock().unwrap().copied, [shown]);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// The picture of a party, end to end: a member who may change the party
/// chooses a file on its Overview page, the dialog cuts it, the real server
/// takes it, and every member sees it where the party is drawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_picture_of_a_party_appears_for_everybody_after_it_was_set() {
    let dir = TempDir::new("live-party-picture");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;
    // Everywhere a party is drawn: its header, its item of the switcher
    // and its card on Home.
    let shown = |state: &ShellState| {
        let tab = state.switcher.parties.first()?.picture.clone()?;
        let card = state.home.parties.first()?.picture.clone()?;
        let header = state.party.picture.clone()?;
        (tab == header && card == header).then_some(header)
    };
    assert_eq!(shown(&mila.state()), None);
    assert_eq!(shown(&jonas.state()), None);

    let file = dir.file("party.png");
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(400, 300, |x, y| {
        image::Rgba([(x % 256) as u8, 40, (y % 256) as u8, 255])
    }))
    .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
    .expect("a PNG");
    std::fs::write(&file, png).expect("the file is written");
    milas.lock().unwrap().picture = Some(file);

    // "Change" of the Overview page opens the dialog on the file of the
    // shell, for the party and not for the user.
    mila.dispatch(Command::Admin(AdminCommand::ChangePartyPicture));
    let state = mila.until("the dialog", |state| state.crop.is_some()).await;
    let crop = state.crop.expect("the dialog is open");
    assert!(crop.for_party);
    assert_eq!((crop.width, crop.height), (400, 300));
    mila.dispatch(Command::SaveCrop);
    assert_eq!(mila.state().crop, None, "the dialog closes at once");
    let state = mila
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(notices(&state), ["Party picture saved"]);
    assert_eq!(state.profile.picture, None, "her own picture is not it");

    // Both see it, and it is the square the dialog kept.
    let state = mila
        .until("the picture, for who set it", |state| {
            shown(state).is_some()
        })
        .await;
    let hers = shown(&state).expect("a picture");
    let state = jonas
        .until("the picture, for the other member", |state| {
            shown(state).is_some()
        })
        .await;
    let his = shown(&state).expect("a picture");
    assert_eq!(hers, his);
    let decoded = image::load_from_memory(&his.bytes).expect("a picture file");
    assert_eq!((decoded.width(), decoded.height()), (256, 256));

    // Who may not change the party is told so, and nothing changes.
    jonas.dispatch(Command::Admin(AdminCommand::RemovePartyPicture));
    let state = jonas
        .until("the refusal", |state| !state.toasts.is_empty())
        .await;
    let refusal = notices(&state).join(" ");
    assert!(
        refusal.starts_with("The party's picture was not removed."),
        "{refusal}"
    );
    assert!(shown(&mila.state()).is_some());

    // "Remove" takes it away for everybody.
    mila.dispatch(Command::Admin(AdminCommand::RemovePartyPicture));
    for live in [&mila, &jonas] {
        live.until("no picture of the party", |state| {
            state.party.picture.is_none()
                && state.switcher.parties[0].picture.is_none()
                && state.home.parties[0].picture.is_none()
        })
        .await;
    }

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// Sends what the composer holds, as it is: text and the mentions that
/// were taken from the list for it. A chat that was opened a moment ago
/// takes nothing until its first page is there; the draft stays then, and
/// is sent again.
async fn send_draft(live: &Live) {
    soon(async {
        loop {
            live.dispatch(Command::SendDraft);
            if live.state().draft.is_empty() {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// The composer writes `text`, with its caret at the end.
fn write(live: &Live, text: &str) {
    live.model.draft_signal().set(text.to_owned());
    live.dispatch(Command::SetMentionQuery(MentionQuery::at(text, text.len())));
}

/// The names the mention list offers.
fn offered(state: &ShellState) -> Vec<String> {
    state
        .mention
        .iter()
        .flat_map(|picker| &picker.rows)
        .map(|row| row.name.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mention_from_the_list_names_the_member_and_counts_for_them() {
    let Kitchen {
        server,
        mila,
        jonas,
        channel: kitchen,
        ..
    } = kitchen().await;
    let lounge = text_channel(&mila, "lounge").await;
    jonas
        .until("the second channel", |state| {
            state.text_channels.iter().any(|listed| listed.id == lounge)
        })
        .await;
    let row = |state: &ShellState, channel: ChannelId| {
        state
            .text_channels
            .iter()
            .find(|listed| listed.id == channel)
            .map(|listed| (listed.unread, listed.mentions))
            .expect("the channel is listed")
    };
    assert_eq!(row(&jonas.state(), lounge), (false, 0));

    // Mila writes where Jonas is not looking, and names him: the list
    // offers who the text finds, and the name stands in the text.
    open(&mila, lounge).await;
    write(&mila, "over here, @jo");
    let state = mila
        .until("the list of names", |state| !offered(state).is_empty())
        .await;
    assert_eq!(offered(&state), ["Jonas"]);
    let jonas_id = jonas.state().me.user;
    assert_eq!(
        state.mention.map(|picker| picker.rows[0].target),
        Some(MentionTarget::Member(jonas_id))
    );
    mila.dispatch(Command::PickMention(None));
    assert_eq!(mila.state().draft, "over here, @Jonas ");
    assert!(offered(&mila.state()).is_empty());
    // The owner may mention everyone, so everyone is offered to her.
    write(&mila, "over here, @Jonas and @every");
    assert_eq!(offered(&mila.state()), ["everyone"]);
    mila.dispatch(Command::CloseMentions);
    mila.model
        .draft_signal()
        .set("over here, @Jonas".to_owned());
    send_draft(&mila).await;

    // For Jonas the channel counts one mention, where a plain message
    // leaves the dot alone; his window stays where it is.
    let state = jonas
        .until("the mention", |state| row(state, lounge).1 == 1)
        .await;
    assert_eq!(row(&state, lounge), (true, 1));
    assert_eq!(row(&state, kitchen), (false, 0));
    assert_eq!(state.chat.channel, kitchen);
    say(&mila, "and one more thing").await;
    for _ in 0..20 {
        tokio::time::sleep(POLL).await;
        assert_eq!(row(&jonas.state(), lounge), (true, 1));
    }
    // For who wrote it the name reads as a name, and nothing mentions
    // her.
    let state = mila
        .until("her own message", |state| {
            texts(state).contains(&"over here, @Jonas".to_owned())
        })
        .await;
    assert!(!message(&state, "over here, @Jonas").mentions_me);
    assert_eq!(row(&state, lounge), (false, 0));

    // Jonas goes there: the message that names him is marked, the other
    // is not, and reading it clears the count.
    open(&jonas, lounge).await;
    let state = jonas
        .until("the messages, read", |state| {
            texts(state).contains(&"and one more thing".to_owned())
                && row(state, lounge) == (false, 0)
        })
        .await;
    assert!(message(&state, "over here, @Jonas").mentions_me);
    assert!(!message(&state, "and one more thing").mentions_me);

    // The party holds the place of the mention and not the name he had:
    // under another name here, the same message reads with the new one.
    jonas.dispatch(Command::EditPartyName(
        jonas.state().switcher.connected.expect("a party"),
    ));
    jonas.model.prompt_name_signal().set("Jo".to_owned());
    jonas.dispatch(Command::AcceptPrompt);
    mila.until("the new name in her message", |state| {
        texts(state).contains(&"over here, @Jo".to_owned())
    })
    .await;

    // Changing the message keeps who it names: the composer shows the
    // name, and what goes back names the member.
    let own = message(&mila.state(), "over here, @Jo").id;
    mila.dispatch(Command::EditMessage(own));
    assert_eq!(mila.state().draft, "over here, @Jo");
    mila.model
        .draft_signal()
        .set("over here, @Jo: now".to_owned());
    send_draft(&mila).await;
    let state = jonas
        .until("the changed message", |state| {
            texts(state).contains(&"over here, @Jo: now".to_owned())
        })
        .await;
    let changed = message(&state, "over here, @Jo: now");
    assert!(changed.mentions_me && changed.edited);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// How many transfer streams the server has served so far: uploads and
/// downloads alike.
fn transfers_started(server: &RealServer) -> u64 {
    server
        .server
        .metrics_text()
        .lines()
        .find_map(|line| line.strip_prefix("parties_transfers_total{result=\"started\"} "))
        .and_then(|count| count.trim().parse().ok())
        .expect("the counter of the transfers")
}

/// The files of the message that says `text`.
fn files_of(state: &ShellState, text: &str) -> Vec<Attachment> {
    messages(state)
        .into_iter()
        .find(|message| message.text == text)
        .map(|message| message.attachments)
        .unwrap_or_default()
}

/// Attaches the files at `paths` to the message being written and waits
/// until the party has them.
async fn attach(live: &Live, chosen: &Arc<Mutex<Chosen>>, paths: Vec<PathBuf>) {
    let count = paths.len();
    chosen.lock().unwrap().attach = paths;
    live.dispatch(Command::AttachFile);
    live.until("the uploads", |state| {
        let uploads = &state.chat.uploads;
        uploads.len() == count && uploads.iter().all(|upload| upload.state == Transfer::Done)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_image_of_a_message_is_drawn_as_a_picture_and_no_other_file_is() {
    let dir = TempDir::new("live-chat-images");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        channel: kitchen,
        ..
    } = kitchen().await;
    let lounge = text_channel(&mila, "lounge").await;
    jonas
        .until("the second channel", |state| {
            state.text_channels.iter().any(|listed| listed.id == lounge)
        })
        .await;

    // A photograph, larger than a message draws it, and a text file that
    // calls itself a picture.
    let photo = dir.file("holiday.png");
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(1200, 900, |x, y| {
        image::Rgba([(x / 5) as u8, (y / 4) as u8, 90, 255])
    }))
    .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
    .expect("a PNG");
    std::fs::write(&photo, &png).expect("the file is written");
    let fake = dir.file("not-a-picture.png");
    std::fs::write(&fake, b"This is text, whatever its name says.\n".repeat(40))
        .expect("the file is written");

    // Jonas looks at another channel while the files arrive: nothing is
    // fetched for a channel that is not on show.
    open(&jonas, lounge).await;
    attach(&mila, &milas, vec![photo, fake]).await;
    let uploads = transfers_started(&server);
    say(&mila, "from the trip").await;

    // The one who sent it sees the picture too: fetched once.
    let state = mila
        .until("her own picture", |state| {
            matches!(
                files_of(state, "from the trip").first(),
                Some(Attachment::Image {
                    picture: Some(_),
                    ..
                })
            )
        })
        .await;
    assert_eq!(transfers_started(&server), uploads + 1);
    // The text file is a file card: the party found no picture in it.
    let files = files_of(&state, "from the trip");
    assert!(
        matches!(&files[1], Attachment::File { name, .. } if name == "not-a-picture.png"),
        "{files:?}"
    );
    // What is drawn is a small copy, not the file.
    let Some(Attachment::Image {
        name,
        size,
        picture: Some(copy),
        download,
        ..
    }) = files.first().cloned()
    else {
        unreachable!("the picture is there");
    };
    assert_eq!((name.as_str(), download), ("holiday.png", Transfer::Idle));
    assert!(size.ends_with("KB"), "{size}");
    let shown = image::load_from_memory(&copy.bytes).expect("a picture file");
    assert_eq!((shown.width(), shown.height()), (496, 280));
    assert!(copy.bytes.len() <= 256 * 1024);
    assert_ne!(&*copy.bytes, png.as_slice());

    // Jonas was told of the message and asked for nothing: he looks
    // elsewhere.
    jonas
        .until("the dot of the channel", |state| {
            state
                .text_channels
                .iter()
                .any(|listed| listed.id == kitchen && listed.unread)
        })
        .await;
    for _ in 0..40 {
        tokio::time::sleep(POLL).await;
        assert_eq!(transfers_started(&server), uploads + 1);
    }

    // He goes there: the picture is fetched by itself, once, and drawn.
    open(&jonas, kitchen).await;
    let state = jonas
        .until("the picture", |state| {
            matches!(
                files_of(state, "from the trip").first(),
                Some(Attachment::Image {
                    picture: Some(_),
                    ..
                })
            )
        })
        .await;
    assert!(matches!(
        &files_of(&state, "from the trip")[1],
        Attachment::File { .. }
    ));
    assert_eq!(transfers_started(&server), uploads + 2);
    // Away and back: the picture is there at once, and nothing is asked
    // of the party again.
    open(&jonas, lounge).await;
    open(&jonas, kitchen).await;
    jonas
        .until("the picture again", |state| {
            matches!(
                files_of(state, "from the trip").first(),
                Some(Attachment::Image {
                    picture: Some(_),
                    ..
                })
            )
        })
        .await;
    jonas.settled().await;
    assert_eq!(transfers_started(&server), uploads + 2);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// Writes a photograph of `width` by `height` pixels to `path`, as a PNG.
/// Two sizes give two files.
fn photograph(path: &Path, width: u32, height: u32) {
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x % 251) as u8, (y % 241) as u8, 90, 255])
    }))
    .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
    .expect("a PNG");
    std::fs::write(path, png).expect("the file is written");
}

/// Whether the first file of the message that says `text` is drawn as a
/// picture that is there.
fn pictured(state: &ShellState, text: &str) -> bool {
    matches!(
        files_of(state, text).first(),
        Some(Attachment::Image {
            picture: Some(_),
            ..
        })
    )
}

/// Whether the first file of the message that says `text` is a file card
/// that offers to show its image.
fn offers_picture(state: &ShellState, text: &str) -> bool {
    matches!(
        files_of(state, text).first(),
        Some(Attachment::File { can_show: true, .. })
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_images_off_an_image_is_fetched_only_when_the_user_asks_for_it() {
    let dir = TempDir::new("live-chat-images-off");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;

    // Jonas turns "Show images in chat" off. It is on in a new client,
    // and a row of his database from now on.
    assert!(jonas.state().show_chat_images);
    jonas.dispatch(Command::SetShowChatImages(false));
    jonas
        .until("the switch, off", |state| !state.show_chat_images)
        .await;
    jonas.settled().await;
    let stored = jonas
        .store(|store| {
            store
                .appearance_settings()
                .map(|appearance| appearance.show_chat_images)
        })
        .await;
    assert_eq!(stored.ok(), Some(false));

    // Mila, who shows images, sends a photograph: her own window fetches
    // it once.
    let first = dir.file("first.png");
    photograph(&first, 640, 480);
    attach(&mila, &milas, vec![first]).await;
    let uploads = transfers_started(&server);
    say(&mila, "one").await;
    mila.until("her own picture", |state| pictured(state, "one"))
        .await;
    assert_eq!(transfers_started(&server), uploads + 1);

    // Jonas has the chat in front of him. The message comes into view as
    // a file card that offers the picture, and nothing is asked of the
    // party for it.
    let state = jonas
        .until("the message with the file", |state| {
            !files_of(state, "one").is_empty()
        })
        .await;
    let Some(Attachment::File {
        id,
        name,
        kind,
        can_show,
        download,
        ..
    }) = files_of(&state, "one").first().cloned()
    else {
        panic!("a file card: {:?}", files_of(&state, "one"));
    };
    assert_eq!(
        (name.as_str(), kind, can_show, download),
        ("first.png", FileKind::Image, true, Transfer::Idle)
    );
    for _ in 0..40 {
        tokio::time::sleep(POLL).await;
        assert_eq!(transfers_started(&server), uploads + 1);
        assert!(offers_picture(&jonas.state(), "one"));
    }

    // He asks for it: that one file is fetched, once, and drawn where
    // the card was.
    jonas.dispatch(Command::ShowImage(id));
    let state = jonas
        .until("the picture he asked for", |state| pictured(state, "one"))
        .await;
    assert_eq!(transfers_started(&server), uploads + 2);
    let Some(Attachment::Image {
        picture: Some(copy),
        ..
    }) = files_of(&state, "one").first().cloned()
    else {
        unreachable!("the picture is there");
    };
    let shown = image::load_from_memory(&copy.bytes).expect("a picture file");
    assert_eq!((shown.width(), shown.height()), (496, 280));

    // The next image is a card again: asking for one shows that one. The
    // picture he asked for stays.
    let second = dir.file("second.png");
    photograph(&second, 320, 240);
    attach(&mila, &milas, vec![second]).await;
    say(&mila, "two").await;
    mila.until("her second picture", |state| pictured(state, "two"))
        .await;
    let fetched = transfers_started(&server);
    jonas
        .until("the second message", |state| offers_picture(state, "two"))
        .await;
    for _ in 0..40 {
        tokio::time::sleep(POLL).await;
        assert_eq!(transfers_started(&server), fetched);
        let state = jonas.state();
        assert!(offers_picture(&state, "two") && pictured(&state, "one"));
    }

    // The switch, on: the pictures of what is in view are fetched and
    // shown without another word.
    jonas.dispatch(Command::SetShowChatImages(true));
    jonas
        .until("every picture", |state| {
            pictured(state, "one") && pictured(state, "two")
        })
        .await;
    assert_eq!(transfers_started(&server), fetched + 1);

    // And off: at once the one he never asked for is a card again, and
    // the one he asked for is still a picture. Nothing more is fetched.
    jonas.dispatch(Command::SetShowChatImages(false));
    jonas
        .until("the card again", |state| {
            offers_picture(state, "two") && pictured(state, "one")
        })
        .await;
    jonas.settled().await;
    assert_eq!(transfers_started(&server), fetched + 1);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attached_image_shows_itself_in_its_chip() {
    let dir = TempDir::new("live-chat-chips");
    let Kitchen {
        server,
        mila,
        milas,
        jonas,
        ..
    } = kitchen().await;

    // A photograph, a text file that calls itself a picture, and a file
    // that says nothing about itself.
    let photo = dir.file("holiday.png");
    photograph(&photo, 1200, 900);
    let fake = dir.file("not-a-picture.png");
    std::fs::write(&fake, b"This is text, whatever its name says.\n".repeat(40))
        .expect("the file is written");
    let notes = dir.file("notes.bin");
    std::fs::write(&notes, [7_u8; 4096]).expect("the file is written");
    let before = transfers_started(&server);
    attach(&mila, &milas, vec![photo, fake, notes]).await;

    // The chip of the photograph shows a small copy of it, made from the
    // file on this device.
    let state = mila
        .until("the picture in the chip", |state| {
            state
                .chat
                .uploads
                .first()
                .is_some_and(|upload| upload.picture.is_some())
        })
        .await;
    let chips = state.chat.uploads;
    assert_eq!(
        chips
            .iter()
            .map(|upload| (upload.name.as_str(), upload.kind))
            .collect::<Vec<_>>(),
        [
            ("holiday.png", FileKind::Image),
            // The sign of a file follows its name while the party found
            // nothing it knows in it.
            ("not-a-picture.png", FileKind::Image),
            ("notes.bin", FileKind::Other)
        ]
    );
    let copy = chips[0].picture.clone().expect("the copy");
    let shown = image::load_from_memory(&copy.bytes).expect("a picture file");
    assert_eq!((shown.width(), shown.height()), (496, 280));
    assert!(copy.bytes.len() <= 256 * 1024);
    // What a file is, is read from its bytes: the text file gets no
    // picture, however long one waits, and neither does the other.
    mila.settled().await;
    for _ in 0..40 {
        tokio::time::sleep(POLL).await;
        let uploads = mila.state().chat.uploads;
        assert!(uploads[0].picture.is_some());
        assert!(uploads[1].picture.is_none() && uploads[2].picture.is_none());
    }
    // Three uploads went to the party, and nothing was asked of it for a
    // chip.
    assert_eq!(transfers_started(&server), before + 3);

    // Taken off, the chip and its picture go; the others stay.
    mila.dispatch(Command::RemoveUpload(chips[0].id));
    let state = mila
        .until("two chips", |state| state.chat.uploads.len() == 2)
        .await;
    assert!(
        state
            .chat
            .uploads
            .iter()
            .all(|upload| upload.picture.is_none())
    );

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

// --- Against the scripted server ---

/// The messages `ids` of #general, written by somebody else.
fn page(ids: core::ops::RangeInclusive<u64>) -> Vec<v2::Message> {
    ids.map(|id| v2::Message {
        id,
        channel_id: GENERAL,
        author_id: 8,
        text: format!("message {id}"),
        ..v2::Message::default()
    })
    .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_pages_back() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = Live::start().await;
    live.join(&server).await;
    let mut peer = server.peer().await;

    // The chat of the channel on show opens by itself, with the newest
    // page.
    let history = peer.any_bulk().await;
    let Some(Body::FetchHistory(fetch)) = &history.request.body else {
        panic!("the history was expected: {:?}", history.request.body);
    };
    assert_eq!((fetch.channel_id, fetch.anchor), (GENERAL, None));
    history.history(page(51..=100), false).await;
    let state = live
        .until("the newest page", |state| messages(state).len() == 50)
        .await;
    assert!(state.chat.has_older);
    assert_eq!(
        texts(&state).first().map(String::as_str),
        Some("message 51")
    );
    assert_eq!(messages(&state)[0].author, "Jonas");

    // The row above the first message asks for the page before it.
    live.dispatch(Command::LoadOlderMessages);
    let older = peer.any_bulk().await;
    let Some(Body::FetchHistory(fetch)) = &older.request.body else {
        panic!("the history was expected: {:?}", older.request.body);
    };
    assert_eq!(
        fetch.anchor,
        Some(fetch_history::Anchor::BeforeId(51)),
        "before the first message on show"
    );
    older.history(page(1..=50), true).await;
    let state = live
        .until("both pages", |state| messages(state).len() == 100)
        .await;
    assert!(!state.chat.has_older, "the start of the channel");
    let shown = texts(&state);
    assert_eq!(
        (shown[0].as_str(), shown[99].as_str()),
        ("message 1", "message 100")
    );
    // Nothing more to ask for.
    live.dispatch(Command::LoadOlderMessages);
    live.settled().await;
    assert!(live.state().toasts.is_empty());

    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_send_is_a_failed_row_and_one_notice() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = Live::start().await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    peer.any_bulk().await.history(Vec::new(), true).await;
    live.until("the open chat", |state| {
        state.chat.channel == ChannelId(GENERAL)
    })
    .await;
    say(&live, "may I?").await;

    // The message is a row at once, on its way.
    let state = live
        .until("the row", |state| !messages(state).is_empty())
        .await;
    let row = message(&state, "may I?");
    assert!(row.mine);
    assert_eq!(state.draft, "");

    // The party refuses it: the row has failed, and the window says why,
    // once.
    let (id, send) = peer
        .expect(|body| match body {
            Body::SendMessage(send) => Some(send),
            _ => None,
        })
        .await;
    assert_eq!((send.channel_id, send.text.as_str()), (GENERAL, "may I?"));
    peer.status(
        id,
        v2::Status {
            code: StatusCode::PermissionDenied as i32,
            message: "TEXT OF THE SERVER".to_owned(),
            missing_permissions: Permissions::SEND_MESSAGES.bits(),
            ..v2::Status::default()
        },
    )
    .await;
    let state = live
        .until("the failed row", |state| {
            messages(state)
                .iter()
                .any(|row| row.delivery == Delivery::Failed)
                && !state.toasts.is_empty()
        })
        .await;
    assert_eq!(
        notices(&state),
        ["Your message was not sent. You need the permission \"Send messages\" for that."]
    );
    assert_eq!(texts(&state), ["may I?"], "one row, not two");
    // The row itself says why, for as long as it stands there: the notice
    // goes after a moment.
    assert_eq!(
        message(&state, "may I?").failure,
        "You need the permission \"Send messages\" for that."
    );
    // Later projections of the same row say nothing more.
    for _ in 0..10 {
        live.dispatch(Command::CloseMenus);
        tokio::time::sleep(POLL).await;
    }
    assert_eq!(live.state().toasts.len(), 1);

    // Sent again, and taken this time: the row is the party's message.
    let failed = message(&live.state(), "may I?");
    live.dispatch(Command::RetryMessage(failed.id));
    let (id, send) = peer
        .expect(|body| match body {
            Body::SendMessage(send) => Some(send),
            _ => None,
        })
        .await;
    assert_eq!(send.text, "may I?");
    peer.ok(
        id,
        Some(response::Payload::SendMessage(v2::MessageResult {
            message: Some(v2::Message {
                id: 500,
                channel_id: GENERAL,
                author_id: ME,
                text: "may I?".to_owned(),
                ..v2::Message::default()
            }),
        })),
    )
    .await;
    let state = live
        .until("the delivered row", |state| {
            messages(state)
                .iter()
                .any(|row| row.delivery == Delivery::Sent)
        })
        .await;
    assert_eq!(texts(&state), ["may I?"]);
    assert_eq!(message(&state, "may I?").id, MessageId(500));

    live.core.stop().await;
    server.shutdown().await;
}
