//! The first run, in place of the views: "Create your identity" next to
//! what an identity is, "Restore your identity", and "Save your recovery
//! phrase" for a key that was just made on this device.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Row, ScrollVertical, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, color::Color, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Named, Off, Role, Said, control, filled, stop},
    enter_does,
    icon::{Icon, icon},
    party_settings::{BUTTON, Tall, plain_button, primary_button},
    settings::check_mark,
    settings_voice::{field_label, radio_mark},
    surface::{FILL, glass, scrollbar, sentence, surfaced},
    swapped, tokens,
};
use crate::{
    commands::Command,
    model::{
        Avatar, BackupPhrase, CreateIdentity, KeyHome, Onboarding, PHRASE_WORDS, RestoreIdentity,
        RestoreMethod,
    },
    msg,
    theme::{
        Animated, Enter, Surface, TextRole, Tokens,
        metrics::TITLE_BAR_HEIGHT,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

const TRANSPARENT: Color = Color::new(0, 0, 0, 0);
/// Space under the step, so that it sits in the middle of the window and
/// not of what is left under the title bar.
const LIFT: f32 = 40.0;
/// Width of the card of "Create your identity", and of the other two.
const CREATE_WIDTH: f32 = 460.0;
const CARD_WIDTH: f32 = 540.0;
/// Where the words about an identity start in a window of the size the
/// design is drawn at, and how wide they run.
const WELCOME_LEFT: f32 = 156.0;
const WELCOME_WIDTH: f32 = 470.0;
/// Space between the card of "Create your identity" and the window edge
/// there, and between the words and the card.
const CREATE_RIGHT: f32 = 152.0;
const CREATE_BETWEEN: f32 = 202.0;
/// The least each of the three spaces is: what they are at the smallest
/// window, where the words and the card just stand side by side.
const CREATE_SPACE_LEAST: f32 = 24.0;
/// The widest the words and the card stand apart: on a wide monitor the
/// two stay one thing in the middle of the window.
const CREATE_MOST: f32 = 1680.0;
/// Space above and below a card that is higher than the window, where the
/// step scrolls.
const SCROLL_MARGIN: f32 = 16.0;
/// The least of the middle of a card that shows while it scrolls.
const BODY_LEAST: f32 = 160.0;
/// What the middle of a card leaves free at its right for the bar it
/// scrolls with.
const BODY_GUTTER: f32 = 12.0;
/// The height of the window from which a step is lifted above the middle:
/// by what the window has over it, up to `LIFT`.
const LIFT_FROM: f32 = 780.0;
const FIELD: f32 = 40.0;
/// A way to keep or to bring back a key, as a card with a radio mark.
const CHOICE: f32 = 62.0;
/// A word of a recovery phrase in its box, and the space between boxes.
const WORD: f32 = 36.0;
const WORD_GAP: f32 = 8.0;
const WORD_ROWS: usize = 4;
pub(crate) const WORDS_HEIGHT: f32 = WORD * WORD_ROWS as f32 + WORD_GAP * (WORD_ROWS as f32 - 1.0);

/// The step the first run is on. The shell mounts it in place of a view.
pub(crate) struct OnboardingView;

impl Component for OnboardingView {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        // What the window has under its title bar. A step stands in the
        // middle of it; a step that is higher scrolls in it, so that the
        // top of its card and its button can both be reached.
        // A window with height to spare has the step a little above its
        // middle; a low one needs all of its height for the step.
        let window = ctx.window().logical_height();
        let lift = (window - LIFT_FROM).clamp(0.0, LIFT);
        let room = (window - TITLE_BAR_HEIGHT - lift).max(0.0);
        let (key, step): (&str, Element) = match model.onboarding() {
            // The three spaces share what the words and the card leave of
            // the width, in the proportion they are drawn with.
            Some(Onboarding::Create(create)) => (
                "create",
                centred(
                    &tokens,
                    Row::new()
                        .flex(1.0)
                        .max_width(CREATE_MOST)
                        .align_items(Alignment::Center)
                        .child(space(WELCOME_LEFT))
                        .child(welcome(&tokens))
                        .child(space(CREATE_BETWEEN))
                        .child(create_card(&tokens, &model, &create, room))
                        .child(space(CREATE_RIGHT)),
                    room,
                ),
            ),
            Some(Onboarding::Restore(restore)) => (
                "restore",
                centred(&tokens, restore_card(&tokens, &model, &restore, room), room),
            ),
            Some(Onboarding::Backup(backup)) => (
                "backup",
                centred(&tokens, backup_card(&tokens, &model, &backup, room), room),
            ),
            // Closed between two state updates: nothing to draw.
            None => ("none", Spacer::new().into()),
        };
        // A step comes in over the one before it, as a view does.
        Column::new()
            .id("onboarding")
            .width(FILL)
            .height(FILL)
            .padding_bottom(lift)
            .child(swapped(tokens.motion, key, Enter::View, step))
    }
}

/// One of the spaces around the words and the card of the first step: it
/// takes its share (`design`, what it is in the window the design is
/// drawn at) of what the two leave.
fn space(design: f32) -> Spacer {
    Spacer::new().flex(design).min_width(CREATE_SPACE_LEAST)
}

/// A step alone in the middle of what the window has (`room` high), and
/// scrolled in it where it is higher.
fn centred(tokens: &Tokens, step: impl Into<Element>, room: f32) -> Element {
    ScrollVertical::new(
        Row::new()
            .width(FILL)
            .min_height(room)
            .padding_vertical(SCROLL_MARGIN)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            // The shadow of the card reaches past the row.
            .overflow_visible()
            .child(step),
    )
    .scrollbar(scrollbar(tokens))
    .width(FILL)
    .height(FILL)
    .into()
}

/// The card of a step: `head`, `body` and `foot` under each other. In a
/// window too low for all of it (`room` is what the window has under its
/// title bar) the head and the foot stay and the body scrolls between
/// them: the title of a step and its buttons are always in sight.
/// `padding` is that of the card: top, sides, bottom.
fn step_card(
    tokens: &Tokens,
    (id, width): (&'static str, f32),
    padding: (f32, f32, f32),
    [head, body, foot]: [Tall; 3],
    room: f32,
) -> Stack {
    let (head, head_height) = head.finish();
    let (body, body_height) = body.finish();
    let (foot, foot_height) = foot.finish();
    let fixed = padding.0 + padding.2 + head_height + foot_height;
    let limit = room - 2.0 * SCROLL_MARGIN;
    let scrolls = fixed + body_height > limit;
    let (body, height): (Element, f32) = if !scrolls {
        (body.into(), fixed + body_height)
    } else {
        // A window that has no room for the least of the body either
        // scrolls the whole card, as `centred` lays it out.
        let shown = (limit - fixed).max(BODY_LEAST).min(body_height);
        (
            ScrollVertical::new(body.padding_right(BODY_GUTTER))
                .id(format!("{id}-scroll"))
                .scrollbar(scrollbar(tokens))
                .width(FILL)
                .flex(1.0)
                .into(),
            fixed + shown,
        )
    };
    let around = Padding::horizontal(padding.1);
    let content = Column::new()
        .width(FILL)
        .height(FILL)
        .padding_custom(around.top(padding.0).bottom(padding.2))
        .child(head)
        .child(body)
        .child(foot);
    let card = glass(&tokens.panel_reading, content).id(id).width(width);
    // A sentence of the head may take one line more than in English: the
    // card grows by it, or the body that scrolls gives it the room.
    if scrolls {
        card.height(height)
    } else {
        card.min_height(height)
    }
}

// --- What an identity is ---

fn point(tokens: &Tokens, glyph: Icon, title: &str, line: &str) -> Row {
    Row::new()
        .height(40.0)
        .spacing(14.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .size(40.0, 40.0)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                tokens.control
            )
            .child(icon(glyph, 18.0, tokens.text)),
        )
        .child(
            Column::new()
                .spacing(3.0)
                .child(text(TextRole::Label, tokens.text, title))
                .child(text(TextRole::Caption, tokens.text_muted, line)),
        )
}

/// The words next to "Create your identity".
fn welcome(tokens: &Tokens) -> Column {
    Column::new()
        .id("welcome")
        .width(WELCOME_WIDTH)
        .child(
            Row::new()
                .height(44.0)
                .spacing(12.0)
                .align_items(Alignment::Center)
                .child(
                    Row::new()
                        .size(44.0, 44.0)
                        .align_items(Alignment::Center)
                        .justify(Justify::Center)
                        .rounded(RADIUS_CONTROL)
                        .background(tokens.accent)
                        .child(icon(Icon::Brand, 26.0, tokens.on_accent)),
                )
                .child(text(TextRole::HeadingLarge, tokens.text, crate::l10n::APP)),
        )
        .child(Spacer::new().height(30.0))
        .child(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Control,
                    tokens.accent_text,
                    msg::onboarding_no_sign_up(),
                )),
        )
        .child(Spacer::new().height(14.0))
        .child(
            // Two lines, broken where the sentence turns.
            Column::new()
                .width(FILL)
                .min_height(96.0)
                .child(
                    paragraph(TextRole::Hero, tokens.text, msg::onboarding_hero_first())
                        .width(FILL)
                        .id("welcome-title"),
                )
                .child(
                    paragraph(TextRole::Hero, tokens.text, msg::onboarding_hero_second())
                        .width(FILL),
                ),
        )
        .child(Spacer::new().height(14.0))
        .child(
            paragraph(
                TextRole::Lead,
                tokens.text_secondary,
                msg::onboarding_lead(),
            )
            .width(FILL)
            .min_height(46.0),
        )
        .child(Spacer::new().height(31.0))
        .child(point(
            tokens,
            Icon::Key,
            msg::onboarding_nothing_title(),
            msg::onboarding_nothing(),
        ))
        .child(Spacer::new().height(16.0))
        .child(point(
            tokens,
            Icon::ShieldCheck,
            msg::onboarding_remembers_title(),
            msg::onboarding_remembers(),
        ))
        .child(Spacer::new().height(16.0))
        .child(point(
            tokens,
            Icon::Lifebuoy,
            msg::onboarding_backup_title(),
            msg::onboarding_backup(),
        ))
}

// --- Create ---

/// A small word next to a label: "Recommended", "Optional".
fn note_chip(tokens: &Tokens, word: &str, lit: bool) -> Row {
    let (surface, color) = if lit {
        (tokens.chip_mine, tokens.accent_text)
    } else {
        (tokens.control, tokens.text_muted)
    };
    surfaced!(
        Row::new()
            .height(18.0)
            .padding_horizontal(6.0)
            .align_items(Alignment::Center),
        Surface {
            radius: 6.0,
            ..surface
        }
    )
    .child(text(TextRole::Micro, color, word))
}

/// A choice among a few, as a card: a radio mark, a name with a line under
/// it, and a glyph at the end.
fn choice_card(
    tokens: &Tokens,
    id: String,
    (label, hint, note): (&str, &str, Option<&str>),
    trailing: impl Into<Element>,
    chosen: bool,
    height: f32,
) -> Button {
    let surface = if chosen {
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.block_lit
        }
    } else {
        tokens.card
    };
    let mut name = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, tokens.text, label));
    if let Some(note) = note {
        name = name.child(note_chip(tokens, note, chosen));
    }
    let row = surfaced!(
        control(tokens)
            .radio(chosen)
            .id(id)
            .width(FILL)
            .height(height)
            .padding_horizontal(14.0)
            .spacing(12.0)
            .align_items(Alignment::Center),
        surface
    )
    .child(radio_mark(tokens, chosen))
    .child(
        Column::new()
            .flex(1.0)
            .spacing(3.0)
            .child(name)
            .child(paragraph(TextRole::Caption, tokens.text_muted, hint).width(FILL)),
    )
    .child(trailing);
    if chosen { row.class("current") } else { row }
}

/// The glyph at the end of a choice.
fn choice_glyph(tokens: &Tokens, glyph: Icon, chosen: bool) -> Element {
    icon(
        glyph,
        17.0,
        if chosen {
            tokens.accent
        } else {
            tokens.text_muted
        },
    )
    .into()
}

const fn home_icon(home: KeyHome) -> Icon {
    match home {
        KeyHome::Passkey => Icon::Fingerprint,
        KeyHome::Device => Icon::Laptop,
        KeyHome::HardwareKey => Icon::Key,
    }
}

/// The passkey card holds two lines under its name; the hardware key card
/// has a chip next to its name.
const fn home_height(home: KeyHome) -> f32 {
    match home {
        KeyHome::Passkey => 81.0,
        KeyHome::Device => CHOICE,
        KeyHome::HardwareKey => 65.0,
    }
}

/// "Create your identity": a name, a picture, and where the key lives.
fn create_card(tokens: &Tokens, model: &ShellModel, create: &CreateIdentity, room: f32) -> Stack {
    let submit = model.clone();
    let picture = Avatar::monogram(if create.name.trim().is_empty() {
        "?"
    } else {
        create.name.trim()
    })
    .with_picture(create.picture.clone());
    let picture_row = Row::new()
        .width(FILL)
        .height(64.0)
        .spacing(16.0)
        .align_items(Alignment::Center)
        // lurq clips a container's children to it, and the badge hangs two
        // pixels over the picture, which is as high as this row: without
        // this the row cut the badge's lower edge off.
        .overflow_visible()
        .child(
            // The badge lies beside the button and not in it: what holds a
            // tooltip cuts off what reaches past it.
            Stack::new()
                .size(64.0, 64.0)
                .overflow_visible()
                .pressable()
                .child(
                    stop(tokens)
                        .id("create-picture")
                        .cursor(CursorIcon::Pointer)
                        .size(64.0, 64.0)
                        .rounded(32.0)
                        .on_click(model.command(Command::ChangePicture))
                        .child(avatar(tokens, &picture, AvatarLook::plain(64.0)))
                        .named(msg::onboarding_picture()),
                )
                .child(
                    Row::new()
                        .id("create-picture-badge")
                        .absolute(42.0, 42.0, 24.0, 24.0)
                        .align_items(Alignment::Center)
                        .justify(Justify::Center)
                        .rounded(12.0)
                        .background(tokens.accent)
                        .pointer_events_none()
                        .child(icon(Icon::Photo, 12.0, tokens.on_accent)),
                ),
        )
        .child(
            Column::new()
                .flex(1.0)
                .spacing(5.0)
                .child(
                    Row::new()
                        .spacing(8.0)
                        .align_items(Alignment::Center)
                        .child(text(
                            TextRole::Label,
                            tokens.text,
                            msg::onboarding_picture(),
                        ))
                        .child(note_chip(tokens, msg::onboarding_picture_optional(), false)),
                )
                .child(
                    paragraph(
                        TextRole::Caption,
                        tokens.text_muted,
                        msg::onboarding_picture_hint(),
                    )
                    .width(FILL),
                ),
        );
    let name = surfaced!(
        Row::new()
            .id("create-name")
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(12.0)
            .align_items(Alignment::Center),
        tokens.field
    )
    .child(enter_does(
        text_input(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.onboarding_name_signal(),
        )
        .id("create-name-input")
        .called(msg::onboarding_name_label())
        .placeholder(msg::onboarding_name_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
        move || submit.dispatch(Command::CreateIdentity),
    ));

    let head = Tall::new()
        .push(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    msg::onboarding_step(),
                )),
            16.0,
        )
        .gap(6.0)
        .push(
            Row::new()
                .height(20.0)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::HeadingPage,
                        tokens.text,
                        msg::onboarding_create_title(),
                    )
                    .id("onboarding-title"),
                ),
            20.0,
        )
        .gap(6.0)
        .push(
            sentence(
                16.0,
                paragraph(
                    TextRole::Caption,
                    tokens.text_secondary,
                    msg::onboarding_create_hint(),
                ),
            ),
            16.0,
        )
        .gap(21.0);
    let mut content = Tall::new()
        .push(picture_row, 64.0)
        .gap(19.0)
        .push(field_label(tokens, msg::onboarding_name_label()), 16.0)
        .gap(7.0)
        .push(name, FIELD)
        .gap(5.0)
        .push(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    msg::onboarding_name_hint(),
                )),
            16.0,
        )
        .gap(20.0)
        .push(field_label(tokens, msg::onboarding_key_place()), 16.0);
    let mut homes = Tall::new();
    for home in KeyHome::ALL {
        homes = homes.gap(9.0).push(
            choice_card(
                tokens,
                format!("key-home-{}", home.slug()),
                (home.label(), home.hint(), home.note()),
                choice_glyph(tokens, home_icon(home), home == create.home),
                home == create.home,
                home_height(home),
            )
            .on_click(model.command(Command::SetKeyHome(home))),
            home_height(home),
        );
    }
    content = content.group(homes);
    let can_create = !create.name.trim().is_empty();
    let button = filled(tokens)
        .id("create-identity")
        .width(FILL)
        .height(FIELD)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(RADIUS_CONTROL)
        .opacity(if can_create { 1.0 } else { 0.45 })
        .child(text(
            TextRole::LabelStrong,
            tokens.on_accent,
            msg::onboarding_create(),
        ));
    let button = if can_create {
        button.on_click(model.command(Command::CreateIdentity))
    } else {
        button.off()
    };
    let foot = Tall::new().gap(21.0).push(button, FIELD).gap(14.0).push(
        Row::new()
            .width(FILL)
            .height(16.0)
            .justify(Justify::Center)
            .align_items(Alignment::Center)
            .child(
                control(tokens)
                    .id("create-restore")
                    .on_click(model.command(Command::ShowRestore))
                    .child(text(
                        TextRole::Label,
                        tokens.accent_text,
                        msg::onboarding_have_key(),
                    )),
            ),
        16.0,
    );
    step_card(
        tokens,
        ("create-card", CREATE_WIDTH),
        (28.0, 28.0, 28.0),
        [head, content, foot],
        room,
    )
}

// --- The words of a phrase ---

/// One box of a phrase: its number and its word.
fn word_box(tokens: &Tokens, index: usize, word: Option<&str>, active: bool) -> Row {
    let mut cell = surfaced!(
        Row::new()
            .id(format!("phrase-word-{}", index + 1))
            .flex(1.0)
            .height(WORD)
            .padding_horizontal(10.0)
            .spacing(9.0)
            .align_items(Alignment::Center),
        Surface {
            radius: RADIUS_CHIP,
            ..tokens.field
        }
    )
    .child(text(
        TextRole::Code,
        tokens.text_faint,
        &format!("{:02}", index + 1),
    ));
    if active {
        cell = cell.border_inside(1.5, tokens.accent).class("active");
    }
    match word {
        Some(word) => cell.child(text(TextRole::CodeBody, tokens.text, word)),
        None => cell,
    }
}

/// Twelve boxes in four rows of three. `active` is the box that takes what
/// is typed, where the boxes can be typed into.
pub(crate) fn word_grid(tokens: &Tokens, words: &[String], active: Option<usize>) -> Column {
    let mut grid = Column::new()
        .width(FILL)
        .height(WORDS_HEIGHT)
        .spacing(WORD_GAP);
    for row in 0..WORD_ROWS {
        let mut line = Row::new().width(FILL).height(WORD).spacing(WORD_GAP);
        for column in 0..PHRASE_WORDS / WORD_ROWS {
            let index = row * (PHRASE_WORDS / WORD_ROWS) + column;
            line = line.child(word_box(
                tokens,
                index,
                words.get(index).map(String::as_str),
                active == Some(index),
            ));
        }
        grid = grid.child(line);
    }
    grid
}

// --- Restore ---

const fn method_icon(method: RestoreMethod) -> Icon {
    match method {
        RestoreMethod::Passkey => Icon::Fingerprint,
        RestoreMethod::Phrase => Icon::AuditLog,
        RestoreMethod::KeyFile => Icon::Folder,
        RestoreMethod::HardwareKey => Icon::Key,
    }
}

/// The recovery phrase, opened under its choice: the boxes, typed into
/// through one invisible input that lies over them, so that a pasted phrase
/// fills every box.
fn phrase_entry(tokens: &Tokens, model: &ShellModel, restore: &RestoreIdentity) -> Column {
    let submit = model.clone();
    let words = restore.words();
    let line = match &restore.error {
        Some(error) => text(TextRole::Caption, tokens.danger_label, error).id("restore-error"),
        None => text(
            TextRole::Caption,
            tokens.text_muted,
            &format!(
                "{} \u{b7} {}",
                restore.progress(),
                msg::restore_paste_whole()
            ),
        )
        .id("restore-progress"),
    };
    Column::new()
        .width(FILL)
        .padding_custom(Padding::new().right(14.0).bottom(14.0).left(14.0))
        .child(
            Stack::new()
                .width(FILL)
                .height(WORDS_HEIGHT)
                .child(word_grid(tokens, &words, Some(restore.active_box())))
                .child(enter_does(
                    text_input(
                        TextRole::CodeBody,
                        TRANSPARENT,
                        TRANSPARENT,
                        model.onboarding_phrase_signal(),
                    )
                    .id("restore-phrase-input")
                    .called(RestoreMethod::Phrase.label())
                    .caret_color(TRANSPARENT)
                    .selection_color(TRANSPARENT)
                    .absolute(0.0, 0.0, FILL, WORDS_HEIGHT)
                    .cursor(CursorIcon::Text),
                    move || submit.dispatch(Command::RestoreIdentity),
                )),
        )
        .child(Spacer::new().height(11.0))
        .child(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(line),
        )
}

/// The key the phrase in the boxes makes, and the question whether it is
/// the user's: a phrase with a word out of place can still be a phrase.
fn found_key(tokens: &Tokens, fingerprint: &str) -> Column {
    Column::new()
        .id("restore-found")
        .width(FILL)
        .child(text(
            TextRole::Control,
            tokens.text_secondary,
            msg::restore_key_of_phrase(),
        ))
        .child(Spacer::new().height(6.0))
        .child(
            surfaced!(
                Row::new()
                    .width(FILL)
                    .height(FOUND_BOX)
                    .padding_horizontal(13.0)
                    .align_items(Alignment::Center),
                tokens.field
            )
            .child(text(TextRole::CodeBody, tokens.text, fingerprint).id("restore-fingerprint")),
        )
        .child(Spacer::new().height(6.0))
        .child(
            text(
                TextRole::Caption,
                tokens.text_muted,
                msg::restore_check_fingerprint(),
            )
            .id("restore-found-hint"),
        )
}

/// Height of the box the fingerprint of a phrase's key stands in.
const FOUND_BOX: f32 = 40.0;
/// Height of [`found_key`].
const FOUND: f32 = 16.0 + 6.0 + FOUND_BOX + 6.0 + 16.0;

/// "Restore your identity": how the key was kept, and for a phrase its
/// words. For an identity whose key is missing from the keystore it is
/// "Enter your recovery phrase": the phrase only, and "Use another
/// identity" beside it.
fn restore_card(
    tokens: &Tokens,
    model: &ShellModel,
    restore: &RestoreIdentity,
    room: f32,
) -> Stack {
    let (title, line) = (restore.title(), restore.line());
    let head = Tall::new()
        .push(
            Row::new()
                .height(24.0)
                .align_items(Alignment::Center)
                .child(text(TextRole::HeadingPage, tokens.text, title).id("onboarding-title")),
            24.0,
        )
        .gap(2.0)
        .push(
            sentence(
                20.0,
                paragraph(TextRole::Detail, tokens.text_secondary, line).id("restore-line"),
            ),
            20.0,
        )
        .gap(15.0);
    let mut content = Tall::new();
    // The key on record is brought back by what keeps it only.
    let methods = restore.methods();
    for (index, method) in methods.iter().copied().enumerate() {
        if index > 0 {
            content = content.gap(17.0);
        }
        let chosen = method == restore.method;
        // A key file is chosen from the file system: its card ends with the
        // button for that while it is the choice.
        let trailing: Element = if chosen && method == RestoreMethod::KeyFile {
            plain_button(tokens, "restore-choose-file", msg::restore_choose_file())
                .on_click(model.command(Command::ChooseKeyFile))
                .into()
        } else {
            choice_glyph(tokens, method_icon(method), chosen)
        };
        let head = choice_card(
            tokens,
            format!("restore-{}", method.slug()),
            (method.label(), method.hint(), None),
            trailing,
            chosen,
            CHOICE,
        )
        .on_click(model.command(Command::SetRestoreMethod(method)));
        if chosen && method == RestoreMethod::Phrase {
            // The words open under the choice, inside its surface.
            let height = CHOICE + WORDS_HEIGHT + 11.0 + 16.0 + 14.0;
            content = content.push(
                surfaced!(
                    Column::new().width(FILL).height(height),
                    Surface {
                        radius: RADIUS_CONTROL,
                        ..tokens.block_lit
                    }
                )
                .child(head.background(TRANSPARENT).border_inside(0.0, TRANSPARENT))
                .child(phrase_entry(tokens, model, restore)),
                height,
            );
        } else {
            content = content.push(head, CHOICE);
        }
    }
    let found = restore.found().filter(|_| restore.missing.is_none());
    if let Some(fingerprint) = found {
        content = content
            .gap(15.0)
            .push(found_key(tokens, fingerprint), FOUND);
    }
    let hover = tokens.row_hover.fill;
    // Without the key on record there is nothing to go back to: the other
    // way on is another identity.
    let way_back = if restore.missing.is_some() {
        control(tokens)
            .id("restore-use-another")
            .height(BUTTON)
            .padding_horizontal(8.0)
            .align_items(Alignment::Center)
            .rounded(RADIUS_CONTROL)
            .hover_fill(hover)
            .on_click(model.command(Command::UseAnotherIdentity))
            .child(text(
                TextRole::Label,
                tokens.text,
                msg::restore_another_identity(),
            ))
    } else {
        control(tokens)
            .id("restore-back")
            .height(BUTTON)
            .padding_horizontal(8.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .rounded(RADIUS_CONTROL)
            .hover_fill(hover)
            .on_click(model.command(Command::BackToCreate))
            .child(icon(Icon::Back, 14.0, tokens.text_secondary))
            .child(text(TextRole::Label, tokens.text, msg::common_back()))
    };
    let accept = restore.accept();
    let foot = Tall::new().gap(21.0).push(
        Row::new()
            .width(FILL)
            .height(BUTTON)
            .align_items(Alignment::Center)
            .child(way_back)
            .child(Spacer::new().flex(1.0))
            .child(
                primary_button(tokens, "restore-accept", None, accept)
                    .on_click(model.command(Command::RestoreIdentity)),
            ),
        BUTTON,
    );
    step_card(
        tokens,
        ("restore-card", CARD_WIDTH),
        (24.0, 24.0, 23.0),
        [head, content, foot],
        room,
    )
}

// --- Back up ---

fn advice(tokens: &Tokens, glyph: Icon, line: &str) -> Row {
    Row::new()
        .min_height(27.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(icon(glyph, 15.0, tokens.text_muted))
        .child(paragraph(TextRole::Detail, tokens.text_secondary, line).flex(1.0))
}

/// "Save your recovery phrase": the words, and what to do with them.
fn backup_card(tokens: &Tokens, model: &ShellModel, backup: &BackupPhrase, room: f32) -> Stack {
    let hover = tokens.control_hover.fill;
    let small = |id: &'static str, glyph: Icon, label: &str| {
        surfaced!(
            control(tokens)
                .id(id)
                .height(BUTTON)
                .padding_horizontal(12.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .hover_tint(hover),
            tokens.control
        )
        .child(icon(glyph, 14.0, tokens.text))
        .child(text(TextRole::Label, tokens.text, label))
    };
    let written = backup.written;
    let toggle = control(tokens)
        .role(Role::Checkbox)
        .checked(written)
        .id("backup-written")
        .height(BUTTON)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .on_click(model.command(Command::SetPhraseWritten(!written)))
        .child(check_mark(tokens, written))
        .child(text(TextRole::Label, tokens.text, msg::backup_written()));
    let proceed = primary_button(tokens, "backup-continue", None, msg::common_continue())
        .opacity(if written { 1.0 } else { 0.45 });
    let proceed = if written {
        proceed.on_click(model.command(Command::FinishBackup))
    } else {
        proceed.off()
    };

    let head = Tall::new()
        .push(
            Row::new()
                .height(24.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::HeadingPage, tokens.text, msg::backup_title())
                        .id("onboarding-title"),
                ),
            24.0,
        )
        .gap(4.0)
        .push(
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                if backup.in_passkey {
                    msg::backup_in_passkey()
                } else {
                    msg::backup_only_way()
                },
            )
            .width(FILL)
            .min_height(40.0),
            40.0,
        )
        .gap(14.0);
    let content = Tall::new()
        .push(word_grid(tokens, &backup.words, None), WORDS_HEIGHT)
        .gap(16.0)
        .push(
            Row::new()
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .child(
                    small("backup-copy", Icon::Copy, msg::common_copy())
                        .on_click(model.command(Command::CopyRecoveryPhrase)),
                )
                .child(
                    small("backup-save", Icon::Download, msg::common_save_as_file())
                        .on_click(model.command(Command::SaveRecoveryPhrase)),
                ),
            BUTTON,
        )
        .gap(16.0)
        .push(
            surfaced!(
                Row::new()
                    .id("backup-warning")
                    .width(FILL)
                    .height(42.0)
                    .padding_horizontal(14.0)
                    .spacing(11.0)
                    .align_items(Alignment::Center),
                Surface {
                    border: tokens.idle,
                    ..tokens.card
                }
            )
            .child(icon(Icon::Warning, 16.0, tokens.idle))
            .child(text(TextRole::Label, tokens.text, msg::backup_anyone())),
            42.0,
        )
        .gap(14.0)
        .push(advice(tokens, Icon::Edit, msg::backup_offline()), 27.0)
        .push(advice(tokens, Icon::Key, msg::backup_more_keys()), 27.0)
        .push(advice(tokens, Icon::Hidden, msg::backup_never_sent()), 27.0);
    let foot = Tall::new().gap(12.0).push(
        Row::new()
            .width(FILL)
            .height(BUTTON)
            .align_items(Alignment::Center)
            .child(if written { toggle.class("on") } else { toggle })
            .child(Spacer::new().flex(1.0))
            .child(proceed),
        BUTTON,
    );
    step_card(
        tokens,
        ("backup-card", CARD_WIDTH),
        (24.0, 24.0, 23.0),
        [head, content, foot],
        room,
    )
}
