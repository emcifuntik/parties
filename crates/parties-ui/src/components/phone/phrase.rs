//! "Enter your recovery phrase": the twelve words that bring a key back, and
//! the key they make, which the user says is theirs before anything is stored.
//!
//! What is typed is the view model's and goes with the step. It is in no name,
//! no tooltip and no notice.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, KeyboardKind, ReturnKey, Row},
    core::ElementRef,
    node::Element,
};

use super::{
    buttons::{able, wide_button},
    frame::Frame,
    joining::{by_letter, refused},
    looked_at::LookedAt,
    navigation::Navigation,
    whole::Whole,
    whole_page::{InSight, Page, SPACING, one_panel},
};
use crate::{
    commands::Command,
    components::{
        control::Said,
        on_enter,
        surface::{FILL, surfaced},
        tokens,
    },
    model::{Onboarding, PHRASE_WORDS, RestoreIdentity, RestoreMethod},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        typography::{paragraph, text, text_area},
    },
};

/// The lines of the field.
const LINES: usize = 3;
/// Space between the edge of the field and the words.
const PADDING: f32 = 14.0;

pub(super) struct Restore {
    phrase: ElementRef,
    in_sight: InSight,
    looked_at: LookedAt,
}

impl Component for Restore {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            phrase: ElementRef::new(),
            in_sight: InSight::default(),
            looked_at: LookedAt::new(ctx),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let Some(Onboarding::Restore(restore)) = model.onboarding() else {
            return Element::new();
        };
        self.in_sight.follow(ctx, frame, &[&self.phrase]);
        let leads_back = restore.missing.is_none();
        let whole = Whole::Restore { leads_back };
        let hint = if leads_back {
            msg::phone_restore_hint()
        } else {
            msg::restore_line_phrase()
        };
        let mut page = Page {
            whole,
            title: msg::restore_title_phrase(),
            over_title: super::first_start::OVER_TITLE_TIGHT,
            hint,
            content: Column::new(),
            line: None,
            foot: Vec::new(),
        };
        // A key that only a hardware key gives back has no phrase.
        if !restore.methods().contains(&RestoreMethod::Phrase) {
            return page.show(&tokens, &frame, &navigation);
        }

        let found = restore.found().filter(|_| leads_back);
        self.looked_at.shows(found);
        let can_go_on = restore.words().len() == PHRASE_WORDS && !restore.is_asking();
        let mut content = Column::new().spacing(SPACING).child(self.field(
            &tokens,
            &navigation,
            can_go_on && found.is_none(),
        ));
        content = match &restore.error {
            Some(error) => content.child(refused(&tokens, error)),
            None => content.child(
                text(TextRole::Detail, tokens.text_muted, &restore.progress())
                    .id("phone-phrase-progress"),
            ),
        };
        if let Some(fingerprint) = found {
            content = content.child(made(&tokens, fingerprint));
        }
        page.content = one_panel(&tokens, content);

        let accept = wide_button(
            &tokens,
            (tokens.send, tokens.on_accent),
            None,
            accepts(&restore),
        );
        let accept = accept.id("phone-restore-accept");
        let press = navigation.on_press(brings_back);
        page.foot = vec![if found.is_some() {
            able(accept, can_go_on, self.looked_at.then(press)).into()
        } else {
            able(accept, can_go_on, press).into()
        }];
        page.show(&tokens, &frame, &navigation)
    }
}

/// What the button is called, for the phrase, which is the one way there is
/// here.
fn accepts(restore: &RestoreIdentity) -> &'static str {
    RestoreIdentity {
        method: RestoreMethod::Phrase,
        ..restore.clone()
    }
    .accept()
}

/// Has the words read as a key, or the key they made stored.
fn brings_back(navigation: &Navigation) {
    navigation.put_keyboard_away();
    let model = navigation.model();
    if let Some(Onboarding::Restore(restore)) = model.onboarding()
        && restore.method != RestoreMethod::Phrase
    {
        model.dispatch(Command::SetRestoreMethod(RestoreMethod::Phrase));
    }
    model.dispatch(Command::RestoreIdentity);
}

impl Restore {
    /// The one field for all the words. Return has them read, and stores
    /// nothing: to say that a key is one's own there is only the button.
    fn field(&self, tokens: &Tokens, navigation: &Navigation, can_read: bool) -> Column {
        let label = RestoreMethod::Phrase.label();
        let value = navigation.model().onboarding_phrase_signal();
        let area = text_area(TextRole::CodeBody, tokens.text, tokens.text_muted, value)
            .rows_exact(LINES)
            .placeholder(RestoreMethod::Phrase.hint())
            .caret_color(tokens.accent)
            .selection_color(tokens.accent_line)
            .called(label)
            .padding(PADDING)
            .flex(1.0);
        // The keyboard for addresses is the one of those that correct nothing
        // which has a space.
        let area = by_letter(area, KeyboardKind::Email)
            .id("phone-phrase-input")
            .ref_element(self.phrase.clone())
            .return_key(ReturnKey::Done);
        let reads = navigation.clone();
        let area = on_enter(area, &self.phrase, move || {
            if can_read {
                brings_back(&reads);
            } else {
                reads.put_keyboard_away();
            }
        });
        let border = if self.phrase.focus_signal().get() {
            tokens.accent
        } else {
            tokens.field.border
        };
        let surface = Surface {
            border,
            ..tokens.field
        };
        Column::new()
            .width(FILL)
            .spacing(6.0)
            .child(text(TextRole::Control, tokens.text_secondary, label))
            .child(surfaced!(Row::new().width(FILL), surface).child(area))
    }
}

/// The key the words make, for the user to say whether it is theirs.
fn made(tokens: &Tokens, fingerprint: &str) -> Column {
    Column::new()
        .id("phone-phrase-key")
        .width(FILL)
        .spacing(6.0)
        .child(text(
            TextRole::Control,
            tokens.text_secondary,
            msg::restore_key_of_phrase(),
        ))
        .child(
            paragraph(TextRole::Code, tokens.text, fingerprint)
                .id("phone-phrase-fingerprint")
                .width(FILL),
        )
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_muted,
                msg::restore_check_fingerprint(),
            )
            .width(FILL),
        )
}
