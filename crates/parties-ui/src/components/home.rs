//! Home: "Your parties" with the state of each, the user's identity card and
//! the "Add a party" card.
//!
//! The page has no panel of its own: a title on the backdrop, then one glass
//! card with the parties and a column of two cards next to it. It is as wide
//! as the design draws it (1136 px) and centred; a narrower window takes the
//! width from the list of parties.
//!
//! # No parties
//!
//! Somebody who has just started has no party yet. The card of the list
//! then says what a party is and how to get into one, with the button that
//! does it ([`no_parties`]); "Add a party" beside it would say the same
//! again and is left out, and so is the line that counts who is online.
//!
//! # Many parties
//!
//! The card of the parties is as high as its rows, and at least as high as
//! the two cards beside it. It never grows past the window: once the rows
//! do not fit under the title any more, the card ends with the last row
//! that fits whole and the list scrolls inside it, while the title and the
//! cards beside it stay where they are ([`fit_list`]). So a list that has
//! not been scrolled never shows half a row, whatever the number of
//! parties and the height of the window. The page itself scrolls only in a
//! window too low for the two cards beside the list.

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Button, Column, Placement, Rect, Row, ScrollVertical, Spacer, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify, text_style::TextAlign},
    node::{CursorIcon, Element, color::Color, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar, party_picture},
    channel_list::{MENU_PADDING, MENU_ROW, menu_row},
    control::{Grouped, InGrid, Named, control, grid, grid_row, hangs},
    icon::{Icon, icon},
    icon_button, menu_below,
    surface::{FILL, glass, scrollbar, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{
        Avatar, IdentityCard, PartyCard, PartyIcon, PartyId, PartyLink, RoomPreview, SelfState,
        View,
    },
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        metrics::{PANEL_GAP, TITLE_BAR_HEIGHT},
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{figures, paragraph, text},
    },
    view_model::ShellModel,
};

/// Width of the page: the list, the gap and the side column.
const PAGE_WIDTH: f32 = 1136.0;
/// Width of the column with the identity card and "Add a party".
const SIDE_WIDTH: f32 = 380.0;
/// From the title bar to the title.
const TITLE_TOP: f32 = 80.0;
/// Padding inside the two side cards.
const CARD_PADDING: f32 = 20.0;
/// Heights of the two side cards. A glass surface cannot take its height
/// from its content (see `surface::glass`), and both cards hold fixed text
/// at a fixed width: each is as high as what it holds. Together they are as
/// high as the four rows of the design's parties beside them.
const IDENTITY_HEIGHT: f32 = 206.0;
const ADD_PARTY_HEIGHT: f32 = 162.0;
/// From the sentence of "Add a party" to its button.
const ADD_PARTY_GAP: f32 = 28.0;
/// Height of the card that stands where the parties would be, the width of
/// its sentence, and the side of the tile over it.
const NO_PARTIES_HEIGHT: f32 = 320.0;
const NO_PARTIES_TEXT_WIDTH: f32 = 380.0;
const NO_PARTIES_TILE: f32 = 56.0;
/// Width of its button.
const NO_PARTIES_BUTTON: f32 = 200.0;
/// Padding inside the list card, around the rows.
const LIST_PADDING: f32 = 8.0;
/// Space between two party rows.
const ROW_GAP: f32 = 4.0;
/// Padding inside a party row.
const ROW_PADDING: f32 = 14.0;
/// From the header of a connected party's row to its room lines.
const ROW_SPACING: f32 = 8.0;
/// From the title bar to the cards: the space above the title, the title
/// with the line under it, and the space under them.
const TITLE_TOP_TO_CARDS: f32 = TITLE_TOP + HEADING + HEADING_GAP;
/// Height of the title and the line under it, and the space under them.
const HEADING: f32 = 62.0;
const HEADING_GAP: f32 = 28.0;
/// Side of a party's tile.
const TILE: f32 = 44.0;
/// Width of the state column of a row (dot, state, detail).
const STATE_WIDTH: f32 = 176.0;
/// Size of the button at the end of a row; rows without one keep the room.
const ROW_BUTTON: (f32, f32) = (76.0, 28.0);
/// Height of a room line in the row of the connected party.
const ROOM_LINE: f32 = 28.0;
/// Side of a picture in a room line, and how far the next one is shifted.
const ROOM_AVATAR: f32 = 20.0;
const ROOM_AVATAR_STEP: f32 = 15.0;
/// Width of the room name and of the pictures in a room line.
const ROOM_NAME_WIDTH: f32 = 84.0;
const ROOM_PICTURES_WIDTH: f32 = 88.0;
/// Side of the user's picture on the identity card.
const PROFILE_AVATAR: f32 = 52.0;
/// Width of the menu of a party row.
const MENU_WIDTH: f32 = 230.0;

/// How the list of parties sits in its card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ListFit {
    /// Height of the card.
    pub card: f32,
    /// Height of the part of the card the rows show in. Rows beyond it
    /// are reached by scrolling.
    pub shown: f32,
}

/// Fits rows of the heights `rows` into a card that has `room` to grow
/// into (from its top edge to the margin at the bottom of the window),
/// beside cards that are `side` high together.
///
/// - Rows that fit: the card is as high as they are, and at least as high
///   as the cards beside it, as far as the window has room for that.
/// - Rows that do not fit: the card shows as many whole rows as fit, one
///   at least, and ends there. It is still at least as high as the cards
///   beside it where the window has room; what is left under the last row
///   is empty then, never half a row.
pub(crate) fn fit_list(rows: &[f32], room: f32, side: f32) -> ListFit {
    let padding = 2.0 * LIST_PADDING;
    let all: f32 = rows.iter().sum::<f32>() + ROW_GAP * rows.len().saturating_sub(1) as f32;
    // What a list with few rows is stretched to: the cards beside it, or
    // the window when it is lower than they are.
    let stretched = side.min(room);
    if all + padding <= room {
        return ListFit {
            card: (all + padding).max(stretched),
            shown: all,
        };
    }
    // The rows that fit whole, the first one always.
    let mut shown = rows.first().copied().unwrap_or(0.0);
    for row in rows.iter().skip(1) {
        if shown + ROW_GAP + row + padding > room {
            break;
        }
        shown += ROW_GAP + row;
    }
    ListFit {
        card: (shown + padding).max(stretched),
        shown,
    }
}

/// Height of a party row: its header, and under it the room lines of a
/// party the client is connected to.
fn row_height(party: &PartyCard) -> f32 {
    let header = 2.0 * ROW_PADDING + TILE;
    if party.link.is_connected() && !party.rooms.is_empty() {
        header + ROW_SPACING + ROOM_LINE * party.rooms.len() as f32
    } else {
        header
    }
}

pub(crate) struct Home {
    /// The button of the row whose menu is open: the anchor of the menu.
    menu: ElementRef,
}

impl Component for Home {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            menu: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let parties = model.home_parties();
        let empty = parties.is_empty();
        let online = parties
            .iter()
            .filter(|party| party.link.is_online())
            .count();

        // The card of the parties ends inside the window, whatever their
        // number: the rows that do not fit are scrolled to inside it.
        let heights: Vec<f32> = parties.iter().map(row_height).collect();
        let room =
            ctx.window().logical_height() - TITLE_BAR_HEIGHT - TITLE_TOP_TO_CARDS - PANEL_GAP;
        let fit = fit_list(
            &heights,
            room,
            IDENTITY_HEIGHT + PANEL_GAP + ADD_PARTY_HEIGHT,
        );
        let menu_of = model.home_menu();
        let mut rows = Column::new().width(FILL).spacing(ROW_GAP);
        for (line, party) in parties.iter().enumerate() {
            let anchor = (menu_of == Some(party.id)).then_some(&self.menu);
            rows = rows.child(party_row(&tokens, &model, party, anchor, line));
        }
        let rows = grid(rows, parties.len());
        // The padding of the card stays where it is while the rows move:
        // they are cut along a straight line inside the card, not by its
        // round corners.
        let list = Column::new()
            .width(FILL)
            .height(FILL)
            .padding(LIST_PADDING)
            .child(
                ScrollVertical::new(rows)
                    .scrollbar(scrollbar(&tokens))
                    .id("home-parties-list")
                    .width(FILL)
                    .height(fit.shown),
            );

        let card = if empty {
            glass(&tokens.panel, no_parties(&tokens, &model))
                .id("home-no-parties")
                .height(NO_PARTIES_HEIGHT.min(room))
        } else {
            glass(&tokens.panel, list)
                .id("home-parties")
                .height(fit.card)
        };
        let side = Column::new()
            .width(SIDE_WIDTH)
            .spacing(PANEL_GAP)
            .child(identity_card(
                &tokens,
                &model,
                &model.me(),
                &model.identity(),
            ));
        let side = if empty {
            side
        } else {
            side.child(add_party_card(&tokens, &model))
        };
        let cards = Row::new()
            .width(FILL)
            .spacing(PANEL_GAP)
            .align_items(Alignment::Start)
            .child(card.flex(1.0))
            .child(side);

        let heading = Column::new()
            .height(HEADING)
            .padding_left(4.0)
            .spacing(6.0)
            .child(text(TextRole::Display, tokens.text, msg::home_title()).id("home-title"));
        let heading = if empty {
            heading
        } else {
            heading.child(
                text(
                    TextRole::Lead,
                    tokens.text_secondary,
                    &msg::home_online(online, parties.len()),
                )
                .id("home-online"),
            )
        };

        let page = Column::new()
            .id("home")
            .flex(1.0)
            .max_width(PAGE_WIDTH)
            .padding_top(TITLE_TOP)
            .child(heading)
            .child(Spacer::new().height(HEADING_GAP))
            .child(cards);
        // The menu of a row hangs under its button.
        let page = match menu_of {
            Some(party) => page.child(
                hangs(
                    ctx,
                    &model,
                    self.menu.clone(),
                    model.home_menu_signal(),
                    menu_below(&tokens, party_menu(&tokens, &model, party)),
                )
                .placement(Placement::BottomEnd)
                .offset(0.0, 4.0),
            ),
            None => page,
        };

        ScrollVertical::new(
            Row::new()
                .width(FILL)
                .padding_custom(
                    Padding::new()
                        .right(PANEL_GAP)
                        .bottom(PANEL_GAP)
                        .left(PANEL_GAP),
                )
                .justify(Justify::Center)
                .child(page),
        )
        .scrollbar(scrollbar(&tokens))
        .width(FILL)
        .height(FILL)
    }
}

const fn party_icon(icon: PartyIcon) -> Icon {
    match icon {
        PartyIcon::Moon => Icon::PartyMoon,
        PartyIcon::Film => Icon::PartyFilm,
        PartyIcon::Shield => Icon::PartyShield,
        PartyIcon::Server => Icon::PartyServer,
    }
}

/// A pill button at the end of a party row.
fn row_button(
    tokens: &Tokens,
    surface: Surface,
    label: &str,
    glyph: Icon,
    color: Color,
    label_color: Color,
) -> Button {
    surfaced!(
        control(tokens)
            .min_width(ROW_BUTTON.0)
            .height(ROW_BUTTON.1)
            .padding_horizontal(7.0)
            .spacing(6.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        Surface {
            radius: ROW_BUTTON.1 / 2.0,
            ..surface
        }
    )
    .child(text(TextRole::Label, label_color, label))
    .child(icon(glyph, 13.0, color))
}

/// One party: tile, name and address, state, and what can be done about it.
/// The party the client is connected to is a lit block that also lists its
/// voice rooms.
fn party_row(
    tokens: &Tokens,
    model: &ShellModel,
    party: &PartyCard,
    menu: Option<&ElementRef>,
    line: usize,
) -> Element {
    let connected = party.link.is_connected();
    // A party that does not answer, and one at whose address somebody else
    // does: neither is there.
    let offline = matches!(
        party.link,
        PartyLink::Offline { .. } | PartyLink::OtherServer
    );
    let open = Command::ShowView(View::Party(party.id));

    let tile_surface = if connected {
        tokens.tile_party
    } else {
        tokens.card
    };
    let tile_icon = if connected {
        tokens.accent
    } else {
        tokens.text_secondary
    };
    let tile = surfaced!(
        Row::new()
            .size(TILE, TILE)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        tile_surface
    );
    // The picture the party chose fills the tile; without one, its icon.
    let tile = match &party.picture {
        Some(picture) => tile.child(
            party_picture(picture, TILE, tile_surface.radius)
                .id(format!("party-picture-{}", party.id.0)),
        ),
        None => tile.child(icon(party_icon(party.icon), 20.0, tile_icon)),
    };

    let name_color = if offline {
        tokens.text_secondary
    } else {
        tokens.text
    };
    let mut name_line = Row::new()
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Title, name_color, &party.name));
    if party.locked {
        name_line = name_line.child(
            Row::new()
                .spacing(5.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Lock, 12.0, tokens.text_muted))
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    msg::home_private(),
                )),
        );
    }

    let button: Element = match party.link {
        PartyLink::Connected { .. } => row_button(
            tokens,
            tokens.control_lit,
            msg::home_open(),
            Icon::ArrowRight,
            tokens.accent_text,
            tokens.text,
        )
        .id(format!("party-open-{}", party.id.0))
        .on_click(model.command(open.clone()))
        .cell(line, 0)
        .into(),
        PartyLink::Offline { .. } => {
            let hover = tokens.control_hover.fill;
            row_button(
                tokens,
                tokens.control,
                msg::home_retry(),
                Icon::Retry,
                tokens.text_muted,
                tokens.text,
            )
            .id(format!("party-retry-{}", party.id.0))
            .hover_tint(hover)
            .on_click(model.command(Command::RetryParty(party.id)))
            .cell(line, 0)
            .into()
        }
        // A connect shows both keys, the pinned one and the one presented
        // now, and refuses the connection: the way to look at what is
        // there.
        PartyLink::OtherServer => {
            let hover = tokens.control_hover.fill;
            row_button(
                tokens,
                tokens.control,
                msg::home_check(),
                Icon::ShieldWarning,
                tokens.danger_icon,
                tokens.text,
            )
            .id(format!("party-check-{}", party.id.0))
            .hover_tint(hover)
            .on_click(model.command(Command::RetryParty(party.id)))
            .cell(line, 0)
            .into()
        }
        PartyLink::Reachable { .. } | PartyLink::Reconnecting { .. } => {
            Spacer::new().width(ROW_BUTTON.0).into()
        }
    };

    let header = grid_row(Row::new())
        .width(FILL)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(tile)
        .child(
            Column::new()
                .flex(1.0)
                .spacing(1.0)
                .child(name_line)
                .child(text(TextRole::Detail, tokens.text_muted, &party.address)),
        )
        .child(link_state(tokens, party))
        .child(button)
        .child(more_button(tokens, model, party.id, menu, line));

    let mut row = Column::new()
        .id(format!("party-{}", party.id.0))
        .width(FILL)
        // As high as the card counts it, whatever the text in it measures.
        .height(row_height(party))
        .padding(ROW_PADDING)
        .spacing(ROW_SPACING)
        .child(header);
    if connected && !party.rooms.is_empty() {
        let mut rooms = Column::new()
            .width(FILL)
            // Under the name: past the tile and its gap, one pixel in.
            .padding_left(TILE + 13.0);
        for room in &party.rooms {
            rooms = rooms.child(room_line(tokens, room));
        }
        row = row.child(rooms);
    }

    // The whole row opens the party. Where a button in it does the same,
    // that is the keyboard's; where there is none, the row is.
    if connected {
        surfaced!(row, tokens.block_lit)
            .class("connected")
            .cursor(CursorIcon::Pointer)
            .pressable()
            .on_click(model.command(open))
            .into()
    } else if party.link.is_online() {
        let hover = tokens.row_hover.fill;
        grid_row(Row::new())
            .width(FILL)
            .child(
                control(tokens)
                    .width(FILL)
                    .rounded(tokens.block_lit.radius)
                    .hover_fill(hover)
                    .on_click(model.command(open))
                    .stops_inside(true)
                    .cell(line, 0)
                    .child(row),
            )
            .into()
    } else {
        row.into()
    }
}

/// The button that opens the menu of a row. A press on it is not a press
/// on the row, which opens the party.
fn more_button(
    tokens: &Tokens,
    model: &ShellModel,
    party: PartyId,
    menu: Option<&ElementRef>,
    line: usize,
) -> Element {
    let model = model.clone();
    let mut button = icon_button(
        tokens,
        Icon::More,
        16.0,
        tokens.text_muted,
        (28.0, 28.0),
        RADIUS_CONTROL,
        tokens.row_hover.fill,
    )
    .id(format!("party-menu-{}", party.0))
    .on_click(move |event: MouseEvent| {
        event.stop_propagation();
        model.pressed(&event);
        model.let_go(&event);
        model.dispatch(Command::ToggleHomeMenu(party));
    })
    .cell(line, 1);
    if let Some(menu) = menu {
        button = button.ref_element(menu.clone());
    }
    button.named(msg::control_more())
}

/// The menu of a party row: the party goes from this device's list, and
/// the membership stays. Every row has it, connected or not.
fn party_menu(tokens: &Tokens, model: &ShellModel, party: PartyId) -> Stack {
    let rows = Column::new()
        .width(FILL)
        .padding(MENU_PADDING)
        .menu_arrows()
        .child(menu_row(
            tokens,
            model,
            ("party-menu-forget", Icon::Trash, msg::home_forget()),
            Command::AskForgetParty(party),
            true,
        ));
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass(&tokens.menu, rows)
        .id("home-party-menu")
        .width(MENU_WIDTH)
        .height(MENU_PADDING * 2.0 + MENU_ROW)
}

/// The state column of a party row: a dot, the state and one detail.
fn link_state(tokens: &Tokens, party: &PartyCard) -> Row {
    let (dot, state, state_color, detail) = match &party.link {
        PartyLink::Connected {
            online,
            capacity,
            latency_ms,
        } => (
            tokens.online,
            msg::home_members_online(online, capacity),
            tokens.text,
            msg::common_milliseconds(latency_ms),
        ),
        // What the party answered to the server query: it may keep its
        // numbers to its members, and it may have no limit.
        PartyLink::Reachable {
            online,
            capacity,
            latency_ms,
        } => (
            tokens.online,
            match (online, capacity) {
                (Some(online), 0) => msg::home_online_count(online),
                (Some(online), capacity) => msg::home_members_online(online, capacity),
                (None, _) => msg::home_party_online().to_owned(),
            },
            tokens.text,
            msg::common_milliseconds(latency_ms),
        ),
        PartyLink::Offline { last_seen } => (
            tokens.text_faint,
            msg::home_party_offline().to_owned(),
            tokens.text_secondary,
            msg::home_last_seen(last_seen),
        ),
        // Somebody answers there, and not the party: no count, no time,
        // nothing of what was answered.
        PartyLink::OtherServer => (
            tokens.do_not_disturb,
            msg::home_different_server().to_owned(),
            tokens.danger_label,
            msg::home_another_key().to_owned(),
        ),
        PartyLink::Reconnecting { attempt } => (
            tokens.idle,
            msg::home_reconnecting().to_owned(),
            tokens.text,
            msg::home_attempt(attempt),
        ),
    };
    Row::new()
        .width(STATE_WIDTH)
        .spacing(8.0)
        .child(
            // The dot sits on the first line, not between the two.
            Row::new()
                .height(17.0)
                .align_items(Alignment::Center)
                .child(Rect::new(8.0, 8.0).rounded(4.0).background(dot)),
        )
        .child(
            Column::new()
                .spacing(1.0)
                .child(
                    text(TextRole::Label, state_color, &state)
                        .id(format!("party-state-{}", party.id.0)),
                )
                .child(
                    figures(text(TextRole::Caption, tokens.text_muted, &detail))
                        .id(format!("party-detail-{}", party.id.0)),
                ),
        )
}

/// A voice room of the connected party: name, the people's pictures, count.
fn room_line(tokens: &Tokens, room: &RoomPreview) -> Row {
    let people = msg::home_people(room.people);
    Row::new()
        .width(FILL)
        .height(ROOM_LINE)
        .align_items(Alignment::Center)
        .child(icon(Icon::Speaker, 16.0, tokens.accent))
        .child(Spacer::new().width(5.0))
        .child(Row::new().width(ROOM_NAME_WIDTH).child(text(
            TextRole::Detail,
            tokens.text_secondary,
            &room.name,
        )))
        .child(Row::new().width(ROOM_PICTURES_WIDTH).child(pictures(
            tokens,
            &room.avatars,
            room.people,
        )))
        .child(text(TextRole::Caption, tokens.text_muted, &people))
}

/// The people of a room as overlapping pictures, with "+N" for the ones the
/// row has no picture of.
fn pictures(tokens: &Tokens, avatars: &[Avatar], people: u32) -> Stack {
    let more = people.saturating_sub(avatars.len() as u32);
    let slots = avatars.len() + usize::from(more > 0);
    let width = if slots == 0 {
        0.0
    } else {
        ROOM_AVATAR + ROOM_AVATAR_STEP * (slots - 1) as f32
    };
    let mut stack = Stack::new().size(width, ROOM_AVATAR).overflow_visible();
    for (index, person) in avatars.iter().enumerate() {
        let x = ROOM_AVATAR_STEP * index as f32;
        stack = stack.child(
            Stack::new()
                .absolute(x, 0.0, ROOM_AVATAR, ROOM_AVATAR)
                .child(avatar(tokens, person, AvatarLook::plain(ROOM_AVATAR))),
        );
    }
    if more > 0 {
        let x = ROOM_AVATAR_STEP * avatars.len() as f32;
        stack = stack.child(
            Row::new()
                .absolute(x, 0.0, ROOM_AVATAR, ROOM_AVATAR)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(ROOM_AVATAR / 2.0)
                .background(tokens.presence_ring)
                .border_inside(1.0, tokens.monogram_border)
                .child(text(
                    TextRole::MicroStrong,
                    tokens.text_secondary,
                    &format!("+{more}"),
                )),
        );
    }
    stack
}

/// The user: picture, name and presence, and the key they sign in with.
fn identity_card(
    tokens: &Tokens,
    model: &ShellModel,
    me: &SelfState,
    identity: &IdentityCard,
) -> Stack {
    let content = Column::new()
        .width(FILL)
        .padding(CARD_PADDING)
        .child(
            // The row is as wide as the card, so that a long name ends in
            // it: a row as wide as what it holds never makes a text give
            // way.
            Row::new()
                .width(FILL)
                .spacing(12.0)
                .align_items(Alignment::Center)
                .child(avatar(
                    tokens,
                    &me.avatar,
                    AvatarLook::plain(PROFILE_AVATAR).presence(me.presence),
                ))
                .child(
                    Column::new()
                        .flex(1.0)
                        .spacing(3.0)
                        .child(text(TextRole::HeadingPage, tokens.text, &me.name))
                        .child(text(
                            TextRole::Detail,
                            tokens.text_secondary,
                            me.presence.label(),
                        )),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(Rect::new(FILL, 1.0).background(tokens.hairline))
        .child(Spacer::new().height(20.0))
        .child(text(
            TextRole::Caption,
            tokens.text_muted,
            msg::home_key_fingerprint(),
        ))
        .child(Spacer::new().height(8.0))
        .child(
            Row::new()
                .width(FILL)
                .height(20.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::CodeBody, tokens.text, &identity.fingerprint)
                        .id("home-fingerprint"),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    icon_button(
                        tokens,
                        Icon::Copy,
                        14.0,
                        tokens.text_secondary,
                        (28.0, 28.0),
                        RADIUS_CHIP,
                        tokens.row_hover.fill,
                    )
                    .id("home-copy-fingerprint")
                    .on_click(model.command(Command::CopyFingerprint))
                    .named(msg::control_copy_fingerprint()),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(
            Row::new()
                .spacing(9.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Key, 14.0, tokens.text_muted))
                .child(
                    text(
                        TextRole::Detail,
                        tokens.text_secondary,
                        identity.key.label(),
                    )
                    .id("home-key"),
                ),
        );
    glass(&tokens.panel, content)
        .id("home-identity")
        .width(FILL)
        .height(IDENTITY_HEIGHT)
}

/// A button of the "Add a party" card.
fn card_button(tokens: &Tokens, surface: Surface, label: &str, label_color: Color) -> Button {
    surfaced!(
        control(tokens)
            .flex(1.0)
            .height(36.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        Surface {
            radius: RADIUS_CONTROL,
            ..surface
        }
    )
    .child(text(TextRole::LabelStrong, label_color, label))
}

/// The button that opens the join dialog: on "Add a party", or on the card
/// of somebody without parties. Only one of them is on show.
fn join_button(tokens: &Tokens, model: &ShellModel) -> Button {
    card_button(
        tokens,
        tokens.send,
        msg::home_join_with_code(),
        tokens.on_accent,
    )
    .id("home-join")
    .ringed(tokens.on_accent)
    .on_click(model.command(Command::JoinWithCode))
}

/// What the list says while the user is in no party.
fn no_parties(tokens: &Tokens, model: &ShellModel) -> Column {
    let tile = surfaced!(
        Row::new()
            .size(NO_PARTIES_TILE, NO_PARTIES_TILE)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.tile
        }
    )
    .child(icon(Icon::Ticket, 26.0, tokens.accent));
    Column::new()
        .width(FILL)
        .height(FILL)
        .padding(CARD_PADDING)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .child(tile)
        .child(Spacer::new().height(18.0))
        .child(text(
            TextRole::HeadingPage,
            tokens.text,
            msg::home_no_parties(),
        ))
        .child(Spacer::new().height(8.0))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                msg::home_no_parties_hint(),
            )
            .width(NO_PARTIES_TEXT_WIDTH)
            .text_align(TextAlign::Center),
        )
        .child(Spacer::new().height(24.0))
        .child(
            Row::new()
                .width(NO_PARTIES_BUTTON)
                .child(join_button(tokens, model)),
        )
}

/// "Add a party": one way in, a button that opens the join dialog with
/// its field empty and the caret in it. A join code names the party's
/// address and key, so there is nothing else to ask; the dialog has the
/// only field a code is pasted into.
fn add_party_card(tokens: &Tokens, model: &ShellModel) -> Stack {
    let content = Column::new()
        .width(FILL)
        .padding(CARD_PADDING)
        .child(text(
            TextRole::HeadingPage,
            tokens.text,
            msg::home_add_party(),
        ))
        .child(Spacer::new().height(4.0))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_muted,
                msg::home_add_party_hint(),
            )
            .width(FILL),
        )
        .child(Spacer::new().height(ADD_PARTY_GAP))
        .child(Row::new().width(FILL).child(join_button(tokens, model)));
    glass(&tokens.panel, content)
        .id("home-add")
        .width(FILL)
        .height(ADD_PARTY_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of the design: the lit row of the connected party with its
    /// two rooms, then `more` plain ones.
    fn rows(more: usize) -> Vec<f32> {
        let mut rows = vec![136.0];
        rows.extend(std::iter::repeat_n(72.0, more));
        rows
    }

    /// Cards beside the list that are higher than the design's four rows.
    const SIDE: f32 = 450.0;

    #[test]
    fn rows_that_fit_make_a_card_as_high_as_they_are() {
        // The four parties of the design, in its window: the rows are 380
        // high with the padding, and the card is as high as the cards
        // beside it.
        assert_eq!(
            fit_list(&rows(3), 666.0, SIDE),
            ListFit {
                card: 450.0,
                shown: 364.0
            }
        );
        // Seven: higher than the cards beside it, and all of them show.
        assert_eq!(
            fit_list(&rows(6), 666.0, SIDE),
            ListFit {
                card: 608.0,
                shown: 592.0
            }
        );
        // No party at all: the card is still there.
        assert_eq!(
            fit_list(&[], 666.0, SIDE),
            ListFit {
                card: 450.0,
                shown: 0.0
            }
        );
        // Exactly as high as the window has room for: no row is left out.
        let exact = fit_list(&rows(6), 608.0, SIDE);
        assert_eq!((exact.card, exact.shown), (608.0, 592.0));
    }

    #[test]
    fn rows_that_do_not_fit_end_with_the_last_whole_one() {
        // Twelve and forty in the window of the design: seven rows show,
        // and the card ends under the seventh.
        for more in [11, 39, 199] {
            assert_eq!(
                fit_list(&rows(more), 666.0, SIDE),
                ListFit {
                    card: 608.0,
                    shown: 592.0
                }
            );
        }
        // One pixel less room than seven rows take: six, and the card
        // ends under the sixth.
        assert_eq!(
            fit_list(&rows(11), 607.0, SIDE),
            ListFit {
                card: 532.0,
                shown: 516.0
            }
        );
        // The smallest window: four whole rows, and the card is as high as
        // the window has room for, which is less than the cards beside it.
        assert_eq!(
            fit_list(&rows(11), 406.0, SIDE),
            ListFit {
                card: 406.0,
                shown: 364.0
            }
        );
        // A first row that alone is higher than the room still shows.
        let tall = fit_list(&[500.0, 72.0], 300.0, SIDE);
        assert_eq!(tall.shown, 500.0);
    }

    #[test]
    fn the_card_never_shows_half_a_row_and_never_grows_past_its_room() {
        // Whatever the height of the window and the number of parties.
        for room in (300..1500).step_by(7) {
            let room = room as f32;
            for more in [0, 1, 3, 6, 11, 39] {
                let rows = rows(more);
                let fit = fit_list(&rows, room, SIDE);
                // What shows is the first k rows, whole, with the gaps
                // between them.
                let mut whole = 0.0;
                let mut is_whole = false;
                for (index, row) in rows.iter().enumerate() {
                    whole += row + if index > 0 { ROW_GAP } else { 0.0 };
                    if (whole - fit.shown).abs() < 0.01 {
                        is_whole = true;
                    }
                }
                assert!(is_whole, "{more} more rows in {room}: {fit:?}");
                // The rows show inside the card, with its padding around
                // them.
                assert!(fit.shown + 2.0 * LIST_PADDING <= fit.card + 0.01);
                // The card is within its room, unless one row alone is not.
                assert!(
                    fit.card <= room + 0.01 || fit.shown == rows[0],
                    "{more} more rows in {room}: {fit:?}"
                );
            }
        }
    }

    #[test]
    fn a_row_is_as_high_as_its_header_and_its_room_lines() {
        let state = crate::fixtures::glass_home(&crate::fixtures::Pictures::none());
        let heights: Vec<f32> = state.home.parties.iter().map(row_height).collect();
        // The connected party lists two rooms; the others are one line.
        assert_eq!(heights, [136.0, 72.0, 72.0, 72.0]);
    }
}
