//! The rows of the people under a voice room of the left panel: who they
//! are, what they do, and whether they share music.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::{
        ctx::Ctx,
        events::{KeyboardEvent, MouseButton, MouseEvent},
    },
    components::{Button, Column, Row, Spacer},
    core::ElementRef,
    layout::Alignment,
    node::{CursorIcon, color::Color, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    card_place::OpensCard,
    control::{Said, control, stop},
    icon::{Icon, icon},
    member_hold::{GripAt, dimmed, grip, holds},
    on_enter,
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{RoomActivity, RoomMember, VoiceRoom},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        motion::ListRow,
        tokens::RADIUS_CONTROL,
        typography::{fixed, text, text_input},
    },
    view_model::{CardSide, OwnName, RoomLook, ShellModel},
};

/// Height of a member row under a room.
pub(super) const MEMBER_ROW: f32 = ListRow::RoomMember.slot_height();
/// Side of a mark at the end of a row.
const MARK: f32 = 14.0;

/// What a member does in the room, as a mark with its name.
fn activity_mark(tokens: &Tokens, activity: RoomActivity) -> Option<Row> {
    let (glyph, color, name) = match activity {
        RoomActivity::Listening => return None,
        RoomActivity::Speaking => (Icon::Speaking, tokens.accent, msg::room_speaking()),
        RoomActivity::SharingScreen => (
            Icon::Sharing,
            tokens.text_secondary,
            msg::room_sharing_screen(),
        ),
        RoomActivity::Muted => (Icon::MicOff, tokens.text_muted, msg::room_muted()),
        RoomActivity::Deafened => (Icon::SpeakerOff, tokens.text_muted, msg::room_deafened()),
    };
    Some(mark(glyph, color, name))
}

/// A mark at the end of a row, called `name` for whoever does not see it.
fn mark(glyph: Icon, color: Color, name: &str) -> Row {
    Row::new().called(name).child(icon(glyph, MARK, color))
}

/// The field that renames the user, and the keyboard while it is there: the
/// field has it, and gives it back to where a key began the rename. After
/// one that the mouse began nothing has it: a ring would light up on a name
/// nobody went to.
pub(super) struct OwnRename {
    field: ElementRef,
    /// Whether the last render had the field.
    shown: AtomicBool,
}

impl OwnRename {
    pub(super) fn new() -> Self {
        Self {
            field: ElementRef::new(),
            shown: AtomicBool::new(false),
        }
    }

    /// The field while the user renames themself, with the caret in it.
    pub(super) fn follow(&self, ctx: &Ctx, model: &ShellModel) -> Option<&ElementRef> {
        let renaming = model.renaming();
        let ended = self.shown.swap(renaming, Ordering::Relaxed) && !renaming;
        if renaming {
            ctx.focus(&self.field);
            return Some(&self.field);
        }
        if ended {
            let begun_on = model.take_rename_by_key();
            // Whatever else has the keyboard by now keeps it.
            if self.field.focus_signal().get_untracked() {
                match begun_on {
                    // The row takes the place of the field in the list, and
                    // the keyboard with it.
                    Some(OwnName::Row) => {}
                    Some(OwnName::Tile) => ctx.focus(&model.own_tile_name()),
                    None => ctx.blur(),
                }
            }
        }
        None
    }
}

/// The user's own row while they rename themself: the field in place of
/// the name, and how to leave it. Enter saves, Escape keeps the old name.
pub(super) fn rename_row(
    tokens: &Tokens,
    model: &ShellModel,
    member: &RoomMember,
    field: &ElementRef,
) -> Column {
    let keys = model.clone();
    Column::new()
        .id("rename-self")
        .width(FILL)
        .padding_custom(Padding::new().top(2.0).right(6.0).bottom(4.0).left(32.0))
        .spacing(5.0)
        .child(
            Row::new()
                .width(FILL)
                .height(MEMBER_ROW)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(avatar(tokens, &member.avatar, AvatarLook::plain(20.0)))
                .child(
                    surfaced!(
                        Row::new()
                            .flex(1.0)
                            .height(26.0)
                            .padding_horizontal(7.0)
                            .align_items(Alignment::Center),
                        Surface {
                            border: tokens.accent,
                            radius: 7.0,
                            ..tokens.field
                        }
                    )
                    .child(on_enter(
                        text_input(
                            TextRole::Detail,
                            tokens.text,
                            tokens.text_muted,
                            model.rename_signal(),
                        )
                        .id("rename-self-input")
                        .called(msg::profile_display_name())
                        .ref_element(field.clone())
                        .caret_color(tokens.accent)
                        .selection_color(tokens.accent_line)
                        .flex(1.0),
                        field,
                        move || keys.dispatch(Command::CommitRename),
                    )),
                ),
        )
        .child(
            Row::new()
                .height(14.0)
                .padding_left(28.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Micro,
                    tokens.text_muted,
                    msg::channels_rename_hint(),
                )),
        )
}

/// The row of a member under a room. A click on somebody else's opens
/// their card, and the right button does on every row; the left button
/// holds whom the user may take to another room ([`super::member_hold`]).
/// `card_open` says that the card of this member is on show.
pub(super) fn room_member(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    member: &RoomMember,
    (is_self, card_open): (bool, bool),
) -> Button {
    let speaking = member.activity == RoomActivity::Speaking;
    let name = if speaking {
        text(TextRole::Label, tokens.text, &member.name)
    } else {
        text(TextRole::Detail, tokens.text_secondary, &member.name)
    };
    let id = format!("room-{}-member-{}", room.id.0, member.user.0);
    let hover = tokens.row_hover.fill;
    let held = model.looks_held(member.user);
    // The block of the room they are taken from is dim as a whole.
    let dim_block = model.room_look(room.id) == RoomLook::Refuses;
    let row = if is_self {
        // A double click on one's own name renames oneself in this party,
        // and so do Enter and F2.
        renames(stop(tokens), model, OwnName::Row).id("own-room-row")
    } else if held {
        // It does not look pressed under the button that holds it.
        stop(tokens).cursor(CursorIcon::Pointer).id(id.as_str())
    } else {
        control(tokens).id(id.as_str())
    };
    let row = holds(
        row.width(FILL)
            .height(MEMBER_ROW)
            .align_items(Alignment::Center),
        model,
        (member.user, &member.name, &member.avatar),
    );
    let row = if held {
        row.class("held").background(tokens.control.fill)
    } else {
        row.hover_fill(hover)
    };
    let row = if is_self {
        row.opens_card(model, member.user, CardSide::LeftPanel)
    } else {
        row.toggles_card(model, member.user, CardSide::LeftPanel)
    };
    let mut contents = Row::new()
        .width(FILL)
        .height(FILL)
        // The grip stands in the indent on the left.
        .padding_custom(Padding::new().right(8.0).left(32.0))
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(avatar(
            tokens,
            &member.avatar,
            AvatarLook::plain(20.0).speaking(speaking),
        ))
        .child(name);
    if is_self {
        // Not the muted colour: on the lit block with the pointer over the
        // row that one is too faint.
        contents = contents.child(fixed(
            TextRole::Caption,
            tokens.text_secondary,
            msg::common_you(),
        ));
    }
    contents = contents.child(Spacer::new().flex(1.0));
    // Music is no state of the voice: it stands beside what the member
    // does and never in its place.
    if room.shares_music(member.user) {
        contents = contents.child(
            mark(Icon::Music, tokens.accent, msg::room_sharing_music()).id(format!("{id}-music")),
        );
    }
    if let Some(activity) = activity_mark(tokens, member.activity) {
        contents = contents.child(activity.id(format!("{id}-activity")));
    }
    let mut row = row
        .expanded(card_open)
        .corner_radius(RADIUS_CONTROL)
        .child(dimmed(contents, held && !dim_block));
    if !held && model.can_hold(member.user) {
        row = row.child(grip(tokens, GripAt::Left(11.0)));
    }
    // The member whose card is open stays lit.
    if card_open && !held {
        row.background(hover).class("open")
    } else {
        row
    }
}

/// The user's own name `row`, which a double click renames, and Enter or F2
/// while the keyboard is on it. A single click only takes the keyboard from
/// what had it, as one on any control does. `name` is where the row is.
pub(super) fn renames(row: Button, model: &ShellModel, name: OwnName) -> Button {
    let (down, twice, pressed, key) = (model.clone(), model.clone(), model.clone(), model.clone());
    let (by_mouse, press) = (
        model.command(Command::StartRename),
        model.command(Command::StartRename),
    );
    // As the button goes down: the toolkit keeps a click back for as long as
    // it may become a double one, and a key typed meanwhile would light the
    // ring.
    row.on_mouse_down(move |event: MouseEvent| {
        if event.button == MouseButton::Left {
            down.let_go(&event);
        }
    })
    .on_dblclick(move |event: MouseEvent| {
        // Only the row can be held, and only its presses are followed.
        if name == OwnName::Row && twice.press_after_hold() {
            return;
        }
        // The button is still down: it holds nobody.
        twice.hold_not_begun();
        twice.note_rename(None);
        by_mouse(event);
    })
    .on_click(move |event: MouseEvent| {
        if event.from_keyboard {
            pressed.note_rename(Some(name));
            press(event);
        }
    })
    .on_key_down(move |event: KeyboardEvent| {
        if event.key == "F2" && event.focus_within {
            event.prevent_default();
            event.stop_propagation();
            key.key_pressed();
            key.note_rename(Some(name));
            key.dispatch(Command::StartRename);
        }
    })
}
