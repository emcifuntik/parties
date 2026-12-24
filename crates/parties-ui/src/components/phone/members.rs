//! The members of the party in front: found by a part of their name, in their
//! groups, each a row that leads to what can be done about them.
//!
//! A party has thousands of them. Only the rows near the view are built, and
//! those in it stay where they are while others come and go.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Mutex, PoisonError},
};

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent, window::WindowHandle},
    components::{Button, Column, Row},
    core::ElementRef,
    layout::{Alignment, layout_kind::KeyboardDismissal},
    node::Element,
};

use super::{
    field::input,
    frame::{Frame, GAP, ICON, MARGIN, TARGET},
    held_rows::HeldRows,
    long_list::{LongList, Placed, placed},
    navigation::Navigation,
    panel::{FIRST_PANEL, GROUP_TITLE, middle, nothing, panel, panels},
    rows::{rests, row},
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::Named,
        icon::{Icon, icon},
        icon_button,
        surface::{FILL, surfaced},
        tokens,
    },
    model::{FoundGroup, Member, MemberList, Presence, UserId},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

/// Around what is in the panel, and at the sides of a row.
const PADDING: f32 = GAP;
const SIDE: f32 = 10.0;
const SEARCH: f32 = 48.0;
/// Height of a member.
const MEMBER: f32 = 56.0;
/// Side of the picture of a member.
const PICTURE: f32 = 40.0;
/// How much of somebody who is not there still shows.
const OFFLINE: f32 = 0.6;
/// Where the list begins in the panel, which scrolls with its search.
const LIST: f32 = PADDING + SEARCH + GAP;

pub(super) struct Members {
    list: LongList,
    held: HeldRows<(u64, UserId)>,
    /// What was searched for when the list was drawn last.
    typed: Mutex<String>,
    search: ElementRef,
}

/// What stands on a line of the list.
enum Line<'a> {
    /// The title of the group with this number.
    Title(usize, &'a str, Option<u32>),
    /// A member of the group with this hash.
    Member(u64, &'a Member),
    /// How many there are that the list does not hold.
    More(u32),
}

impl Component for Members {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        // One who opens the page looks for nobody yet, whoever was searched
        // for on another.
        let typed = ctx.props::<Navigation>().model().member_search_signal();
        if typed.with_untracked(|typed: &String| !typed.is_empty()) {
            typed.set(String::new());
        }
        let list = LongList::new(ctx);
        list.scroll()
            .set_keyboard_dismissal(KeyboardDismissal::OnDrag);
        Self {
            list,
            held: HeldRows::default(),
            typed: Mutex::default(),
            search: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        self.list.begin();
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let window = ctx.window();
        let model = ctx.props::<Navigation>().model().clone();
        let typed = model.member_search();
        let search = self.search(&tokens, &model, &typed);
        let list = model
            .with_members(|members| self.found(&tokens, &frame, &model, &window, members, &typed));
        let content = Column::new()
            .width(FILL)
            .padding(PADDING)
            .spacing(GAP)
            .child(search)
            .child(list);
        let content = self.list.scrolls(&tokens, content).height(FILL);
        let panel = panel(&tokens, content).id("phone-member-list").flex(1.0);
        middle(&frame, panels().flex(1.0).child(panel)).height(FILL)
    }

    fn after_layout(&self) {
        self.list.after_layout();
    }
}

impl Members {
    fn found(
        &self,
        tokens: &Tokens,
        frame: &Frame,
        model: &ShellModel,
        window: &WindowHandle,
        members: &MemberList,
        typed: &str,
    ) -> Column {
        let groups = members.found_by(typed);
        let rows = lines(&groups, members.hidden_from(typed));
        self.hold(&rows, typed);
        if rows.is_empty() && !typed.trim().is_empty() {
            return nothing(tokens, msg::prompt_no_such_name()).id("phone-nobody-found");
        }
        let around = (FIRST_PANEL + LIST, frame.height);
        let is_stop = |line: &Line<'_>| matches!(line, Line::Member(..));
        self.list
            .list(&rows, around, is_stop, |line, stop| match line {
                Line::Title(number, title, count) => {
                    let title = group(tokens, title, *count);
                    (format!("group-{number}"), title.into())
                }
                Line::Member(_, member) => {
                    let row = member_row(tokens, model, window, member).focus_row(stop);
                    (format!("member-{}", member.user.0), row.into())
                }
                Line::More(more) => ("more".to_owned(), others(tokens, *more).into()),
            })
    }

    /// Keeps the members in view where they are, once the search is out of it.
    fn hold(&self, rows: &[Placed<Line<'_>>], typed: &str) {
        let mut last = self.typed.lock().unwrap_or_else(PoisonError::into_inner);
        if *last != typed {
            typed.clone_into(&mut last);
            self.held.forget();
        }
        let now = rows.iter().filter_map(|row| match row.item {
            Line::Member(group, member) => Some(((group, member.user), row.top)),
            _ => None,
        });
        let above = FIRST_PANEL + LIST;
        let view = self.list.scroll().scroll_y() - above;
        let goes_to = self.held.follow(now.collect(), view);
        if let Some(view) = goes_to.filter(|_| view > 0.0) {
            self.list.go_to(view + above);
        }
    }

    /// The field that narrows the list to the names that hold what is in it.
    fn search(&self, tokens: &Tokens, model: &ShellModel, typed: &str) -> Row {
        let border = if self.search.focus_signal().get() {
            tokens.accent
        } else {
            tokens.field.border
        };
        let label = msg::members_search();
        let words = model.member_search_signal();
        let field = input(tokens, words.clone(), (label, label))
            .id("phone-member-search")
            .ref_element(self.search.clone());
        let row = surfaced!(
            Row::new()
                .width(FILL)
                .height(SEARCH)
                .padding_left(14.0)
                .padding_right(if typed.is_empty() { 14.0 } else { 2.0 })
                .spacing(SIDE)
                .align_items(Alignment::Center),
            Surface {
                border,
                radius: RADIUS_BLOCK,
                ..tokens.field
            }
        )
        .child(icon(Icon::Search, 18.0, tokens.text_muted))
        .child(field.key("words"));
        if typed.is_empty() {
            return row;
        }
        let clear = icon_button(
            tokens,
            Icon::Close,
            ICON,
            tokens.text_secondary,
            (TARGET, TARGET),
            RADIUS_CONTROL,
            tokens.row_hover.fill,
        );
        // The keyboard stays for the next name.
        let clear = clear
            .id("phone-member-search-clear")
            .on_click(move |event: MouseEvent| {
                event.stop_propagation();
                words.set(String::new());
            });
        row.child(clear.named(msg::phone_clear_search()))
    }
}

/// What tells a group from another while groups come and go. It has nothing
/// but its name.
fn name_hash(title: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    title.hash(&mut hasher);
    hasher.finish()
}

fn lines<'a>(groups: &[FoundGroup<'a>], more: Option<u32>) -> Vec<Placed<Line<'a>>> {
    let mut lines = Vec::new();
    for (number, group) in groups.iter().enumerate() {
        let title = Line::Title(number, group.title, group.count);
        lines.push((title, GROUP_TITLE));
        let hash = name_hash(group.title);
        let members = group.members.iter();
        lines.extend(members.map(|member| (Line::Member(hash, member), MEMBER)));
    }
    lines.extend(more.map(|more| (Line::More(more), GROUP_TITLE)));
    placed(lines, 0.0)
}

fn group(tokens: &Tokens, title: &str, count: Option<u32>) -> Row {
    let row = Row::new()
        .width(FILL)
        .height(GROUP_TITLE)
        .padding_horizontal(SIDE)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text_muted, title));
    match count {
        Some(count) => row.child(fixed(
            TextRole::Control,
            tokens.text_muted,
            &count.to_string(),
        )),
        None => row,
    }
}

/// Says that there are `more`. Nothing brings them: it is no button.
fn others(tokens: &Tokens, more: u32) -> Row {
    Row::new()
        .id("phone-more-members")
        .width(FILL)
        .height(GROUP_TITLE)
        .padding_horizontal(SIDE)
        .align_items(Alignment::Center)
        .child(text(
            TextRole::Control,
            tokens.text_muted,
            &msg::members_show_more(more),
        ))
}

/// A member, and what they do. A finger that rests on them does what a tap
/// does.
fn member_row(
    tokens: &Tokens,
    model: &ShellModel,
    window: &WindowHandle,
    member: &Member,
) -> Button {
    let look = AvatarLook::plain(PICTURE)
        .presence(member.presence)
        .speaking(member.speaking);
    let words = Column::new()
        .flex(1.0)
        .child(text(TextRole::BodyStrong, tokens.text, &member.name))
        .child(text(TextRole::Caption, tokens.text_muted, &member.status));
    let is_there = member.presence != Presence::Offline;
    let who = Row::new()
        .flex(1.0)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .overflow_visible()
        .child(avatar(tokens, &member.avatar, look))
        .child(words);
    let who = if is_there {
        who
    } else {
        who.class("dim").opacity(OFFLINE)
    };
    let who = who.id(format!("phone-member-{}-who", member.user.0));
    let card = Command::ToggleProfileCard(member.user);
    row(tokens, MEMBER)
        .id(format!("phone-member-{}", member.user.0))
        .padding_horizontal(SIDE)
        .on_click(model.command(card.clone()))
        .on_long_press(rests(model, window, card))
        .child(who)
}
