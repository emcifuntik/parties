//! What the card of a member is opened from, and where it then stands.
//!
//! Everywhere a member is drawn the right button opens their card, and on
//! what is a stop of the keyboard, the rows of the two panels, so does the
//! menu key: [`OpensCard`] gives an element both. It notes which
//! part of the window the element is in and where it lies; [`place`] puts
//! the card beside it, wholly inside the window.

use lurq::{
    app::events::{KeyboardEvent, MouseButton, MouseEvent, PointerKind},
    components::{Button, Column, Row},
    core::ElementRef,
};

use super::control::HasMenu;
use crate::{
    commands::Command,
    model::UserId,
    theme::metrics::{PANEL_GAP, SIDE_PANEL_WIDTH, TITLE_BAR_HEIGHT},
    view_model::{CardOrigin, CardSide, ShellModel},
};

/// Space between the card and what it stands beside.
const GAP: f32 = 9.0;
/// How far under the title bar a card stands that was opened from nothing
/// on the screen.
const TOP: f32 = 69.0;

/// What draws a member, and opens their card.
pub(crate) trait OpensCard: Sized {
    /// Opens the card of `user` on a press of the right button and on the
    /// menu key. The card stands beside this element, whatever opens it.
    fn opens_card(self, model: &ShellModel, user: UserId, side: CardSide) -> Self {
        self.opens_card_as(model, user, side, ElementRef::new())
    }

    /// The same for an element its component keeps a reference of: `place`
    /// becomes the one it has.
    fn opens_card_as(
        self,
        model: &ShellModel,
        user: UserId,
        side: CardSide,
        place: ElementRef,
    ) -> Self;

    /// The same for the row of a member, whose click opens their card and
    /// closes it again.
    fn toggles_card(self, model: &ShellModel, user: UserId, side: CardSide) -> Self;

    /// The same for a row on which the left button of a mouse is for
    /// something else: the tap of a finger opens the card and closes it, and
    /// so do Enter and Space.
    fn toggles_card_without_mouse(self, model: &ShellModel, user: UserId, side: CardSide) -> Self;
}

macro_rules! opens_card {
    ($($builder:ty),* $(,)?) => {$(
        impl OpensCard for $builder {
            fn opens_card_as(
                self,
                model: &ShellModel,
                user: UserId,
                side: CardSide,
                place: ElementRef,
            ) -> Self {
                let note = {
                    let (model, place) = (model.clone(), place.clone());
                    move || model.note_card_origin(CardOrigin { user, side, rect: place.bounds() })
                };
                let note_by_key = note.clone();
                // Noted before the press is answered, by the menu or by a
                // click of the element's own.
                self.ref_element(place)
                    .on_mouse_down(move |_: MouseEvent| note())
                    .on_key_down(move |event: KeyboardEvent| {
                        if event.focus_within {
                            note_by_key();
                        }
                    })
                    .has_menu(model, Command::ToggleProfileCard(user))
            }

            fn toggles_card(self, model: &ShellModel, user: UserId, side: CardSide) -> Self {
                let pressed = model.clone();
                let clicked = model.clone();
                let toggle = model.command(Command::ToggleProfileCard(user));
                self.on_click(move |event: MouseEvent| {
                    if clicked.click_was_hold(&event) {
                        event.stop_propagation();
                    } else {
                        toggle(event);
                    }
                })
                .on_mouse_down(move |event: MouseEvent| {
                    if event.button == MouseButton::Left {
                        pressed.note_card_toggle(user);
                    }
                })
                .opens_card(model, user, side)
            }

            fn toggles_card_without_mouse(
                self,
                model: &ShellModel,
                user: UserId,
                side: CardSide,
            ) -> Self {
                let pressed = model.clone();
                let toggle = model.command(Command::ToggleProfileCard(user));
                self.on_click(move |event: MouseEvent| {
                    if event.from_keyboard || event.pointer_kind != PointerKind::Mouse {
                        toggle(event);
                    }
                })
                .on_mouse_down(move |event: MouseEvent| {
                    if event.button == MouseButton::Left && event.pointer_kind != PointerKind::Mouse
                    {
                        pressed.note_card_toggle(user);
                    }
                })
                .opens_card(model, user, side)
            }
        }
    )*};
}

opens_card!(Button, Column, Row);

/// Where a card of `card` (its width and height) stands in `window`: beside
/// what it was opened from and level with it, and never outside the window.
/// A card that was opened from nothing stands beside the members panel, and
/// at the edge of the window when that is hidden.
pub(super) fn place(
    origin: Option<CardOrigin>,
    window: (f32, f32),
    members_open: bool,
    card: (f32, f32),
) -> (f32, f32) {
    let last_x = window.0 - PANEL_GAP - card.0;
    let x = match origin {
        Some(CardOrigin {
            side: CardSide::LeftPanel,
            ..
        }) => PANEL_GAP + SIDE_PANEL_WIDTH + GAP,
        Some(CardOrigin {
            side: CardSide::Tile,
            rect,
            ..
        }) => {
            let (right, left) = (rect.x + rect.width + GAP, rect.x - GAP - card.0);
            if right <= last_x || left < PANEL_GAP {
                right
            } else {
                left
            }
        }
        Some(CardOrigin {
            side: CardSide::MembersPanel,
            ..
        })
        | None => {
            let panel = if members_open { SIDE_PANEL_WIDTH } else { 0.0 };
            last_x - panel - GAP
        }
    };
    let y = origin.map_or(TITLE_BAR_HEIGHT + TOP, |origin| origin.rect.y);
    let last_y = window.1 - PANEL_GAP - card.1;
    (x.min(last_x).max(0.0), y.min(last_y).max(TITLE_BAR_HEIGHT))
}

#[cfg(test)]
mod tests {
    use lurq::core::ElementRect;

    use super::*;

    const WINDOW: (f32, f32) = (1020.0, 640.0);
    const CARD: (f32, f32) = (310.0, 540.0);

    fn from(side: CardSide, (x, y, width): (f32, f32, f32)) -> Option<CardOrigin> {
        Some(CardOrigin {
            user: UserId(2),
            side,
            rect: ElementRect {
                x,
                y,
                width,
                height: 40.0,
                ..ElementRect::default()
            },
        })
    }

    #[test]
    fn a_card_beside_a_tile_takes_the_side_that_has_room() {
        let at = |x: f32| place(from(CardSide::Tile, (x, 100.0, 200.0)), WINDOW, true, CARD).0;
        assert_eq!(at(280.0), 280.0 + 200.0 + GAP);
        assert_eq!(at(600.0), 600.0 - GAP - CARD.0);
        // As wide as the stage, with no room on either side: over it.
        let wide = place(
            from(CardSide::Tile, (280.0, 100.0, 460.0)),
            WINDOW,
            true,
            CARD,
        );
        assert_eq!(wide.0, WINDOW.0 - PANEL_GAP - CARD.0);
    }

    #[test]
    fn a_card_is_wholly_inside_the_window_wherever_it_is_opened_from() {
        let sides = [CardSide::LeftPanel, CardSide::MembersPanel, CardSide::Tile];
        for side in sides {
            for y in [0.0, 60.0, 300.0, 620.0] {
                let (x, top) = place(from(side, (20.0, y, 200.0)), WINDOW, true, CARD);
                assert!(x >= 0.0 && x + CARD.0 <= WINDOW.0, "{side:?}: {x}");
                assert!(top >= TITLE_BAR_HEIGHT, "{side:?} at {y}: {top}");
                assert!(top + CARD.1 <= WINDOW.1, "{side:?} at {y}: {top}");
            }
        }
    }
}
