//! The settings of a party: its own navigation in the left panel, with the
//! voice block under it, and the page it is on.
//!
//! A page is built like a page of the user's settings: a title on the
//! backdrop and glass cards that scroll to the bottom edge of the window.
//! Built so far: Overview. The other pages show their title only.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Rect, Row, ScrollVertical, Spacer, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, color::Color, dimension::Dimension, padding::Padding},
};

use super::{
    avatar::party_picture,
    control::{Grouped, Named, Said, control, filled},
    enter_does,
    icon::{Icon, icon},
    icon_button,
    list_popup::opens_list,
    party_audit, party_channels, party_codes, party_members, party_roles,
    settings::card,
    settings_voice::{caption, field_label},
    split,
    surface::{FILL, glass, scrollbar, surfaced},
    swapped, tokens,
    voice_block::VoiceBlock,
};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        ListField, PartyAdmin, PartyHeader, PartyIcon, PartySettingsPage, PartyStats, Role,
        RoleColor,
    },
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        metrics::{PAGE_MOST, PANEL_GAP, PANEL_PADDING, SIDE_PANEL_WIDTH},
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text, text_area, text_input},
    },
    view_model::ShellModel,
};

/// Height of a row of the navigation.
const NAV_ROW: f32 = 36.0;
/// Height of a button of a page.
pub(crate) const BUTTON: f32 = 36.0;
/// Height of a tile of numbers at the top of Overview.
const STAT_TILE: f32 = 76.0;
/// Height of a field and of the description box.
const FIELD: f32 = 44.0;
const DESCRIPTION: f32 = 110.0;
/// Side of the party picture on the Profile card.
const PICTURE: f32 = 64.0;
/// Height of a setting on the Access card: two lines of text, or a list.
const ROW: f32 = 36.0;
const TALL_ROW: f32 = 44.0;
/// Width of a list at the end of a setting.
const LIST_WIDTH: f32 = 220.0;
/// Space above and below the hairline between two settings.
const DIVIDER_GAP: (f32, f32) = (15.0, 16.0);

/// A column that knows how tall it is: a glass card needs its height
/// given, so its content is stacked with the height of every piece.
pub(crate) struct Tall {
    column: Column,
    height: f32,
}

impl Tall {
    pub(crate) fn new() -> Self {
        Self {
            column: Column::new().width(FILL),
            height: 0.0,
        }
    }

    /// Adds `child`, which is `height` tall.
    pub(crate) fn push(mut self, child: impl Into<Element>, height: f32) -> Self {
        self.column = self.column.child(child);
        self.height += height;
        self
    }

    /// Adds what `group` holds as one stop of Tab ([`Grouped::arrows`]).
    pub(crate) fn group(self, group: Tall) -> Self {
        let (column, height) = group.finish();
        self.push(column.arrows(), height)
    }

    pub(crate) fn gap(self, height: f32) -> Self {
        self.push(Spacer::new().height(height), height)
    }

    /// The column and its height.
    pub(crate) fn finish(self) -> (Column, f32) {
        (self.column, self.height)
    }
}

/// The colour of a role.
pub(crate) fn role_color(tokens: &Tokens, color: RoleColor) -> Color {
    let index = RoleColor::ALL
        .iter()
        .position(|entry| *entry == color)
        .unwrap_or(0);
    tokens.role_colors[index]
}

/// A chip that narrows a list: its name, and how many it admits. The one
/// in use is lit.
pub(crate) fn filter_chip(
    tokens: &Tokens,
    id: String,
    label: &str,
    count: Option<u32>,
    current: bool,
) -> Button {
    let surface = Surface {
        radius: 10.0,
        ..if current {
            tokens.control_lit
        } else {
            tokens.control
        }
    };
    let mut chip = surfaced!(
        control(tokens)
            .radio(current)
            .id(id)
            .height(32.0)
            .padding_horizontal(10.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        surface
    )
    .child(text(TextRole::Label, tokens.text, label));
    if let Some(count) = count {
        let color = if current {
            tokens.accent_text
        } else {
            tokens.text_muted
        };
        chip = chip.child(text(TextRole::Caption, color, &count.to_string()));
    }
    if current {
        chip.class("current")
    } else {
        let hover = tokens.control_hover.fill;
        chip.hover_tint(hover)
    }
}

/// The name of a role with its colour, as a small chip.
pub(crate) fn role_badge(tokens: &Tokens, role: &Role, dimmed: bool) -> Row {
    let name = if dimmed {
        tokens.text_muted
    } else {
        tokens.text
    };
    surfaced!(
        Row::new()
            .height(24.0)
            .padding_horizontal(8.0)
            .spacing(6.0)
            .align_items(Alignment::Center),
        Surface {
            radius: 8.0,
            ..tokens.control
        }
    )
    .child(
        Rect::new(8.0, 8.0)
            .rounded(4.0)
            .background(role_color(tokens, role.color))
            .opacity(if dimmed { 0.55 } else { 1.0 }),
    )
    .child(text(TextRole::Control, name, &role.name))
}

/// A neutral button with a label.
pub(crate) fn plain_button(tokens: &Tokens, id: impl Into<String>, label: &str) -> Button {
    let hover = tokens.control_hover.fill;
    surfaced!(
        control(tokens)
            .id(id.into())
            .height(BUTTON)
            .padding_horizontal(14.0)
            .align_items(Alignment::Center)
            .hover_tint(hover),
        tokens.control
    )
    .child(text(TextRole::Label, tokens.text, label))
}

/// The button a page recommends: it takes the accent.
pub(crate) fn primary_button(
    tokens: &Tokens,
    id: &'static str,
    glyph: Option<Icon>,
    label: &str,
) -> Button {
    let mut button = filled(tokens)
        .id(id)
        .height(BUTTON)
        .padding_horizontal(14.0)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL);
    if let Some(glyph) = glyph {
        button = button.child(icon(glyph, 14.0, tokens.on_accent));
    }
    button.child(text(TextRole::LabelStrong, tokens.on_accent, label))
}

pub(crate) struct PartySettings {
    /// The button the menu of a member hangs from, on the Members page.
    member_menu: ElementRef,
}

impl Component for PartySettings {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            member_menu: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let page = model.party_settings().unwrap_or_default();

        let navigation = glass(
            &tokens.panel,
            Column::new()
                .width(FILL)
                .height(FILL)
                .padding(PANEL_PADDING)
                .spacing(PANEL_PADDING)
                .child(navigation(&tokens, &model, &model.party(), page))
                .child(ctx.mount::<VoiceBlock>(model.clone())),
        )
        .id("party-settings-nav")
        .width(SIDE_PANEL_WIDTH)
        .height(FILL);

        let mut content = Column::new()
            .id("party-settings-page")
            .width(FILL)
            .max_width(PAGE_MOST)
            .padding_custom(Padding::new().right(PANEL_GAP).bottom(PANEL_GAP))
            .spacing(PANEL_GAP)
            // The shadow of the last card reaches past the end of the column.
            .overflow_visible()
            .child(page_header(&tokens, page));
        let admin = model.party_admin();
        let access = model.party().access;
        let mut bar: Option<Stack> = None;
        match page {
            // A list the party refused says so, in place of the list.
            PartySettingsPage::Members | PartySettingsPage::JoinCodes | PartySettingsPage::Bans
                if access.refused(page) =>
            {
                content = content.child(refused(&tokens, page));
            }
            PartySettingsPage::Overview => {
                content = content
                    .child(stat_tiles(&tokens, &admin.stats))
                    .child(split(
                        &tokens,
                        PANEL_GAP,
                        [
                            Column::new()
                                .overflow_visible()
                                .child(profile_card(&tokens, &model, &admin)),
                            Column::new()
                                .overflow_visible()
                                .child(access_card(&tokens, &model, &admin)),
                        ],
                    ));
            }
            PartySettingsPage::Roles => {
                content = content.child(party_roles::page(&tokens, &model, &admin.roles));
                bar = Some(party_roles::save_bar(&tokens, &model, &admin.roles));
            }
            PartySettingsPage::Members => {
                content = content.child(party_members::page(
                    ctx,
                    &tokens,
                    &model,
                    &admin,
                    &self.member_menu,
                ));
            }
            PartySettingsPage::JoinCodes => {
                content = content.child(party_codes::page(&tokens, &model, &admin));
            }
            PartySettingsPage::Bans => {
                content = content.child(party_audit::bans_card(&tokens, &model, &admin.bans));
            }
            // The log, and under it the bans it keeps mentioning.
            PartySettingsPage::AuditLog => {
                content = content.child(if access.refused(PartySettingsPage::AuditLog) {
                    refused(&tokens, PartySettingsPage::AuditLog)
                } else {
                    party_audit::audit_card(&tokens, &model, &admin.audit)
                });
                if access.opens(PartySettingsPage::Bans) {
                    content = content.child(if access.refused(PartySettingsPage::Bans) {
                        refused(&tokens, PartySettingsPage::Bans)
                    } else {
                        party_audit::bans_card(&tokens, &model, &admin.bans)
                    });
                }
            }
            PartySettingsPage::Channels => {
                content = content.child(party_channels::page(
                    &tokens,
                    &model,
                    &admin,
                    &model.voice_rooms(),
                    &model.text_channels(),
                ));
            }
        }

        // The page scrolls; a bar under it stays in view.
        // A page comes in over the one before it, which fades out; the
        // bar of a page fades as it comes and goes with the page.
        let mut page_column = Column::new().flex(1.0).height(FILL).keeps_leaving().child(
            Stack::new().width(FILL).flex(1.0).child(swapped(
                tokens.motion,
                page.slug(),
                Enter::Page,
                ScrollVertical::new(content)
                    .scrollbar(scrollbar(&tokens))
                    .width(FILL)
                    .height(FILL),
            )),
        );
        if let Some(bar) = bar {
            page_column = page_column.child(
                Column::new()
                    .key("party-settings-bar")
                    .entering(tokens.motion, Enter::Fade)
                    .leaving(tokens.motion, Exit::Fade)
                    .width(FILL)
                    .max_width(PAGE_MOST)
                    .padding_custom(
                        Padding::new()
                            .top(PANEL_GAP)
                            .right(PANEL_GAP)
                            .bottom(PANEL_GAP),
                    )
                    .overflow_visible()
                    .child(bar),
            );
        }

        Row::new()
            .width(FILL)
            .height(FILL)
            .padding_left(PANEL_GAP)
            .spacing(PANEL_GAP)
            .child(
                Column::new()
                    .height(FILL)
                    .padding_bottom(PANEL_GAP)
                    .child(navigation),
            )
            .child(page_column)
    }
}

const fn party_icon(icon: PartyIcon) -> Icon {
    match icon {
        PartyIcon::Moon => Icon::PartyMoon,
        PartyIcon::Film => Icon::PartyFilm,
        PartyIcon::Shield => Icon::PartyShield,
        PartyIcon::Server => Icon::PartyServer,
    }
}

const fn page_icon(page: PartySettingsPage) -> Icon {
    match page {
        PartySettingsPage::Overview => Icon::Overview,
        PartySettingsPage::Channels => Icon::Hash,
        PartySettingsPage::Roles => Icon::PartyShield,
        PartySettingsPage::Members => Icon::Members,
        PartySettingsPage::JoinCodes => Icon::Ticket,
        PartySettingsPage::Bans => Icon::Ban,
        PartySettingsPage::AuditLog => Icon::AuditLog,
    }
}

/// The party, the way back to its channels, and the pages.
fn navigation(
    tokens: &Tokens,
    model: &ShellModel,
    party: &PartyHeader,
    current: PartySettingsPage,
) -> Column {
    let hover = tokens.row_hover.fill;
    let list = Column::new()
        .width(FILL)
        .flex(1.0)
        .spacing(2.0)
        .child(
            Row::new()
                .width(FILL)
                .padding_custom(Padding::new().top(6.0).right(4.0).bottom(10.0).left(8.0))
                .spacing(10.0)
                .align_items(Alignment::Center)
                .child(
                    surfaced!(
                        Row::new()
                            .size(36.0, 36.0)
                            .align_items(Alignment::Center)
                            .justify(Justify::Center),
                        tokens.tile_party
                    )
                    .child(match &party.picture {
                        Some(picture) => {
                            party_picture(picture, 36.0, tokens.tile_party.radius).into()
                        }
                        None => Element::from(icon(party_icon(party.icon), 18.0, tokens.text)),
                    }),
                )
                .child(
                    Column::new()
                        .flex(1.0)
                        .spacing(1.0)
                        .child(text(TextRole::Title, tokens.text, &party.name))
                        .child(text(
                            TextRole::Caption,
                            tokens.text_muted,
                            msg::party_menu_settings(),
                        )),
                ),
        )
        .child(
            control(tokens)
                .id("party-settings-back")
                .width(FILL)
                .height(NAV_ROW)
                .padding_horizontal(10.0)
                .spacing(10.0)
                .align_items(Alignment::Center)
                .rounded(RADIUS_CONTROL)
                .hover_fill(hover)
                .on_click(model.command(Command::ClosePartySettings))
                .child(icon(Icon::Back, 16.0, tokens.text_secondary))
                .child(text(
                    TextRole::Label,
                    tokens.text,
                    msg::party_settings_back(),
                )),
        )
        .child(
            Column::new()
                .width(FILL)
                .padding_custom(Padding::new().top(6.0).bottom(7.0))
                .child(Rect::new(FILL, 1.0).background(tokens.hairline)),
        );
    // Only the pages the permissions open.
    let mut pages = Column::new().width(FILL).spacing(2.0).arrows();
    for page in party.access.pages.iter().copied() {
        pages = pages.child(nav_row(tokens, model, page, page == current));
    }
    list.child(pages)
}

/// The card of a list the party refused to send: the user may not see it.
fn refused(tokens: &Tokens, page: PartySettingsPage) -> Stack {
    glass(
        &tokens.panel_reading,
        Row::new()
            .width(FILL)
            .height(REFUSED)
            .padding_horizontal(24.0)
            .align_items(Alignment::Center)
            .child(
                text(
                    TextRole::Body,
                    tokens.text_muted,
                    msg::party_settings_hidden(),
                )
                .id(format!("{}-refused-text", page.slug())),
            ),
    )
    .id(format!("{}-refused", page.slug()))
    .width(FILL)
    .height(REFUSED)
}

/// The height of the card of a refused list.
const REFUSED: f32 = 72.0;

fn nav_row(tokens: &Tokens, model: &ShellModel, page: PartySettingsPage, current: bool) -> Button {
    let (icon_color, label_color) = if current {
        (tokens.accent, tokens.text)
    } else {
        (tokens.text_secondary, tokens.text_secondary)
    };
    let row = control(tokens)
        .shows_page(current)
        .id(format!("party-settings-{}", page.slug()))
        .width(FILL)
        .height(NAV_ROW)
        .padding_horizontal(10.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .on_click(model.command(Command::ShowPartySettings(page)))
        .child(icon(page_icon(page), 16.0, icon_color))
        .child(text(TextRole::Label, label_color, page.label()));
    let row = row.selectable(current, tokens.row_selected, tokens.row_hover.fill);
    if current { row.class("current") } else { row }
}

/// The title of a page and the line under it, on the backdrop.
fn page_header(tokens: &Tokens, page: PartySettingsPage) -> Column {
    Column::new()
        .width(FILL)
        .padding_custom(Padding::new().top(22.0).bottom(21.0).left(10.0))
        .spacing(3.0)
        .child(text(TextRole::HeadingLarge, tokens.text, page.title()).id("party-settings-title"))
        .child(paragraph(TextRole::Body, tokens.text_secondary, page.summary()).width(FILL))
}

// --- Overview ---

/// One tile of numbers: what it counts, the number, and a line about it.
fn stat_tile(
    tokens: &Tokens,
    id: &'static str,
    label: impl Into<Element>,
    name: &str,
    value: &str,
    detail: impl Into<Element>,
) -> Stack {
    glass(
        &tokens.panel_reading,
        Column::new()
            .width(FILL)
            .height(FILL)
            .padding_custom(Padding::new().top(14.0).right(18.0).bottom(10.0).left(18.0))
            .spacing(6.0)
            .child(
                Row::new()
                    .height(16.0)
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .child(label)
                    .child(text(TextRole::Control, tokens.text_secondary, name)),
            )
            .child(
                Row::new()
                    .width(FILL)
                    .min_height(30.0)
                    .spacing(10.0)
                    .align_items(Alignment::Center)
                    .child(text(TextRole::HeadingLarge, tokens.text, value))
                    .child(detail),
            ),
    )
    .id(id)
    .flex(1.0)
    .min_height(STAT_TILE)
}

/// The four tiles at the top of Overview: in one row, or two to a row
/// where the window is narrow.
fn stat_tiles(tokens: &Tokens, stats: &PartyStats) -> Column {
    let line =
        |content: String| paragraph(TextRole::Caption, tokens.text_muted, &content).flex(1.0);
    let glyph = |glyph: Icon| -> Element { icon(glyph, 14.0, tokens.text_secondary).into() };
    let storage: Element = Row::new()
        .flex(1.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(text(
            TextRole::Caption,
            tokens.text_muted,
            &msg::party_stat_storage_total(&stats.storage_total),
        ))
        .child(
            Row::new()
                .id("party-storage-bar")
                .flex(1.0)
                .height(4.0)
                .rounded(2.0)
                .clip()
                .background(tokens.switch_track)
                .child(
                    Rect::new(
                        Dimension::Pct(stats.storage_fraction.clamp(0.0, 1.0) * 100.0),
                        4.0,
                    )
                    .id("party-storage-used")
                    .rounded(2.0)
                    .background(tokens.accent),
                ),
        )
        .into();
    let tiles = [
        stat_tile(
            tokens,
            "party-stat-members",
            glyph(Icon::Members),
            msg::party_stat_members(),
            &stats.members.to_string(),
            line(msg::party_stat_members_new(stats.joined_this_month)),
        ),
        stat_tile(
            tokens,
            "party-stat-online",
            Rect::new(8.0, 8.0).rounded(4.0).background(tokens.online),
            msg::party_stat_online(),
            &stats.online.to_string(),
            line(msg::party_stat_online_voice(stats.in_voice)),
        ),
        stat_tile(
            tokens,
            "party-stat-rooms",
            glyph(Icon::Speaker),
            msg::channels_voice_rooms(),
            &stats.voice_rooms.to_string(),
            line(msg::party_stat_rooms_used(
                stats.voice_rooms_in_use,
                stats.text_channels,
            )),
        ),
        stat_tile(
            tokens,
            "party-stat-storage",
            glyph(Icon::Storage),
            msg::party_stat_storage(),
            &stats.storage_used,
            storage,
        ),
    ];
    let per_row = if tokens.fit.narrow { 2 } else { 4 };
    let mut rows = Column::new()
        .width(FILL)
        .spacing(PANEL_GAP)
        .overflow_visible();
    let mut tiles = tiles.into_iter().peekable();
    while tiles.peek().is_some() {
        let row = Row::new().width(FILL).align_items(Alignment::Stretch);
        let mut row = row.spacing(PANEL_GAP).overflow_visible();
        for tile in tiles.by_ref().take(per_row) {
            row = row.child(tile);
        }
        rows = rows.child(row);
    }
    rows
}

/// "Profile": the party's picture, name and description.
/// Space above the label of a field of the Profile card.
const FIELD_GAP: f32 = 21.0;
const PROFILE_BODY: f32 = PICTURE
    + (FIELD_GAP + 16.0 + 9.0 + FIELD)
    + (FIELD_GAP + 16.0 + 9.0 + DESCRIPTION)
    + 9.0
    + 16.0;
const DIVIDER: f32 = DIVIDER_GAP.0 + 1.0 + DIVIDER_GAP.1;
const ACCESS_BODY: f32 =
    ROW + DIVIDER + ROW + 12.0 + FIELD + DIVIDER + TALL_ROW + DIVIDER + TALL_ROW;
/// The two cards of Overview stand side by side and end together.
const OVERVIEW_BODY: f32 = PROFILE_BODY.max(ACCESS_BODY);

fn profile_card(tokens: &Tokens, model: &ShellModel, admin: &PartyAdmin) -> Stack {
    let hover = tokens.control_hover.fill;
    let party = model.party();
    let commit = model.clone();
    let tile = Surface {
        radius: 14.0,
        ..tokens.tile_party
    };
    let button = |id: &'static str, label: &str, command: AdminCommand| {
        surfaced!(
            control(tokens)
                .id(id)
                .height(36.0)
                .padding_horizontal(14.0)
                .align_items(Alignment::Center)
                .hover_tint(hover)
                .on_click(model.admin(command)),
            tokens.control
        )
        .child(text(TextRole::Label, tokens.text, label))
    };
    let mut picture = Row::new()
        .width(FILL)
        .min_height(PICTURE)
        .spacing(16.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .id("party-picture-tile")
                    .size(PICTURE, PICTURE)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                tile
            )
            .child(match &party.picture {
                Some(picture) => party_picture(picture, PICTURE, tile.radius)
                    .id("party-picture-shown")
                    .into(),
                None => Element::from(icon(party_icon(party.icon), 28.0, tokens.text)),
            }),
        )
        .child(
            Column::new()
                .flex(1.0)
                .spacing(4.0)
                .child(text(TextRole::Label, tokens.text, msg::party_picture()))
                .child(
                    paragraph(
                        TextRole::Caption,
                        tokens.text_muted,
                        msg::party_picture_hint(),
                    )
                    .width(FILL),
                ),
        );
    // A party that has a picture can go back to having none.
    if party.picture.is_some() {
        picture = picture.child(button(
            "party-remove-picture",
            msg::common_remove(),
            AdminCommand::RemovePartyPicture,
        ));
    }
    let picture = picture.child(button(
        "party-change-picture",
        msg::common_change(),
        AdminCommand::ChangePartyPicture,
    ));
    let name = surfaced!(
        Row::new()
            .id("party-name")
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
            model.admin_texts().name.clone(),
        )
        .id("party-name-input")
        .called(msg::party_name())
        .placeholder(msg::party_name_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
        move || commit.dispatch(Command::Admin(AdminCommand::CommitPartyProfile)),
    ));
    let description = surfaced!(
        Row::new()
            .id("party-description")
            .width(FILL)
            .height(DESCRIPTION)
            .padding_custom(Padding::new().top(11.0).right(12.0).bottom(11.0).left(12.0)),
        tokens.field
    )
    .child(
        text_area(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.admin_texts().description.clone(),
        )
        .id("party-description-input")
        .called(msg::party_description())
        .placeholder(msg::party_description_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .height(FILL),
    );
    let count = admin.description.chars().count();
    card(
        tokens,
        "party-profile",
        msg::party_profile(),
        None,
        None,
        OVERVIEW_BODY,
        Column::new()
            .width(FILL)
            .child(picture)
            .child(Spacer::new().height(FIELD_GAP))
            .child(field_label(tokens, msg::party_name()))
            .child(Spacer::new().height(9.0))
            .child(name)
            .child(Spacer::new().height(FIELD_GAP))
            .child(field_label(tokens, msg::party_description()))
            .child(Spacer::new().height(9.0))
            .child(description)
            .child(Spacer::new().height(9.0))
            .child(
                Row::new()
                    .width(FILL)
                    .justify(Justify::SpaceBetween)
                    .child(caption(tokens.text_muted, msg::party_description_hint()))
                    .child(
                        text(
                            TextRole::Caption,
                            if count > PartyAdmin::DESCRIPTION_MAX {
                                tokens.danger_label
                            } else {
                                tokens.text_muted
                            },
                            &format!("{count} / {}", PartyAdmin::DESCRIPTION_MAX),
                        )
                        .id("party-description-count"),
                    ),
            ),
    )
}

/// A setting of the Access card: its name and a line about it, and what
/// stands at its end.
pub(crate) fn setting(
    tokens: &Tokens,
    (title, hint): (&str, &str),
    control: impl Into<Element>,
    height: f32,
) -> Row {
    // The line about the setting is a sentence: it wraps where the card
    // is narrow, and the setting is as high as it then needs.
    Row::new()
        .width(FILL)
        .min_height(height)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            Column::new()
                .flex(1.0)
                .spacing(3.0)
                .child(paragraph(TextRole::Label, tokens.text, title).width(FILL))
                .child(paragraph(TextRole::Caption, tokens.text_muted, hint).width(FILL)),
        )
        .child(control)
}

/// A hairline between two settings, with `above` and `below` it.
pub(crate) fn divider(tokens: &Tokens, (above, below): (f32, f32)) -> Column {
    Column::new()
        .width(FILL)
        .child(Spacer::new().height(above))
        .child(Rect::new(FILL, 1.0).background(tokens.hairline))
        .child(Spacer::new().height(below))
}

/// A square button that copies what stands next to it.
fn copy_button(tokens: &Tokens, id: &'static str, side: f32) -> Button {
    surfaced!(
        icon_button(
            tokens,
            Icon::Copy,
            15.0,
            tokens.text,
            (side, side),
            RADIUS_CONTROL,
            tokens.control_hover.fill,
        )
        .id(id),
        tokens.control
    )
}

/// The value in use, drawn as the closed field of a list.
pub(crate) fn list_field(
    tokens: &Tokens,
    id: &'static str,
    glyph: Option<Icon>,
    value: &str,
) -> Button {
    let mut field = surfaced!(
        control(tokens)
            .id(id)
            .height(TALL_ROW)
            .padding_horizontal(12.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        tokens.field
    );
    if let Some(glyph) = glyph {
        field = field.child(icon(glyph, 15.0, tokens.text_secondary));
    }
    field
        .child(text(TextRole::Body, tokens.text, value))
        .child(Spacer::new().flex(1.0))
        .child(icon(Icon::CaretDown, 13.0, tokens.text_muted))
}

/// "Access": where the party is, its key, and who may join.
fn access_card(tokens: &Tokens, model: &ShellModel, admin: &PartyAdmin) -> Stack {
    let address = Row::new()
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::CodeBody, tokens.text, &admin.address).id("party-address"))
        .child(
            copy_button(tokens, "party-copy-address", 32.0)
                .on_click(model.admin(AdminCommand::CopyPartyAddress))
                .named(msg::party_menu_copy_address()),
        );
    let fingerprint = Row::new()
        .width(FILL)
        .spacing(8.0)
        .child(
            surfaced!(
                Row::new()
                    .flex(1.0)
                    .height(FIELD)
                    .padding_horizontal(13.0)
                    .align_items(Alignment::Center),
                tokens.field
            )
            .child(
                text(TextRole::CodeLarge, tokens.text, &admin.fingerprint).id("party-fingerprint"),
            ),
        )
        .child(
            copy_button(tokens, "party-copy-key", FIELD)
                .on_click(model.admin(AdminCommand::CopyPartyKey))
                .named(msg::control_copy_fingerprint()),
        );
    let join_policy = opens_list(
        model,
        ListField::JoinPolicy,
        list_field(tokens, "party-join-policy", None, admin.join_policy.label()),
    )
    .called(msg::party_join_policy())
    .min_width(LIST_WIDTH);
    let default_channel = opens_list(
        model,
        ListField::DefaultChannel,
        list_field(
            tokens,
            "party-default-channel",
            Some(Icon::Speaker),
            &admin.default_channel,
        ),
    )
    .called(msg::party_join_channel())
    .width(LIST_WIDTH);

    card(
        tokens,
        "party-access",
        msg::party_access(),
        None,
        None,
        OVERVIEW_BODY,
        Column::new()
            .width(FILL)
            .child(setting(
                tokens,
                (msg::party_address(), msg::party_address_hint()),
                address,
                ROW,
            ))
            .child(divider(tokens, DIVIDER_GAP))
            .child(setting(
                tokens,
                (msg::party_key(), msg::party_key_hint()),
                Spacer::new(),
                ROW,
            ))
            .child(Spacer::new().height(12.0))
            .child(fingerprint)
            .child(divider(tokens, DIVIDER_GAP))
            .child(setting(
                tokens,
                (msg::party_join_policy(), admin.join_policy.hint()),
                join_policy,
                TALL_ROW,
            ))
            .child(divider(tokens, DIVIDER_GAP))
            .child(setting(
                tokens,
                (msg::party_join_channel(), msg::party_join_channel_hint()),
                default_channel,
                TALL_ROW,
            )),
    )
}
