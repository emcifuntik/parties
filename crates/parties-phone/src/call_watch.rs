//! Follows the voice room of the user, tells the phone of it, and carries
//! out the buttons of its notification.
//!
//! The task is woken by a change: of the engine, of the session that has
//! the microphone, of the language, or by a button. It polls nothing. The
//! phone is told only what differs from what it was told last: a session
//! changes with every word that is spoken in it.

use std::sync::{Arc, Mutex, PoisonError};

use parties_core::{SessionId, SessionReader, StateReader};
use parties_l10n::Language;
use parties_ui::ShellModel;
use tokio::sync::{Notify, mpsc};

use crate::call::{Call, CallNotice, Place, SessionFacts};
use crate::orders::Order;

/// Where the call is shown.
pub trait CallDisplay: Send + Sync {
    /// The call is this one from now on; `None` ends it.
    fn show(&self, notice: Option<&CallNotice>);

    /// Whether the user is on the way into a room, said before the room is
    /// shown and before its sound begins, and taken back after the room was
    /// shown or was not entered. For a system that has to be told before the
    /// sound.
    fn expect(&self, _coming: bool) {}
}

/// Told that the texts may be in another language now.
#[derive(Debug)]
pub struct LanguageWatch {
    seen: Mutex<Language>,
    changed: Notify,
}

impl LanguageWatch {
    /// Watches from the language that is in use now.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(parties_l10n::language()),
            changed: Notify::new(),
        })
    }

    /// Looks which language is in use. The window calls it after each of
    /// its turns, so it costs nothing while that stays the same.
    pub fn look(&self) {
        let language = parties_l10n::language();
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if core::mem::replace(&mut *seen, language) != language {
            self.changed.notify_one();
        }
    }
}

/// The display with what it shows.
struct Shown {
    display: Arc<dyn CallDisplay>,
    notice: Option<CallNotice>,
    /// Whether it was told to expect a call.
    expects: bool,
}

impl Shown {
    fn new(display: Arc<dyn CallDisplay>) -> Self {
        Self {
            display,
            notice: None,
            expects: false,
        }
    }

    /// Tells the display of `call`, and before it that one is `coming`, or
    /// after it that none is.
    fn follow(&mut self, call: Option<&Call>, coming: bool) {
        if coming {
            self.expect(true);
        }
        self.update(call);
        if !coming {
            self.expect(false);
        }
    }

    fn expect(&mut self, coming: bool) {
        if self.expects != coming {
            self.expects = coming;
            self.display.expect(coming);
        }
    }

    /// Tells the display of `call` when it shows something else.
    fn update(&mut self, call: Option<&Call>) {
        let notice = call.map(CallNotice::of);
        if notice != self.notice {
            self.display.show(notice.as_ref());
            self.notice = notice;
        }
    }
}

/// The session with the microphone, and what reads it. A new reader takes the
/// state it finds for a change, so one is made only for another session.
struct Followed {
    id: SessionId,
    session: SessionReader,
    /// The revision of its state when it was seen with the microphone.
    first: u64,
}

impl Followed {
    fn new(id: SessionId, session: SessionReader) -> Self {
        let first = session.snapshot().revision;
        Self { id, session, first }
    }

    fn place(&self) -> Place {
        let state = self.session.snapshot();
        Place::of(Some(SessionFacts::of(&state)), state.revision == self.first)
    }
}

/// The task: it runs until it is aborted.
pub async fn follow(
    mut engine: StateReader,
    model: ShellModel,
    mut orders: mpsc::Receiver<Order>,
    language: Arc<LanguageWatch>,
    display: Arc<dyn CallDisplay>,
) {
    let mut shown = Shown::new(display);
    let mut followed: Option<Followed> = None;
    let mut call = None;
    loop {
        let (microphone, pressed) = {
            let engine = engine.engine();
            (engine.microphone, engine.on_the_way.is_some())
        };
        if microphone != followed.as_ref().map(|followed| followed.id) {
            followed = microphone.and_then(|id| Some(Followed::new(id, engine.session(id)?)));
        }
        let place = followed.as_ref().map_or(Place::Nowhere, Followed::place);
        let between_rooms = place == Place::OnTheWay;
        match place {
            Place::Room(room) => call = Some(room),
            Place::Nowhere => call = None,
            // An end and a new start would take the call away from the system
            // and ask for another. Android may refuse that one its service.
            Place::OnTheWay => {}
        }
        shown.follow(call.as_ref(), pressed || between_rooms);
        tokio::select! {
            _ = engine.engine_changed() => {}
            () = change_of(&mut followed) => {}
            () = language.changed.notified() => {}
            // Pressed between two rooms, it is about the next.
            Some(order) = orders.recv(), if !between_rooms => {
                if let Some(command) = order.command(call.as_ref()) {
                    model.dispatch(command);
                }
            }
        }
    }
}

/// Waits for a change of the session. Without one, and after its last, there
/// is none: the engine says which session has the microphone then.
async fn change_of(followed: &mut Option<Followed>) {
    if let Some(followed) = followed
        && followed.session.changed().await.is_some()
    {
        return;
    }
    core::future::pending().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call::Link;
    use crate::call::tests::{call, in_a_room};

    /// Notes the title and the text of what it is told, or nothing for the
    /// end.
    #[derive(Default)]
    struct Phone(Mutex<Vec<Option<[String; 2]>>>);

    impl CallDisplay for Phone {
        fn show(&self, notice: Option<&CallNotice>) {
            let told = notice.map(|notice| [notice.title.clone(), notice.text.clone()]);
            self.0.lock().expect("one thread").push(told);
        }
    }

    impl Phone {
        fn told(&self) -> usize {
            core::mem::take(&mut *self.0.lock().expect("one thread")).len()
        }
    }

    #[test]
    fn the_phone_is_told_of_a_change_and_of_nothing_else() {
        let phone = Arc::new(Phone::default());
        let mut shown = Shown::new(Arc::clone(&phone) as Arc<dyn CallDisplay>);
        // No call yet, and none was shown.
        shown.update(None);
        assert_eq!(phone.told(), 0);

        let mut facts = in_a_room();
        for (change, told) in [
            // Someone speaks: the session changed, and nothing that shows.
            (None, [1, 0]),
            (Some(Link::ComingBack), [1, 0]),
            (Some(Link::Up), [1, 0]),
        ] {
            facts.link = change.unwrap_or(facts.link);
            for told in told {
                shown.update(call(facts.clone()).as_ref());
                assert_eq!(phone.told(), told, "{change:?}");
            }
        }
        facts.muted = true;
        shown.update(call(facts.clone()).as_ref());
        assert_eq!(phone.told(), 1);

        // Into the room of another party, without a moment in none.
        facts.party = "Day Shift".to_owned();
        shown.update(call(facts).as_ref());
        assert_eq!(phone.told(), 1);

        // The end, once.
        shown.update(None);
        shown.update(None);
        assert_eq!(*phone.0.lock().expect("one thread"), [None]);
    }

    /// Notes in which order it is told.
    #[derive(Default)]
    struct Order(Mutex<Vec<&'static str>>);

    impl CallDisplay for Order {
        fn show(&self, notice: Option<&CallNotice>) {
            let told = if notice.is_some() { "room" } else { "none" };
            self.0.lock().expect("one thread").push(told);
        }

        fn expect(&self, coming: bool) {
            let told = if coming { "coming" } else { "not coming" };
            self.0.lock().expect("one thread").push(told);
        }
    }

    #[test]
    fn a_room_is_expected_before_it_is_shown_and_no_longer_after() {
        let phone = Arc::new(Order::default());
        let mut shown = Shown::new(Arc::clone(&phone) as Arc<dyn CallDisplay>);
        let room = call(in_a_room());
        for (call, coming) in [
            // Pressed, on the way, there.
            (None, true),
            (None, true),
            (room.as_ref(), true),
            (room.as_ref(), false),
            // The way into another room, which is not entered, and the end.
            (room.as_ref(), true),
            (room.as_ref(), false),
            (None, false),
            // A server that lets nobody in.
            (None, true),
            (None, false),
        ] {
            shown.follow(call, coming);
        }
        let told = phone.0.lock().expect("one thread");
        let first = ["coming", "room", "not coming"];
        assert_eq!(told[..3], first);
        assert_eq!(told[3..6], ["coming", "not coming", "none"]);
        assert_eq!(told[6..], ["coming", "not coming"]);
    }
}
