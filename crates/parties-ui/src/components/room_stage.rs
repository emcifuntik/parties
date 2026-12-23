//! The voice room in the middle panel: a header and a tile for everyone in
//! the room and for every stream.
//!
//! Tiles stand in three columns and share the height of the panel. A stream
//! takes two columns and stands in for its owner, who gets no tile of their
//! own. Whoever is speaking comes first, then the streams, then the others
//! in the order of the room.
//!
//! From two streams on the stage belongs to them: a grid of two columns of
//! stream tiles in the shape of a picture, in the middle of the panel. The
//! people without a stream are in the channel list and the members panel.
//!
//! A tile draws the whole live picture of its stream, as large as fits,
//! with its own fill around it: the rule of the stream view
//! ([`stream_picture`]), so a shared window looks the same to the one who
//! shares it and to the one who watches. A stream nobody opened has no
//! live picture here: its tile shows the preview picture its owner sends
//! ([`RoomStream::preview`]), which fills the tile and is cut to its
//! shape, never squeezed. Until the first one arrived the tile shows its
//! fill.
//!
//! A stream is known by who shares it and what it is: a member who shares
//! a screen and a camera has two tiles, and either opens its own stream
//! ([`tile_id`]).

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Grid, Rect, Row, Spacer, Stack},
    layout::{
        Alignment,
        grid::GridTrack,
        layout_kind::{Justify, ShrinkLimit},
        text_style::TextAlign,
    },
    node::{Element, border::Border, color::Color, padding::Padding},
};

use super::{
    Arrivals,
    avatar::{AvatarLook, avatar},
    channel_list::renames,
    chat_panel::{header_title, header_topic},
    control::{Grouped, Named, Said, control, filled, still, stop},
    icon::{Icon, icon},
    icon_button,
    stream_view::{stream_picture, stream_view},
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{RoomActivity, RoomId, RoomMember, RoomStream, StreamSource, UserId, VoiceRoom},
    msg,
    theme::{
        Animated, Enter, Surface, TextRole, Tokens,
        metrics::{PANEL_GAP, TITLE_BAR_HEIGHT, main_panel},
        tokens::{RADIUS_CHIP, RADIUS_CONTROL, RADIUS_MENU},
        typography::{excerpt, fixed, paragraph, text},
    },
    view_model::ShellModel,
};

/// Height of the room header, as the chat header.
const HEADER: f32 = 52.0;
/// Side of a header action button.
const ACTION: f32 = 32.0;
/// Padding around the tiles and the gap between them.
const PADDING: f32 = 16.0;
const GAP: f32 = 12.0;
/// Columns of the grid, and how many of them a stream takes.
const COLUMNS: usize = 3;
const STREAM_SPAN: usize = 2;
/// Side of a person's picture on their tile.
const AVATAR: f32 = 96.0;
/// Height of the line under a stream's picture: who shares, and "Watch".
const STREAM_FOOTER: f32 = 58.0;
/// The space between two words that are laid out as texts of their own.
const WORD_GAP: f32 = 3.0;
/// From this many streams on, the stage shows a grid of streams.
const GRID_FROM: usize = 2;
/// Columns of the grid of streams.
const GRID_COLUMNS: usize = 2;
/// The tallest a tile of the grid gets, and the line under its picture.
const GRID_TILE: f32 = 285.0;
const GRID_FOOTER: f32 = 56.0;
/// What stands above and below the grid besides the stage itself: the
/// title bar, the header, the padding of the stage and the gap under the
/// panel.
const GRID_CHROME: f32 = TITLE_BAR_HEIGHT + HEADER + PADDING * 2.0 + PANEL_GAP;

/// The id of the tile of a stream: `stage-stream-4` for the first stream
/// a member shares into the room, and with what it is for their second
/// (`stage-stream-4-camera`), so that the two tiles of one member differ.
/// What stands on a tile hangs its own name on this.
pub(crate) fn tile_id(room: &VoiceRoom, stream: &RoomStream) -> String {
    let first = room
        .streams
        .iter()
        .find(|listed| listed.owner == stream.owner)
        .is_none_or(|listed| listed.source == stream.source);
    if first {
        format!("stage-stream-{}", stream.owner.0)
    } else {
        format!("stage-stream-{}-{}", stream.owner.0, stream.source.slug())
    }
}

/// One tile of the stage.
enum Tile<'a> {
    Person(&'a RoomMember),
    Stream(&'a RoomStream, &'a RoomMember),
}

impl Tile<'_> {
    const fn span(&self) -> usize {
        match self {
            Self::Person(_) => 1,
            Self::Stream(..) => STREAM_SPAN,
        }
    }
}

/// The tiles of `room` in the order the stage shows them.
fn tiles(room: &VoiceRoom) -> Vec<Tile<'_>> {
    let streaming = |user: UserId| room.streams.iter().any(|stream| stream.owner == user);
    let speaking = |member: &&RoomMember| member.activity == RoomActivity::Speaking;
    let people = || room.members.iter().filter(|member| !streaming(member.user));
    let mut tiles: Vec<Tile<'_>> = people().filter(speaking).map(Tile::Person).collect();
    for stream in &room.streams {
        if let Some(owner) = room
            .members
            .iter()
            .find(|member| member.user == stream.owner)
        {
            tiles.push(Tile::Stream(stream, owner));
        }
    }
    tiles.extend(
        people()
            .filter(|member| !speaking(member))
            .map(Tile::Person),
    );
    tiles
}

/// The rows a grid of [`COLUMNS`] columns needs for `tiles`, placed as the
/// grid places them: left to right, a tile that does not fit starts a row.
fn rows_for(tiles: &[Tile<'_>]) -> usize {
    let (mut rows, mut used) = (0, COLUMNS);
    for tile in tiles {
        if used + tile.span() > COLUMNS {
            rows += 1;
            used = 0;
        }
        used += tile.span();
    }
    rows
}

pub(crate) struct RoomStage {
    /// The tiles the room was first drawn with: the ones that come later
    /// (somebody joins, somebody starts to share) come in with a motion.
    arrivals: Arrivals<RoomId, String>,
}

impl Component for RoomStage {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            arrivals: Arrivals::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let me = model.me();
        let rooms = model.voice_rooms();
        let room = me
            .room_here()
            .and_then(|own| rooms.iter().find(|room| room.id == own.id));

        let mut stage = Column::new().id("room").width(FILL).height(FILL);
        let Some(room) = room else {
            // The view is only shown while the user is in a room; between the
            // two state updates of leaving it has nothing to draw.
            return stage;
        };
        stage = stage.child(header(&tokens, &model, room, model.members_panel_open()));
        // The stage under its header, and what it has inside its padding.
        let (window_height, stage_size, size) = {
            let window = ctx.window();
            let window = (window.logical_width(), window.logical_height());
            let panel = main_panel(window, model.members_panel_open());
            let stage = (panel.0, (panel.1 - HEADER).max(0.0));
            (
                window.1,
                stage,
                (
                    (stage.0 - 2.0 * PADDING).max(0.0),
                    (stage.1 - 2.0 * PADDING).max(0.0),
                ),
            )
        };

        // A stream that is watched takes the place of the tiles.
        let watched = model.stream_view().and_then(|view| {
            room.streams
                .iter()
                .find(|stream| stream.owner == view.owner && stream.source == view.source)
                .map(|stream| (stream, view))
        });
        let body: Element = match watched {
            Some((stream, view)) => {
                stream_view(&tokens, &model, room, stream, &view, (me.user, size)).into()
            }
            None if room.streams.len() >= GRID_FROM => {
                streams_grid(&tokens, &model, room, me.user, window_height).into()
            }
            None => {
                let tiles = tiles(room);
                let name = |tile: &Tile<'_>| match tile {
                    Tile::Person(member) => person_id(member),
                    Tile::Stream(stream, _) => tile_id(room, stream),
                };
                let opened_with = self
                    .arrivals
                    .opened_with(room.id, || tiles.iter().map(name).collect());
                let mut grid = Grid::with_columns(COLUMNS)
                    .rows(vec![GridTrack::Fr(1.0); rows_for(&tiles)])
                    .gap(GAP)
                    .width(FILL)
                    .flex(1.0);
                for tile in &tiles {
                    let built = match tile {
                        Tile::Person(member) => {
                            person_tile(&tokens, &model, member, member.user == me.user)
                        }
                        // Music has no picture to watch: its tile holds
                        // what can be done about its sound.
                        Tile::Stream(stream, owner) if stream.source == StreamSource::Music => {
                            super::music_menu::tile(
                                &tokens,
                                &model,
                                &tile_id(room, stream),
                                stream,
                                owner,
                                owner.user == me.user,
                            )
                            .column_span(STREAM_SPAN)
                        }
                        Tile::Stream(stream, owner) => {
                            stream_tile(&tokens, &model, &tile_id(room, stream), stream, owner)
                                .column_span(STREAM_SPAN)
                        }
                    };
                    grid = grid.child(if opened_with.contains(&name(tile)) {
                        built
                    } else {
                        built.entering(tokens.motion, Enter::Tile)
                    });
                }
                grid.into()
            }
        };
        // The diagnostics card of a share of the user lies over the stage
        // while it is open.
        stage.child(super::diagnostics::over_stage(
            &tokens,
            &model,
            Column::new()
                .width(FILL)
                .height(FILL)
                .padding(PADDING)
                .child(body),
            stage_size,
        ))
    }
}

fn header(tokens: &Tokens, model: &ShellModel, room: &VoiceRoom, members_open: bool) -> Row {
    let action = |glyph: Icon| {
        icon_button(
            tokens,
            glyph,
            18.0,
            tokens.text_secondary,
            (ACTION, ACTION),
            RADIUS_CONTROL,
            tokens.row_hover.fill,
        )
    };
    let members = if members_open {
        surfaced!(
            icon_button(
                tokens,
                Icon::Members,
                18.0,
                tokens.text,
                (ACTION, ACTION),
                RADIUS_CONTROL,
                tokens.tile_on.fill,
            ),
            tokens.tile_on
        )
        .class("on")
    } else {
        action(Icon::Members)
    };

    Row::new()
        .id("room-header")
        .width(FILL)
        .height(HEADER)
        .padding_custom(Padding::new().right(10.0).left(18.0))
        .spacing(10.0)
        .align_items(Alignment::Center)
        .border_bottom(Border::inside(1.0, tokens.hairline))
        // As in the header of a chat: what names the room takes what the
        // buttons leave, the topic gives way before the name, and goes
        // where there is room for a few words of it only.
        .child(
            Row::new()
                .flex(1.0)
                .spacing(10.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Speaker, 18.0, tokens.text_muted))
                .child(header_title(tokens, "room-title", &room.name))
                .child(header_topic(
                    tokens,
                    "room-topic",
                    &live_line(room).unwrap_or_else(|| room.topic.clone()),
                )),
        )
        .child(
            Row::new()
                .spacing(4.0)
                .align_items(Alignment::Center)
                .arrows()
                .child(
                    action(Icon::Chat)
                        .id("room-chat")
                        .on_click(model.command(Command::ShowChat))
                        .named(msg::control_chat()),
                )
                .child(
                    members
                        .id("room-members")
                        .expanded(members_open)
                        .on_click(model.command(Command::ToggleMembersPanel))
                        .named(msg::control_members()),
                ),
        )
}

/// What a person in the room is doing, as the line under their name.
fn activity_line(tokens: &Tokens, member: &RoomMember, is_self: bool) -> Row {
    let line = Row::new().spacing(6.0).align_items(Alignment::Center);
    match member.activity {
        RoomActivity::Speaking => {
            line.child(icon(Icon::Speaking, 14.0, tokens.accent))
                .child(text(
                    TextRole::Detail,
                    tokens.accent_text,
                    msg::room_speaking(),
                ))
        }
        RoomActivity::Muted => line
            .child(icon(Icon::MicOff, 14.0, tokens.text_muted))
            .child(text(TextRole::Detail, tokens.text_muted, msg::room_muted())),
        RoomActivity::Deafened => line
            .child(icon(Icon::SpeakerOff, 14.0, tokens.text_muted))
            .child(text(
                TextRole::Detail,
                tokens.text_muted,
                msg::room_deafened(),
            )),
        // A sentence: on a narrow tile it takes a second line.
        RoomActivity::Listening | RoomActivity::SharingScreen if is_self => {
            line.width(FILL).justify(Justify::Center).child(
                paragraph(TextRole::Detail, tokens.text_muted, msg::room_rename_hint())
                    .text_align(TextAlign::Center)
                    .flex(1.0),
            )
        }
        RoomActivity::Listening | RoomActivity::SharingScreen => line.child(text(
            TextRole::Detail,
            tokens.text_muted,
            msg::room_listening(),
        )),
    }
}

/// A person in the room: picture, name and what they are doing. The tile of
/// whoever is speaking is lit.
/// The name of the tile of somebody in the room.
fn person_id(member: &RoomMember) -> String {
    format!("stage-person-{}", member.user.0)
}

fn person_tile(tokens: &Tokens, model: &ShellModel, member: &RoomMember, is_self: bool) -> Column {
    let speaking = member.activity == RoomActivity::Speaking;
    let surface = Surface {
        radius: RADIUS_MENU,
        ..if speaking {
            tokens.block_lit
        } else {
            tokens.block
        }
    };
    let words = text(TextRole::Title, tokens.text, &member.name);
    let name: Element = if is_self {
        // A double click on one's own name renames oneself in this party,
        // here as in the list of the room: the field opens there, with
        // the caret in it.
        renames(stop(tokens), model)
            .id("stage-own-name")
            .spacing(8.0)
            .align_items(Alignment::Center)
            .child(words)
            .child(fixed(
                TextRole::Caption,
                tokens.text_muted,
                msg::common_you(),
            ))
            .into()
    } else {
        words.into()
    };
    // The name and the line under it have the width of the tile less
    // this, and end in an ellipsis in it.
    let tile = surfaced!(
        Column::new()
            .id(person_id(member))
            .padding_horizontal(12.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        surface
    )
    .child(avatar(
        tokens,
        &member.avatar,
        AvatarLook::plain(AVATAR).speaking(speaking),
    ))
    .child(Spacer::new().height(20.0))
    .child(name)
    .child(Spacer::new().height(6.0))
    .child(activity_line(tokens, member, is_self));
    if speaking {
        tile.class("speaking")
    } else {
        tile
    }
}

/// "3 watching", where the number is known ([`RoomStream::watching`]).
pub(super) fn watching_label(stream: &RoomStream) -> Option<String> {
    stream.watching.map(msg::room_watching)
}

fn sharing(source: StreamSource) -> &'static str {
    match source {
        StreamSource::Screen => msg::room_sharing_screen(),
        StreamSource::Camera => msg::room_camera_on(),
        StreamSource::Music => msg::room_sharing_music(),
    }
}

/// The line under the owner's name on the tile of a stream: what the
/// stream is, in `color`. A share of the user that goes out lower than it
/// was set says what holds it there instead ([`RoomStream::note`]), cut
/// where the tile ends; the diagnostics card of the stream has it whole.
fn stream_caption(
    tokens: &Tokens,
    id: &str,
    stream: &RoomStream,
    state: &str,
    color: Color,
) -> Element {
    if stream.note.is_empty() {
        return text(TextRole::Caption, color, state).into();
    }
    // The start of what holds the share back: its diagnostics card has
    // all of it.
    excerpt(TextRole::Caption, tokens.text_secondary, &stream.note)
        .id(format!("{id}-note"))
        .width(FILL)
        .into()
}

/// The chips at the top left of the picture of a stream: what it is
/// (`kind`), its format, and a speaker when it has sound
/// ([`RoomStream::sound`]).
fn stream_chips(tokens: &Tokens, id: &str, stream: &RoomStream, kind: Row) -> Row {
    // On a narrow picture what the stream is stays, and how it is sent
    // goes: the chips never stand on one another.
    let chips = Row::new()
        .absolute(0.0, 12.0, FILL, 22.0)
        .padding_horizontal(12.0)
        .spacing(8.0)
        .pointer_events_none()
        .child(kind)
        .child(
            badge(
                tokens.overlay_chip,
                fixed(TextRole::Code, tokens.text, &stream.quality),
            )
            .flex_shrink(1.0)
            .shrink_order(-2)
            .shrink_limit(ShrinkLimit::Drop),
        );
    if stream.sound {
        chips.child(
            badge(
                tokens.overlay_chip,
                icon(Icon::Speaker, 13.0, tokens.text_secondary),
            )
            .id(format!("{id}-sound"))
            .flex_shrink(1.0)
            .shrink_order(-1)
            .shrink_limit(ShrinkLimit::Drop),
        )
    } else {
        chips
    }
}

/// A chip over the picture of a stream.
fn badge(surface: Surface, content: impl Into<Element>) -> Row {
    surfaced!(
        Row::new()
            .height(22.0)
            .padding_horizontal(8.0)
            .spacing(5.0)
            .align_items(Alignment::Center),
        Surface {
            radius: RADIUS_CHIP,
            ..surface
        }
    )
    .child(content)
}

/// A stream: its picture with what it is, and under it who shares it, who
/// watches and the button to watch. `id` is [`tile_id`].
fn stream_tile(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    stream: &RoomStream,
    owner: &RoomMember,
) -> Column {
    let watch = Command::WatchStream(stream.owner, stream.source);
    // The whole picture, with the fill of the box around it where the two
    // differ in shape: the rule of `stream_picture`.
    let mut picture = Stack::new()
        .id(format!("{id}-picture"))
        .width(FILL)
        .flex(1.0)
        .background(tokens.well.fill);
    if let Some(shown) = stream_picture(model, stream) {
        picture = picture.child(shown);
    }
    let live = Surface {
        fill: tokens.accent,
        border: tokens.accent,
        radius: RADIUS_CHIP,
    };
    let picture = picture
        .child(stream_chips(
            tokens,
            id,
            stream,
            badge(
                live,
                Rect::new(6.0, 6.0)
                    .rounded(3.0)
                    .background(tokens.on_accent),
            )
            .child(text(
                TextRole::CaptionStrong,
                tokens.on_accent,
                msg::common_live(),
            )),
        ))
        .child(
            Row::new()
                .absolute(0.0, 12.0, FILL, 28.0)
                .padding_right(12.0)
                .justify(Justify::End)
                .child(
                    surfaced!(
                        icon_button(
                            tokens,
                            Icon::Expand,
                            14.0,
                            tokens.text,
                            (28.0, 28.0),
                            RADIUS_CHIP,
                            tokens.control_hover.fill,
                        )
                        .id(format!("{id}-expand"))
                        .on_click(model.command(watch.clone())),
                        Surface {
                            radius: RADIUS_CHIP,
                            ..tokens.overlay_chip
                        }
                    )
                    .named(msg::room_watch()),
                ),
        );
    // A share of the user has the way to its diagnostics next to that.
    let picture = match super::diagnostics::share_button_on_picture(tokens, model, id, stream) {
        Some(diagnostics) => picture.child(diagnostics),
        None => picture,
    };

    let watching = watching_label(stream);
    // Who shares, what, and how many watch: all of it takes what the
    // button leaves and gives way inside its own row, so the button
    // stands at the right edge whatever went. The count of who watches
    // goes first (it is the one thing here that stands at the right, and
    // a row that had to give way does not grow a space again); then the
    // name and the line under it end in an ellipsis. A note under the
    // name is long by nature and gives way before anything else.
    let mut owner_lines = Column::new()
        .flex_shrink(1.0)
        .spacing(1.0)
        .child(text(TextRole::Label, tokens.text, &owner.name))
        .child(stream_caption(
            tokens,
            id,
            stream,
            sharing(stream.source),
            tokens.text_muted,
        ));
    if !stream.note.is_empty() {
        owner_lines = owner_lines.shrink_order(-3);
    }
    let mut who = Row::new()
        .flex(1.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(avatar(tokens, &owner.avatar, AvatarLook::plain(28.0)))
        .child(owner_lines)
        .child(Spacer::new().flex(1.0));
    // How many watch, where the party told: it tells the one who shares.
    if let Some(watching) = &watching {
        who = who.child(
            Row::new()
                .spacing(10.0)
                .align_items(Alignment::Center)
                .flex_shrink(1.0)
                .shrink_order(-2)
                .shrink_limit(ShrinkLimit::Drop)
                .child(icon(Icon::Watching, 14.0, tokens.text_muted))
                .child(
                    fixed(TextRole::Caption, tokens.text_muted, watching)
                        .id(format!("{id}-watching")),
                ),
        );
    }
    let footer = Row::new()
        .width(FILL)
        .height(STREAM_FOOTER)
        .padding_custom(Padding::new().right(11.0).left(12.0))
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(who);
    let footer = footer.child(
        filled(tokens)
            .id(format!("{id}-watch"))
            .height(32.0)
            .padding_horizontal(12.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .rounded(RADIUS_CONTROL)
            .on_click(model.command(watch))
            .child(icon(Icon::Screen, 14.0, tokens.on_accent))
            .child(fixed(
                TextRole::LabelStrong,
                tokens.on_accent,
                msg::room_watch(),
            )),
    );

    surfaced!(
        Column::new().id(id).clip(),
        Surface {
            radius: RADIUS_MENU,
            ..tokens.block
        }
    )
    .child(picture)
    .child(footer)
}

// --- The grid of streams ---

/// "2 screens and 2 cameras live": what the header says while the stage
/// shows streams. `None` below that.
fn live_line(room: &VoiceRoom) -> Option<String> {
    if room.streams.len() < GRID_FROM {
        return None;
    }
    let count = |source: StreamSource, said: fn(usize) -> String| {
        let count = room
            .streams
            .iter()
            .filter(|stream| stream.source == source)
            .count();
        (count > 0).then(|| said(count))
    };
    let parts: Vec<String> = [
        count(StreamSource::Screen, msg::room_live_screens),
        count(StreamSource::Camera, msg::room_live_cameras),
        count(StreamSource::Music, msg::room_live_music),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| msg::room_live(&crate::l10n::list(&parts)))
}

/// The height of a row of the grid: a picture-shaped tile, or less when
/// the window is too low for that many rows.
fn grid_row(rows: usize, window_height: f32) -> f32 {
    let rows = rows.max(1) as f32;
    let room = window_height - GRID_CHROME - GAP * (rows - 1.0);
    (room / rows).clamp(GRID_FOOTER + 60.0, GRID_TILE)
}

/// One stream of the grid. A click watches it full size; the user's own
/// camera is only shown. `id` is [`tile_id`].
fn grid_tile(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    stream: &RoomStream,
    owner: &RoomMember,
    is_self: bool,
) -> Button {
    let speaking = owner.activity == RoomActivity::Speaking;
    let mut picture = Stack::new()
        .id(format!("{id}-picture"))
        .width(FILL)
        .flex(1.0)
        .background(tokens.well.fill);
    if let Some(shown) = stream_picture(model, stream) {
        picture = picture.child(shown);
    }
    // What the stream is, at the top left of its picture.
    let kind = if stream.source == StreamSource::Camera {
        badge(
            tokens.overlay_chip,
            Rect::new(6.0, 6.0).rounded(3.0).background(tokens.accent),
        )
        .child(text(
            TextRole::CaptionStrong,
            tokens.text,
            msg::room_camera(),
        ))
    } else {
        badge(
            Surface {
                fill: tokens.accent,
                border: tokens.accent,
                radius: RADIUS_CHIP,
            },
            Rect::new(6.0, 6.0)
                .rounded(3.0)
                .background(tokens.on_accent),
        )
        .child(text(
            TextRole::CaptionStrong,
            tokens.on_accent,
            msg::common_live(),
        ))
    };
    // Who sees it, at the top right: the number, with the words around it
    // that a narrow picture drops.
    let audience = if is_self {
        stream
            .watching
            .map(|count| (Icon::Members, count, msg::room_visible_to(count)))
    } else {
        // A party tells only the one who shares who watches: no number
        // for a stream of somebody else.
        stream
            .watching
            .map(|count| (Icon::Watching, count, msg::room_watching(count)))
    };
    // Who sees it stands at the end of the line of the chips, and is the
    // last of them to give way: it ends in an ellipsis.
    let chips = stream_chips(tokens, id, stream, kind);
    let picture = picture.child(match audience {
        Some((glyph, count, line)) => {
            // The number stays where the words around it are dropped.
            let number = count.to_string();
            let (before, after) = line.split_once(&number).unwrap_or((&line, ""));
            let word = |word: &str| {
                fixed(TextRole::Caption, tokens.text, word.trim())
                    .flex_shrink(1.0)
                    .shrink_limit(ShrinkLimit::Drop)
            };
            let mut said = Row::new()
                .id(format!("{id}-audience"))
                .spacing(WORD_GAP)
                .align_items(Alignment::Center)
                .flex_shrink(1.0)
                .shrink_limit(ShrinkLimit::Content);
            if !before.is_empty() {
                said = said.child(word(before));
            }
            said = said.child(fixed(TextRole::Caption, tokens.text, &number));
            if !after.is_empty() {
                said = said.child(word(after));
            }
            chips.child(Spacer::new().flex(1.0)).child(
                badge(
                    tokens.overlay_chip,
                    icon(glyph, 13.0, tokens.text_secondary),
                )
                .flex_shrink(1.0)
                .shrink_limit(ShrinkLimit::Content)
                .child(said),
            )
        }
        None => chips,
    });

    let (state, state_color, mark) = if speaking {
        (msg::room_speaking(), tokens.accent, Icon::Speaking)
    } else if is_self && stream.source == StreamSource::Camera {
        (msg::room_your_camera(), tokens.text_muted, Icon::Camera)
    } else if stream.source == StreamSource::Camera {
        (sharing(stream.source), tokens.text_muted, Icon::Camera)
    } else {
        (sharing(stream.source), tokens.text_muted, Icon::Speaker)
    };
    let mut name = Row::new()
        .spacing(6.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, tokens.text, &owner.name));
    if is_self {
        name = name.child(fixed(
            TextRole::Caption,
            tokens.text_muted,
            msg::common_you(),
        ));
    }
    let footer = Row::new()
        .width(FILL)
        .height(GRID_FOOTER)
        .padding_custom(Padding::new().right(14.0).left(12.0))
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(avatar(
            tokens,
            &owner.avatar,
            AvatarLook::plain(28.0).speaking(speaking),
        ))
        .child(
            Column::new()
                .flex(1.0)
                .spacing(1.0)
                .child(name)
                .child(stream_caption(tokens, id, stream, state, state_color)),
        )
        .child(icon(
            mark,
            16.0,
            if speaking {
                tokens.accent
            } else {
                tokens.text_secondary
            },
        ));
    // A share of the user has the way to its diagnostics here.
    let footer = match super::diagnostics::share_button(tokens, model, id, stream) {
        Some(diagnostics) => footer.child(diagnostics),
        None => footer,
    };

    let surface = Surface {
        radius: RADIUS_MENU,
        ..if speaking {
            tokens.block_lit
        } else {
            tokens.block
        }
    };
    let content = Column::new()
        .width(FILL)
        .height(FILL)
        .child(picture)
        .child(footer);
    let tile = if is_self {
        still()
    } else {
        control(tokens).on_click(model.command(Command::WatchStream(stream.owner, stream.source)))
    };
    let tile = surfaced!(tile.id(id).clip(), surface).child(content);
    if speaking {
        tile.class("speaking")
    } else {
        tile
    }
}

/// Every stream of the room in two columns, in the middle of the stage.
fn streams_grid(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    me: UserId,
    window_height: f32,
) -> Column {
    let shown: Vec<(&RoomStream, &RoomMember)> = room
        .streams
        .iter()
        .filter_map(|stream| {
            room.members
                .iter()
                .find(|member| member.user == stream.owner)
                .map(|owner| (stream, owner))
        })
        .collect();
    let rows = shown.len().div_ceil(GRID_COLUMNS);
    let row = grid_row(rows, window_height);
    let height = rows as f32 * row + GAP * (rows.max(1) - 1) as f32;
    let mut grid = Grid::with_columns(GRID_COLUMNS)
        .rows(vec![GridTrack::Px(row); rows])
        .gap(GAP)
        .id("streams-grid")
        .width(FILL)
        .height(height);
    for (stream, owner) in shown {
        let id = tile_id(room, stream);
        grid = grid.child(if stream.source == StreamSource::Music {
            Element::from(super::music_menu::tile(
                tokens,
                model,
                &id,
                stream,
                owner,
                owner.user == me,
            ))
        } else {
            Element::from(grid_tile(
                tokens,
                model,
                &id,
                stream,
                owner,
                owner.user == me,
            ))
        });
    }
    Column::new()
        .width(FILL)
        .flex(1.0)
        .justify(Justify::Center)
        .child(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixtures::{Pictures, ROOM_GENERAL, glass_shell},
        model::Avatar,
    };

    fn general() -> VoiceRoom {
        glass_shell(&Pictures::none())
            .voice_rooms
            .into_iter()
            .find(|room| room.id == ROOM_GENERAL)
            .expect("the fixture has the room")
    }

    fn names(tiles: &[Tile<'_>]) -> Vec<String> {
        tiles
            .iter()
            .map(|tile| match tile {
                Tile::Person(member) => member.name.clone(),
                Tile::Stream(_, owner) => format!("stream of {}", owner.name),
            })
            .collect()
    }

    #[test]
    fn the_speaker_comes_first_and_a_stream_stands_in_for_its_owner() {
        let room = general();
        assert_eq!(
            names(&tiles(&room)),
            ["IceTroll", "stream of ivan", "tuxick", "Sara", "Maks"]
        );
        // One row of a person and the stream, one row of three people.
        assert_eq!(rows_for(&tiles(&room)), 2);
    }

    #[test]
    fn rows_follow_the_spans() {
        let mut room = general();
        room.streams.clear();
        // Five people: three and two.
        assert_eq!(tiles(&room).len(), 5);
        assert_eq!(rows_for(&tiles(&room)), 2);

        room.members.truncate(3);
        assert_eq!(rows_for(&tiles(&room)), 1);
        room.members.clear();
        assert_eq!(rows_for(&tiles(&room)), 0);

        // A stream that does not fit next to two people starts a row.
        let mut room = general();
        room.members.push(RoomMember {
            user: UserId(99),
            name: "Zed".to_owned(),
            avatar: Avatar::monogram("Zed"),
            activity: RoomActivity::Speaking,
        });
        // Speakers IceTroll and Zed, then the stream (new row), then three.
        assert_eq!(
            names(&tiles(&room)),
            [
                "IceTroll",
                "Zed",
                "stream of ivan",
                "tuxick",
                "Sara",
                "Maks"
            ]
        );
        assert_eq!(rows_for(&tiles(&room)), 3);
    }
}
