//! "Join a party": the one field a join code or its link is put into, what is
//! known about it, and the name the user has in the party.
//!
//! What the code holds is read from the text alone; what its party answers
//! is the state's to say ([`JoinServer`]).

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, ContentKind, KeyboardKind, Rect, ReturnKey, Row, Stack, TextInput},
    core::ElementRef,
    layout::Alignment,
    node::{Element, color::Color},
};

use super::{
    buttons::{able, wide_button},
    field::{field, input},
    frame::Frame,
    navigation::Navigation,
    whole::Whole,
    whole_page::{InSight, Page, SPACING, one_panel},
};
use crate::{
    components::{
        control::INERT,
        icon::{Icon, icon},
        on_enter,
        surface::{FILL, surfaced},
        tokens,
    },
    model::{JoinDialog, JoinHolds, JoinServer},
    msg,
    theme::{
        Animated, Enter, Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
};

/// The dot before what the party answered, and the space after it.
const DOT: f32 = 8.0;
/// The sign before a refusal.
const SIGN: f32 = 16.0;
/// Height of the party that was found, at least.
const FOUND: f32 = 48.0;
/// Between two lines about the code.
const BETWEEN: f32 = 6.0;

pub(super) struct Join {
    code: ElementRef,
    name: ElementRef,
    in_sight: InSight,
}

impl Component for Join {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        let code = ElementRef::new();
        // Who came here by a link has the code already, and a keyboard over
        // what is said about it would only be in the way.
        if ctx.props::<Navigation>().takes_code_by_hand() {
            ctx.focus(&code);
        }
        Self {
            code,
            name: ElementRef::new(),
            in_sight: InSight::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let Some(dialog) = navigation.model().join_dialog() else {
            return Element::new();
        };
        let is_joining = dialog.server == JoinServer::Joining;
        let can_join = dialog.holds.is_party() && !is_joining;
        self.in_sight.follow(ctx, frame, &[&self.code, &self.name]);

        let code = Column::new()
            .width(FILL)
            .spacing(BETWEEN)
            .child(self.code_field(ctx, &tokens, &navigation))
            .child(known(&tokens, &dialog));
        let fields = Column::new()
            .id("phone-join-fields")
            .width(FILL)
            .spacing(SPACING)
            .follows_state()
            .child(code)
            .child(self.name_field(&tokens, &navigation, can_join));
        let fields = if is_joining {
            fields.class("dim").opacity(INERT).inert(true)
        } else {
            fields.opacity(1.0)
        };

        let label = if is_joining {
            msg::join_looking()
        } else {
            msg::join_accept()
        };
        let join = wide_button(&tokens, (tokens.send, tokens.on_accent), None, label)
            .id("phone-join-accept");
        let join = able(join, can_join, navigation.on_press(Navigation::join));
        let page = Page {
            whole: Whole::Join,
            title: msg::join_title(),
            over_title: 0.0,
            hint: msg::phone_join_hint(),
            content: one_panel(&tokens, Column::new().child(fields)),
            line: None,
            foot: vec![join.into()],
        };
        page.show(&tokens, &frame, &navigation)
    }
}

impl Join {
    /// The field of the code. Return goes on to the name.
    fn code_field(&self, ctx: &Ctx, tokens: &Tokens, navigation: &Navigation) -> Column {
        let words = (msg::join_code_label(), msg::join_placeholder());
        let value = navigation.model().join_code_dialog_signal();
        let input = by_letter(input(tokens, value, words), KeyboardKind::Url)
            .id("phone-join-code")
            .ref_element(self.code.clone())
            .return_key(ReturnKey::Next);
        let (focus, name) = (ctx.focus_handle(), self.name.clone());
        let input = on_enter(input, &self.code, move || focus.focus(&name));
        let is_focused = self.code.focus_signal().get();
        field(tokens, msg::join_code_label(), input, is_focused)
    }

    /// The field of the name. Return joins.
    fn name_field(&self, tokens: &Tokens, navigation: &Navigation, can_join: bool) -> Column {
        let words = (msg::join_name_label(), msg::join_name_placeholder());
        let value = navigation.model().join_name_signal();
        let input = input(tokens, value, words)
            .id("phone-join-name")
            .ref_element(self.name.clone())
            .return_key(ReturnKey::Go);
        let joins = navigation.clone();
        let input = on_enter(input, &self.name, move || {
            if can_join {
                joins.join();
            }
        });
        let is_focused = self.name.focus_signal().get();
        field(tokens, msg::join_name_label(), input, is_focused)
    }
}

/// `input` for a text that is a code or a key and not a sentence: the
/// keyboard `kind` corrects nothing, begins with no capital and fills nothing
/// in.
pub(super) fn by_letter(input: TextInput, kind: KeyboardKind) -> TextInput {
    input.keyboard(kind).content(ContentKind::None)
}

/// What is known about the code in the field: one line under the other.
fn known(tokens: &Tokens, dialog: &JoinDialog) -> Column {
    let mut lines = Column::new()
        .id("phone-join-known")
        .width(FILL)
        .spacing(BETWEEN);
    // Why the party was not joined counts for more than anything else that
    // can be said about the code.
    if let Some(error) = &dialog.error {
        return lines.child(comes(tokens, "error", refused(tokens, error)));
    }
    let quiet = |key: &str, words: &str| {
        let line = paragraph(TextRole::Detail, tokens.text_secondary, words)
            .id(format!("phone-join-{key}"))
            .width(FILL);
        comes(tokens, key, line)
    };
    match &dialog.holds {
        JoinHolds::Nothing => return lines,
        JoinHolds::Unfinished => {
            let line = paragraph(TextRole::Detail, tokens.text_muted, msg::join_unfinished())
                .id("phone-join-unfinished")
                .width(FILL);
            return lines.child(comes(tokens, "unfinished", line));
        }
        JoinHolds::Invalid { reason } => {
            let line = paragraph(TextRole::Detail, tokens.danger_label, reason)
                .id("phone-join-invalid")
                .width(FILL);
            return lines.child(comes(tokens, "invalid", line));
        }
        JoinHolds::Party { address, admits } => {
            lines = lines
                .child(quiet("leads", &msg::join_leads_to(address)))
                .child(quiet("key", JoinHolds::key_line()));
            if !*admits {
                lines = lines.child(quiet("address-only", JoinHolds::address_only_line()));
            }
        }
    }
    match answered(tokens, &dialog.server) {
        Some((key, line)) => lines.child(comes(tokens, key, line)),
        None => lines,
    }
}

/// `line`, which is `key`, as it comes under the field.
fn comes(tokens: &Tokens, key: &str, line: impl Into<Element>) -> Stack {
    Stack::new()
        .key(key)
        .width(FILL)
        .entering(tokens.motion, Enter::Fade)
        .child(line)
}

/// What the party the code names answered.
fn answered(tokens: &Tokens, server: &JoinServer) -> Option<(&'static str, Element)> {
    let line = |dot, words: &str| {
        let words = paragraph(TextRole::Detail, tokens.text_secondary, words)
            .id("phone-join-server")
            .flex(1.0);
        with_dot(dot).child(words).into()
    };
    Some(match server {
        JoinServer::Unknown => return None,
        JoinServer::NotAsked => {
            let words = paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                msg::join_nothing_sent(),
            );
            let words = words.id("phone-join-server").width(FILL);
            ("not-asked", words.into())
        }
        JoinServer::Looking | JoinServer::Joining => {
            ("looking", line(tokens.idle, msg::join_looking()))
        }
        // Nobody vouches for what was answered: none of it is shown.
        JoinServer::Answers => ("answers", line(tokens.idle, msg::join_answers())),
        JoinServer::Found {
            name,
            online,
            needs_code,
        } => {
            // A party may keep how many are there to its members.
            let online = online.map(msg::home_online_count);
            let code = needs_code.then(|| msg::join_needs_code().to_owned());
            let more: Vec<String> = online.into_iter().chain(code).collect();
            ("found", found(tokens, name, &more).into())
        }
        JoinServer::Unreachable => {
            let words = format!("{} {}", msg::join_unreachable(), msg::join_ask_for_new());
            ("unreachable", line(tokens.do_not_disturb, &words))
        }
    })
}

/// A line that begins with a dot in `color`, beside its first row of letters.
fn with_dot(color: Color) -> Row {
    let dot = Rect::new(DOT, DOT).rounded(DOT / 2.0).background(color);
    Row::new()
        .width(FILL)
        .spacing(DOT)
        .child(Column::new().padding_top(BETWEEN).child(dot))
}

/// The party, as its own key vouches for it, and what `more` it tells.
fn found(tokens: &Tokens, name: &str, more: &[String]) -> Row {
    let mut words = Column::new()
        .flex(1.0)
        .child(text(TextRole::BodyStrong, tokens.text, name).id("phone-join-party"));
    if !more.is_empty() {
        let more = more.join(" \u{b7} ");
        words = words.child(
            paragraph(TextRole::Caption, tokens.text_muted, &more)
                .id("phone-join-more")
                .width(FILL),
        );
    }
    let card = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    surfaced!(
        Row::new()
            .id("phone-join-found")
            .width(FILL)
            .min_height(FOUND)
            .padding_horizontal(14.0)
            .padding_vertical(BETWEEN)
            .align_items(Alignment::Center),
        card
    )
    .child(words)
}

/// `error` behind the sign of a warning: why something did not go through.
pub(super) fn refused(tokens: &Tokens, error: &str) -> Row {
    Row::new()
        .width(FILL)
        .spacing(DOT)
        .child(icon(Icon::Warning, SIGN, tokens.danger_label))
        .child(
            paragraph(TextRole::Detail, tokens.danger_label, error)
                .id("phone-refused")
                .flex(1.0),
        )
}
