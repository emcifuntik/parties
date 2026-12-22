//! The Members page of the party settings: everyone who has joined, with
//! their role, how they joined, when they were last seen and where they keep
//! their key; and the menu of what a moderator can do to one of them.

use lurq::{
    app::ctx::Ctx,
    components::{Button, Column, Placement, Rect, Row, Spacer, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, color::Color, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Grouped, Named, Role, Said, control, hangs},
    icon::{Icon, icon},
    icon_button, menu_below,
    party_settings::{Tall, filter_chip, role_badge},
    surface::{FILL, glass, glass_fitted, surfaced},
};
use crate::{
    commands::AdminCommand,
    model::{MemberFilter, MemberKey, MemberRow, PartyAdmin, PartyMembers, Presence, Roles},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{fixed, text, text_input},
    },
    view_model::ShellModel,
};

const PADDING: f32 = 28.0;
/// Height of the search field and of the line it stands on.
const TOOLBAR: f32 = 36.0;
const SEARCH_WIDTH: f32 = 300.0;
/// Height of a member: the hairline above and the row.
const ROW: f32 = 48.0;
/// Height of the button under the table.
const FOOTER: f32 = 32.0;
/// The columns. The member and how they joined share the width that is
/// left, in this proportion; the others are as wide as their widest value.
const MEMBER_FLEX: f32 = 264.0;
const JOINED_FLEX: f32 = 306.0;
const ROLE_WIDTH: f32 = 166.0;
const SEEN_WIDTH: f32 = 146.0;
const KEY_WIDTH: f32 = 174.0;
const MORE: f32 = 28.0;
/// The menu of a member.
const MENU_WIDTH: f32 = 200.0;
const MENU_ROW: f32 = 34.0;
const MENU_PADDING: f32 = 6.0;
const MENU_RULE: f32 = 9.0;

/// The page: one card with the search, the filters and the table. `anchor`
/// is the reference the open menu hangs from.
pub(crate) fn page(
    ctx: &Ctx,
    tokens: &Tokens,
    model: &ShellModel,
    admin: &PartyAdmin,
    anchor: &ElementRef,
) -> Stack {
    let members = &admin.members;
    let visible = members.visible();
    // What the party does not tell is not drawn: a party that says nothing
    // of its members' keys has no column for them.
    let keys = keys_known(members);

    let mut table = Tall::new()
        .push(toolbar(tokens, model, admin), TOOLBAR)
        .gap(26.0)
        .push(header(tokens, keys), 16.0)
        .gap(9.0);
    let mut rows = Tall::new();
    for row in &visible {
        let open = members.menu == Some(row.user);
        rows = rows.push(
            member_row(
                tokens,
                model,
                &admin.roles,
                row,
                open.then_some(anchor),
                keys,
            ),
            ROW,
        );
    }
    table = table.group(rows);
    if visible.is_empty() {
        table = table.push(
            Column::new()
                .width(FILL)
                .height(ROW)
                .child(Rect::new(FILL, 1.0).background(tokens.hairline))
                .child(
                    Row::new()
                        .id("members-empty")
                        .width(FILL)
                        .flex(1.0)
                        .align_items(Alignment::Center)
                        .justify(Justify::Center)
                        .child(text(
                            TextRole::Detail,
                            tokens.text_muted,
                            msg::admin_members_none_match(),
                        )),
                ),
            ROW,
        );
    }
    table = table
        .push(Rect::new(FILL, 1.0).background(tokens.hairline), 1.0)
        .gap(14.0)
        .push(footer(tokens, model, members, visible.len()), FOOTER);

    let (column, height) = table.finish();
    let mut column = column.padding(PADDING);
    // The menu hangs from the button of its row, under it, flush right.
    if let Some(row) = members
        .menu
        .and_then(|user| members.rows.iter().find(|row| row.user == user))
        .filter(|row| row.actions.any())
    {
        column = column.child(
            hangs(
                ctx,
                model,
                anchor.clone(),
                model.member_menu_signal(),
                menu_below(tokens, member_menu(tokens, model, row)),
            )
            .placement(Placement::BottomEnd)
            .offset(0.0, 6.0),
        );
    }
    // As high as what is in it: the toolbar takes a second line where
    // the card is narrow.
    glass(
        &tokens.panel_reading,
        column.min_height(PADDING * 2.0 + height),
    )
    .id("members-card")
    .width(FILL)
}

/// Whether the party told the key of any member the page has loaded.
fn keys_known(members: &PartyMembers) -> bool {
    members.rows.iter().any(|row| !row.fingerprint.is_empty())
}

fn toolbar(tokens: &Tokens, model: &ShellModel, admin: &PartyAdmin) -> Row {
    let members = &admin.members;
    let search = surfaced!(
        Row::new()
            .id("members-search")
            .width(SEARCH_WIDTH)
            .height(TOOLBAR)
            .padding_horizontal(12.0)
            .spacing(9.0)
            .align_items(Alignment::Center),
        tokens.field
    )
    .child(icon(Icon::Search, 15.0, tokens.text_muted))
    .child(
        text_input(
            TextRole::Detail,
            tokens.text,
            tokens.text_muted,
            model.admin_texts().member_search.clone(),
        )
        .id("members-search-input")
        .called(msg::control_search_members())
        .placeholder(if keys_known(members) {
            msg::admin_members_search_key()
        } else {
            msg::admin_members_search()
        })
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
    );

    // The filters that do not fit beside the search go under it.
    let row = Row::new()
        .width(FILL)
        .min_height(TOOLBAR)
        .spacing(8.0)
        .wrap()
        .align_items(Alignment::Center)
        .child(search)
        .child(Spacer::new().width(4.0));
    let mut filters = Row::new()
        .arrows()
        .spacing(8.0)
        .align_items(Alignment::Center);
    for filter in MemberFilter::ALL {
        let count = match filter {
            MemberFilter::All => members.total,
            MemberFilter::Online => members.online,
            MemberFilter::Offline => members.total.saturating_sub(members.online),
        };
        filters = filters.child(
            filter_chip(
                tokens,
                format!("members-filter-{}", filter.slug()),
                filter.label(),
                Some(count),
                members.filter == filter,
            )
            .on_click(model.admin(AdminCommand::SetMemberFilter(filter))),
        );
    }

    // The role the list is narrowed to. The list of roles behind the chip
    // is not built: a click moves to the next role.
    let role = members.role_filter.and_then(|id| admin.roles.get(id));
    let hover = tokens.control_hover.fill;
    let lit = role.is_some();
    let surface = Surface {
        radius: 10.0,
        ..if lit {
            tokens.control_lit
        } else {
            tokens.control
        }
    };
    let chip = surfaced!(
        control(tokens)
            .id("members-filter-role")
            .height(32.0)
            .padding_horizontal(10.0)
            .spacing(7.0)
            .align_items(Alignment::Center)
            .on_click(model.admin(AdminCommand::CycleMemberRoleFilter)),
        surface
    )
    .child(icon(Icon::PartyShield, 14.0, tokens.text_secondary))
    .child(text(
        TextRole::Label,
        tokens.text,
        role.map_or(msg::admin_members_any_role(), |role| role.name.as_str()),
    ))
    .child(icon(Icon::CaretDown, 12.0, tokens.text_muted));
    let chip = if lit {
        chip.class("current")
    } else {
        chip.hover_tint(hover)
    };

    row.child(filters)
        .child(chip)
        .child(Spacer::new().flex(1.0))
        .child(
            Row::new()
                .spacing(7.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Sort, 14.0, tokens.text_secondary))
                .child(fixed(
                    TextRole::Control,
                    tokens.text_secondary,
                    msg::admin_members_sorted(),
                )),
        )
}

/// The headings of the table. In a narrow window the table has three
/// columns: how a member joined stands under their name, and their key,
/// where the party tells one, under when they were last seen.
fn header(tokens: &Tokens, keys: bool) -> Row {
    let head = |title: &str| text(TextRole::Control, tokens.text_muted, title);
    let row = Row::new()
        .width(FILL)
        .height(16.0)
        .align_items(Alignment::Center);
    if tokens.fit.narrow {
        let seen = if keys {
            msg::admin_members_column_seen_key()
        } else {
            msg::admin_members_column_seen()
        };
        return row
            .child(
                Row::new()
                    .flex(1.0)
                    .child(head(msg::admin_members_column_member_joined())),
            )
            .child(
                Row::new()
                    .width(ROLE_WIDTH)
                    .child(head(msg::admin_members_column_role())),
            )
            .child(Row::new().width(SEEN_WIDTH).child(head(seen)))
            .child(Spacer::new().width(MORE));
    }
    let mut row = row
        .child(
            Row::new()
                .flex(MEMBER_FLEX)
                .child(head(msg::admin_members_column_member())),
        )
        .child(
            Row::new()
                .width(ROLE_WIDTH)
                .child(head(msg::admin_members_column_role())),
        )
        .child(
            Row::new()
                .flex(JOINED_FLEX)
                .child(head(msg::admin_members_column_joined())),
        )
        .child(
            Row::new()
                .width(SEEN_WIDTH)
                .child(head(msg::admin_members_column_seen())),
        );
    if keys {
        row = row.child(
            Row::new()
                .id("members-head-key")
                .width(KEY_WIDTH)
                .child(head(msg::admin_members_column_key())),
        );
    }
    row.child(Spacer::new().width(MORE))
}

/// One member. `anchor` is given to the row whose menu is open.
fn member_row(
    tokens: &Tokens,
    model: &ShellModel,
    roles: &Roles,
    row: &MemberRow,
    anchor: Option<&ElementRef>,
    keys: bool,
) -> Column {
    let offline = row.presence == Presence::Offline;
    let (name_color, text_color): (Color, Color) = if offline {
        (tokens.text_secondary, tokens.text_muted)
    } else {
        (tokens.text, tokens.text_body)
    };
    let id = row.user.0;

    let narrow = tokens.fit.narrow;
    // The name gives way to what stands beside it and ends in an
    // ellipsis; "you" and the mark of a mute keep their width.
    let mut name = Row::new()
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, name_color, &row.name).id(format!("member-row-{id}-name")));
    if row.is_self {
        name = name.child(fixed(
            TextRole::Caption,
            tokens.text_muted,
            msg::common_you(),
        ));
    }
    if row.server_muted {
        name = name.child(Row::new().id(format!("member-row-{id}-muted")).child(icon(
            Icon::MicOff,
            14.0,
            tokens.danger_icon,
        )));
    }
    let who = Row::new()
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(avatar(
            tokens,
            &row.avatar,
            AvatarLook::plain(28.0)
                .presence(row.presence)
                .dimmed(offline),
        ));
    let who = if narrow {
        who.flex(1.0).child(
            Column::new()
                .flex(1.0)
                .spacing(1.0)
                .child(name.width(FILL))
                .child(text(TextRole::Caption, tokens.text_muted, &row.joined)),
        )
    } else {
        who.flex(MEMBER_FLEX).child(name.flex(1.0))
    };

    let role: Element = match roles.get(row.role) {
        Some(role) => role_badge(tokens, role, offline).into(),
        None => Spacer::new().into(),
    };
    let (key_icon, key_color) = match row.key {
        MemberKey::Hardware => (Icon::ShieldCheck, tokens.accent),
        MemberKey::Software => (Icon::Key, tokens.text_muted),
    };

    let hover = tokens.row_hover.fill;
    let more = icon_button(
        tokens,
        Icon::More,
        16.0,
        tokens.text_muted,
        (MORE, MORE),
        RADIUS_CHIP,
        hover,
    )
    .id(format!("member-row-{id}-more"))
    .expanded(anchor.is_some())
    .on_click(model.admin(AdminCommand::ToggleMemberMenu(row.user)));
    let more = match anchor {
        Some(anchor) => more
            .background(tokens.control.fill)
            .class("open")
            .ref_element(anchor.clone()),
        None => more,
    };
    // A member the user may do nothing to has no menu: the space stays,
    // so that the columns line up.
    let more: Element = if row.actions.any() {
        more.named(msg::control_more())
    } else {
        Spacer::new().width(MORE).height(MORE).into()
    };

    let key = Row::new()
        .spacing(if narrow { 6.0 } else { 9.0 })
        .align_items(Alignment::Center)
        .child(icon(key_icon, if narrow { 12.0 } else { 14.0 }, key_color));
    let cells = Row::new()
        .id(format!("member-row-{id}"))
        .width(FILL)
        .flex(1.0)
        .align_items(Alignment::Center)
        .child(who)
        .child(Row::new().width(ROLE_WIDTH).child(role));
    let cells = if narrow {
        let seen = Column::new().width(SEEN_WIDTH).spacing(1.0).child(text(
            TextRole::Detail,
            text_color,
            &row.last_seen,
        ));
        cells.child(if keys {
            seen.child(key.child(text(TextRole::Caption, tokens.text_muted, row.key.label())))
        } else {
            seen
        })
    } else {
        let cells = cells
            .child(Row::new().flex(JOINED_FLEX).child(text(
                TextRole::Detail,
                text_color,
                &row.joined,
            )))
            .child(Row::new().width(SEEN_WIDTH).child(text(
                TextRole::Detail,
                text_color,
                &row.last_seen,
            )));
        if keys {
            cells.child(key.width(KEY_WIDTH).child(text(
                TextRole::Detail,
                text_color,
                row.key.label(),
            )))
        } else {
            cells
        }
    };
    Column::new()
        .width(FILL)
        .height(ROW)
        .child(Rect::new(FILL, 1.0).background(tokens.hairline))
        .child(cells.child(more))
}

fn footer(tokens: &Tokens, model: &ShellModel, members: &PartyMembers, visible: usize) -> Row {
    let loaded = members.rows.len();
    let summary = if members.narrowed() {
        msg::admin_members_match(visible, loaded)
    } else {
        msg::admin_members_showing(loaded, members.total)
    };
    let mut row = Row::new()
        .width(FILL)
        .height(FOOTER)
        .align_items(Alignment::Center)
        .child(text(TextRole::Caption, tokens.text_muted, &summary).id("members-summary"))
        .child(Spacer::new().flex(1.0));
    let more = (members.total as usize).saturating_sub(loaded);
    if more > 0 {
        let hover = tokens.control_hover.fill;
        row = row.child(
            surfaced!(
                control(tokens)
                    .id("members-load-more")
                    .height(FOOTER)
                    .padding_horizontal(10.0)
                    .spacing(7.0)
                    .align_items(Alignment::Center)
                    .hover_tint(hover)
                    .on_click(model.admin(AdminCommand::LoadMoreMembers)),
                Surface {
                    radius: 10.0,
                    ..tokens.control
                }
            )
            .child(text(
                TextRole::Control,
                tokens.text,
                &msg::members_show_more(more),
            ))
            .child(icon(Icon::CaretDown, 12.0, tokens.text_muted)),
        );
    }
    row
}

// --- The menu of a member ---

fn menu_row(tokens: &Tokens, id: String, glyph: Icon, label: &str, danger: bool) -> Button {
    let hover = tokens.menu_row_current.fill;
    let (icon_color, label_color) = if danger {
        (tokens.danger_icon, tokens.danger_label)
    } else {
        (tokens.text_secondary, tokens.text)
    };
    control(tokens)
        .role(Role::MenuItem)
        .id(id)
        .height(MENU_ROW)
        .padding_horizontal(10.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .rounded(tokens.menu_row_current.radius)
        .hover_fill(hover)
        .child(icon(glyph, 16.0, icon_color))
        .child(text(TextRole::Label, label_color, label))
}

/// What the user may do to `row`: only what their permissions and their
/// rank allow. The user's own row offers only what one does to oneself.
fn member_menu(tokens: &Tokens, model: &ShellModel, row: &MemberRow) -> Stack {
    let user = row.user;
    let actions = row.actions;
    let mut rows = Column::new()
        .menu_arrows()
        .min_width(MENU_WIDTH)
        .height(FILL)
        .padding(MENU_PADDING)
        .align_items(Alignment::Stretch);
    let mut height = MENU_PADDING * 2.0;
    if actions.roles {
        rows = rows.child(
            menu_row(
                tokens,
                "member-menu-roles".to_owned(),
                Icon::PartyShield,
                msg::member_menu_roles(),
                false,
            )
            .on_click(model.admin(AdminCommand::ChangeMemberRoles(user))),
        );
        height += MENU_ROW;
    }
    if actions.nickname {
        rows = rows.child(
            menu_row(
                tokens,
                "member-menu-nickname".to_owned(),
                Icon::Edit,
                msg::member_menu_nickname(),
                false,
            )
            .on_click(model.admin(AdminCommand::ChangeMemberNickname(user))),
        );
        height += MENU_ROW;
    }
    if actions.mute {
        let (label, mute) = if row.server_muted {
            (msg::member_menu_server_unmute(), false)
        } else {
            (msg::member_menu_server_mute(), true)
        };
        rows = rows.child(
            menu_row(
                tokens,
                "member-menu-mute".to_owned(),
                Icon::MicOff,
                label,
                false,
            )
            .on_click(model.admin(AdminCommand::SetServerMute(user, mute))),
        );
        height += MENU_ROW;
    }
    if actions.kick || actions.ban {
        // The rule parts what removes a member from the rest, when there
        // is a rest.
        if actions.roles || actions.nickname || actions.mute {
            rows = rows.child(
                Column::new()
                    .height(MENU_RULE)
                    .padding_custom(Padding::new().top(4.0).right(4.0).left(4.0))
                    .align_items(Alignment::Stretch)
                    .child(Column::new().height(1.0).background(tokens.hairline)),
            );
            height += MENU_RULE;
        }
        if actions.kick {
            rows = rows.child(
                menu_row(
                    tokens,
                    "member-menu-kick".to_owned(),
                    Icon::Kick,
                    msg::member_menu_kick(),
                    false,
                )
                .on_click(model.admin(AdminCommand::KickMember(user))),
            );
            height += MENU_ROW;
        }
        if actions.ban {
            rows = rows.child(
                menu_row(
                    tokens,
                    "member-menu-ban".to_owned(),
                    Icon::Ban,
                    msg::member_menu_ban(),
                    true,
                )
                .on_click(model.admin(AdminCommand::BanMember(user))),
            );
            height += MENU_ROW;
        }
    }
    // A popup is measured without a height limit, so the glass needs its
    // height spelled out.
    glass_fitted(&tokens.menu, rows)
        .id("member-menu")
        .min_width(MENU_WIDTH)
        .height(height)
}
