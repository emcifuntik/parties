//! Who speaks, over a stream that fills the phone, or that nobody hears the
//! user.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use lurq::{
    app::ctx::{Ctx, Timeout},
    components::Row,
    core::Signal,
    node::padding::Padding,
};

use super::{
    frame::{GAP, TARGET},
    over_picture::chip,
    own_room::OwnRoom,
    voice_notice::unheard_sign,
};
use crate::{
    components::{
        avatar::{AvatarLook, avatar},
        control::{Role, Said},
        icon::{Icon, icon},
    },
    model::{RoomMember, UserId},
    msg,
    theme::{TextRole, Tokens, typography::text},
};

const PICTURE: f32 = 28.0;
const SIGN: f32 = 16.0;
/// Their name stays this long after they stopped, so that it does not
/// flicker between two words.
const REST: Duration = Duration::from_secs(1);

/// Whose name stands there.
#[derive(Default)]
struct Named {
    user: Option<UserId>,
    /// They stopped, and the name goes when the rest is over.
    rests: bool,
}

/// Keeps the name of the last of the others who spoke.
pub(super) struct Speaker {
    named: Arc<Mutex<Named>>,
    /// Counts the names that went.
    gone: Signal<u32>,
    rest: Timeout,
}

fn lock(named: &Mutex<Named>) -> MutexGuard<'_, Named> {
    named.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Speaker {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let named: Arc<Mutex<Named>> = Arc::default();
        let gone = ctx.signal(0);
        let rest = ctx.create_timeout(REST, {
            let (named, gone) = (Arc::clone(&named), gone.clone());
            move || {
                *lock(&named) = Named::default();
                gone.update(|times: &mut u32| *times = times.wrapping_add(1));
            }
        });
        Self { named, gone, rest }
    }

    /// Whose name to show in `own`. A render that asks runs again when it
    /// goes.
    pub(super) fn follow<'a>(&self, own: &'a OwnRoom) -> Option<&'a RoomMember> {
        self.gone.get();
        let speaks = own.speaker();
        let mut named = lock(&self.named);
        if speaks.is_some() {
            self.rest.cancel();
            *named = Named {
                user: speaks,
                rests: false,
            };
        } else if named.user.is_some() && !named.rests {
            named.rests = true;
            self.rest.start();
        }
        // Who left the room does not stay for the rest.
        own.person(named.user?)
    }
}

/// The name of `person`, who speaks.
pub(super) fn speaker(tokens: &Tokens, person: &RoomMember) -> Row {
    chip(tokens, TARGET, 0.0, GAP)
        .id("phone-stream-speaker")
        .padding_custom(Padding::new().left(GAP).right(14.0))
        .flex_shrink(1.0)
        .child(avatar(tokens, &person.avatar, AvatarLook::plain(PICTURE)))
        .child(text(TextRole::Control, tokens.text, &person.name))
        .child(icon(Icon::Speaking, SIGN, tokens.accent))
}

/// That nobody hears the user, in the place of who speaks.
pub(super) fn unheard(tokens: &Tokens) -> Row {
    let said = msg::voice_unheard();
    chip(tokens, TARGET, 0.0, GAP)
        .id("phone-stream-unheard")
        .padding_custom(Padding::new().left(12.0).right(14.0))
        .border_inside(1.0, tokens.idle_line)
        .flex_shrink(1.0)
        .role(Role::Status)
        .called(said)
        .child(unheard_sign(tokens))
        .child(text(TextRole::Control, tokens.text, said))
}
