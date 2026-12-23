//! The diagnostics: the card of a watched stream, the card of a share of
//! the user, and the overlay that shows the session as a whole.
//!
//! All three are built from the same parts: [`group`]s of readings (a name
//! on the left, what it reads on the right, in the monospaced face so that
//! digits stand under digits), [`graph`]s over the last minute, a line
//! about the health of what is shown, and the last freezes.
//!
//! - **The card of a stream** lies on the picture of the stream view, at
//!   its top right ([`stream_card`]): two columns, the graphs on the left.
//!   A share of the user has the same card with what is sent in place of
//!   what arrives.
//! - **The card of a share** also opens over the tiles of the room, from
//!   the button on the tile of the share ([`share_button`],
//!   [`over_stage`]): the one who shares does not have to open their own
//!   stream to read it.
//! - **The overlay** lies over the window, under its title bar on the
//!   right ([`DiagnosticsOverlay`]), while "Show overlay" of the App page
//!   is on; the hotkey turns the same switch. It takes no input, so that
//!   what is under it stays usable: only its close button does, and that
//!   turns the switch off.
//!
//! A graph is a row of bars, one a second: what the toolkit draws
//! everywhere else, in the accent of the light. A second in which the
//! stream froze has its bar in the colour of a warning.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Rect, Row, ScrollVertical, Spacer, Stack},
    layout::{
        Alignment,
        layout_kind::{Justify, ShrinkLimit},
    },
    node::{CursorIcon, Element, HitTestBehavior, color::Color},
};

use super::{
    control::Named,
    icon::{Icon, icon},
    icon_button, layer_host,
    surface::{FILL, glass, scrollbar, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{
        AppSwitch, FreezeKind, FreezeLine, GRAPH_FULL, GRAPH_SAMPLES, Graph, Health, Overlay,
        Reading, ReadingGroup, RoomStream, SpeakerRow, StreamCard, StreamLine, StreamSource,
    },
    msg,
    theme::{
        Animated, Enter, Exit, Glass, Surface, TextRole, Tokens,
        metrics::{PANEL_GAP, TITLE_BAR_HEIGHT},
        tokens::{RADIUS_BLOCK, RADIUS_CHIP, RADIUS_MENU},
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// Width of a bar of a graph and the gap to the next one.
const BAR: f32 = 3.0;
const BAR_GAP: f32 = 1.0;
/// Width of a graph of [`GRAPH_SAMPLES`] bars and of the column they are in.
const COLUMN: f32 = GRAPH_SAMPLES as f32 * (BAR + BAR_GAP) - BAR_GAP;
/// Width of the column beside it, whose readings are the longest.
const READINGS: f32 = 257.0;
/// Height of the bars of a graph, of the line above them, and of a graph
/// with the room under it.
const GRAPH_BARS: f32 = 28.0;
const GRAPH_HEADING: f32 = 16.0;
const GRAPH: f32 = GRAPH_HEADING + GRAPH_BARS + 6.0;
/// Height of a reading and of the title of a group.
const ROW: f32 = 17.0;
const TITLE: f32 = 20.0;
/// Room between two groups, and between the two columns.
const GROUP_GAP: f32 = 8.0;
const COLUMN_GAP: f32 = 12.0;
/// Padding of a card and of the overlay.
const PADDING: f32 = 12.0;
/// Height of the header of a card.
const HEADER: f32 = 20.0;
/// Width of a card.
pub(crate) const CARD_WIDTH: f32 = COLUMN + COLUMN_GAP + READINGS + PADDING * 2.0;
/// Distance of the card of a share from the edge of the stage.
const INSET: f32 = 12.0;
/// Distance of the overlay from the edge of the window.
const OVERLAY_MARGIN: f32 = 8.0;
/// The most people and streams the overlay lists; the rest is counted in
/// one line.
pub const OVERLAY_MAX_SPEAKERS: usize = 8;
pub const OVERLAY_MAX_STREAMS: usize = 6;
/// Widths of the number columns of the list of voices.
const SPEAKER_CELL: f32 = 66.0;
/// How many lines a stream takes in the overlay.
const STREAM_ROWS: f32 = 2.0;
/// The dot before the name of a stream, and the gap after it.
const STREAM_DOT: f32 = 6.0;
const STREAM_DOT_GAP: f32 = 8.0;

/// One reading: its name on the left, what it reads on the right. The
/// value has the id `{id}-{group}-{key}`.
fn reading(tokens: &Tokens, id: &str, group: &str, reading: &Reading) -> Row {
    Row::new()
        .width(FILL)
        .height(ROW)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Code, tokens.text_muted, reading.label))
        .child(Spacer::new().flex(1.0))
        .child(
            text(TextRole::Code, tokens.text, &reading.value)
                .id(format!("{id}-{group}-{}", reading.key)),
        )
}

/// How high a group is drawn.
fn group_height(group: &ReadingGroup) -> f32 {
    TITLE + group.rows.len() as f32 * ROW
}

/// A group of readings under its title.
fn group(tokens: &Tokens, id: &str, shown: &ReadingGroup) -> Column {
    let mut column = Column::new()
        .id(format!("{id}-{}", shown.key))
        .width(FILL)
        .height(group_height(shown))
        .child(
            Row::new()
                .width(FILL)
                .height(TITLE)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::CaptionStrong,
                    tokens.text_secondary,
                    shown.title,
                )),
        );
    for row in &shown.rows {
        column = column.child(reading(tokens, id, shown.key, row));
    }
    column
}

/// How high the bar of a sample is drawn: at least a pixel, so that a
/// second with nothing in it still shows that it was sampled.
fn bar_height(sample: u16) -> f32 {
    (f32::from(sample.min(GRAPH_FULL)) / f32::from(GRAPH_FULL) * GRAPH_BARS)
        .round()
        .max(1.0)
}

/// A value over the last minute: its name, what the full height stands
/// for, what it reads now, and a bar a second, the newest on the right.
/// The graph has the id `{id}-graph-{key}`, its bars
/// `{id}-graph-{key}-bar-{n}` from the oldest.
fn graph(tokens: &Tokens, id: &str, shown: &Graph) -> Column {
    let id = format!("{id}-graph-{}", shown.key);
    let mut bars = surfaced!(
        Row::new()
            .id(format!("{id}-bars"))
            .width(COLUMN)
            .height(GRAPH_BARS)
            .spacing(BAR_GAP)
            .align_items(Alignment::End)
            .justify(Justify::End)
            .clip(),
        Surface {
            radius: 2.0,
            border: Color::new(0, 0, 0, 0),
            ..tokens.well
        }
    );
    // Never more than a minute, whatever the state holds.
    let skipped = shown.samples.len().saturating_sub(GRAPH_SAMPLES);
    for (index, sample) in shown.samples.iter().enumerate().skip(skipped) {
        let marked = shown.marks.get(index).copied().unwrap_or(false);
        let color = if marked {
            tokens.danger_label
        } else {
            tokens.accent
        };
        let bar = Rect::new(BAR, bar_height(*sample))
            .id(format!("{id}-bar-{}", index - skipped))
            .background(color);
        bars = bars.child(if marked { bar.class("marked") } else { bar });
    }
    Column::new()
        .id(id.clone())
        .width(COLUMN)
        .height(GRAPH)
        .child(
            Row::new()
                .width(FILL)
                .height(GRAPH_HEADING)
                .spacing(6.0)
                .align_items(Alignment::Center)
                .child(text(TextRole::Code, tokens.text_muted, shown.label))
                .child(text(TextRole::Micro, tokens.text_faint, &shown.top).id(format!("{id}-top")))
                .child(Spacer::new().flex(1.0))
                .child(text(TextRole::Code, tokens.text, &shown.now).id(format!("{id}-now"))),
        )
        .child(bars)
}

/// The colour of a freeze line, by what the freeze was.
const fn freeze_color(tokens: &Tokens, kind: FreezeKind) -> Color {
    match kind {
        FreezeKind::Sender => tokens.text_muted,
        FreezeKind::Network => tokens.idle,
        FreezeKind::Lost => tokens.danger_label,
        FreezeKind::Decode => tokens.accent_text,
    }
}

/// One freeze of the last minute.
fn freeze_line(tokens: &Tokens, id: &str, index: usize, line: &FreezeLine) -> Row {
    Row::new()
        .width(FILL)
        .height(ROW)
        .align_items(Alignment::Center)
        .child(
            text(TextRole::Code, freeze_color(tokens, line.kind), &line.text)
                .id(format!("{id}-freeze-{index}")),
        )
}

/// The header of a card: its name and the button that closes it, over which
/// the pointer is `pointer`.
fn header(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    title: &str,
    (close, pointer): (Command, CursorIcon),
) -> Row {
    Row::new()
        .width(FILL)
        .height(HEADER)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(icon(Icon::Speaking, 14.0, tokens.accent))
        .child(text(TextRole::LabelStrong, tokens.text, title).id(format!("{id}-title")))
        .child(Spacer::new().flex(1.0))
        .child(
            icon_button(
                tokens,
                Icon::Close,
                12.0,
                tokens.text_muted,
                (20.0, 20.0),
                RADIUS_CHIP,
                tokens.row_hover.fill,
            )
            .id(format!("{id}-close"))
            .cursor(pointer)
            .on_click(model.command(close))
            .named(msg::common_close()),
        )
}

/// The dot in front of the summary of a card.
const fn health_color(tokens: &Tokens, health: Health) -> Color {
    match health {
        Health::Good => tokens.online,
        Health::Fair => tokens.idle,
        Health::Bad => tokens.danger_label,
    }
}

/// The two columns of a card: the graphs and the first groups on the
/// left, the rest on the right, so that the two are about as high. Where
/// the card has the width of one column only (`one`), the right one comes
/// under the left one.
fn columns(tokens: &Tokens, id: &str, card: &StreamCard, one: bool) -> Element {
    let graphs = card.graphs.len() as f32 * GRAPH;
    let total: f32 = graphs
        + card
            .groups
            .iter()
            .map(|group| group_height(group) + GROUP_GAP)
            .sum::<f32>();
    let mut left = Column::new().spacing(GROUP_GAP);
    left = left.width(if one { READINGS } else { COLUMN });
    let mut right = Column::new().width(READINGS).spacing(GROUP_GAP);
    let mut graph_column = Column::new().width(COLUMN);
    for shown in &card.graphs {
        graph_column = graph_column.child(graph(tokens, id, shown));
    }
    if !card.graphs.is_empty() {
        left = left.child(graph_column);
    }
    // The first groups go to the right until it holds half of everything;
    // the ones after them go under the graphs, in their order.
    let mut right_height = 0.0;
    let mut right_full = false;
    for shown in &card.groups {
        let height = group_height(shown) + GROUP_GAP;
        right_full |= right_height > 0.0 && right_height + height / 2.0 > total / 2.0;
        if right_full {
            left = left.child(group(tokens, id, shown));
        } else {
            right = right.child(group(tokens, id, shown));
            right_height += height;
        }
    }
    if one {
        return Column::new()
            .width(FILL)
            .spacing(GROUP_GAP)
            .child(left)
            .child(right)
            .into();
    }
    Row::new()
        .width(FILL)
        .spacing(COLUMN_GAP)
        .align_items(Alignment::Start)
        .child(left)
        .child(right)
        .into()
}

/// A diagnostics card: the header, the two columns, the line about how
/// the stream is doing, its last freezes, and under them `note`, which
/// for a share of the user says what holds it back, on as many lines as
/// it takes. `id` names the card and everything in it.
///
/// `room` is what the card may take of what it lies over. Narrower than
/// its two columns, it has one; lower than what it shows, the card keeps
/// its header and what is under it scrolls.
fn card(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    shown: &StreamCard,
    note: &str,
    (close, pointer, room): (Command, CursorIcon, (f32, f32)),
) -> Column {
    let one = room.0 < CARD_WIDTH;
    let width = CARD_WIDTH - if one { COLUMN + COLUMN_GAP } else { 0.0 };
    let mut column = Column::new()
        .width(FILL)
        .child(columns(tokens, id, shown, one))
        .child(Spacer::new().height(8.0))
        .child(Rect::new(FILL, 1.0).background(tokens.hairline))
        .child(Spacer::new().height(8.0))
        .child(
            Row::new()
                .height(16.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(
                    Rect::new(6.0, 6.0)
                        .rounded(3.0)
                        .background(health_color(tokens, shown.health)),
                )
                .child(
                    text(TextRole::Caption, tokens.text_secondary, &shown.summary)
                        .id(format!("{id}-summary")),
                ),
        );
    for (index, line) in shown
        .freezes
        .iter()
        .take(StreamCard::MAX_FREEZES)
        .enumerate()
    {
        column = column.child(freeze_line(tokens, id, index, line));
    }
    if !note.is_empty() {
        column = column.child(Spacer::new().height(6.0)).child(
            paragraph(TextRole::Caption, tokens.text_secondary, note)
                .id(format!("{id}-note"))
                .width(FILL),
        );
    }
    let under = (room.1 - PADDING * 2.0 - HEADER - 8.0).max(ROW);
    surfaced!(
        // What is under the card is blurred: the text of a tile or the
        // picture of a stream is not read through its numbers.
        Column::new()
            .id(id)
            .width(width)
            .padding(PADDING)
            .backdrop_blur(tokens.menu.backdrop_blur),
        Surface {
            radius: RADIUS_BLOCK,
            ..tokens.overlay_panel
        }
    )
    .child(header(
        tokens,
        model,
        id,
        msg::diagnostics_title(),
        (close, pointer),
    ))
    .child(Spacer::new().height(8.0))
    .child(
        ScrollVertical::new(column)
            .id(format!("{id}-scroll"))
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .max_height(under),
    )
}

/// The diagnostics card of the stream in the stream view, while it is
/// open: `None` until the first numbers of it are there. `note` is what
/// holds a share of the user back ([`RoomStream::note`]), and `pointer` the
/// pointer over its button: none while a stream on the whole screen hides
/// it.
///
/// `room` is what the picture leaves the card: see [`card`].
pub(crate) fn stream_card(
    tokens: &Tokens,
    model: &ShellModel,
    note: &str,
    room: (f32, f32),
    pointer: CursorIcon,
) -> Option<Column> {
    let shown = model.diagnostics().stream?;
    Some(card(
        tokens,
        model,
        "stream-diagnostics",
        &shown,
        note,
        (Command::SetStreamDiagnostics(false), pointer, room),
    ))
}

/// The button on the tile of a share of the user that opens its
/// diagnostics card over the room, lit while that card is open. `None`
/// for the stream of somebody else: their card is in the stream view.
/// `id` is the id of the tile.
pub(crate) fn share_button(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    stream: &RoomStream,
) -> Option<Element> {
    if model.me().user != stream.owner || stream.source == StreamSource::Music {
        return None;
    }
    let open = model
        .diagnostics()
        .share
        .is_some_and(|share| share.source == stream.source);
    let (surface, color) = if open {
        (tokens.control_lit, tokens.accent)
    } else {
        (tokens.overlay_chip, tokens.text)
    };
    let button = surfaced!(
        icon_button(
            tokens,
            Icon::Speaking,
            14.0,
            color,
            (28.0, 28.0),
            RADIUS_CHIP,
            tokens.control_hover.fill,
        )
        .id(format!("{id}-diagnostics"))
        .on_click(model.command(Command::SetShareDiagnostics(
            (!open).then_some(stream.source)
        ))),
        Surface {
            radius: RADIUS_CHIP,
            ..surface
        }
    );
    let button = if open { button.class("on") } else { button };
    Some(button.named(msg::control_diagnostics()))
}

/// [`share_button`] where the tile of a stream has its buttons: at the top
/// right of its picture, left of the one that opens the stream. A press
/// beside it reaches what is under the row it stands in.
pub(crate) fn share_button_on_picture(
    tokens: &Tokens,
    model: &ShellModel,
    id: &str,
    stream: &RoomStream,
) -> Option<Row> {
    let button = share_button(tokens, model, id, stream)?;
    Some(
        Row::new()
            .absolute(0.0, 12.0, FILL, 28.0)
            // The button that opens the stream, and the room between.
            .padding_right(12.0 + 28.0 + 8.0)
            .justify(Justify::End)
            .hit_test(HitTestBehavior::ContentOnly)
            .child(button),
    )
}

/// The stage of the room with the card of a share of the user over it,
/// at its top right, while that card is open. Without it the stage is as
/// it was. A press beside the card reaches the tiles under it. `size` is
/// the size of the stage.
pub(crate) fn over_stage(
    tokens: &Tokens,
    model: &ShellModel,
    stage: impl Into<Element>,
    size: (f32, f32),
) -> Stack {
    let inset = INSET + PADDING;
    let room = (size.0 - 2.0 * inset, size.1 - 2.0 * inset);
    let stack = Stack::new().width(FILL).flex(1.0).child(stage);
    let Some(share) = model.diagnostics().share else {
        return stack;
    };
    let note = model
        .me()
        .room
        .and_then(|own| {
            model
                .voice_rooms()
                .into_iter()
                .find(|room| room.id == own.id)
        })
        .and_then(|room| {
            let me = model.me().user;
            room.streams
                .into_iter()
                .find(|stream| stream.owner == me && stream.source == share.source)
        })
        .map(|stream| stream.note)
        .unwrap_or_default();
    stack.child(
        Row::new()
            .id("share-diagnostics-layer")
            .width(FILL)
            .height(FILL)
            .padding(inset)
            .align_items(Alignment::Start)
            .justify(Justify::End)
            .hit_test(HitTestBehavior::ContentOnly)
            .child(card(
                tokens,
                model,
                "share-diagnostics",
                &share.card,
                &note,
                (
                    Command::SetShareDiagnostics(None),
                    CursorIcon::Pointer,
                    room,
                ),
            )),
    )
}

/// The head of the list of voices.
fn speakers_head(tokens: &Tokens) -> Row {
    let cell = |label: &str| {
        Row::new()
            .width(SPEAKER_CELL)
            .justify(Justify::End)
            .child(text(TextRole::Code, tokens.text_muted, label))
    };
    Row::new()
        .width(FILL)
        .height(ROW)
        .align_items(Alignment::Center)
        .child(text(
            TextRole::CaptionStrong,
            tokens.text_secondary,
            msg::diagnostics_voices(),
        ))
        .child(Spacer::new().flex(1.0))
        .child(cell(msg::diagnostics_column_packets()))
        .child(cell(msg::diagnostics_column_lost()))
        .child(cell(msg::diagnostics_column_concealed()))
        .child(cell(msg::diagnostics_column_late()))
        .child(cell(msg::diagnostics_column_buffer()))
}

/// Somebody the user hears.
fn speaker_row(tokens: &Tokens, speaker: &SpeakerRow) -> Row {
    let id = format!("diagnostics-overlay-voice-{}", speaker.user.0);
    let cell = |key: &str, value: &str| {
        Row::new()
            .width(SPEAKER_CELL)
            .justify(Justify::End)
            .child(text(TextRole::Code, tokens.text, value).id(format!("{id}-{key}")))
    };
    Row::new()
        .id(id.clone())
        .width(FILL)
        .height(ROW)
        .align_items(Alignment::Center)
        .child(text(TextRole::Code, tokens.text_muted, &speaker.name).id(format!("{id}-name")))
        .child(Spacer::new().flex(1.0))
        .child(cell("packets", &speaker.packets))
        .child(cell("lost", &speaker.lost))
        .child(cell("concealed", &speaker.concealed))
        .child(cell("late", &speaker.late))
        .child(cell("buffer", &speaker.buffer))
}

/// A stream the session sends or receives: whose it is and in what
/// format, and under them how it goes. Two lines, so that neither is
/// wider than the overlay.
fn stream_line(tokens: &Tokens, index: usize, line: &StreamLine) -> Column {
    let id = format!("diagnostics-overlay-stream-{index}");
    let dot = if line.frozen {
        tokens.danger_label
    } else if line.own {
        tokens.accent
    } else {
        tokens.online
    };
    let lines = Column::new()
        .id(id.clone())
        .width(FILL)
        .height(STREAM_ROWS * ROW)
        .child(
            Row::new()
                .width(FILL)
                .height(ROW)
                .spacing(STREAM_DOT_GAP)
                .align_items(Alignment::Center)
                .child(
                    Rect::new(STREAM_DOT, STREAM_DOT)
                        .rounded(STREAM_DOT / 2.0)
                        .background(dot),
                )
                .child(text(TextRole::Code, tokens.text, &line.name).id(format!("{id}-name")))
                .child(Spacer::new().flex(1.0))
                .child(
                    text(TextRole::Code, tokens.text_muted, &line.format)
                        .id(format!("{id}-format")),
                ),
        )
        .child(
            Row::new()
                .width(FILL)
                .height(ROW)
                .align_items(Alignment::Center)
                .child(Spacer::new().width(STREAM_DOT + STREAM_DOT_GAP))
                .child(
                    text(TextRole::Code, tokens.text_muted, &line.text).id(format!("{id}-text")),
                ),
        );
    if line.frozen {
        lines.class("frozen")
    } else {
        lines
    }
}

/// A line of the overlay that says how many more there are than it lists.
fn more_line(tokens: &Tokens, id: &str, line: &str) -> Row {
    Row::new()
        .width(FILL)
        .height(ROW)
        .align_items(Alignment::Center)
        .child(text(TextRole::Code, tokens.text_faint, line).id(id))
}

/// The title of a part of the overlay that is no group of readings.
fn part_title(tokens: &Tokens, title: &str) -> Row {
    Row::new()
        .width(FILL)
        .height(TITLE)
        .align_items(Alignment::Center)
        .child(text(TextRole::CaptionStrong, tokens.text_secondary, title))
}

/// How high the overlay is drawn for what it shows.
fn overlay_height(overlay: &Overlay) -> f32 {
    let left = group_height(&overlay.connection)
        + GROUP_GAP
        + group_height(&overlay.server)
        + GROUP_GAP
        + group_height(&overlay.process);
    let right = overlay.graphs.len() as f32 * GRAPH
        + group_height(&overlay.microphone)
        + GROUP_GAP
        + group_height(&overlay.voice);
    let listed = |len: usize, max: usize| len.min(max) as f32 + if len > max { 1.0 } else { 0.0 };
    let speakers = if overlay.speakers.is_empty() {
        0.0
    } else {
        GROUP_GAP + ROW * (1.0 + listed(overlay.speakers.len(), OVERLAY_MAX_SPEAKERS))
    };
    let streams = if overlay.streams.is_empty() {
        0.0
    } else {
        let shown = overlay.streams.len().min(OVERLAY_MAX_STREAMS) as f32;
        let more = if overlay.streams.len() > OVERLAY_MAX_STREAMS {
            1.0
        } else {
            0.0
        };
        GROUP_GAP + TITLE + ROW * (STREAM_ROWS * shown + more)
    };
    let freezes = if overlay.freezes.is_empty() {
        0.0
    } else {
        GROUP_GAP + TITLE + ROW * overlay.freezes.len().min(Overlay::MAX_FREEZES) as f32
    };
    PADDING * 2.0 + HEADER + 8.0 + left.max(right) + speakers + streams + freezes
}

/// What the overlay shows, under its header: its parts from the top.
///
/// The overlay takes no input, so it cannot scroll: in a window too low
/// for all of it, whole parts give way from the bottom (the freezes, then
/// the streams, then the voices), and what is shown is shown whole.
fn overlay_parts(tokens: &Tokens, overlay: &Overlay) -> Vec<Element> {
    // A part that gives way: the higher `rank`, the sooner.
    let gives_way = |part: Column, rank: i32| -> Element {
        part.flex_shrink(1.0)
            .shrink_order(-rank)
            .shrink_limit(ShrinkLimit::Drop)
            .pointer_events_none()
            .into()
    };
    const ID: &str = "diagnostics-overlay";
    let mut right = Column::new().width(COLUMN);
    for shown in &overlay.graphs {
        right = right.child(graph(tokens, ID, shown));
    }
    let right = right
        .child(group(tokens, ID, &overlay.microphone))
        .child(Spacer::new().height(GROUP_GAP))
        .child(group(tokens, ID, &overlay.voice));
    let left = Column::new()
        .width(COLUMN)
        .spacing(GROUP_GAP)
        .child(group(tokens, ID, &overlay.connection))
        .child(group(tokens, ID, &overlay.server))
        .child(group(tokens, ID, &overlay.process));
    let mut body: Vec<Element> = vec![
        Row::new()
            .width(FILL)
            .spacing(COLUMN_GAP)
            .align_items(Alignment::Start)
            .pointer_events_none()
            .child(left)
            .child(right)
            .into(),
    ];
    if !overlay.speakers.is_empty() {
        let mut voices = Column::new()
            .id("diagnostics-overlay-voices")
            .width(FILL)
            .child(speakers_head(tokens));
        for speaker in overlay.speakers.iter().take(OVERLAY_MAX_SPEAKERS) {
            voices = voices.child(speaker_row(tokens, speaker));
        }
        if overlay.speakers.len() > OVERLAY_MAX_SPEAKERS {
            voices = voices.child(more_line(
                tokens,
                "diagnostics-overlay-voices-more",
                &msg::diagnostics_more_voices(overlay.speakers.len() - OVERLAY_MAX_SPEAKERS),
            ));
        }
        body.push(gives_way(voices, 1));
    }
    if !overlay.streams.is_empty() {
        let mut streams = Column::new()
            .id("diagnostics-overlay-streams")
            .width(FILL)
            .child(part_title(tokens, msg::diagnostics_streams()));
        for (index, line) in overlay.streams.iter().take(OVERLAY_MAX_STREAMS).enumerate() {
            streams = streams.child(stream_line(tokens, index, line));
        }
        if overlay.streams.len() > OVERLAY_MAX_STREAMS {
            streams = streams.child(more_line(
                tokens,
                "diagnostics-overlay-streams-more",
                &msg::diagnostics_more_streams(overlay.streams.len() - OVERLAY_MAX_STREAMS),
            ));
        }
        body.push(gives_way(streams, 2));
    }
    if !overlay.freezes.is_empty() {
        let mut freezes = Column::new()
            .id("diagnostics-overlay-freezes")
            .width(FILL)
            .child(part_title(tokens, msg::diagnostics_recent_freezes()));
        for (index, line) in overlay
            .freezes
            .iter()
            .take(Overlay::MAX_FREEZES)
            .enumerate()
        {
            freezes = freezes.child(freeze_line(tokens, ID, index, line));
        }
        body.push(gives_way(freezes, 3));
    }
    body
}

/// The overlay: the session as a whole, over the window.
///
/// Mounted by the shell while [`ShellModel::diagnostics_overlay_shown`]
/// holds. It lies under the title bar at the right edge, as high as what
/// it shows and never higher than the window, and takes no input but on
/// its close button, which turns "Show overlay" off.
pub(crate) struct DiagnosticsOverlay;

impl Component for DiagnosticsOverlay {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        const ID: &str = "diagnostics-overlay";
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let window = ctx.window();
        let (window_width, window_height) = (window.logical_width(), window.logical_height());
        let overlay = model
            .diagnostics_overlay_shown()
            .then(|| model.diagnostics().overlay)
            .flatten();
        let Some(overlay) = overlay else {
            // Closed: the overlay that was open leaves from the host.
            return layer_host(None);
        };
        let top = TITLE_BAR_HEIGHT + OVERLAY_MARGIN;
        let width = CARD_WIDTH.min((window_width - 2.0 * PANEL_GAP).max(0.0));
        let height = overlay_height(&overlay).min((window_height - top - PANEL_GAP).max(0.0));
        let close = Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, false);
        // Only the close button takes a press: the header lets presses
        // through to its children, the rest of the overlay lets them
        // through to what is under it.
        let header = header(
            &tokens,
            &model,
            ID,
            msg::diagnostics_title(),
            (close, CursorIcon::Pointer),
        )
        .hit_test(HitTestBehavior::ContentOnly);
        let content = Column::new()
            .width(FILL)
            .height(FILL)
            .padding(PADDING)
            .spacing(GROUP_GAP)
            .clip()
            .hit_test(HitTestBehavior::ContentOnly)
            .child(header)
            .with_children(overlay_parts(&tokens, &overlay));
        let card = glass(
            &Glass {
                radius: RADIUS_MENU,
                ..tokens.menu
            },
            content,
        )
        .id(ID)
        .absolute(
            (window_width - width - PANEL_GAP).max(0.0),
            top,
            width,
            height,
        )
        .hit_test(HitTestBehavior::ContentOnly)
        .entering(tokens.motion, Enter::MenuBelow)
        .leaving(tokens.motion, Exit::MenuBelow);
        layer_host(Some(card.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_as_high_as_its_share_and_never_nothing() {
        assert!((bar_height(0) - 1.0).abs() < f32::EPSILON);
        assert!((bar_height(GRAPH_FULL) - GRAPH_BARS).abs() < f32::EPSILON);
        assert!((bar_height(GRAPH_FULL / 2) - GRAPH_BARS / 2.0).abs() < f32::EPSILON);
        // A sample beyond the full height is drawn at the full height.
        assert!((bar_height(u16::MAX) - GRAPH_BARS).abs() < f32::EPSILON);
    }

    #[test]
    fn a_column_is_as_wide_as_a_minute_of_bars() {
        assert!((COLUMN - 239.0).abs() < f32::EPSILON);
        assert!((CARD_WIDTH - 532.0).abs() < f32::EPSILON);
    }
}
