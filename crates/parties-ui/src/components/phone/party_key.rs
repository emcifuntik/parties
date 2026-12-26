//! The key of a party, when somebody has to look at it: "Check the key" of a
//! party this phone keeps none of, and "The key changed".
//!
//! A key that changed is trusted here in one case only: a new join code of
//! the party names it. Where a server shows another key by itself there is no
//! button that trusts it, and nothing here that could send that
//! ([`TrustKind::KeyChanged`]).

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Row, Stack},
    layout::{Alignment, layout_kind::Justify, text_style::TextAlign},
    node::{Element, color::Color},
};

use super::{
    buttons::wide_button,
    frame::{Frame, GAP, ICON},
    looked_at::LookedAt,
    navigation::Navigation,
    panel::panels,
    whole::Whole,
    whole_page::{Page, inside, one_panel},
};
use crate::{
    commands::Command,
    components::{
        icon::{Icon, icon},
        surface::{FILL, glass, surfaced},
        tokens,
    },
    model::{TrustDialog, TrustKind},
    msg,
    theme::{
        Glass, Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
};

/// Height of the box a key stands in, at least, and the space inside it.
const KEY: f32 = 64.0;
const KEY_PADDING: (f32, f32) = (14.0, 12.0);
/// Between two things in the panel of a key that changed.
const SPACING: f32 = 14.0;

/// "Check the key".
pub(super) struct CheckKey {
    looked_at: LookedAt,
}

impl Component for CheckKey {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            looked_at: LookedAt::new(ctx),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let Some(TrustDialog {
            party_name,
            kind:
                TrustKind::FirstContact {
                    fingerprint,
                    matches_link,
                    ..
                },
            ..
        }) = model.trust()
        else {
            return Element::new();
        };
        self.looked_at.shows(Some(&fingerprint));

        let mut content = Column::new().spacing(super::whole_page::SPACING).child(key(
            &tokens,
            (msg::phone_trust_key(), "phone-party-key"),
            (tokens.text, &fingerprint),
        ));
        if matches_link {
            content = content.child(
                Row::new()
                    .id("phone-matches-link")
                    .width(FILL)
                    .spacing(GAP)
                    .align_items(Alignment::Center)
                    .child(icon(Icon::CheckCircle, ICON, tokens.online))
                    .child(
                        paragraph(TextRole::Control, tokens.text, msg::trust_matches_link())
                            .flex(1.0),
                    ),
            );
        }
        let remembers = msg::phone_trust_remember();
        content = content.child(
            paragraph(TextRole::Detail, tokens.text_secondary, remembers)
                .id("phone-trust-remember")
                .width(FILL),
        );
        let trust = wide_button(
            &tokens,
            (tokens.send, tokens.on_accent),
            None,
            msg::trust_join(),
        );
        let trust = trust.id("phone-trust-join").on_click(
            self.looked_at
                .then(model.command(Command::TrustParty(fingerprint))),
        );
        let page = Page {
            whole: Whole::CheckKey,
            title: &msg::trust_title(&party_name),
            over_title: 0.0,
            hint: msg::phone_trust_hint(),
            content: one_panel(&tokens, content),
            line: None,
            foot: vec![
                trust.into(),
                leaves(
                    &tokens,
                    (&navigation, Whole::CheckKey),
                    (tokens.control, tokens.text),
                    ("phone-trust-cancel", msg::common_cancel()),
                )
                .into(),
            ],
        };
        page.show(&tokens, &frame, &navigation)
    }
}

/// "The key changed", for both ways that can come to light.
pub(super) struct KeyChanged {
    looked_at: LookedAt,
}

impl Component for KeyChanged {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            looked_at: LookedAt::new(ctx),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let Some(trust) = model.trust() else {
            return Element::new();
        };
        let party = &trust.party_name;
        let stays_out = leaves(
            &tokens,
            (&navigation, Whole::KeyChanged),
            (tokens.send, tokens.on_accent),
            ("phone-stay-out", msg::phone_stay_out()),
        );
        let (title, hint, content, foot) = match &trust.kind {
            TrustKind::FirstContact { .. } => return Element::new(),
            TrustKind::KeyChanged {
                known,
                trusted_since,
                presented,
            } => {
                self.looked_at.shows(None);
                let known = (msg::phone_key_known(), known.as_str());
                let since = (!trusted_since.is_empty()).then(|| {
                    let since = msg::trust_known_since(trusted_since);
                    text(TextRole::Caption, tokens.text_muted, &since).id("phone-key-since")
                });
                let shown = (msg::phone_key_now(), presented.as_str());
                (
                    msg::phone_key_changed(party),
                    msg::phone_key_changed_hint().to_owned(),
                    two_keys(&tokens, known, since.map(Into::into), shown)
                        .child(about(&tokens, msg::phone_key_way_back())),
                    vec![stays_out.into()],
                )
            }
            TrustKind::NewKeyInCode { known, named } => {
                self.looked_at.shows(Some(named));
                let trusts = wide_button(
                    &tokens,
                    (tokens.control_danger, tokens.danger_label),
                    None,
                    msg::trust_new_key(),
                );
                let key = named.clone();
                let trust_it = navigation.on_press(move |phone| phone.join_anew(&key));
                let trusts = trusts
                    .id("phone-trust-new-key")
                    .on_click(self.looked_at.then(trust_it));
                let known = (msg::trust_trusted_key(), known.as_str());
                let named = (msg::trust_in_code(), named.as_str());
                (
                    msg::trust_new_title(party),
                    msg::trust_new_body(party),
                    two_keys(&tokens, known, None, named)
                        .child(about(&tokens, msg::trust_new_warning())),
                    vec![stays_out.into(), trusts.into()],
                )
            }
        };
        let page = Page {
            whole: Whole::KeyChanged,
            title: &title,
            over_title: 0.0,
            hint: &hint,
            content: panels().child(warned(&tokens, content)),
            line: None,
            foot,
        };
        page.show(&tokens, &frame, &navigation)
    }
}

/// The button that turns the key down.
fn leaves(
    tokens: &Tokens,
    (navigation, whole): (&Navigation, Whole),
    look: (Surface, Color),
    (id, label): (&'static str, &str),
) -> Button {
    wide_button(tokens, look, None, label)
        .id(id)
        .on_click(navigation.on_press(move |navigation| {
            navigation.leave_whole(whole);
        }))
}

/// The panel of a key that changed: `content` in a border of danger.
fn warned(tokens: &Tokens, content: Column) -> Stack {
    let border = tokens.control_danger.border;
    let framed = Glass {
        border_top: border,
        border_bottom: border,
        ..tokens.panel_reading
    };
    glass(&framed, inside(content))
        .id("phone-whole-panel")
        .width(FILL)
}

/// The key that was trusted, with what is said `under` it, and the one that
/// is `shown` in its place.
fn two_keys(
    tokens: &Tokens,
    (known_label, known): (&str, &str),
    under: Option<Element>,
    (shown_label, shown): (&str, &str),
) -> Column {
    let mut first = Column::new().width(FILL).spacing(6.0).child(key(
        tokens,
        (known_label, "phone-key-known"),
        (tokens.text, known),
    ));
    if let Some(under) = under {
        first = first.child(under);
    }
    Column::new().spacing(SPACING).child(first).child(key(
        tokens,
        (shown_label, "phone-key-shown"),
        (tokens.danger_label, shown),
    ))
}

fn about(tokens: &Tokens, words: &str) -> impl Into<Element> {
    paragraph(TextRole::Detail, tokens.text_secondary, words)
        .id("phone-key-about")
        .width(FILL)
}

/// A key under its label, whole on as many lines as it takes.
fn key(
    tokens: &Tokens,
    (label, id): (&str, &'static str),
    (color, words): (Color, &str),
) -> Column {
    let place = surfaced!(
        Column::new()
            .width(FILL)
            .min_height(KEY)
            .padding_horizontal(KEY_PADDING.0)
            .padding_vertical(KEY_PADDING.1)
            .justify(Justify::Center),
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.field
        }
    );
    Column::new()
        .width(FILL)
        .spacing(6.0)
        .child(text(TextRole::Control, tokens.text_secondary, label))
        .child(
            place.child(
                paragraph(TextRole::CodeLarge, color, words)
                    .id(id)
                    .width(FILL)
                    .text_align(TextAlign::Center),
            ),
        )
}
