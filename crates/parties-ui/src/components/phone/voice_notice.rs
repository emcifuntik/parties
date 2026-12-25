//! What is to be said of the voice room before its name: that the user is on
//! the way into it, or that nobody hears them there. The strip says it in the
//! place of the room, the head of a channel while a message is written, and
//! over the controls it has a line of its own.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lurq::{
    app::ctx::{Ctx, Timeout},
    components::{Rect, Row, Stack},
    core::Signal,
    layout::{Alignment, layout_kind::Justify},
    node::color::Color,
    ui::{Spinner, SpinnerPart},
};

use super::{
    controls::HELD,
    frame::{BAR_HEIGHT, Frame, GAP, MARGIN, TARGET},
};
use crate::{
    components::{
        control::{Role, Said},
        icon::{Icon, icon},
        surface::{FILL, glass},
    },
    model::{GoingInto, PartyId, RoomId, RoomRef, SelfState},
    msg,
    theme::{
        Animated, Enter, Exit, Glass, TextRole, Tokens, tokens::RADIUS_CONTROL, typography::text,
    },
};

/// How long a way into a room takes before the page of the room speaks of it:
/// most are over by then.
const LONG: Duration = Duration::from_millis(300);
/// Height of the line in a low window.
const LOW: f32 = 32.0;
const PADDING: f32 = 14.0;
const SPACING: f32 = 10.0;
/// The sign before the words.
pub(super) const SIGN: f32 = 18.0;
/// The ring that turns: its line, and the side of the toolkit's icon whose own
/// ring, a sixth smaller, is as large as the sign.
const RING_LINE: f32 = 2.0;
const RING_ICON: f32 = SIGN * 1.2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum VoiceNotice {
    /// The user is on the way into a room. The words name it.
    Going(String),
    Unheard,
}

impl VoiceNotice {
    pub(super) fn of(me: &SelfState) -> Option<Self> {
        let Some(going) = &me.going_into else {
            return me.is_unheard().then_some(Self::Unheard);
        };
        Some(Self::Going(match going {
            GoingInto::Room(room) => match &room.party {
                Some(party) => msg::phone_going_in_party(&room.name, party),
                None => msg::phone_going_in(&room.name),
            },
            GoingInto::Unknown => msg::phone_going_in_room().to_owned(),
        }))
    }

    pub(super) fn words(&self) -> &str {
        match self {
            Self::Going(words) => words,
            Self::Unheard => msg::voice_unheard(),
        }
    }

    /// The colour of the words where they stand in the line under a name.
    pub(super) const fn color(&self, tokens: &Tokens) -> Color {
        match self {
            Self::Going(_) => tokens.text_muted,
            Self::Unheard => tokens.idle,
        }
    }

    /// The line over the controls, at its place in the window: the bars leave
    /// it what is [`taken`]. It is no press target.
    pub(super) fn over_controls(&self, tokens: &Tokens, frame: &Frame) -> Stack {
        let (sign, border) = match self {
            Self::Going(_) => (turning_ring(tokens), tokens.divider),
            Self::Unheard => (unheard_sign(tokens), tokens.idle_line),
        };
        let row = Row::new()
            .size(FILL, FILL)
            .padding_horizontal(PADDING)
            .spacing(SPACING)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(sign)
            .child(
                text(TextRole::Control, tokens.text, self.words())
                    .id("phone-voice-notice-words")
                    .flex_shrink(1.0),
            );
        let rows = if frame.low {
            BAR_HEIGHT
        } else {
            2.0 * BAR_HEIGHT + GAP
        };
        let top = frame.height - frame.under_bars() - rows - taken(frame);
        let surface = Glass {
            border_top: border,
            border_bottom: border,
            radius: RADIUS_CONTROL,
            ..tokens.panel_reading
        };
        glass(&surface, row)
            .id("phone-voice-notice")
            .key("notice")
            .absolute(frame.left + MARGIN, top, frame.bars(), height(frame))
            .pointer_events_none()
            .role(Role::Status)
            .called(self.words())
            .entering(tokens.motion, Enter::Fade)
            .leaving(tokens.motion, Exit::Fade)
    }
}

const fn height(frame: &Frame) -> f32 {
    if frame.low { LOW } else { TARGET }
}

/// How much the line takes of the height, with the space under it.
pub(super) const fn taken(frame: &Frame) -> f32 {
    height(frame) + GAP
}

pub(super) fn unheard_sign(tokens: &Tokens) -> Stack {
    Stack::new()
        .size(SIGN, SIGN)
        .child(icon(Icon::Warning, SIGN, tokens.idle))
}

/// A ring of which a part is lit and goes round.
fn turning_ring(tokens: &Tokens) -> Stack {
    let track = Rect::new(SIGN, SIGN)
        .rounded(SIGN / 2.0)
        .border_inside(RING_LINE, tokens.switch_track);
    let lit = tokens.accent;
    let spinner = Spinner::new()
        .decorative(true)
        .style(SpinnerPart::Indicator, |style| {
            style.square(RING_ICON).foreground(lit)
        });
    let around = (SIGN - RING_ICON) / 2.0;
    Stack::new().size(SIGN, SIGN).child(track).child(
        Stack::new()
            .absolute(around, around, RING_ICON, RING_ICON)
            .child(spinner),
    )
}

/// A room, whichever party it is in.
type Place = (PartyId, RoomId);

/// Whether the user came into the room that was `ahead`. Then `ahead` is the one
/// they are on the way into now.
fn has_arrived(ahead: &mut Option<Place>, me: &SelfState) -> bool {
    let place = |room: &RoomRef| (room.party_id, room.id);
    let before = std::mem::replace(ahead, me.room_ahead().map(place));
    me.going_into.is_none() && before.is_some() && before == me.room.as_ref().map(place)
}

/// Follows the way of the user into a room: how long it takes, and that it led
/// there. The pages keep it, and give it to what is in them.
#[derive(Clone)]
pub(super) struct OnTheWay {
    is_long: Signal<bool>,
    long: Timeout,
    ahead: Arc<Mutex<Option<Place>>>,
}

impl OnTheWay {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let is_long = ctx.signal(false);
        let long = ctx.create_timeout(LONG, {
            let is_long = is_long.clone();
            move || is_long.set(true)
        });
        Self {
            is_long,
            long,
            ahead: Arc::default(),
        }
    }

    /// Goes on with `me`. Whether they came into the room they were on the way
    /// to.
    pub(super) fn follow(&self, me: &SelfState) -> bool {
        let is_long = self.is_long.get();
        if me.going_into.is_none() {
            self.long.cancel();
            if is_long {
                self.is_long.set(false);
            }
        } else if !is_long && !self.long.is_active() {
            self.long.start();
        }
        let mut ahead = self.ahead.lock().unwrap_or_else(PoisonError::into_inner);
        has_arrived(&mut ahead, me)
    }

    /// What stands over the controls. A render that asks follows it.
    pub(super) fn notice(&self, me: &SelfState) -> Option<VoiceNotice> {
        let is_long = self.is_long.get();
        VoiceNotice::of(me).filter(|notice| is_long || *notice == VoiceNotice::Unheard)
    }

    /// How much of the height the line over the controls takes, that of a
    /// moderator included.
    pub(super) fn over_controls(&self, me: &SelfState, frame: &Frame) -> f32 {
        if self.notice(me).is_some() {
            taken(frame)
        } else if me.held_by_moderator().is_some() {
            HELD + GAP
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Avatar, UserId};

    const HERE: PartyId = PartyId(1);

    fn room(id: u64) -> RoomRef {
        RoomRef::here(RoomId(id), "General", HERE)
    }

    fn user(room: Option<RoomRef>, going_into: Option<GoingInto>) -> SelfState {
        SelfState {
            room,
            going_into,
            ..SelfState::new(UserId(1), "mila", Avatar::monogram("M"))
        }
    }

    #[test]
    fn only_the_room_that_was_ahead_is_one_the_user_came_into() {
        let to = |id| Some(GoingInto::Room(room(id)));
        let mut ahead = None;
        let mut arrives = |room, going_into| has_arrived(&mut ahead, &user(room, going_into));
        assert!(!arrives(Some(room(1)), None), "they were in it before");
        assert!(!arrives(Some(room(1)), to(2)));
        assert!(!arrives(Some(room(1)), to(3)), "another one instead");
        assert!(arrives(Some(room(3)), None));
        assert!(!arrives(Some(room(3)), None), "once");
        assert!(!arrives(Some(room(3)), to(2)));
        assert!(!arrives(Some(room(3)), None), "it failed");
        assert!(!arrives(None, to(2)));
        assert!(!arrives(None, None), "they gave it up");
    }
}
