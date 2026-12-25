//! The members panel: a search field and the members in groups (Owner,
//! Moderators, Online, Offline).

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Row, ScrollVertical},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    card_place::OpensCard,
    control::{Grouped, Said, still, stop},
    icon::{Icon, icon},
    member_hold::{GRIP, GripAt, dimmed, grip, holds},
    surface::{FILL, scrollbar, surfaced},
    tokens,
};
use crate::{
    model::{Member, MemberGroup, Presence, name_matches},
    msg,
    theme::{
        Animated, Exit, TextRole, Tokens,
        metrics::PANEL_PADDING,
        motion::ListRow,
        tokens::RADIUS_CONTROL,
        typography::{if_any, paragraph, text, text_input},
    },
    view_model::{CardSide, ShellModel},
};

/// Height of a member row.
const ROW: f32 = 44.0;
/// Side of a member's picture.
const AVATAR: f32 = 28.0;
/// From the edges of a row to what it holds.
const INSET: f32 = 8.0;
/// Between the parts of a row.
const GAP: f32 = 10.0;

pub(crate) struct MemberList;

impl Component for MemberList {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let members = model.members();
        let query = model.member_search().trim().to_lowercase();

        let card_of = model.profile_card_user();

        // The 2 px that part the rows are in the place of each row, so
        // that a member who is gone (or whom a search no longer finds)
        // gives the whole of it back as the row fades.
        let mut list = Column::new().width(FILL).keeps_leaving().arrows();
        for group in &members.groups {
            let shown: Vec<&Member> = group
                .members
                .iter()
                .filter(|member| name_matches(&member.name, &query))
                .collect();
            if shown.is_empty() {
                continue;
            }
            list = list.child(group_header(&tokens, group, query.is_empty()));
            for member in shown {
                list = list.child(
                    Column::new()
                        .key(format!("member-place-{}", member.user.0))
                        .width(FILL)
                        .padding_bottom(ListRow::Member.slot_height() - ROW)
                        .clip()
                        .leaving(tokens.motion, Exit::Row(ListRow::Member))
                        .child(member_row(
                            &tokens,
                            &model,
                            member,
                            card_of == Some(member.user),
                        )),
                );
            }
        }
        // "Show more" counts members the list does not hold, so it cannot
        // say how many of them match a search.
        if members.hidden > 0 && query.is_empty() {
            list = list.child(show_more(&tokens, members.hidden));
        }

        Column::new()
            .id("members")
            .width(FILL)
            .height(FILL)
            .padding(PANEL_PADDING)
            .spacing(2.0)
            .child(search_field(&tokens, &model))
            .child(
                ScrollVertical::new(list)
                    .scrollbar(scrollbar(&tokens))
                    .width(FILL)
                    .flex(1.0),
            )
    }
}

fn search_field(tokens: &Tokens, model: &ShellModel) -> Row {
    surfaced!(
        Row::new()
            .id("member-search")
            .width(FILL)
            .height(36.0)
            .padding_horizontal(10.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        tokens.field
    )
    .child(icon(Icon::Search, 15.0, tokens.text_muted))
    .child(
        text_input(
            TextRole::Detail,
            tokens.text,
            tokens.text_muted,
            model.member_search_signal(),
        )
        .id("member-search-input")
        .called(msg::members_search())
        .placeholder(msg::members_search())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
    )
}

fn group_header(tokens: &Tokens, group: &MemberGroup, show_count: bool) -> Row {
    let mut header = Row::new()
        .width(FILL)
        .padding_custom(Padding::new().top(12.0).right(8.0).bottom(6.0).left(8.0))
        .align_items(Alignment::Center)
        .justify(Justify::SpaceBetween)
        .child(text(TextRole::Control, tokens.text_muted, &group.title));
    if let Some(count) = group.count.filter(|_| show_count) {
        header = header.child(text(
            TextRole::Control,
            tokens.text_muted,
            &count.to_string(),
        ));
    }
    header
}

fn member_row(tokens: &Tokens, model: &ShellModel, member: &Member, open: bool) -> Button {
    let offline = member.presence == Presence::Offline;
    let (name_color, status_color) = if member.speaking {
        (tokens.text, tokens.accent)
    } else if offline {
        (tokens.text_muted, tokens.text_offline)
    } else {
        (tokens.text, tokens.text_muted)
    };
    // The speaking ring takes the place of the presence dot.
    let look = AvatarLook::plain(AVATAR)
        .speaking(member.speaking)
        .dimmed(offline);
    let look = if member.speaking {
        look
    } else {
        look.presence(member.presence)
    };
    let hover = tokens.row_hover.fill;
    let held = model.looks_held(member.user);
    // The left button of a mouse holds a member and does nothing else here:
    // the row is a stop of the keyboard with the arrow for a pointer, and no
    // control.
    let row = holds(
        stop(tokens),
        model,
        (member.user, &member.name, &member.avatar),
    );
    let row = if held {
        row.class("held").background(tokens.control.fill)
    } else {
        row.hover_fill(hover)
    };
    let words = Column::new()
        .flex(1.0)
        .child(text(TextRole::Label, name_color, &member.name))
        // "Last seen" takes a second line in a language that says it with
        // more letters.
        .with_children(
            if_any(paragraph, TextRole::Caption, status_color, &member.status)
                .map(|status| status.max_lines(2)),
        );
    // The grip has a place of its own, which stays while the row is held, so
    // that the name does not jump.
    let can_hold = model.can_hold(member.user);
    let grip_place = if held || can_hold { GAP + GRIP } else { 0.0 };
    let contents = Row::new()
        .flex(1.0)
        .padding_custom(Padding::new().left(INSET).right(grip_place + INSET))
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(avatar(tokens, &member.avatar, look))
        .child(words);
    let mut row = row
        .expanded(open)
        .id(format!("member-{}", member.user.0))
        .class("member")
        .width(FILL)
        .min_height(ROW)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        .toggles_card_without_mouse(model, member.user, CardSide::MembersPanel)
        .child(dimmed(contents, held));
    if can_hold && !held {
        row = row.child(grip(tokens, GripAt::Right(INSET)));
    }
    if member.speaking {
        row = row.class("speaking");
    }
    // The member whose card is open stays lit.
    if open && !held {
        row = row.background(hover).class("open");
    }
    row
}

fn show_more(tokens: &Tokens, hidden: u32) -> Button {
    let hover = tokens.row_hover.fill;
    still()
        .cursor(CursorIcon::Pointer)
        .pressable()
        .id("members-show-more")
        .width(FILL)
        .height(32.0)
        .padding_horizontal(8.0)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        .hover_fill(hover)
        .child(text(
            TextRole::Control,
            tokens.text_secondary,
            &msg::members_show_more(hidden),
        ))
        .child(icon(Icon::CaretDown, 11.0, tokens.text_muted))
}
