//! The call the phone knows of: the voice room the user is in, and what the
//! notification of the system says of it.
//!
//! It follows the user's room and not the streams. The streams close for a
//! moment whenever a device changes and stay closed during a telephone
//! call, and the client has to be kept running through both.
//!
//! All of it is plain data and pure functions; [`crate::call_watch`] reads
//! the engine.
//!
//! The names are text of a server: shown as names, shortened to
//! [`MAX_NAME_CHARS`], and never logged.

use parties_core::{ConnectionState, SessionState};

use crate::l10n::msg;
use crate::orders::Order;

/// The most characters of a name the notification shows.
pub const MAX_NAME_CHARS: usize = 48;

/// Where the connection of a session stands, as far as a call cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    /// Signed in.
    #[default]
    Up,
    /// Lost, and the session comes back by itself, into the same room.
    ComingBack,
    /// Lost for good.
    Down,
}

/// What a call takes from the state of a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionFacts {
    /// The name of the party.
    pub party: String,
    /// The connection.
    pub link: Link,
    /// The name of the voice room the user is in, or comes back into.
    pub room: Option<String>,
    /// The user muted themselves.
    pub muted: bool,
    /// A moderator muted the user, who cannot lift that.
    pub muted_by_a_moderator: bool,
}

/// A name of a server, shortened for the notification.
fn shown(name: &str) -> String {
    name.chars().take(MAX_NAME_CHARS).collect()
}

impl SessionFacts {
    /// The facts of a session's state.
    #[must_use]
    pub fn of(state: &SessionState) -> Self {
        let own = state.members.get(state.user_id).unwrap_or(&state.me);
        Self {
            party: shown(&state.settings.name),
            link: match state.connection {
                ConnectionState::Connected => Link::Up,
                ConnectionState::Reconnecting { .. } => Link::ComingBack,
                ConnectionState::Disconnected(_) => Link::Down,
            },
            room: state.voice.channel_id.map(|id| {
                state
                    .channels
                    .get(id)
                    .map(|room| shown(&room.name))
                    .unwrap_or_default()
            }),
            muted: state.voice.muted,
            muted_by_a_moderator: own.server_muted,
        }
    }
}

/// Where the user is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// In a voice room.
    Room(Call),
    /// Between two rooms: the microphone went to a session whose state does
    /// not name its room yet. What was said before stands meanwhile.
    OnTheWay,
    /// In no voice room.
    Nowhere,
}

impl Place {
    /// Where the user is, by the session that has the microphone. `unheard`
    /// says that this session has published nothing since it got it.
    ///
    /// The engine gives the microphone to a session that enters a room,
    /// and that session publishes the room right after. One that leaves
    /// gives the microphone up first. So a session that has the
    /// microphone and no room is on its way into one, until it says
    /// something else.
    #[must_use]
    pub fn of(microphone: Option<SessionFacts>, unheard: bool) -> Self {
        let Some(facts) = microphone.filter(|facts| facts.link != Link::Down) else {
            return Self::Nowhere;
        };
        match Call::of(facts) {
            Some(call) => Self::Room(call),
            None if unheard => Self::OnTheWay,
            None => Self::Nowhere,
        }
    }
}

/// The voice room the user is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The name of the party, shortened.
    pub party: String,
    /// The name of the room, shortened.
    pub room: String,
    /// The user muted themselves.
    pub muted: bool,
    /// Whether the user decides over their microphone: not while a
    /// moderator muted them.
    pub may_unmute: bool,
    /// The connection is lost, and the session comes back into the room.
    pub reconnecting: bool,
}

impl Call {
    /// The call of a session, when it is in a room.
    fn of(facts: SessionFacts) -> Option<Self> {
        Some(Self {
            party: facts.party,
            room: facts.room?,
            muted: facts.muted,
            may_unmute: !facts.muted_by_a_moderator,
            reconnecting: facts.link == Link::ComingBack,
        })
    }
}

/// A button of the notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    /// What it orders.
    pub order: Order,
    /// What it says.
    pub label: String,
}

/// The notification of a call, in the language that is in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallNotice {
    /// The name of the room.
    pub title: String,
    /// The name of the party, or that the connection is coming back.
    pub text: String,
    /// The name of the party, for a place that says it all the time.
    pub party: String,
    /// The text without the names, for a screen that is locked.
    pub hidden: String,
    /// "Mute" or "Unmute". A button that would do nothing is not there.
    pub microphone: Option<Button>,
    /// "Leave".
    pub leave: Button,
    /// The name of this kind of notification in the settings of the system.
    pub channel: String,
}

impl CallNotice {
    /// The notification of `call`.
    #[must_use]
    pub fn of(call: &Call) -> Self {
        let microphone = if call.muted {
            (Order::Unmute, msg::call_unmute())
        } else {
            (Order::Mute, msg::call_mute())
        };
        Self {
            title: call.room.clone(),
            text: if call.reconnecting {
                msg::call_reconnecting().to_owned()
            } else {
                call.party.clone()
            },
            party: call.party.clone(),
            hidden: msg::call_hidden().to_owned(),
            microphone: call.may_unmute.then(|| Button {
                order: microphone.0,
                label: microphone.1.to_owned(),
            }),
            leave: Button {
                order: Order::Leave,
                label: msg::call_leave().to_owned(),
            },
            channel: msg::call_channel().to_owned(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A session in the room "Lounge" of "Night Owls".
    pub(crate) fn in_a_room() -> SessionFacts {
        SessionFacts {
            party: "Night Owls".to_owned(),
            room: Some("Lounge".to_owned()),
            ..SessionFacts::default()
        }
    }

    pub(crate) fn call(facts: SessionFacts) -> Option<Call> {
        match Place::of(Some(facts), false) {
            Place::Room(call) => Some(call),
            Place::OnTheWay | Place::Nowhere => None,
        }
    }

    fn notice(facts: SessionFacts) -> CallNotice {
        CallNotice::of(&call(facts).expect("the user is in a room"))
    }

    fn label(notice: &CallNotice) -> Option<(Order, &str)> {
        let button = notice.microphone.as_ref()?;
        Some((button.order, &button.label))
    }

    #[test]
    fn a_room_is_named_with_its_party() {
        let notice = notice(in_a_room());
        assert_eq!(notice.title, "Lounge");
        assert_eq!(notice.text, "Night Owls");
        assert_eq!(label(&notice), Some((Order::Mute, "Mute")));
        assert_eq!(notice.leave.order, Order::Leave);
        assert_eq!(notice.leave.label, "Leave");
        // What a locked screen shows names nobody.
        assert_eq!(notice.hidden, "In a voice room");
        assert_eq!(notice.channel, "Voice room");
    }

    #[test]
    fn who_is_muted_is_offered_to_unmute() {
        let mut facts = in_a_room();
        facts.muted = true;
        assert_eq!(
            label(&notice(facts.clone())),
            Some((Order::Unmute, "Unmute"))
        );
        // A moderator's mute is not the user's to lift: no button for it.
        for muted in [false, true] {
            facts.muted = muted;
            facts.muted_by_a_moderator = true;
            assert_eq!(label(&notice(facts.clone())), None);
        }
    }

    #[test]
    fn the_call_goes_on_through_a_reconnect_and_says_so() {
        let mut facts = in_a_room();
        facts.link = Link::ComingBack;
        let notice = notice(facts);
        assert_eq!(notice.title, "Lounge");
        assert_eq!(notice.text, "Reconnecting…");
        assert_eq!(notice.party, "Night Owls", "it is still the same call");
    }

    #[test]
    fn without_a_room_there_is_no_call() {
        // The user left, and is still signed in.
        let mut facts = in_a_room();
        facts.room = None;
        assert_eq!(call(facts), None);
        // The session is over: what it says of the room is of before.
        let mut facts = in_a_room();
        facts.link = Link::Down;
        assert_eq!(call(facts), None);
        // Nobody has the microphone.
        assert_eq!(Place::of(None, false), Place::Nowhere);
    }

    #[test]
    fn a_session_that_just_got_the_microphone_is_on_its_way_into_a_room() {
        let mut facts = in_a_room();
        facts.room = None;
        assert_eq!(Place::of(Some(facts.clone()), true), Place::OnTheWay);
        // It has said something since, and it was no room.
        assert_eq!(Place::of(Some(facts.clone()), false), Place::Nowhere);
        // It ended on the way, and says nothing any more.
        facts.link = Link::Down;
        assert_eq!(Place::of(Some(facts), true), Place::Nowhere);
        // It is there: nothing to wait for.
        assert!(matches!(Place::of(Some(in_a_room()), true), Place::Room(_)));
    }

    #[test]
    fn a_long_name_is_cut_at_a_character() {
        assert_eq!(shown("Lounge"), "Lounge");
        let long = "ж".repeat(MAX_NAME_CHARS + 20);
        assert_eq!(shown(&long), "ж".repeat(MAX_NAME_CHARS));
    }
}
