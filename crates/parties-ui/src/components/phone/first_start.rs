//! The first start: what the user is called, and then the recovery phrase of
//! the key that was made for them. The key is made on the phone; the other
//! places a key can live in are not offered.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, ReturnKey, Row, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    buttons::{WIDE, able, wide_button},
    field::{field, input},
    frame::{Frame, ICON, MARGIN},
    navigation::Navigation,
    whole::Whole,
    whole_page::{InSight, Page, SPACING, one_panel},
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::{Named, Role, Said, control},
        icon::{Icon, icon},
        on_enter,
        settings::check_mark,
        surface::{FILL, surfaced},
        tokens,
    },
    model::{Avatar, CreateIdentity, KeyHome, Onboarding, PHRASE_WORDS, RestoreMethod},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{fixed, paragraph, text},
    },
    view_model::ShellModel,
};

/// Side of the picture of the user.
const PICTURE: f32 = 64.0;
/// Space over the title of a page that begins with it, and in a window that
/// has less room.
const OVER_TITLE: f32 = 72.0;
pub(super) const OVER_TITLE_TIGHT: f32 = 24.0;
/// Height of a word of the phrase, and the room of its number.
const WORD: f32 = 40.0;
const NUMBER: f32 = 24.0;

/// "What do your friends call you?".
pub(super) struct Name {
    name: ElementRef,
    in_sight: InSight,
}

impl Component for Name {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            name: ElementRef::new(),
            in_sight: InSight::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let Some(Onboarding::Create(create)) = model.onboarding() else {
            return Element::new();
        };
        self.in_sight.follow(ctx, frame, &[&self.name]);
        let can_go_on = !create.name.trim().is_empty() && !create.making;

        let words = (
            msg::join_name_placeholder(),
            msg::onboarding_name_placeholder(),
        );
        let name = input(&tokens, model.onboarding_name_signal(), words)
            .id("phone-name")
            .ref_element(self.name.clone())
            .return_key(ReturnKey::Go);
        let goes_on = navigation.clone();
        let name = on_enter(name, &self.name, move || {
            if can_go_on {
                make_key(&goes_on);
            }
        });
        let is_focused = self.name.focus_signal().get();
        let content = Column::new().spacing(14.0).align_items(Alignment::Center);
        let content = match picture(&tokens, model, &create) {
            Some(picture) => content.child(picture.key("picture")),
            None => content,
        };
        let content = content.child(field(&tokens, words.0, name, is_focused).key("name"));

        let accent = (tokens.send, tokens.on_accent);
        let plain = (tokens.control, tokens.text);
        let go_on = wide_button(&tokens, accent, None, msg::common_continue());
        let restore = wide_button(&tokens, plain, None, msg::onboarding_have_key());
        let page = Page {
            whole: Whole::Name,
            title: msg::phone_name_title(),
            over_title: if frame.is_tight() {
                OVER_TITLE_TIGHT
            } else {
                OVER_TITLE
            },
            hint: msg::phone_name_hint(),
            content: one_panel(&tokens, content),
            line: Some(msg::phone_key_made_here()),
            foot: vec![
                able(
                    go_on.id("phone-name-continue"),
                    can_go_on,
                    navigation.on_press(make_key),
                )
                .into(),
                able(
                    restore.id("phone-have-key"),
                    !create.making,
                    navigation.on_press(restores),
                )
                .into(),
            ],
        };
        page.show(&tokens, &frame, &navigation)
    }
}

/// Makes the key of the user, on this phone: another home may be the one that
/// the state begins with.
fn make_key(navigation: &Navigation) {
    navigation.put_keyboard_away();
    let model = navigation.model();
    if let Some(Onboarding::Create(create)) = model.onboarding()
        && create.home != KeyHome::Device
    {
        model.dispatch(Command::SetKeyHome(KeyHome::Device));
    }
    model.dispatch(Command::CreateIdentity);
}

/// Goes on to the recovery phrase of a key the user has.
fn restores(navigation: &Navigation) {
    navigation.put_keyboard_away();
    let model = navigation.model();
    model.dispatch(Command::ShowRestore);
    model.dispatch(Command::SetRestoreMethod(RestoreMethod::Phrase));
}

/// The picture others see: the chosen one, or the sign to choose it. There is
/// none where the platform lets nobody choose a file.
fn picture(tokens: &Tokens, model: &ShellModel, create: &CreateIdentity) -> Option<Stack> {
    if !model.picks_files() {
        return None;
    }
    let button = control(tokens)
        .id("phone-choose-picture")
        .cursor(CursorIcon::Pointer)
        .size(PICTURE, PICTURE)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .on_click(model.command(Command::ChangePicture));
    let round = Surface {
        radius: PICTURE / 2.0,
        ..tokens.control
    };
    let button: Button = match &create.picture {
        Some(chosen) => {
            let chosen = Avatar::monogram(create.name.trim()).with_picture(Some(chosen.clone()));
            button
                .rounded(PICTURE / 2.0)
                .child(avatar(tokens, &chosen, AvatarLook::plain(PICTURE)))
        }
        None => surfaced!(button, round).child(icon(Icon::Plus, ICON, tokens.text)),
    };
    let place = Stack::new().size(PICTURE, PICTURE);
    Some(place.child(button.named(msg::onboarding_picture())))
}

/// "Save your recovery phrase". The words are drawn here and nowhere else, and
/// are gone with the page: nothing copies them, and no name or tooltip holds
/// them.
pub(super) struct WriteDown;

impl Component for WriteDown {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let Some(Onboarding::Backup(backup)) = model.onboarding() else {
            return Element::new();
        };
        let write_down = model.command(Command::SetPhraseWritten(!backup.written));
        let warning = Row::new()
            .width(FILL)
            .spacing(MARGIN)
            .child(icon(Icon::Warning, ICON, tokens.idle))
            .child(
                paragraph(
                    TextRole::Detail,
                    tokens.text_secondary,
                    msg::backup_anyone(),
                )
                .flex(1.0),
            );
        let content = Column::new()
            .spacing(SPACING)
            .child(phrase_words(&tokens, &backup.words))
            .child(warning);
        let go_on = wide_button(
            &tokens,
            (tokens.send, tokens.on_accent),
            None,
            msg::common_continue(),
        );
        let page = Page {
            whole: Whole::WriteDown,
            title: msg::backup_title(),
            over_title: OVER_TITLE_TIGHT,
            hint: msg::backup_only_way(),
            content: one_panel(&tokens, content),
            line: None,
            foot: vec![
                written(&tokens, backup.written).on_click(write_down).into(),
                able(
                    go_on.id("phone-phrase-continue"),
                    backup.written,
                    model.command(Command::FinishBackup),
                )
                .into(),
            ],
        };
        page.show(&tokens, &frame, &navigation)
    }
}

/// The words with their numbers, in two columns that are read one after the
/// other.
pub(super) fn phrase_words(tokens: &Tokens, words: &[String]) -> Row {
    let mut columns = Row::new().id("phone-phrase").width(FILL).spacing(MARGIN);
    let half = PHRASE_WORDS / 2;
    for (column, words) in words.chunks(half).enumerate() {
        let mut lines = Column::new().flex(1.0);
        for (line, word) in words.iter().enumerate() {
            let number = (column * half + line + 1).to_string();
            let number = Row::new().width(NUMBER).child(fixed(
                TextRole::Control,
                tokens.text_muted,
                &number,
            ));
            lines = lines.child(
                Row::new()
                    .width(FILL)
                    .height(WORD)
                    .align_items(Alignment::Center)
                    .child(number)
                    .child(fixed(TextRole::CodeBody, tokens.text, word)),
            );
        }
        columns = columns.child(lines);
    }
    columns
}

/// "I wrote it down", with its mark.
fn written(tokens: &Tokens, is_written: bool) -> Button {
    control(tokens)
        .role(Role::Checkbox)
        .checked(is_written)
        .id("phone-phrase-written")
        .width(FILL)
        .height(WIDE)
        .padding_horizontal(MARGIN)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        .press_fill(tokens.row_hover.fill)
        .child(check_mark(tokens, is_written))
        .child(text(TextRole::Label, tokens.text, msg::backup_written()))
}
