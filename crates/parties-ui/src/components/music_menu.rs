//! Music: the menu that chooses what to share as music, and the tile of
//! music somebody shares into the room.
//!
//! Music is sound without a picture: what one application plays, or
//! everything the computer plays, sent into the room next to the voice.
//! The "Music" row of the Stream menu opens the menu, which lists the
//! whole computer first and then the applications that have a window. A
//! second press of the row stops music that plays.
//!
//! The tile of music has nothing to watch, so it has no "Watch" and no way
//! to the whole screen. In their place stands what can be done about
//! sound: the user's own music is stopped there, and the music of
//! somebody else is turned down, turned up or muted, for this user alone
//! and apart from the voice of who shares it.
//!
//! `size` and `content` give the dialog layer what it needs; `tile` is the
//! tile of the voice room.

use lurq::{
    components::{Button, Column, Row, ScrollVertical, Spacer, Stack, TextOverflow},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Grouped, Named, Said, control},
    icon::{Icon, icon},
    icon_button,
    party_settings::{plain_button, primary_button},
    surface::{FILL, scrollbar, sentence, surfaced},
};
use crate::{
    commands::Command,
    model::{MusicChoice, MusicHeard, MusicMenu, RoomMember, RoomStream, StreamSource},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL, RADIUS_MENU},
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

const WIDTH: f32 = 440.0;
const PADDING: f32 = 24.0;
/// A source of the list, and the space between two.
const ROW: f32 = 44.0;
const ROW_GAP: f32 = 6.0;
/// What stands in place of the list while the machine is being asked.
const EMPTY: f32 = 92.0;
/// A button.
const FIELD: f32 = 40.0;
/// The line that says what is left out, and the space over it.
const LEFT_OUT_LINE: f32 = 4.0 + 18.0;
/// The two lines of the footer of a tile: who shares it, and what can be
/// done about its sound. They are two lines because a tile of the grid in
/// the smallest window is too narrow to hold both in one.
const TILE_OWNER_LINE: f32 = 44.0;
const TILE_CONTROLS_LINE: f32 = 40.0;
/// A button of the footer of a tile, and the place of the volume between
/// two of them.
const TILE_BUTTON: f32 = 28.0;
const TILE_VOLUME: f32 = 42.0;

/// The height of the list: as many rows as there are, up to
/// [`MusicMenu::VISIBLE_ROWS`]; beyond that it scrolls.
fn list_height(menu: &MusicMenu) -> f32 {
    if menu.sources.is_empty() {
        return EMPTY;
    }
    let rows = menu.sources.len().min(MusicMenu::VISIBLE_ROWS) as f32;
    rows * ROW + (rows - 1.0) * ROW_GAP
}

/// The size of the dialog: it grows with what it lists.
pub(crate) fn size(menu: &MusicMenu) -> (f32, f32) {
    let height = PADDING
        + 24.0
        + 6.0
        + 20.0
        + LEFT_OUT_LINE
        + 16.0
        + list_height(menu)
        + 20.0
        + FIELD
        + PADDING;
    (WIDTH, height)
}

/// One source: a row that chooses it.
fn source_row(tokens: &Tokens, model: &ShellModel, source: &MusicChoice, chosen: bool) -> Button {
    let hover = tokens.control_hover.fill;
    let surface = if chosen {
        tokens.control_lit
    } else {
        tokens.control
    };
    let row = surfaced!(
        control(tokens)
            .radio(chosen)
            .id(format!("music-source-{}", source.id))
            .width(FILL)
            .height(ROW)
            .padding_horizontal(12.0)
            .spacing(10.0)
            .align_items(Alignment::Center)
            .on_click(model.command(Command::SelectMusicSource(source.id))),
        Surface {
            radius: RADIUS_CONTROL,
            ..surface
        }
    )
    .child(icon(
        if source.system {
            Icon::Speaker
        } else {
            Icon::Music
        },
        16.0,
        if chosen {
            tokens.accent
        } else {
            tokens.text_secondary
        },
    ))
    .child(
        text(TextRole::Label, tokens.text, &source.name)
            .id(format!("music-source-{}-name", source.id))
            .text_overflow(TextOverflow::Elipsis)
            .flex(1.0)
            .flex_shrink(1.0),
    );
    if chosen {
        row.class("current")
            .child(icon(Icon::Check, 14.0, tokens.accent))
    } else {
        row.hovered(move |style| style.background(hover))
    }
}

/// What can be shared, or that the machine is being asked.
fn sources(tokens: &Tokens, model: &ShellModel, menu: &MusicMenu) -> Element {
    if menu.sources.is_empty() {
        let lines = Column::new()
            .id("music-empty")
            .width(FILL)
            .height(EMPTY)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(Icon::Music, 20.0, tokens.text_muted))
            .child(
                text(
                    TextRole::Label,
                    tokens.text,
                    if menu.looking {
                        msg::music_looking()
                    } else {
                        msg::music_nothing_found()
                    },
                )
                .id("music-empty-line"),
            );
        return surfaced!(
            lines,
            Surface {
                radius: RADIUS_CONTROL,
                ..tokens.well
            }
        )
        .into();
    }
    let mut rows = Column::new().width(FILL).spacing(ROW_GAP).arrows();
    for source in &menu.sources {
        rows = rows.child(source_row(
            tokens,
            model,
            source,
            menu.selected == Some(source.id),
        ));
    }
    let list: Element = if menu.sources.len() > MusicMenu::VISIBLE_ROWS {
        ScrollVertical::new(rows)
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .height(list_height(menu))
            .into()
    } else {
        rows.into()
    };
    Column::new()
        .id("music-list")
        .width(FILL)
        .height(list_height(menu))
        .child(list)
        .into()
}

/// What the dialog holds.
pub(crate) fn content(tokens: &Tokens, model: &ShellModel, menu: &MusicMenu) -> Column {
    let column = Column::new()
        .width(FILL)
        .padding(PADDING)
        .child(
            Row::new()
                .width(FILL)
                .height(24.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::HeadingPage, tokens.text, msg::music_title()).id("music-title"),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    icon_button(
                        tokens,
                        Icon::Refresh,
                        15.0,
                        tokens.text_secondary,
                        (28.0, 28.0),
                        RADIUS_CHIP,
                        tokens.row_hover.fill,
                    )
                    .id("music-refresh")
                    .on_click(model.command(Command::RefreshMusicSources))
                    .named(msg::control_refresh_sources()),
                ),
        )
        .child(Spacer::new().height(6.0))
        .child(sentence(
            20.0,
            paragraph(
                TextRole::Body,
                tokens.text_secondary,
                &msg::music_everyone_hears(&menu.room),
            )
            .id("music-room"),
        ))
        .child(Spacer::new().height(4.0))
        .child(sentence(
            18.0,
            paragraph(
                TextRole::Caption,
                tokens.text_muted,
                msg::music_without_voices(),
            )
            .id("music-left-out"),
        ))
        .child(Spacer::new().height(16.0))
        .child(sources(tokens, model, menu));
    let mut buttons = Row::new()
        .width(FILL)
        .height(FIELD)
        .spacing(11.0)
        .justify(Justify::End)
        .child(
            plain_button(tokens, "music-cancel", msg::common_cancel())
                .height(FIELD)
                .on_click(model.command(Command::CloseMusicMenu)),
        );
    // Without something chosen there is nothing to start.
    if menu.chosen().is_some() {
        buttons = buttons.child(
            primary_button(tokens, "music-start", Some(Icon::Music), msg::music_start())
                .height(FIELD)
                .on_click(model.command(Command::StartMusic)),
        );
    }
    column.child(Spacer::new().height(20.0)).child(buttons)
}

/// "100%": how loud the music of somebody else is for the user.
fn volume_text(heard: &MusicHeard) -> String {
    format!("{}%", heard.volume)
}

/// A square button of the footer of a tile.
fn tile_button(
    tokens: &Tokens,
    id: String,
    glyph: Icon,
    command: Command,
    model: &ShellModel,
) -> Button {
    surfaced!(
        icon_button(
            tokens,
            glyph,
            14.0,
            tokens.text,
            (TILE_BUTTON, TILE_BUTTON),
            RADIUS_CONTROL,
            tokens.control_hover.fill,
        )
        .id(id)
        .on_click(model.command(command)),
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.control
        }
    )
}

/// What the footer of the tile offers: "Stop" for the user's own music,
/// the volume and the mute for the music of somebody else.
fn tile_controls(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    stream: &RoomStream,
    own: bool,
) -> Row {
    let controls = Row::new()
        .id(format!("{id}-controls"))
        .width(FILL)
        .height(TILE_CONTROLS_LINE)
        .padding_horizontal(12.0)
        .spacing(6.0)
        .align_items(Alignment::Start);
    if own {
        return controls.child(
            plain_button(tokens, format!("{id}-stop"), msg::music_stop())
                .height(TILE_BUTTON)
                .on_click(model.command(Command::ToggleStream(StreamSource::Music))),
        );
    }
    let heard = model.music_heard(stream.owner);
    // The speaker mutes the music for the user and brings it back, as the
    // one of the bar of a watched stream does for its sound.
    let mute = tile_button(
        tokens,
        format!("{id}-mute"),
        if heard.muted {
            Icon::SpeakerOff
        } else {
            Icon::Speaker
        },
        Command::SetMusicMuted(stream.owner, !heard.muted),
        model,
    );
    controls
        .child(
            tile_button(
                tokens,
                format!("{id}-quieter"),
                Icon::Minus,
                Command::SetMusicVolume(stream.owner, heard.stepped(false)),
                model,
            )
            .named(msg::control_quieter()),
        )
        .child(
            Row::new()
                .size(TILE_VOLUME, TILE_BUTTON)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(
                    text(
                        TextRole::Code,
                        if heard.muted {
                            tokens.text_muted
                        } else {
                            tokens.text_secondary
                        },
                        &volume_text(&heard),
                    )
                    .id(format!("{id}-volume")),
                ),
        )
        .child(
            tile_button(
                tokens,
                format!("{id}-louder"),
                Icon::Plus,
                Command::SetMusicVolume(stream.owner, heard.stepped(true)),
                model,
            )
            .named(msg::control_louder()),
        )
        .child(
            if heard.muted { mute.class("on") } else { mute }
                .switched(heard.muted)
                .named(msg::control_mute_music()),
        )
}

/// The tile of music somebody shares into the room: a note where a stream
/// has its picture, and under it who shares it and what can be done about
/// its sound. `id` is the id of the tile; `own` says that the music is the
/// user's.
pub(crate) fn tile(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    stream: &RoomStream,
    owner: &RoomMember,
    own: bool,
) -> Column {
    let muted = !own && model.music_heard(stream.owner).muted;
    let live = Surface {
        fill: tokens.accent,
        border: tokens.accent,
        radius: RADIUS_CHIP,
    };
    let picture = Stack::new()
        .id(format!("{id}-picture"))
        .width(FILL)
        .flex(1.0)
        .background(tokens.well.fill)
        .child(
            Column::new()
                .width(FILL)
                .height(FILL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .pointer_events_none()
                .child(icon(
                    if muted { Icon::SpeakerOff } else { Icon::Music },
                    36.0,
                    tokens.text_muted,
                )),
        )
        .child(
            Row::new()
                .absolute(12.0, 12.0, FILL, 22.0)
                .pointer_events_none()
                .child(
                    surfaced!(
                        Row::new()
                            .height(22.0)
                            .padding_horizontal(8.0)
                            .spacing(5.0)
                            .align_items(Alignment::Center),
                        live
                    )
                    .child(text(
                        TextRole::CaptionStrong,
                        tokens.on_accent,
                        msg::common_live(),
                    )),
                ),
        );
    let owner_line = Row::new()
        .width(FILL)
        .height(TILE_OWNER_LINE)
        .padding_horizontal(12.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(avatar(tokens, &owner.avatar, AvatarLook::plain(28.0)))
        .child(
            Column::new()
                .flex(1.0)
                .flex_shrink(1.0)
                .spacing(1.0)
                .child(
                    text(TextRole::Label, tokens.text, &owner.name)
                        .text_overflow(TextOverflow::Elipsis),
                )
                .child(
                    text(
                        TextRole::Caption,
                        tokens.text_muted,
                        if muted {
                            msg::music_sharing_muted()
                        } else {
                            msg::music_sharing()
                        },
                    )
                    .id(format!("{id}-caption"))
                    .text_overflow(TextOverflow::Elipsis),
                ),
        );
    let footer = Column::new()
        .width(FILL)
        .child(owner_line)
        .child(tile_controls(tokens, model, id, stream, own));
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
