//! Files the user chose for a message and that the shell still has to get,
//! against the scripted server: from the choice until it hands them over the
//! window says so, and whatever becomes of them, not a moment longer.

#![cfg(feature = "live")]

mod live_support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use live_support::real::TempDir;
use live_support::{GENERAL, Live, Peer, Setup, TestServer, channel as room_or_channel, snapshot};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, event};
use parties_ui::Command;
use parties_ui::live::{FileRequest, LiveOptions};
use parties_ui::model::{ChannelId, FilesComing, PartyId, ShellState, View};

/// The other text channel of the party.
const CLIPS: u64 = 52;

/// What happens to a question of the shell, one thing after another.
enum Step {
    /// The user has chosen, and the files are to be got.
    Chosen,
    /// Here they are, none if the user chose nothing.
    Here(Vec<PathBuf>),
    /// The shell fails.
    Panics,
}

/// The shell of a user who answers as the test has it. It hears of each
/// question.
struct User {
    asked: Receiver<Question>,
}

/// A question of the shell that is open.
struct Question {
    request: FileRequest,
    steps: Sender<Step>,
}

impl User {
    /// The next question is on the screen.
    fn is_asked(&self) -> Question {
        let asked = self.asked.recv_timeout(Duration::from_secs(10));
        asked.expect("the shell is asked")
    }
}

impl Question {
    fn gets(&self, step: Step) {
        self.steps.send(step).expect("the shell listens");
    }
}

/// What the shell does with a question.
fn answers(steps: &Receiver<Step>, chosen: &dyn Fn()) -> Vec<PathBuf> {
    loop {
        match steps.recv() {
            Ok(Step::Chosen) => chosen(),
            Ok(Step::Here(paths)) => return paths,
            Ok(Step::Panics) => panic!("the shell fails"),
            // The test is over.
            Err(_) => return Vec::new(),
        }
    }
}

/// A client in #general of a party that has another channel, and who answers
/// the shell.
async fn in_a_chat() -> (TestServer, Peer, Live, User) {
    let mut ready = snapshot("Night Shift");
    let clips = room_or_channel(CLIPS, ChannelKind::Text, "clips");
    ready.channels.push(clips);
    let rights = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES;
    ready.channel_permissions.push(v2::ChannelPermissions {
        channel_id: GENERAL,
        permissions: rights.bits(),
    });
    let mut server = TestServer::start(1, ready);
    let (tells, asked) = channel();
    let live = Live::with(Setup {
        options: LiveOptions {
            files: Some(Arc::new(move |request: &FileRequest, chosen: &dyn Fn()| {
                let (steps, next) = channel();
                let request = request.clone();
                // The test may be over.
                let _ = tells.send(Question { request, steps });
                answers(&next, chosen)
            })),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    live.join(&server).await;
    let peer = opens(&mut server, &live).await;
    (server, peer, live, User { asked })
}

/// The client that has just joined gets the chat of #general, which is empty.
async fn opens(server: &mut TestServer, live: &Live) -> Peer {
    let mut peer = server.peer().await;
    peer.any_bulk().await.history(Vec::new(), true).await;
    live.until("#general", |state| {
        state.chat.channel == ChannelId(GENERAL) && !state.chat.loading
    })
    .await;
    peer
}

fn file(dir: &TempDir, name: &str) -> PathBuf {
    let path = dir.file(name);
    std::fs::write(&path, "a file").expect("the file is written");
    path
}

async fn says(live: &Live, wanted: FilesComing) -> ShellState {
    let what = format!("{wanted:?}");
    live.until(&what, |state| state.chat.files_coming == wanted)
        .await
}

async fn stops(server: TestServer, live: Live) {
    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_are_on_their_way_from_the_choice_until_they_have_their_rows() {
    let dir = TempDir::new("live-files-coming");
    let (server, _peer, live, user) = in_a_chat().await;
    live.dispatch(Command::AttachFile);
    let question = user.is_asked();
    assert_eq!(
        live.state().chat.files_coming,
        FilesComing::No,
        "the user chooses"
    );
    question.gets(Step::Chosen);
    says(&live, FilesComing::Here).await;
    // The question is still open: nobody is asked again.
    live.dispatch(Command::AttachFile);
    live.dispatch(Command::SelectChannel(ChannelId(CLIPS)));
    says(&live, FilesComing::Elsewhere).await;
    live.dispatch(Command::AttachFile);
    live.dispatch(Command::SelectChannel(ChannelId(GENERAL)));
    says(&live, FilesComing::Here).await;
    assert!(user.asked.try_recv().is_err());

    // No moment has neither the one nor the other.
    let paths = vec![file(&dir, "a.txt"), file(&dir, "b.txt")];
    question.gets(Step::Here(paths));
    let state = says(&live, FilesComing::No).await;
    assert!(!state.chat.uploads.is_empty());
    let both = |state: &ShellState| state.chat.uploads.len() == 2;
    live.until("the row of each", both).await;
    live.settled().await;
    live.dispatch(Command::AttachFile);
    let question = user.is_asked();
    question.gets(Step::Here(Vec::new()));
    live.settled().await;
    stops(server, live).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_choice_a_dialog_of_a_computer_and_the_picture_of_the_user_say_nothing() {
    let dir = TempDir::new("live-files-none");
    let (server, _peer, live, user) = in_a_chat().await;
    // The dialog of a computer hands over the files and says nothing before.
    for paths in [Vec::new(), vec![file(&dir, "a.txt")]] {
        let count = paths.len();
        live.dispatch(Command::AttachFile);
        let question = user.is_asked();
        question.gets(Step::Here(paths));
        live.settled().await;
        let chat = live.state().chat;
        assert_eq!(
            (chat.files_coming, chat.uploads.len()),
            (FilesComing::No, count)
        );
    }

    live.dispatch(Command::ChangePicture);
    let question = user.is_asked();
    assert_eq!(question.request, FileRequest::Picture);
    question.gets(Step::Chosen);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(live.state().chat.files_coming, FilesComing::No);
    question.gets(Step::Here(Vec::new()));
    live.settled().await;
    stops(server, live).await;
}

/// A phone has room for one question and answers the other with nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_question_that_came_too_late_takes_nothing_back() {
    let (server, _peer, live, user) = in_a_chat().await;
    live.dispatch(Command::AttachFile);
    live.dispatch(Command::AttachFile);
    let (first, second) = (user.is_asked(), user.is_asked());
    first.gets(Step::Chosen);
    says(&live, FilesComing::Here).await;
    second.gets(Step::Here(Vec::new()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(live.state().chat.files_coming, FilesComing::Here);
    first.gets(Step::Here(Vec::new()));
    says(&live, FilesComing::No).await;
    live.settled().await;
    stops(server, live).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_left_standing_when_the_files_never_come() {
    let (server, _peer, live, user) = in_a_chat().await;
    for end in [Step::Here(Vec::new()), Step::Panics] {
        live.dispatch(Command::AttachFile);
        let question = user.is_asked();
        question.gets(Step::Chosen);
        says(&live, FilesComing::Here).await;
        question.gets(end);
        let state = says(&live, FilesComing::No).await;
        assert!(state.chat.uploads.is_empty());
        live.settled().await;
    }
    stops(server, live).await;
}

/// They go to no other channel.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_of_a_channel_that_is_gone_end_up_nowhere() {
    let dir = TempDir::new("live-files-channel");
    let (server, mut peer, live, user) = in_a_chat().await;
    live.dispatch(Command::AttachFile);
    let question = user.is_asked();
    question.gets(Step::Chosen);
    says(&live, FilesComing::Here).await;
    let gone = v2::ChannelDeleted {
        channel_id: GENERAL,
    };
    peer.event(event::Body::ChannelDeleted(gone)).await;
    live.until("the other channel", |state| {
        state.chat.channel == ChannelId(CLIPS)
    })
    .await;
    assert_eq!(live.state().chat.files_coming, FilesComing::Elsewhere);
    question.gets(Step::Here(vec![file(&dir, "a.txt")]));
    says(&live, FilesComing::No).await;
    live.settled().await;
    let state = live.state();
    assert_eq!(state.chat.channel, ChannelId(CLIPS));
    assert!(state.chat.uploads.is_empty());
    stops(server, live).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_of_a_party_that_was_left_end_up_nowhere() {
    let dir = TempDir::new("live-files-session");
    let (mut server, _peer, live, user) = in_a_chat().await;
    let View::Party(party) = live.state().switcher.view else {
        panic!("the window is on the party");
    };
    live.dispatch(Command::AttachFile);
    let question = user.is_asked();
    question.gets(Step::Chosen);
    says(&live, FilesComing::Here).await;
    forgets(&live, party).await;
    question.gets(Step::Here(vec![file(&dir, "a.txt")]));
    live.settled().await;

    // In the party, joined anew, nothing is left of it.
    live.join(&server).await;
    let _peer = opens(&mut server, &live).await;
    let state = says(&live, FilesComing::No).await;
    assert!(state.chat.uploads.is_empty());
    live.dispatch(Command::AttachFile);
    let question = user.is_asked();
    question.gets(Step::Here(Vec::new()));
    live.settled().await;
    stops(server, live).await;
}

/// Takes the party off the list, which closes its session.
async fn forgets(live: &Live, party: PartyId) {
    live.dispatch(Command::AskForgetParty(party));
    live.dispatch(Command::AcceptPrompt);
    live.until("no party", |state| state.switcher.connected.is_none())
        .await;
}
