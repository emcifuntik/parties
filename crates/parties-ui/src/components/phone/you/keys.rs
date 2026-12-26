//! "Keys": the key this phone keeps, the others that sign the user in, and
//! the recovery phrase, which stands in a sheet and nowhere else.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Row},
    layout::Alignment,
    node::Element,
};

use super::{hint, scrolls};
use crate::{
    commands::Command,
    components::{
        control::Named,
        icon::{Icon, icon},
        icon_button,
        phone::{
            buttons::wide_button,
            first_start::phrase_words,
            frame::{Frame, GAP, ICON, MARGIN, TARGET},
            navigation::Navigation,
            panel::panels,
            setting_rows::rows_panel,
            sheet_parts::sheet,
        },
        surface::FILL,
        tokens,
    },
    model::{KeyEntry, KeyKind, KeyStorage},
    msg,
    theme::{
        TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// The least height of the row of a key.
const KEY: f32 = 64.0;

pub(super) struct Keys;

impl Component for Keys {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<Navigation>().model().clone();
        let own = is_kept_here(&model).then(|| own_key(&tokens, &model).into());
        let others = model.keys().keys;
        let others = others.iter().map(|key| other_key(&tokens, &model, key));
        let mut page = panels()
            .child(hint(&tokens, msg::phone_keys_hint()))
            .child(rows_panel(&tokens, own.into_iter().chain(others)).id("phone-keys-list"));
        // A phone has nothing to ask a passkey or a hardware key with, and
        // only a key it keeps itself has words it can show.
        if model.identity().key == KeyStorage::Device {
            let plain = (tokens.control, tokens.text);
            let button = wide_button(&tokens, plain, None, msg::keys_show_phrase())
                .id("phone-show-phrase")
                .on_click(model.command(Command::ShowRecoveryPhrase));
            page = page.child(button);
        }
        scrolls(&tokens, &frame, page)
    }
}

/// Whether the key of the user is kept on this phone. One on a hardware key
/// is one of the others.
fn is_kept_here(model: &ShellModel) -> bool {
    model.identity().key != KeyStorage::HardwareKey
}

/// How many keys the page lists.
pub(super) fn count(model: &ShellModel) -> usize {
    model.keys().keys.len() + usize::from(is_kept_here(model))
}

fn key_row(tokens: &Tokens, sign: Icon, words: Column) -> Row {
    Row::new()
        .width(FILL)
        .min_height(KEY)
        .padding_vertical(GAP)
        .padding_horizontal(MARGIN)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .child(icon(sign, ICON, tokens.text_secondary))
        .child(words.flex(1.0).spacing(2.0))
}

/// The key this phone signs in with. Its fingerprint is there to be compared,
/// and is never cut.
fn own_key(tokens: &Tokens, model: &ShellModel) -> Row {
    let fingerprint = model.identity().fingerprint;
    let words = Column::new()
        .child(text(TextRole::Label, tokens.text, msg::phone_this_phone()))
        .child(
            paragraph(TextRole::Code, tokens.text_muted, &fingerprint)
                .id("phone-fingerprint")
                .width(FILL),
        )
        .child(text(
            TextRole::Caption,
            tokens.text_muted,
            msg::phone_used_now(),
        ));
    key_row(tokens, Icon::Fingerprint, words).id("phone-key-here")
}

/// Another key, and the button that takes it away once the user said so.
fn other_key(tokens: &Tokens, model: &ShellModel, key: &KeyEntry) -> Element {
    let sign = match key.kind {
        KeyKind::Passkey => Icon::Fingerprint,
        KeyKind::HardwareKey => Icon::Key,
    };
    let words = Column::new()
        .child(text(TextRole::Label, tokens.text, &key.name))
        .child(paragraph(TextRole::Caption, tokens.text_muted, &key.detail).width(FILL));
    let remove = icon_button(
        tokens,
        Icon::Trash,
        ICON,
        tokens.text_secondary,
        (TARGET, TARGET),
        RADIUS_CONTROL,
        tokens.row_hover.fill,
    )
    .id(format!("phone-key-{}-remove", key.id))
    .on_click(model.command(Command::RemoveKey(key.id)));
    key_row(tokens, sign, words)
        .id(format!("phone-key-{}", key.id))
        .child(remove.named(msg::common_remove()))
        .into()
}

/// The recovery phrase, for as long as its sheet is there. Nothing copies the
/// words, and no name or tooltip holds them.
pub(in crate::components::phone) fn phrase_sheet(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    words: &[String],
) -> Column {
    let title = paragraph(TextRole::HeadingLarge, tokens.text, msg::key_phrase_title());
    let warning = paragraph(
        TextRole::Body,
        tokens.text_secondary,
        msg::key_phrase_warning(),
    );
    let close = wide_button(
        tokens,
        (tokens.control, tokens.text),
        None,
        msg::common_close(),
    );
    sheet(frame)
        .id("phone-phrase-sheet")
        .child(title.width(FILL))
        .child(warning.width(FILL))
        .child(phrase_words(tokens, words))
        .child(
            close
                .id("phone-phrase-close")
                .on_click(model.command(Command::KeyDialogCancel)),
        )
}
