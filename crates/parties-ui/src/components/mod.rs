//! The views of the main window, split the way the design is split.
//!
//! - [`shell`]: the root; backdrop, window chrome and the view in it.
//! - [`title_bar`]: brand, switcher, update notice, window buttons.
//! - [`onboarding`]: the first run; creating an identity, bringing one
//!   back, saving the recovery phrase.
//! - [`home`]: the Home view; the user's parties, identity, "Add a party".
//! - [`dialog`]: the layer a dialog lies in, over the window.
//!   [`join_dialog`]: "Join a party", which Home opens. [`trust_dialog`]:
//!   the check of a party's key, which follows it. [`prompts`]: the small
//!   dialogs of a party (a new channel, a new name, a join code, a
//!   question). [`share_picker`]: "Share your screen". [`camera_menu`]:
//!   which camera to turn on. [`music_menu`]: what to share as music, and
//!   the tile of music in the room. [`key_dialog`]: a
//!   passkey or a hardware key being made, asked for or named.
//!   [`picture_crop`]: "Adjust your picture".
//! - [`settings`]: the Settings view; its navigation, the Appearance page
//!   and what its pages are built from. The other pages: [`settings_account`]
//!   (Profile and Keys), [`settings_voice`], [`settings_video`],
//!   [`settings_hotkeys`], [`settings_app`], [`settings_storage`].
//! - [`channel_list`]: party header, voice rooms, text channels.
//!   [`room_block`]: a voice room with its people. [`room_members`]: their
//!   rows.
//! - [`voice_block`] and [`voice_menus`]: the profile and voice block with
//!   its Stream and presence menus.
//! - [`chat_panel`], [`message_list`], [`composer`]: the chat.
//!   [`message_text`]: the text of a message, with its links;
//!   [`link_place`] and [`link_focus`]: which of them a press or a key is
//!   about.
//!   [`chat_scroll`]: where the list of messages is scrolled.
//!   [`to_newest`]: the button down to the newest message.
//!   [`file_name`]: the name of a file where it is too long for its place.
//!   [`picture_caption`]: the line under a picture. `message_facts` and
//!   `mentions`: what a message says of itself and how a mention is
//!   written, for the desktop and the phone.
//! - [`room_stage`]: the voice room in the middle panel; a tile for everyone
//!   in it and for every stream. [`person_tile`]: the tiles of the people.
//!   [`stream_view`]: the same panel while a stream is watched.
//!   [`stream_strip`]: the streams and the people under it.
//!   [`stream_picture`]: the picture of a stream, live or a still.
//!   [`pop_out`]: what the window of a stream that was
//!   popped out draws.
//! - [`diagnostics`]: the diagnostics card of a stream and of a share of
//!   the user, and the overlay that shows the session as a whole.
//! - [`member_list`]: the members panel. [`profile_card`]: the card of a
//!   member. [`card_place`]: what opens it, and where it then stands.
//!   [`member_hold`]: a member held with the left button, on the way to
//!   another voice room. [`move_to_room`]: the same from the card.
//! - [`notices`]: the banner of a reconnect and the short notices, over the
//!   view.
//! - [`party_settings`]: the settings of a party, shown in place of its
//!   channels and chat; its navigation and the Overview page, whose
//!   Profile card is [`party_profile`]. [`unsaved_bar`]: the bar of the
//!   pages that are saved with a button. The other
//!   pages: [`party_channels`], [`party_roles`], [`party_members`] (with
//!   [`member_name`]), [`party_codes`], [`party_audit`].
//! - [`phone`]: the other root, for a screen held in the hand; tabs with
//!   stacked pages in place of panels side by side.
//! - [`surface`], [`avatar`], [`icon`]: the pieces they are built from.
//!   [`slider`]: the one slider of the window.
//!   [`control`]: what every button, row and card that can be pressed is
//!   made from, for the mouse and the keyboard alike.
//!
//! How the views move is not theirs to decide: they name an entrance, an
//! exit or a transition of [`theme::motion`](crate::theme::motion), which
//! has every duration and curve. Two shapes recur, and are here:
//! [`layer_host`], the place of a layer that lies over the window and
//! leaves with an animation, and [`swapped`], a place whose content changes
//! as a whole.
//!
//! Views hold no state of their own beyond element references: everything
//! they show comes from [`ShellModel`](crate::view_model::ShellModel) and
//! everything the user does leaves as a
//! [`Command`](crate::commands::Command).

mod attachments;
pub mod avatar;
pub mod camera_menu;
mod card_place;
pub mod channel_list;
pub mod chat_drawer;
pub mod chat_panel;
mod chat_scroll;
pub mod composer;
pub(crate) mod control;
pub mod diagnostics;
pub mod dialog;
pub mod emoji_picker;
pub mod features_dialog;
pub mod file_name;
pub mod home;
pub mod icon;
pub mod join_dialog;
pub mod key_dialog;
mod link_focus;
mod link_place;
pub mod list_popup;
mod member_hold;
pub mod member_list;
mod member_name;
pub(crate) mod mentions;
pub(crate) mod message_facts;
pub mod message_list;
mod message_text;
mod move_to_room;
pub mod music_menu;
pub mod notices;
pub mod onboarding;
pub mod party_audit;
pub mod party_channels;
pub mod party_codes;
pub mod party_members;
mod party_profile;
pub mod party_roles;
pub mod party_settings;
mod person_tile;
pub mod phone;
pub(crate) mod picture;
mod picture_caption;
pub mod picture_crop;
mod picture_menu;
pub mod picture_viewer;
mod picture_viewing;
pub mod pop_out;
pub mod profile_card;
pub mod prompts;
pub mod qr;
mod room_block;
mod room_members;
pub mod room_stage;
pub mod settings;
pub mod settings_account;
pub mod settings_app;
pub mod settings_hotkeys;
pub mod settings_storage;
pub mod settings_video;
pub mod settings_voice;
pub mod share_picker;
pub mod shell;
mod slider;
mod stage_grid;
pub mod stream_fullscreen;
pub(crate) mod stream_picture;
mod stream_still;
pub mod stream_strip;
mod stream_tile;
pub mod stream_view;
pub mod surface;
pub mod title_bar;
mod to_newest;
pub mod trust_dialog;
mod unavailable;
mod unsaved_bar;
pub mod updates_card;
pub mod voice_block;
pub mod voice_menus;
pub(crate) mod window_root;

use std::{
    collections::HashSet,
    hash::Hash,
    sync::{Arc, Mutex, PoisonError},
};

use lurq::{
    app::{
        ctx::Ctx,
        events::{KeyboardEvent, MouseEvent},
    },
    components::{Button, Column, Row, Stack, TextInput},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, HitTestBehavior, color::Color},
};

use self::{
    icon::{Icon, icon},
    surface::FILL,
};
use crate::theme::{Animated, Enter, Exit, LightId, Motion, TextRole, Tokens, typography::text};

/// The tokens the shell provided for the current light. Reading them
/// subscribes the component, so it renders again when the light changes.
pub(crate) fn tokens(ctx: &mut Ctx) -> Tokens {
    ctx.use_context::<Tokens>()
        .unwrap_or_else(|| Tokens::for_light(LightId::default()))
}

/// The most space between two parts that stand under each other: what
/// parts them side by side is too much there.
const STACKED_GAP: f32 = 28.0;

/// Parts of a page or of a card that stand side by side, each as wide as
/// the others, where the window has the width for it, and under each
/// other where it does not ([`Fit::narrow`](crate::theme::metrics::Fit)).
/// `gap` is the space between them either way.
pub(crate) fn split(tokens: &Tokens, gap: f32, parts: impl IntoIterator<Item = Column>) -> Element {
    if tokens.fit.narrow {
        let mut column = Column::new()
            .width(FILL)
            .spacing(gap.min(STACKED_GAP))
            .overflow_visible();
        for part in parts {
            column = column.child(part.width(FILL));
        }
        column.into()
    } else {
        let mut row = Row::new().width(FILL).spacing(gap).overflow_visible();
        for part in parts {
            row = row.child(part.flex(1.0));
        }
        row.into()
    }
}

/// A card of its own width (`side`) next to what takes the rest of the
/// page (`main`): the list of a page and what is chosen in it. Where the
/// window is narrow ([`Fit::narrow`](crate::theme::metrics::Fit)) the two
/// stand under each other, each as wide as the page, `side` first when
/// `side_first`.
pub(crate) fn beside(
    tokens: &Tokens,
    gap: f32,
    side: Stack,
    main: Column,
    side_first: bool,
) -> Element {
    let (side, main): (Element, Element) = if tokens.fit.narrow {
        (side.width(FILL).into(), main.width(FILL).into())
    } else {
        (side.into(), main.flex(1.0).into())
    };
    let parts = if side_first {
        [side, main]
    } else {
        [main, side]
    };
    if tokens.fit.narrow {
        Column::new()
            .width(FILL)
            .spacing(gap)
            .with_children(parts)
            .into()
    } else {
        Row::new()
            .width(FILL)
            .spacing(gap)
            .with_children(parts)
            .into()
    }
}

/// Keeps a press on a control inside the title bar from starting a window
/// drag: the title bar listens for presses on everything it contains.
pub(crate) fn swallow_press(event: MouseEvent) {
    event.prevent_default();
    event.stop_immediate_propagation();
}

/// A square or rectangular button that shows one icon, with a hover fill.
/// The caller says what it does and names it ([`control::Named::named`]).
pub(crate) fn icon_button(
    tokens: &Tokens,
    glyph: Icon,
    icon_size: f32,
    color: Color,
    (width, height): (f32, f32),
    radius: f32,
    hover: Color,
) -> Button {
    control::control(tokens)
        .size(width, height)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(radius)
        .hover_fill(hover)
        .child(icon(glyph, icon_size, color))
}

/// Makes Enter in `input` do `act`, and only there: the toolkit gives a
/// key to every handler of the window, whichever field has the keyboard,
/// so a handler that did not ask would act on a key typed somewhere else.
/// `focus` is the reference `input` is known by. Enter with Shift, and
/// the Enter that ends an input method's composition, are not for `act`.
///
/// Escape is nobody's own: the root of the window has the one handler for
/// it (`model::layer`).
pub(crate) fn on_enter(
    input: TextInput,
    focus: &ElementRef,
    act: impl Fn() + Send + Sync + 'static,
) -> TextInput {
    let here = focus.clone();
    input.on_key_down(move |event: KeyboardEvent| {
        if event.key == "Enter"
            && !event.shift
            && !event.composing
            && here.focus_signal().get_untracked()
        {
            event.prevent_default();
            act();
        }
    })
}

/// [`on_enter`] for an input nobody else needs a reference to.
pub(crate) fn enter_does(input: TextInput, act: impl Fn() + Send + Sync + 'static) -> TextInput {
    let focus = ElementRef::new();
    on_enter(input.ref_element(focus.clone()), &focus, act)
}

/// The place of a layer that lies over the whole window while it has
/// something to show: a dialog with its scrim, the card of a member, the
/// notices. The component of the layer stays mounted and gives its host
/// the layer, or nothing; a layer that is no longer given leaves with the
/// exit it names ([`Animated::leaving`]), which is why it needs an id.
///
/// The host itself takes no pointer: what is under it stays within reach
/// wherever the layer is not.
pub(crate) fn layer_host(layer: Option<Element>) -> Stack {
    let host = Stack::new()
        .absolute(0.0, 0.0, FILL, FILL)
        .hit_test(HitTestBehavior::ContentOnly)
        .keeps_leaving();
    match layer {
        Some(layer) => host.child(layer),
        None => host,
    }
}

/// The content of a menu that hangs under what opened it: it drops into
/// place and grows a little as it opens, and fades as it closes. A popup
/// plays the way out of its content when it closes.
pub(crate) fn menu_below(tokens: &Tokens, menu: Stack) -> Stack {
    menu.entering(tokens.motion, Enter::MenuBelow)
        .leaving(tokens.motion, Exit::MenuBelow)
}

/// The same for a menu that opens upwards.
pub(crate) fn menu_above(tokens: &Tokens, menu: Stack) -> Stack {
    menu.entering(tokens.motion, Enter::MenuAbove)
        .leaving(tokens.motion, Exit::MenuAbove)
}

/// Height of a [`count_badge`], which is as wide when the count has one
/// digit.
const COUNT_BADGE: f32 = 18.0;

/// How many of something are unread, in the pill every such number has.
pub(crate) fn count_badge(tokens: &Tokens, id: &str, count: &str) -> Row {
    Row::new()
        .id(id)
        .height(COUNT_BADGE)
        .min_width(COUNT_BADGE)
        .padding_horizontal(5.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(COUNT_BADGE / 2.0)
        .background(tokens.accent)
        .child(text(TextRole::MicroStrong, tokens.on_accent, count).id(format!("{id}-count")))
}

/// Which rows of a list came after the list was first drawn. A row the list
/// opened with stands still; one that comes later comes in with a motion.
/// It is told so on every render it is drawn in, not only the first: what
/// a row is told must not change in the middle of its motion.
pub(crate) struct Arrivals<L, K> {
    opened: Mutex<Option<(L, Arc<HashSet<K>>)>>,
}

impl<L: PartialEq, K: Eq + Hash> Arrivals<L, K> {
    pub(crate) const fn new() -> Self {
        Self {
            opened: Mutex::new(None),
        }
    }

    /// The rows `list` was first drawn with: `rows`, when this is the
    /// first time, or when another list was drawn before.
    pub(crate) fn opened_with(
        &self,
        list: L,
        rows: impl FnOnce() -> HashSet<K>,
    ) -> Arc<HashSet<K>> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        match opened.as_ref() {
            Some((known, first)) if *known == list => Arc::clone(first),
            _ => {
                let first = Arc::new(rows());
                *opened = Some((list, Arc::clone(&first)));
                first
            }
        }
    }

    /// The next list is drawn for the first time, whichever it is: this one
    /// goes out of sight, and stands still when it is seen again.
    pub(crate) fn forget(&self) {
        *self.opened.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// A place whose content changes as a whole: a view, a page, the middle
/// panel. The content `key` names comes in with `enter` over the one
/// before it, which fades out in the same place; the two never push each
/// other. The place fills what it is given.
pub(crate) fn swapped(
    motion: Motion,
    key: &str,
    enter: Enter,
    content: impl Into<Element>,
) -> Stack {
    swapping(swapped_part(motion, key, enter, content))
}

/// [`swapped`], with the name the content answers to: `chat-panel` or
/// `room-panel` on the one glass of the middle panel. The name belongs to
/// the part that changes and not to the place: an element whose name
/// changed is a new element to the toolkit, with or without a key, and a
/// new place has nothing leaving in it.
pub(crate) fn swapped_as(
    motion: Motion,
    (key, id): (&str, &str),
    enter: Enter,
    content: impl Into<Element>,
) -> Stack {
    swapping(swapped_part(motion, key, enter, content).id(id))
}

fn swapping(part: Stack) -> Stack {
    Stack::new()
        .width(FILL)
        .height(FILL)
        .keeps_leaving()
        .child(part)
}

fn swapped_part(motion: Motion, key: &str, enter: Enter, content: impl Into<Element>) -> Stack {
    Stack::new()
        .key(key)
        .width(FILL)
        .height(FILL)
        .entering(motion, enter)
        .leaving(motion, Exit::Fade)
        .child(content)
}
