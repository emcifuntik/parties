//! Your parties: every party of this device with how the client stands with
//! it, and the way to add one.

use lurq::{
    app::{component::Component, ctx::Ctx, window::WindowHandle},
    components::{Button, Column, Row, Stack},
    layout::Alignment,
    node::Element,
};

use super::{
    buttons::wide_button,
    frame::{Frame, MARGIN},
    long_list::{LongList, Placed, placed},
    navigation::Navigation,
    panel::{FIRST_PANEL, middle, panel, panels, says},
    rows::{dot, first, party_tile, rests, row},
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::{HasMenu, Said},
        home::link_color,
        icon::{Icon, icon},
        surface::{FILL, surfaced},
        tokens,
    },
    model::{PartyCard, PartyLink, RoomPreview, View},
    msg,
    theme::{
        TextRole, Tokens,
        tokens::RADIUS_BLOCK,
        typography::{fixed, paragraph, text},
    },
    view_model::ShellModel,
};

/// Around the rows of the list, and between two of them.
const PADDING: f32 = 8.0;
const APART: f32 = 2.0;
/// Height of the line of a party, and under the rooms of a connected one.
const LINE: f32 = 72.0;
const UNDER_ROOMS: f32 = 8.0;
/// The rooms a row previews: how many, the height of each, and how many of
/// its people have their picture there.
const ROOMS: usize = 3;
const ROOM: f32 = 32.0;
const PEOPLE: usize = 5;
const PERSON: f32 = 24.0;

pub(super) struct Parties {
    list: LongList,
}

impl Component for Parties {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            list: LongList::new(ctx),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        self.list.begin();
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let window = ctx.window();
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model().clone();
        let parties = model.home_parties();
        let page = if parties.is_empty() {
            Column::new()
                .width(FILL)
                .overflow_visible()
                .child(
                    says(&tokens, msg::home_no_parties(), msg::home_no_parties_hint())
                        .id("phone-no-parties"),
                )
                .child(panels().child(add_party(&tokens, &navigation)))
        } else {
            let list = self.list(&tokens, &frame, &model, &window, &parties);
            panels()
                .child(panel(&tokens, list).id("phone-party-list"))
                .child(add_party(&tokens, &navigation))
        };
        let scrolls = self.list.scrolls(&tokens, middle(&frame, page));
        // What a component is made of last takes its name: by the one of the
        // scroll an audit knows that it scrolls.
        Column::new().size(FILL, FILL).child(scrolls.height(FILL))
    }

    fn after_layout(&self) {
        self.list.after_layout();
    }
}

impl Parties {
    fn list(
        &self,
        tokens: &Tokens,
        frame: &Frame,
        model: &ShellModel,
        window: &WindowHandle,
        parties: &[PartyCard],
    ) -> Column {
        let rows: Vec<Placed<&PartyCard>> = placed(
            parties.iter().map(|party| (party, row_height(party))),
            APART,
        );
        let around = (FIRST_PANEL + PADDING, frame.height);
        let list = self.list.list(
            &rows,
            around,
            |_| true,
            |party, stop| {
                let row = party_row(tokens, model, window, party, stop);
                (format!("party-{}", party.id.0), row.into())
            },
        );
        Column::new().width(FILL).padding(PADDING).child(list)
    }
}

/// The rooms the row of `party` previews.
fn previews(party: &PartyCard) -> &[RoomPreview] {
    if party.link.is_connected() {
        &party.rooms[..party.rooms.len().min(ROOMS)]
    } else {
        &[]
    }
}

fn row_height(party: &PartyCard) -> f32 {
    match previews(party).len() {
        _ if !party.link.is_connected() => LINE,
        rooms => LINE + ROOM * rooms as f32 + UNDER_ROOMS,
    }
}

fn party_row(
    tokens: &Tokens,
    model: &ShellModel,
    window: &WindowHandle,
    party: &PartyCard,
    stop: usize,
) -> Stack {
    let connected = party.link.is_connected();
    let mut lines = Column::new()
        .width(FILL)
        .child(party_line(tokens, model, party));
    for room in previews(party) {
        lines = lines.child(room_line(tokens, room));
    }
    let asks = Command::ToggleHomeMenu(party.id);
    let mut button: Button = row(tokens, row_height(party))
        .id(format!("phone-party-{}", party.id.0))
        // Its lines have their own margins, and begin at its upper edge.
        .padding(0.0)
        .align_items(Alignment::Start)
        .rounded(RADIUS_BLOCK)
        .focus_row(stop)
        .has_menu(model, asks.clone())
        .on_long_press(rests(model, window, asks))
        .child(lines);
    if let Some(command) = opens(model, party) {
        button = button.on_click(model.command(command));
    }
    let place = Stack::new().width(FILL).height(FILL);
    if connected {
        surfaced!(place, tokens.block_lit).child(button)
    } else {
        place.child(button)
    }
}

/// Whether the client was connected to `party`, which it reaches again: the
/// state gives one that was lost and one that is connected to for the first
/// time the same link.
fn was_open(model: &ShellModel, party: &PartyCard) -> bool {
    model.switcher().connected == Some(party.id)
        || model
            .reconnecting()
            .is_some_and(|lost| lost.is_of(party.id))
}

/// What a tap on the row of `party` asks for.
fn opens(model: &ShellModel, party: &PartyCard) -> Option<Command> {
    let shows = Command::ShowView(View::Party(party.id));
    match party.link {
        PartyLink::Connected { .. } | PartyLink::Reachable { .. } => Some(shows),
        PartyLink::Offline { .. } | PartyLink::OtherServer => Some(Command::RetryParty(party.id)),
        // Its page is there, under what says that the connection is lost.
        PartyLink::Reconnecting { .. } if was_open(model, party) => Some(shows),
        // One that is connected to for the first time answers by itself, and
        // nothing makes it answer sooner.
        PartyLink::Reconnecting { .. } => None,
    }
}

fn party_line(tokens: &Tokens, model: &ShellModel, party: &PartyCard) -> Row {
    let mut name = Row::new()
        .width(FILL)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Heading, tokens.text, &party.name));
    if party.locked {
        let lock = Row::new()
            .id(format!("phone-party-{}-private", party.id.0))
            .called(msg::home_private())
            .child(icon(Icon::Lock, 16.0, tokens.text_muted));
        name = name.child(lock);
    }
    let state = Row::new()
        .width(FILL)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .child(dot(link_color(tokens, &party.link)))
        .child(
            text(
                TextRole::Caption,
                tokens.text_muted,
                &says_link(model, party),
            )
            .id(format!("phone-party-{}-state", party.id.0)),
        );
    let connected = party.link.is_connected();
    Row::new()
        .width(FILL)
        .height(LINE)
        .padding_horizontal(MARGIN)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .child(party_tile(
            tokens,
            party.icon,
            party.picture.as_ref(),
            connected,
        ))
        .child(
            Column::new()
                .flex(1.0)
                .spacing(2.0)
                .child(name)
                .child(state),
        )
        .child(icon(Icon::Next, 18.0, tokens.text_muted))
}

/// The line under the name of `party`.
fn says_link(model: &ShellModel, party: &PartyCard) -> String {
    match &party.link {
        PartyLink::Connected { .. } | PartyLink::Reachable { .. } => {
            party.link.attendance().unwrap_or_default()
        }
        PartyLink::Offline { last_seen } if last_seen == PartyLink::NEVER_SEEN => {
            msg::home_party_offline().to_owned()
        }
        PartyLink::Offline { last_seen } => msg::home_last_seen(last_seen),
        PartyLink::OtherServer => msg::home_another_key().to_owned(),
        PartyLink::Reconnecting { attempt } => {
            if *attempt > 1 || was_open(model, party) {
                msg::home_reconnecting().to_owned()
            } else {
                msg::phone_connecting().to_owned()
            }
        }
    }
}

/// A room of the connected party with the first of its people.
fn room_line(tokens: &Tokens, room: &RoomPreview) -> Row {
    let mut people = Row::new().spacing(PADDING).align_items(Alignment::Center);
    let shown = room.avatars.len().min(PEOPLE);
    for person in &room.avatars[..shown] {
        people = people.child(avatar(tokens, person, AvatarLook::plain(PERSON)));
    }
    let more = room.people.saturating_sub(shown as u32);
    if more > 0 {
        let more = format!("+{more}");
        people = people.child(fixed(TextRole::Control, tokens.text_muted, &more));
    }
    Row::new()
        .width(FILL)
        .height(ROOM)
        .padding_horizontal(MARGIN)
        .spacing(PADDING)
        .align_items(Alignment::Center)
        .child(icon(Icon::Speaker, 16.0, tokens.text_muted))
        .child(first(text(TextRole::Control, tokens.text, &room.name)))
        .child(people)
}

fn add_party(tokens: &Tokens, navigation: &Navigation) -> Stack {
    let join = wide_button(
        tokens,
        (tokens.send, tokens.on_accent),
        Some(Icon::Ticket),
        msg::home_join_with_code(),
    );
    let hint = paragraph(
        TextRole::Detail,
        tokens.text_secondary,
        msg::phone_add_party_hint(),
    );
    let content = Column::new()
        .width(FILL)
        .padding(16.0)
        .spacing(12.0)
        .child(text(TextRole::Heading, tokens.text, msg::home_add_party()))
        .child(hint.width(FILL))
        .child(
            join.id("phone-join")
                .on_click(navigation.on_press(Navigation::ask_for_code)),
        );
    panel(tokens, content).id("phone-add-party")
}
