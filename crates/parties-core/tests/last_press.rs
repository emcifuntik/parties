//! The presses of a user who is on two servers: which voice room they are in
//! at the end, and with which flags, whatever the servers answer first
//! (`docs/architecture/08-client-design.md` section 2, "From room to room").
//! There is one microphone, one room it is in, and the last press says which.

#[path = "last_press/lost.rs"]
mod lost;
#[path = "last_press/seeded.rs"]
mod seeded;
#[path = "last_press/site.rs"]
mod site;
mod support;
#[path = "last_press/wishes.rs"]
mod wishes;

use core::time::Duration;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::{Arc, Mutex};
use std::task::Poll;

use parties_core::{RequestError, SessionId};
use site::{STAGE, Site, Told};
use support::{Client, LOBBY, soon};
use tokio::sync::RwLock;
use tokio::task::JoinHandle;

/// The pace of a run: on most machines long enough for a session to have
/// taken a press, or an answer. Where a run ends does not depend on it.
const PACE: Duration = Duration::from_millis(12);

/// How long what was reached has to last: longer than a session waits for the
/// rate of a server here.
const LASTS: Duration = Duration::from_millis(120);

/// How long a run may take to its end once both servers answer.
const ENDS_WITHIN: Duration = Duration::from_secs(8);

/// A voice room of one of the servers, or none.
type Place = Option<(usize, u64)>;

type Answer = Result<(), RequestError>;

/// Two servers, and the user on both.
struct Two {
    client: Client,
    /// The user talks all the time ([`seeded::talks`]).
    talks: bool,
    sites: [Site; 2],
}

/// What the user presses: one of the two rooms of a server, or "Leave", which
/// goes to the session of either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Room(usize),
    Stage(usize),
    Leave(usize),
}

impl Press {
    const fn site(self) -> usize {
        let (Self::Room(site) | Self::Stage(site) | Self::Leave(site)) = self;
        site
    }

    /// Where it leads to.
    const fn place(self) -> Place {
        match self {
            Self::Room(site) => Some((site, LOBBY)),
            Self::Stage(site) => Some((site, STAGE)),
            Self::Leave(_) => None,
        }
    }
}

const PRESSES: [Press; 4] = [
    Press::Room(0),
    Press::Room(1),
    Press::Leave(0),
    Press::Leave(1),
];

/// Where the user is at first, how the servers keep them waiting, and what
/// happens.
type Run = (Option<usize>, Told, Vec<Step>);

/// What happens in one run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Press(Press),
    /// A server treats requests in another way from now on.
    Tell(usize, Told),
    /// The connection to a server ends; the session comes back by itself.
    Lost(usize),
    /// Nothing, for longer than a session of an impatient client waits.
    Wait,
}

/// The server begins to answer.
const fn answers(site: usize) -> Step {
    Step::Tell(site, Told::Everything)
}

/// How long [`Step::Wait`] lasts.
const WAIT: Duration = Duration::from_millis(230);

impl Two {
    async fn start(seed: u8) -> Self {
        Self::with(seed, Client::new(seed)).await
    }

    async fn with(seed: u8, client: Client) -> Self {
        let first = Site::start(seed + 1, &client).await;
        let second = Site::start(seed + 2, &client).await;
        Self {
            client,
            talks: false,
            sites: [first, second],
        }
    }

    async fn with_a_talker(seed: u8) -> Self {
        let mut two = Self::with(seed, seeded::talks(seed)).await;
        two.talks = true;
        two
    }

    fn session(&self, site: usize) -> SessionId {
        self.sites[site].session
    }

    /// Presses. The press is made when this returns, before any other; the
    /// task waits for the answer.
    async fn press(&self, press: Press) -> JoinHandle<Answer> {
        let session = self.client.engine.session(self.session(press.site()));
        let handle = session.expect("the session");
        let mut answer = Box::pin(async move {
            match press.place() {
                Some((_, room)) => handle.join_voice(room, &[]).await,
                None => handle.leave_voice().await,
            }
        });
        // Its first step is made here, as the window does it: a task of its
        // own begins at any time, and two of them in any order.
        let at_once = poll_fn(|context| Poll::Ready(answer.as_mut().poll(context))).await;
        let answer = match at_once {
            Poll::Ready(answer) => tokio::spawn(async move { answer }),
            Poll::Pending => tokio::spawn(answer),
        };
        tokio::time::sleep(PACE).await;
        answer
    }

    /// Whether the user is in `place` and nowhere else, for the servers, for
    /// the sessions and for the microphone.
    fn is_in(&self, place: Place) -> bool {
        let owner = self.client.engine.microphone_owner();
        let of_the_microphone = owner == place.map(|(site, _)| self.session(site));
        of_the_microphone
            && self.sites.iter().enumerate().all(|(index, one)| {
                let room = place
                    .filter(|(site, _)| *site == index)
                    .map(|(_, room)| room);
                let voice = &self.client.state(one.session).voice;
                one.seat() == room.unwrap_or(0) && voice.channel_id == room
            })
    }

    /// Waits until the user is in `place`, and stays there.
    async fn ends_in(&self, place: Place) -> bool {
        self.ends_in_one_of(&[place]).await.is_some()
    }

    /// Waits until the user is in one of the `places`, and stays there.
    async fn ends_in_one_of(&self, places: &[Place]) -> Option<Place> {
        let deadline = tokio::time::Instant::now() + ENDS_WITHIN;
        let mut since: Option<(Place, tokio::time::Instant)> = None;
        while tokio::time::Instant::now() < deadline {
            let now = tokio::time::Instant::now();
            // Who came back and was told that the room did not take them.
            let mut sites = places.iter().flatten().map(|(site, _)| &self.sites[*site]);
            let out = sites.any(Site::is_kept_out).then_some(None);
            let mut places = places.iter().copied().chain(out);
            let there = places.find(|place| self.is_in(*place));
            match (there, since) {
                (Some(place), Some((before, at))) if place == before => {
                    if now - at >= LASTS {
                        if self.is_heard_only_in(place, at) {
                            return Some(place);
                        }
                        since = None;
                    }
                }
                (there, _) => since = there.map(|place| (place, now)),
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        None
    }

    /// Whether since `from` the voice of a user who talks came to the server
    /// of `place`, and to no other. Of one who does not talk nothing comes
    /// anywhere.
    fn is_heard_only_in(&self, place: Place, from: tokio::time::Instant) -> bool {
        let there = place.map(|(site, _)| site).filter(|_| self.talks);
        self.sites.iter().enumerate().all(|(index, site)| {
            let is_heard = site.sound_at().is_some_and(|at| at > from);
            is_heard == (there == Some(index))
        })
    }

    /// Waits until both sessions are connected.
    async fn are_connected(&self) {
        for site in &self.sites {
            let mut reader = self.client.reader(site.session);
            support::wait_for(&mut reader, |state| state.connection.is_connected()).await;
        }
    }

    /// Where everybody has the user, for a message.
    fn whereabouts(&self) -> String {
        let seats = [0, 1].map(|site| self.sites[site].seat());
        let rooms = [0, 1].map(|site| self.client.state(self.session(site)).voice.channel_id);
        let owner = self.client.engine.microphone_owner();
        format!("servers {seats:?}, sessions {rooms:?}, microphone {owner:?}")
    }

    /// Goes to `place` with both servers answering, whatever a run before
    /// this one left behind.
    async fn begins_in(&self, press: Press) -> Result<(), String> {
        self.are_connected().await;
        let mut answer = soon(self.press(press).await).await.expect("runs");
        // The wait for the rate a server showed in the run before may be
        // longer than an impatient client's.
        let deadline = tokio::time::Instant::now() + ENDS_WITHIN;
        while answer.is_err() && tokio::time::Instant::now() < deadline {
            answer = soon(self.press(press).await).await.expect("runs");
        }
        if answer != Ok(()) || !self.ends_in(press.place()).await {
            let there = self.whereabouts();
            return Err(format!("the start was not reached: {answer:?}, {there}"));
        }
        Ok(())
    }

    /// One run: from the room of `start`, or from none, with both servers as
    /// `silent` says until a step says otherwise.
    async fn run(&self, start: Option<usize>, silent: Told, steps: &[Step]) -> Result<(), String> {
        let first = start.map_or(Press::Leave(0), Press::Room);
        self.begins_in(first).await?;
        for site in &self.sites {
            site.set_kept_out(false);
            site.tell(silent);
        }
        let mut connections = [0, 1].map(|site| self.sites[site].connections());
        let mut pressed: Vec<Pressed> = Vec::new();
        for step in steps {
            match *step {
                Step::Press(press) => {
                    if let Some(before) = pressed.last_mut() {
                        before.settled = before.answer.is_finished();
                    }
                    let was_kept_out = self.sites[press.site()].set_kept_out(false);
                    let answer = self.press(press).await;
                    pressed.push(Pressed {
                        press,
                        was_kept_out,
                        answer,
                        settled: true,
                    });
                }
                Step::Tell(site, told) => {
                    self.sites[site].tell(told);
                    tokio::time::sleep(PACE).await;
                }
                Step::Lost(site) => {
                    self.sites[site].is_connected_for(connections[site]).await;
                    self.sites[site].close().await;
                    connections[site] += 1;
                    tokio::time::sleep(PACE).await;
                }
                Step::Wait => tokio::time::sleep(WAIT).await,
            }
        }
        for (site, count) in self.sites.iter().zip(connections) {
            site.is_connected_for(count).await;
        }
        let mut heard = Vec::new();
        for one in pressed {
            let answer = tokio::time::timeout(ENDS_WITHIN, one.answer).await;
            let answer = answer.map_err(|_| format!("{:?} is not answered", one.press))?;
            let answer = answer.expect("runs");
            if answer.is_err() && one.was_kept_out {
                self.sites[one.press.site()].set_kept_out(true);
            }
            heard.push((one.press, answer, one.settled));
        }
        // Without a loss a press another one took back is no failure to tell
        // the user, and a patient client gives nothing up here.
        let lets_all_in = |told| matches!(told, Told::Everything | Told::Nothing | Told::ToWait);
        let smooth = |step: &Step| matches!(step, Step::Press(_) | Step::Tell(_, Told::Everything));
        let is_smooth = !self.talks && lets_all_in(silent) && steps.iter().all(smooth);
        if is_smooth && heard.iter().any(|(_, answer, _)| answer.is_err()) {
            return Err(format!("a press failed: {heard:?}"));
        }
        self.are_connected().await;
        let places = places_after(first.place(), &heard);
        let ended = self.ends_in_one_of(&places).await;
        ended.map(|_| ()).ok_or_else(|| {
            let there = self.whereabouts();
            format!("not in one of {places:?}: {there}, {heard:?}")
        })
    }
}

/// A press of a run.
struct Pressed {
    press: Press,
    answer: JoinHandle<Answer>,
    /// The session had not come back into its room.
    was_kept_out: bool,
    /// It was answered before the next press was made.
    settled: bool,
}

/// Where the user may be after a run: where the last press led to that a
/// server carried out. That is one place, unless a press came to nothing the
/// user could know of: then it is one of those from before it.
fn places_after(start: Place, heard: &[(Press, Answer, bool)]) -> Vec<Place> {
    let mut places = Vec::new();
    // The server that did not let the user go. The other one did: "Leave"
    // ends a room there, whichever session it is pressed on.
    let mut kept_on = None;
    let still = |place: Place, kept_on: Option<usize>| {
        place.filter(|(site, _)| kept_on.is_none_or(|kept_on| kept_on == *site))
    };
    let mut from_the_start = true;
    for (press, answer, settled) in heard.iter().rev() {
        let leaves = press.place().is_none();
        match answer {
            // Said to have worked. A later press may have taken a join back
            // that was not answered, and may have come to nothing itself.
            Ok(()) => {
                places.push(still(press.place(), kept_on));
                if leaves || *settled {
                    from_the_start = false;
                    break;
                }
            }
            // Refused. Who was not let go is still in the room.
            Err(RequestError::PermissionDenied { .. }) => {
                if leaves && kept_on.is_some_and(|kept_on| kept_on != press.site()) {
                    places.push(None);
                    from_the_start = false;
                    break;
                }
                if leaves {
                    kept_on = Some(press.site());
                }
            }
            // Who pressed "Leave" is brought back by nobody.
            Err(_) if leaves => {
                places.push(None);
                if kept_on.is_none() {
                    from_the_start = false;
                    break;
                }
            }
            // The server may carry the join out later.
            Err(RequestError::TimedOut) => places.push(still(press.place(), kept_on)),
            Err(_) => {}
        }
    }
    if from_the_start {
        places.push(still(start, kept_on));
    }
    places
}

/// Every run there is: where the user is at first, how the servers keep them
/// waiting, three presses, and which server answers when.
fn every_run() -> VecDeque<Run> {
    let mut runs = VecDeque::new();
    for number in 0..64 {
        let three = [number % 4, number / 4 % 4, number / 16].map(|one| PRESSES[one]);
        for early in 0..3 {
            for first in 0..2 {
                let mut steps: Vec<Step> = three.map(Step::Press).to_vec();
                // One server answers after the first, the second or the last
                // press, the other one after all of them.
                steps.insert(early + 1, answers(first));
                steps.push(answers(1 - first));
                for start in [None, Some(0)] {
                    for silent in [Told::Nothing, Told::ToWait] {
                        runs.push_back((start, silent, steps.clone()));
                    }
                }
            }
        }
    }
    runs
}

/// Many runs at once need all of a small machine. A test that gives up on
/// requests by the clock waits until they are over, and the other way round.
static CALM: RwLock<()> = RwLock::const_new(());

/// Carries out runs, many at a time, and fails with the ones that did not end
/// where they should.
async fn all_end_well(runs: VecDeque<Run>, talks: bool) {
    let _alone = CALM.write().await;
    let arrive = async move |seed| {
        if talks {
            Two::with_a_talker(seed).await
        } else {
            Two::start(seed).await
        }
    };

    let runs = Arc::new(Mutex::new(runs));
    let mut workers = tokio::task::JoinSet::new();
    for worker in 0..32_u8 {
        let runs = Arc::clone(&runs);
        workers.spawn(async move {
            let mut two = arrive(1 + worker * 4).await;
            let mut failed = Vec::new();
            loop {
                let run = runs.lock().expect("the runs").pop_front();
                let Some((start, silent, steps)) = run else {
                    return failed;
                };
                if let Err(why) = two.run(start, silent, &steps).await {
                    failed.push(format!("{start:?} {silent:?} {steps:?}: {why}"));
                    two = arrive(1 + worker * 4).await;
                }
            }
        });
    }
    let failed = workers.join_all().await.concat();
    let some = failed.iter().take(12).cloned().collect::<Vec<_>>();
    assert!(failed.is_empty(), "{} runs: {some:#?}", failed.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn the_last_press_counts_in_every_order_of_presses_and_answers() {
    all_end_well(every_run(), false).await;
}

/// The user is in the room of the first server, and the second one does not
/// let them in yet.
async fn on_the_way(seed: u8, silent: Told) -> (Two, JoinHandle<Answer>) {
    let two = Two::start(seed).await;
    let there = two.press(Press::Room(0)).await;
    assert_eq!(soon(there).await.expect("runs"), Ok(()));
    two.sites[1].tell(silent);
    let away = two.press(Press::Room(1)).await;
    (two, away)
}

/// A room elsewhere that comes to nothing: it refuses the user, or the
/// session of its server is over. They are where they were, with their voice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_elsewhere_that_comes_to_nothing_leaves_the_user_where_they_are() {
    let (two, away) = on_the_way(200, Told::Nothing).await;
    let mut engine = two.client.engine.state();
    assert_eq!(engine.engine().on_the_way, Some(two.session(1)));
    two.sites[1].tell(Told::Refuse);
    let refused = soon(away).await.expect("runs");
    assert!(
        matches!(refused, Err(RequestError::PermissionDenied { .. })),
        "{refused:?}"
    );
    soon(engine.wait_for(|state| state.on_the_way.is_none())).await;
    assert!(two.ends_in(Press::Room(0).place()).await);

    two.sites[1].tell(Told::Nothing);
    let away = two.press(Press::Room(1)).await;
    assert_eq!(engine.engine().on_the_way, Some(two.session(1)));
    assert!(soon(two.client.engine.disconnect(two.session(1))).await);
    assert!(soon(away).await.expect("runs").is_err());
    assert_eq!(engine.engine().on_the_way, None);
    assert_eq!(engine.engine().microphone, Some(two.session(0)));
    assert_eq!(two.sites[0].seat(), LOBBY);
}

/// The flags are the user's, not those of a server: what they press on the
/// session `on` holds where they are and where they arrive.
async fn both_hear_of(seed: u8, silent: Told, on: usize) {
    let (two, away) = on_the_way(seed, silent).await;
    let handle = two.client.engine.session(two.session(on));
    let handle = handle.expect("the session");
    for muted in [true, false, true] {
        assert_eq!(soon(handle.set_muted(muted)).await, Ok(()));
        // Where the user still is.
        two.sites[0].hears_that(muted, false).await;
    }
    assert_eq!(soon(handle.set_deafened(true)).await, Ok(()));
    two.sites[0].hears_that(true, true).await;

    two.sites[1].tell(Told::Everything);
    assert_eq!(soon(away).await.expect("runs"), Ok(()));
    // Where they arrive.
    two.sites[1].hears_that(true, true).await;
    if silent == Told::ToWait {
        assert_eq!(two.sites[1].joined_with(), (true, true), "the join says it");
    }
    let voice = two.client.state(two.session(1)).voice.clone();
    assert!(voice.muted && voice.deafened, "{voice:?}");

    // And back, the same way.
    let handle = two.client.engine.session(two.session(1));
    let handle = handle.expect("the session");
    assert_eq!(soon(handle.set_deafened(false)).await, Ok(()));
    assert_eq!(soon(handle.set_muted(false)).await, Ok(()));
    let back = two.press(Press::Room(0)).await;
    assert_eq!(soon(back).await.expect("runs"), Ok(()));
    assert_eq!(two.sites[0].joined_with(), (false, false));
    let voice = two.client.state(two.session(0)).voice.clone();
    assert!(!voice.muted && !voice.deafened, "{voice:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mute_while_the_join_elsewhere_is_put_off_counts_in_both_rooms() {
    both_hear_of(140, Told::ToWait, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mute_while_the_join_elsewhere_is_not_answered_counts_in_both_rooms() {
    both_hear_of(150, Told::Nothing, 0).await;
}

/// The window sends the press to the party in front when it knows no better.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mute_on_the_session_one_goes_to_counts_in_both_rooms() {
    both_hear_of(160, Told::ToWait, 1).await;
}
