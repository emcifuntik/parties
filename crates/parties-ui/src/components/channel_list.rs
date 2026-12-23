//! The upper part of the left panel: the party header, the voice rooms with
//! their members, and the text channels.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{KeyboardEvent, MouseEvent},
    },
    components::{Button, Column, Placement, Rect, Row, ScrollVertical, Spacer, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, color::Color, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar, party_picture},
    control::{Grouped, HasMenu, Named, Off, Role, Said, control, hangs, stop},
    icon::{Icon, icon},
    icon_button, menu_below, on_enter,
    surface::{FILL, glass, scrollbar, surfaced},
    tokens,
};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        AdminChannel, CenterView, PartyHeader, PartyIcon, RoomActivity, RoomId, RoomMember,
        TextChannel, UserId, VoiceRoom,
    },
    msg,
    theme::{
        Animated, Exit, TextRole, Tokens,
        motion::ListRow,
        tokens::RADIUS_CONTROL,
        typography::{fixed, text, text_input},
    },
    view_model::ShellModel,
};

/// Height of a room or channel row.
const ROW: f32 = 32.0;
/// Height of a member row under a room.
const MEMBER_ROW: f32 = ListRow::RoomMember.slot_height();
/// The party menu: its width, its rows, and where it hangs from its
/// button (to the right of the button's right edge, below its bottom).
const MENU_WIDTH: f32 = 262.0;
pub(crate) const MENU_ROW: f32 = 34.0;
pub(crate) const MENU_PADDING: f32 = 6.0;
pub(crate) const MENU_RULE: f32 = 9.0;
const MENU_OFFSET: (f32, f32) = (26.0, 16.0);
/// Width of the menu of a channel.
const CHANNEL_MENU_WIDTH: f32 = 212.0;
/// Height of the count of unread mentions on a channel row, which is as
/// wide when the count has one digit.
const MENTION_BADGE: f32 = 18.0;

pub(crate) struct ChannelList {
    /// The button in the header: trigger and anchor of the party menu.
    menu: ElementRef,
    /// The row whose menu is open: the anchor of the menu of a channel.
    channel_menu: ElementRef,
    /// The field that renames the user, to give it the caret when it
    /// appears.
    rename: ElementRef,
}

impl Component for ChannelList {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            menu: ElementRef::new(),
            channel_menu: ElementRef::new(),
            rename: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let me = model.me();
        let party = model.party();
        let own_room = me.room_here().map(|room| room.id);
        // No channel is marked while the middle panel shows the voice room.
        let selected = (model.center() == CenterView::Chat).then(|| model.selected_channel());

        let manage = party.access.manage_channels;
        // The rooms, the channels and what stands beside them are one stop
        // of Tab.
        let mut list = Column::new()
            .width(FILL)
            .spacing(2.0)
            .arrows()
            .child(group_header(
                &tokens,
                &model,
                (msg::channels_voice_rooms(), true, manage),
                8.0,
            ));

        let menu_of = model.channel_menu();
        // While the user edits their own name, its field has the caret.
        let renaming = model.renaming().then_some(&self.rename);
        if renaming.is_some() {
            ctx.focus(&self.rename);
        }
        for room in model.voice_rooms() {
            let lit = own_room == Some(room.id);
            let anchor =
                (menu_of == Some(AdminChannel::Voice(room.id))).then_some(&self.channel_menu);
            list = list.child(voice_room(
                &tokens,
                &model,
                &room,
                (lit, me.user),
                anchor,
                renaming,
            ));
        }

        list = list.child(group_header(
            &tokens,
            &model,
            (msg::channels_text_channels(), false, manage),
            14.0,
        ));
        for channel in model.text_channels() {
            let anchor =
                (menu_of == Some(AdminChannel::Text(channel.id))).then_some(&self.channel_menu);
            list = list.child(text_channel(
                &tokens,
                &model,
                &channel,
                Some(channel.id) == selected,
                anchor,
            ));
        }

        // The menu of a channel hangs under its row.
        let channel_popup = menu_of.map(|channel| {
            hangs(
                ctx,
                &model,
                self.channel_menu.clone(),
                model.channel_menu_signal(),
                menu_below(
                    &tokens,
                    channel_menu(&tokens, &model, channel, (own_room, manage)),
                ),
            )
            .placement(Placement::BottomStart)
            .offset(0.0, 4.0)
        });

        // The header stays put; the rooms and channels take the height that
        // is left above the voice block and scroll when they need more.
        let mut column = Column::new()
            .id("channel-list")
            .width(FILL)
            .flex(1.0)
            .spacing(2.0)
            .child(party_header(&tokens, &model, &party, &self.menu))
            // The menu hangs under the header, from the left edge of the
            // panel's content to a little past its right edge.
            .child(
                hangs(
                    ctx,
                    &model,
                    self.menu.clone(),
                    model.party_menu_signal(),
                    menu_below(&tokens, party_menu(&tokens, &model, &party)),
                )
                .placement(Placement::BottomEnd)
                .offset(MENU_OFFSET.0, MENU_OFFSET.1),
            )
            .child(
                ScrollVertical::new(list)
                    .scrollbar(scrollbar(&tokens))
                    .width(FILL)
                    .flex(1.0),
            );
        if let Some(popup) = channel_popup {
            column = column.child(popup);
        }
        column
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

fn party_header(
    tokens: &Tokens,
    model: &ShellModel,
    party: &PartyHeader,
    menu: &ElementRef,
) -> Row {
    let mut name_row = Row::new()
        .spacing(6.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Title, tokens.text, &party.name));
    if party.locked {
        name_row = name_row.child(icon(Icon::Lock, 12.0, tokens.text_muted));
    }
    Row::new()
        .id("party-header")
        .width(FILL)
        .padding_custom(Padding::new().top(6.0).right(4.0).bottom(10.0).left(8.0))
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .size(36.0, 36.0)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                tokens.tile_party
            )
            .child(match &party.picture {
                Some(picture) => party_picture(picture, 36.0, tokens.tile_party.radius)
                    .id("party-picture")
                    .into(),
                None => Element::from(icon(party_icon(party.icon), 18.0, tokens.text)),
            }),
        )
        .child(
            Column::new()
                .flex(1.0)
                .spacing(1.0)
                .child(name_row)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    &msg::channels_online(party.online, party.capacity),
                )),
        )
        .child(
            icon_button(
                tokens,
                Icon::More,
                18.0,
                tokens.text_muted,
                (28.0, 28.0),
                RADIUS_CONTROL,
                tokens.row_hover.fill,
            )
            .id("party-menu")
            .ref_element(menu.clone())
            .on_click(model.command(Command::TogglePartyMenu))
            .named(msg::control_party_menu()),
        )
}

/// A row of the party menu. Choosing it closes the menu.
pub(crate) fn menu_row(
    tokens: &Tokens,
    model: &ShellModel,
    (id, glyph, label): (&'static str, Icon, &str),
    command: Command,
    danger: bool,
) -> Button {
    let hover = tokens.menu_row_current.fill;
    let (icon_color, label_color) = if danger {
        (tokens.danger_icon, tokens.danger_label)
    } else {
        (tokens.text_secondary, tokens.text)
    };
    let model = model.clone();
    control(tokens)
        .role(Role::MenuItem)
        .id(id)
        .width(FILL)
        .height(MENU_ROW)
        .padding_horizontal(10.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .rounded(tokens.menu_row_current.radius)
        .hover_fill(hover)
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            model.pressed(&event);
            model.let_go(&event);
            model.dispatch(Command::CloseMenus);
            model.dispatch(command.clone());
        })
        .child(icon(glyph, 16.0, icon_color))
        .child(text(TextRole::Label, label_color, label).flex(1.0))
}

/// The menu of the party: a join code, its settings, its address, and
/// the way out. A join code and the settings are there only for whom the
/// permissions allow them; an owner cannot leave, so their menu ends
/// before that.
fn party_menu(tokens: &Tokens, model: &ShellModel, party: &PartyHeader) -> Stack {
    let mut rows = Column::new()
        .width(FILL)
        .padding(MENU_PADDING)
        .menu_arrows();
    let mut height = MENU_PADDING * 2.0;
    if party.access.create_codes {
        rows = rows.child(menu_row(
            tokens,
            model,
            (
                "party-menu-code",
                Icon::Ticket,
                msg::party_menu_create_join_code(),
            ),
            Command::CreatePartyJoinCode,
            false,
        ));
        height += MENU_ROW;
    }
    if let Some(page) = party.access.pages.first() {
        rows = rows.child(menu_row(
            tokens,
            model,
            (
                "party-menu-settings",
                Icon::Settings,
                msg::party_menu_settings(),
            ),
            Command::ShowPartySettings(*page),
            false,
        ));
        height += MENU_ROW;
    }
    rows = rows.child(menu_row(
        tokens,
        model,
        (
            "party-menu-address",
            Icon::Copy,
            msg::party_menu_copy_address(),
        ),
        Command::Admin(AdminCommand::CopyPartyAddress),
        false,
    ));
    height += MENU_ROW;
    if !party.owned {
        rows = rows
            .child(
                Row::new()
                    .width(FILL)
                    .height(MENU_RULE)
                    .padding_custom(Padding::new().top(4.0).right(4.0).left(4.0))
                    .child(Rect::new(FILL, 1.0).background(tokens.hairline)),
            )
            .child(menu_row(
                tokens,
                model,
                ("party-menu-leave", Icon::Leave, msg::party_menu_leave()),
                Command::AskLeaveParty,
                true,
            ));
        height += MENU_RULE + MENU_ROW;
    }
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass(&tokens.menu, rows)
        .id("party-menu-list")
        .width(MENU_WIDTH)
        .height(height)
}

/// The title of a group of channels, and the button that adds one where
/// the user may manage channels.
fn group_header(
    tokens: &Tokens,
    model: &ShellModel,
    (title, voice, manage): (&str, bool, bool),
    padding_top: f32,
) -> Row {
    let header = Row::new()
        .width(FILL)
        .height(padding_top + 24.0)
        .padding_custom(
            Padding::new()
                .top(padding_top)
                .right(6.0)
                .bottom(4.0)
                .left(8.0),
        )
        .align_items(Alignment::Center)
        .justify(Justify::SpaceBetween)
        .child(text(TextRole::Control, tokens.text_muted, title));
    if !manage {
        return header;
    }
    header.child(
        icon_button(
            tokens,
            Icon::Plus,
            14.0,
            tokens.text_muted,
            (20.0, 20.0),
            6.0,
            tokens.row_hover.fill,
        )
        .id(if voice { "add-room" } else { "add-channel" })
        .on_click(model.command(Command::AskCreateChannel { voice }))
        .named(if voice {
            msg::control_add_room()
        } else {
            msg::control_add_channel()
        }),
    )
}

/// A room row and the rows of its members. The room the user is in is drawn
/// as a lit block around both.
/// The menu of a channel: go to it, and where the user may manage
/// channels, rename it, its settings, move it, delete it.
fn channel_menu(
    tokens: &Tokens,
    model: &ShellModel,
    channel: AdminChannel,
    (own_room, manage): (Option<RoomId>, bool),
) -> Stack {
    let go = match channel {
        AdminChannel::Voice(room) if own_room == Some(room) => (
            (
                "channel-menu-go",
                Icon::ArrowRight,
                msg::channel_menu_show_room(),
            ),
            Command::ShowRoom,
        ),
        AdminChannel::Voice(room) => (
            (
                "channel-menu-go",
                Icon::ArrowRight,
                msg::channel_menu_join(),
            ),
            Command::JoinRoom(room),
        ),
        AdminChannel::Text(text) => (
            (
                "channel-menu-go",
                Icon::ArrowRight,
                msg::channel_menu_open(),
            ),
            Command::SelectChannel(text),
        ),
    };
    let rows = Column::new()
        .width(FILL)
        .padding(MENU_PADDING)
        .menu_arrows()
        .child(menu_row(tokens, model, go.0, go.1, false));
    if !manage {
        return glass(&tokens.menu, rows)
            .id("channel-menu")
            .width(CHANNEL_MENU_WIDTH)
            .height(MENU_PADDING * 2.0 + MENU_ROW);
    }
    let rows = rows
        .child(menu_row(
            tokens,
            model,
            (
                "channel-menu-rename",
                Icon::Edit,
                msg::channel_menu_rename(),
            ),
            Command::AskRenameChannel(channel),
            false,
        ))
        .child(menu_row(
            tokens,
            model,
            (
                "channel-menu-settings",
                Icon::Settings,
                msg::channel_menu_settings(),
            ),
            Command::ShowChannelSettings(channel),
            false,
        ))
        .child(move_row(tokens, model, channel, true))
        .child(move_row(tokens, model, channel, false))
        .child(
            Row::new()
                .width(FILL)
                .height(MENU_RULE)
                .padding_custom(Padding::new().top(4.0).right(4.0).left(4.0))
                .child(Rect::new(FILL, 1.0).background(tokens.hairline)),
        )
        .child(menu_row(
            tokens,
            model,
            (
                "channel-menu-delete",
                Icon::Trash,
                msg::channel_menu_delete(),
            ),
            Command::AskDeleteChannel(channel),
            true,
        ));
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass(&tokens.menu, rows)
        .id("channel-menu")
        .width(CHANNEL_MENU_WIDTH)
        .height(MENU_PADDING * 2.0 + MENU_ROW * 6.0 + MENU_RULE)
}

/// "Move up" or "Move down" of the menu of a channel. At the end of its
/// list a channel has nowhere to go: the row is there and does nothing.
fn move_row(tokens: &Tokens, model: &ShellModel, channel: AdminChannel, up: bool) -> Button {
    let (place, count) = match channel {
        AdminChannel::Voice(id) => {
            let rooms = model.voice_rooms();
            (rooms.iter().position(|room| room.id == id), rooms.len())
        }
        AdminChannel::Text(id) => {
            let channels = model.text_channels();
            (
                channels.iter().position(|entry| entry.id == id),
                channels.len(),
            )
        }
    };
    let can_move = place.is_some_and(|at| if up { at > 0 } else { at + 1 < count });
    let labels = if up {
        ("channel-menu-up", Icon::ArrowUp, msg::channel_menu_up())
    } else {
        (
            "channel-menu-down",
            Icon::ArrowDown,
            msg::channel_menu_down(),
        )
    };
    if can_move {
        menu_row(
            tokens,
            model,
            labels,
            Command::MoveChannel { channel, up },
            false,
        )
    } else {
        control(tokens)
            .role(Role::MenuItem)
            .off()
            .id(labels.0)
            .width(FILL)
            .height(MENU_ROW)
            .padding_horizontal(10.0)
            .spacing(10.0)
            .align_items(Alignment::Center)
            .opacity(0.45)
            .child(icon(labels.1, 16.0, tokens.text_secondary))
            .child(text(TextRole::Label, tokens.text, labels.2).flex(1.0))
    }
}

fn voice_room(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    (lit, me): (bool, UserId),
    anchor: Option<&ElementRef>,
    renaming: Option<&ElementRef>,
) -> Column {
    let (icon_color, name_color) = if lit {
        (tokens.accent, tokens.text)
    } else {
        (tokens.text_muted, tokens.text_secondary)
    };
    let mut row = control(tokens)
        .id(format!("room-{}", room.id.0))
        .width(FILL)
        .height(ROW)
        .padding_horizontal(8.0)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        // The room the user is in comes into view; another one is joined.
        .on_click(model.command(if lit {
            Command::ShowRoom
        } else {
            Command::JoinRoom(room.id)
        }))
        .has_menu(
            model,
            Command::OpenChannelMenu(AdminChannel::Voice(room.id)),
        )
        .child(icon(Icon::Speaker, 16.0, icon_color))
        .child(text(TextRole::Label, name_color, &room.name))
        .child(Spacer::new().flex(1.0));
    if let Some(anchor) = anchor {
        row = row.ref_element(anchor.clone());
    }
    if !lit {
        let hover = tokens.row_hover.fill;
        row = row.hover_fill(hover);
    }
    if !room.members.is_empty() {
        row = row.child(fixed(
            TextRole::Control,
            tokens.text_muted,
            &room.members.len().to_string(),
        ));
    }

    // In the lit block the rows touch; outside it they keep the panel's
    // 2 px rhythm, which each member's place holds above its row. A
    // member who leaves the room gives the place back: the row fades as
    // the ones under it move up.
    let leaves = if lit {
        ListRow::RoomMember
    } else {
        ListRow::RoomMemberApart
    };
    let mut block = Column::new().width(FILL).keeps_leaving().child(row);
    for member in &room.members {
        let is_self = member.user == me;
        let place = Column::new()
            .key(format!("room-{}-member-{}", room.id.0, member.user.0))
            .width(FILL)
            .justify(Justify::End)
            .clip();
        block = match renaming.filter(|_| is_self) {
            // The field is higher than a row: its place is as high as it.
            Some(field) => block.child(
                place
                    .padding_top(leaves.slot_height() - MEMBER_ROW)
                    .child(rename_row(tokens, model, member, field)),
            ),
            None => block.child(
                place
                    .height(leaves.slot_height())
                    .leaving(tokens.motion, Exit::Row(leaves))
                    .child(room_member(tokens, model, member, is_self)),
            ),
        };
    }
    if lit {
        surfaced!(
            block.padding_custom(Padding::new().top(2.0).right(2.0).bottom(4.0).left(2.0)),
            tokens.block_lit
        )
        .class("lit-room")
    } else {
        block
    }
}

fn activity_mark(tokens: &Tokens, activity: RoomActivity) -> Option<(Icon, Color)> {
    match activity {
        RoomActivity::Listening => None,
        RoomActivity::Speaking => Some((Icon::Speaking, tokens.accent)),
        RoomActivity::SharingScreen => Some((Icon::Sharing, tokens.text_secondary)),
        RoomActivity::Muted => Some((Icon::MicOff, tokens.text_muted)),
        RoomActivity::Deafened => Some((Icon::SpeakerOff, tokens.text_muted)),
    }
}

/// The user's own row while they rename themself: the field in place of
/// the name, and how to leave it. Enter saves, Escape keeps the old name.
fn rename_row(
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
                        crate::theme::Surface {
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

/// The place of a member under a room.
macro_rules! member_place {
    ($row:expr) => {
        $row.width(FILL)
            .height(MEMBER_ROW)
            .padding_custom(Padding::new().right(8.0).left(32.0))
            .spacing(8.0)
            .align_items(Alignment::Center)
    };
}

fn room_member(tokens: &Tokens, model: &ShellModel, member: &RoomMember, is_self: bool) -> Element {
    let speaking = member.activity == RoomActivity::Speaking;
    let name = if speaking {
        text(TextRole::Label, tokens.text, &member.name)
    } else {
        text(TextRole::Detail, tokens.text_secondary, &member.name)
    };
    let picture = avatar(
        tokens,
        &member.avatar,
        AvatarLook::plain(20.0).speaking(speaking),
    );
    let mark =
        activity_mark(tokens, member.activity).map(|(glyph, color)| icon(glyph, 14.0, color));
    if !is_self {
        let mut row = member_place!(Row::new())
            .child(picture)
            .child(name)
            .child(Spacer::new().flex(1.0));
        if let Some(mark) = mark {
            row = row.child(mark);
        }
        return row.into();
    }
    // A double click on one's own name renames oneself in this party, and
    // so do Enter and F2.
    let mut row = member_place!(renames(stop(tokens), model))
        .id("own-room-row")
        .corner_radius(RADIUS_CONTROL)
        .child(picture)
        .child(name)
        .child(fixed(
            TextRole::Caption,
            tokens.text_muted,
            msg::common_you(),
        ))
        .child(Spacer::new().flex(1.0));
    if let Some(mark) = mark {
        row = row.child(mark);
    }
    row.into()
}

/// The user's own name `row`, which a double click renames, and Enter or F2
/// while the keyboard is on it. A single click does nothing.
pub(crate) fn renames(row: Button, model: &ShellModel) -> Button {
    let (press, key) = (model.command(Command::StartRename), model.clone());
    row.on_dblclick(model.command(Command::StartRename))
        .on_click(move |event: MouseEvent| {
            if event.from_keyboard {
                press(event);
            }
        })
        .on_key_down(move |event: KeyboardEvent| {
            if event.key == "F2" && event.focus_within {
                event.prevent_default();
                event.stop_propagation();
                key.key_pressed();
                key.dispatch(Command::StartRename);
            }
        })
}

fn text_channel(
    tokens: &Tokens,
    model: &ShellModel,
    channel: &TextChannel,
    selected: bool,
    anchor: Option<&ElementRef>,
) -> Button {
    let (icon_color, name) = if selected {
        (
            tokens.accent,
            text(TextRole::Label, tokens.text, &channel.name),
        )
    } else if channel.unread || channel.mentions > 0 {
        (
            tokens.text,
            text(TextRole::LabelStrong, tokens.text, &channel.name),
        )
    } else {
        (
            tokens.text_muted,
            text(TextRole::Label, tokens.text_secondary, &channel.name),
        )
    };
    let mut row = control(tokens)
        .id(format!("channel-{}", channel.id.0))
        .width(FILL)
        .height(ROW)
        .padding_custom(
            Padding::new()
                .right(if channel.unread && channel.mentions == 0 {
                    10.0
                } else {
                    8.0
                })
                .left(8.0),
        )
        .spacing(8.0)
        .align_items(Alignment::Center)
        .on_click(model.command(Command::SelectChannel(channel.id)))
        .has_menu(
            model,
            Command::OpenChannelMenu(AdminChannel::Text(channel.id)),
        )
        .child(icon(Icon::Hash, 16.0, icon_color))
        .child(name)
        .child(Spacer::new().flex(1.0));
    // The number of unread mentions takes the place of the dot.
    if let Some(count) = channel.mention_badge() {
        row = row.child(
            Row::new()
                .id(format!("channel-{}-mentions", channel.id.0))
                .class("mention-badge")
                .height(MENTION_BADGE)
                .min_width(MENTION_BADGE)
                .padding_horizontal(5.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(MENTION_BADGE / 2.0)
                .background(tokens.accent)
                .child(
                    text(TextRole::MicroStrong, tokens.on_accent, &count)
                        .id(format!("channel-{}-mentions-count", channel.id.0)),
                ),
        );
    } else if channel.unread {
        row = row.child(
            Rect::new(8.0, 8.0)
                .rounded(4.0)
                .background(tokens.accent)
                .id(format!("channel-{}-unread", channel.id.0)),
        );
    }
    if let Some(anchor) = anchor {
        row = row.ref_element(anchor.clone());
    }
    let row = row.selectable(selected, tokens.row_selected, tokens.row_hover.fill);
    if selected {
        row.class("selected-channel").chosen(true)
    } else {
        row
    }
}
