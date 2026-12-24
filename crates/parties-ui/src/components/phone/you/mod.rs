//! The tab "You": the user as others see them, whether they are there, and
//! the way to their pages.

mod about;
mod appearance;
mod keys;
mod name;
mod notifications;
mod storage;
mod voice;

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Row, ScrollVertical},
    layout::{Alignment, layout_kind::Justify, text_style::TextAlign},
    node::{CursorIcon, Element, dimension::Dimension},
};

pub(super) use self::keys::phrase_sheet;
use super::{
    frame::{Frame, GAP, ICON, TARGET},
    long_list::indicator,
    navigation::Navigation,
    own_pages::OwnPage,
    panel::{middle, panel, panels},
    places::Place,
    rows::{dot, row},
    setting_rows::{leads_to, rows_panel},
    sheet_parts::SPACE,
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar, presence_color},
        control::{Grouped, Said, control},
        icon::{Icon, icon},
        surface::{FILL, surfaced},
        tokens,
    },
    model::{AppSettings, AppSwitch, Presence, SelfState},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// Side of the picture of the user.
const PICTURE: f32 = 64.0;
/// The panel with the user: the space around it, and that around what is
/// pressed in it.
const AROUND: f32 = 8.0;
/// Height of a segment, and the same where a window is so narrow that the
/// words of one take two lines.
const SEGMENT: f32 = TARGET;
const SEGMENT_HIGH: f32 = 52.0;
const NARROW: f32 = 380.0;
/// The sign that nobody is to disturb.
const SIGN: f32 = 14.0;

pub(super) struct You;

impl Component for You {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let me = model.me();
        let about_me = Column::new()
            .width(FILL)
            .padding(AROUND)
            .spacing(AROUND)
            .child(who(&tokens, &navigation, &me))
            .child(presence(&tokens, &frame, model, me.presence).padding(AROUND));
        let rows = OwnPage::ALL
            .into_iter()
            .filter(|page| leads_from_here(model, *page));
        let rows = rows.map(|page| {
            let value = value(model, page);
            let id = format!("phone-you-{}", &page.path()[1..]);
            leads_to(&tokens, page.sign(), page.title(), value.as_deref(), &id)
                .on_click(navigation.on_press(move |navigation| navigation.open(Place::Own(page))))
                .into()
        });
        let page = panels()
            .child(panel(&tokens, about_me).id("phone-you-me"))
            .child(rows_panel(&tokens, rows).id("phone-you-rows"));
        scrolls(&tokens, &frame, page)
    }
}

/// The content of a page of the user, which scrolls where it is higher than
/// its place.
fn scrolls(tokens: &Tokens, frame: &Frame, page: Column) -> Column {
    let scrolls = ScrollVertical::new(middle(frame, page))
        .scrollbar(indicator(tokens))
        .size(FILL, FILL);
    Column::new().size(FILL, FILL).child(scrolls)
}

/// Mounts `page` of the user.
pub(super) fn page(ctx: &mut Ctx, page: OwnPage, navigation: &Navigation) -> Element {
    let props = navigation.clone();
    match page {
        OwnPage::NameAndPicture => ctx.mount::<name::NameAndPicture>(props),
        OwnPage::Voice => ctx.mount::<voice::Voice>(props),
        OwnPage::Keys => ctx.mount::<keys::Keys>(props),
        OwnPage::Notifications => ctx.mount::<notifications::Notifications>(props),
        OwnPage::Appearance => ctx.mount::<appearance::Appearance>(props),
        OwnPage::Storage => ctx.mount::<storage::Storage>(props),
        OwnPage::About => ctx.mount::<about::About>(props),
    }
}

/// Whether a row leads to `page`: the one with the name has the panel over
/// the rows, and of notices nothing is asked where none can be shown.
fn leads_from_here(model: &ShellModel, page: OwnPage) -> bool {
    match page {
        OwnPage::NameAndPicture => false,
        OwnPage::Notifications => model.notifies(),
        _ => true,
    }
}

/// What the row of `page` says of it.
fn value(model: &ShellModel, page: OwnPage) -> Option<String> {
    match page {
        OwnPage::Keys => Some(msg::phone_keys_count(keys::count(model))),
        OwnPage::Notifications => Some(notices(&model.app()).to_owned()),
        OwnPage::Appearance => Some(model.light().label().to_owned()),
        OwnPage::Storage => {
            let storage = model.storage();
            storage.keeps_pictures.then_some(storage.pictures_kept)
        }
        OwnPage::NameAndPicture | OwnPage::Voice | OwnPage::About => None,
    }
}

/// Which notices the user gets, in a word.
fn notices(app: &AppSettings) -> &'static str {
    let others = [AppSwitch::NotifyRoomJoins, AppSwitch::NotifyStreams];
    if app.is_on(AppSwitch::NotifyMentions) {
        AppSwitch::NotifyMentions.title()
    } else if others.into_iter().any(|switch| app.is_on(switch)) {
        msg::phone_on()
    } else {
        msg::phone_off()
    }
}

/// The user as others see them: the way to their name and picture.
fn who(tokens: &Tokens, navigation: &Navigation, me: &SelfState) -> Button {
    let words = Column::new()
        .flex(1.0)
        .child(text(TextRole::HeadingLarge, tokens.text, &me.name).id("phone-you-name-text"))
        .child(text(
            TextRole::Control,
            tokens.text_muted,
            OwnPage::NameAndPicture.title(),
        ));
    // It looks like a button and is none: all of the row is.
    let edit = surfaced!(
        Row::new()
            .size(TARGET, TARGET)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.control
        }
    );
    row(tokens, PICTURE)
        .id("phone-you-name")
        .height(Dimension::Auto)
        .padding(AROUND)
        .spacing(14.0)
        .rounded(RADIUS_BLOCK)
        .on_click(
            navigation.on_press(|navigation| navigation.open(Place::Own(OwnPage::NameAndPicture))),
        )
        .child(avatar(tokens, &me.avatar, AvatarLook::plain(PICTURE)))
        .child(words)
        .child(edit.child(icon(Icon::Edit, ICON, tokens.text)))
}

/// Whether the user is there, one of three: as wide and as high as each other,
/// whatever their words take.
fn presence(tokens: &Tokens, frame: &Frame, model: &ShellModel, current: Presence) -> Row {
    let is_narrow = frame.width < NARROW;
    let height = if is_narrow { SEGMENT_HIGH } else { SEGMENT };
    let role = if is_narrow {
        TextRole::Caption
    } else {
        TextRole::Control
    };
    let mut row = Row::new()
        .id("phone-presence")
        .width(FILL)
        .spacing(GAP)
        .align_items(Alignment::Stretch)
        .arrows();
    for presence in Presence::CHOICES {
        let is_chosen = presence == current;
        let (surface, color) = if is_chosen {
            (tokens.control_lit, tokens.text)
        } else {
            (tokens.control, tokens.text_secondary)
        };
        let segment = surfaced!(
            control(tokens)
                .radio(is_chosen)
                .id(format!("phone-presence-{}", presence.slug()))
                .cursor(CursorIcon::Pointer)
                .flex(1.0)
                .min_height(height)
                .padding_horizontal(6.0)
                .spacing(6.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center),
            Surface {
                radius: RADIUS_CONTROL,
                ..surface
            }
        );
        let words = paragraph(role, color, presence.label())
            .max_lines(2)
            .flex_shrink(1.0)
            .text_align(TextAlign::Center);
        row = row.child(
            segment
                .on_click(model.command(Command::SetPresence(presence)))
                .child(mark(tokens, presence))
                .child(words),
        );
    }
    row
}

fn mark(tokens: &Tokens, presence: Presence) -> Element {
    let color = presence_color(tokens, presence).unwrap_or(tokens.text_faint);
    if presence == Presence::DoNotDisturb {
        icon(Icon::DoNotDisturb, SIGN, color).into()
    } else {
        dot(color).into()
    }
}

/// What a page says over its panels, `MARGIN` to them.
fn hint(tokens: &Tokens, words: &str) -> Column {
    Column::new()
        .width(FILL)
        .padding_horizontal(GAP)
        .padding_bottom(GAP)
        .child(paragraph(TextRole::Body, tokens.text_secondary, words).width(FILL))
}

/// The space of a panel around what is no row.
fn inside(content: Column) -> Column {
    content.width(FILL).padding(SPACE).spacing(SPACE)
}
