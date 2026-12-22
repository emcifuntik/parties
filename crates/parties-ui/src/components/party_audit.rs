//! The audit log and the bans of the party settings: what changed and who
//! changed it, and the keys that are kept out.

use lurq::{
    components::{Column, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    party_settings::{Tall, filter_chip},
    surface::{FILL, glass, surfaced},
};
use crate::{
    commands::AdminCommand,
    model::{AuditActor, AuditEntry, AuditFilter, AuditLog, AuditPart, Avatar, Ban},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

const PADDING: f32 = 28.0;
/// Height of the line the title and the filters stand on.
const HEAD: f32 = 32.0;
/// Height of an entry of the log: the hairline above and the row.
const ENTRY: f32 = 40.0;
/// Height of a ban.
const BAN: f32 = 44.0;
/// Height of a ban of two lines, in a narrow window.
const BAN_TWO_LINES: f32 = 52.0;

/// The height of a ban in a window of this width.
const fn ban_height(tokens: &Tokens) -> f32 {
    if tokens.fit.narrow {
        BAN_TWO_LINES
    } else {
        BAN
    }
}

/// Side of the picture of who did something.
const ACTOR: f32 = 22.0;
/// Width of the column with the time of an entry.
const WHEN_WIDTH: f32 = 131.0;
/// The columns of the bans: the reason takes the width that is left.
const NAME_WIDTH: f32 = 206.0;
const FINGERPRINT_WIDTH: f32 = 266.0;
const BY_WIDTH: f32 = 213.0;
const UNBAN_WIDTH: f32 = 57.0;

/// A small square with a glyph, where a person would have a picture: the
/// server, or a key nobody knows by name.
fn glyph_tile(tokens: &Tokens, glyph: Icon) -> Row {
    surfaced!(
        Row::new()
            .size(ACTOR, ACTOR)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        Surface {
            radius: 6.0,
            ..tokens.control
        }
    )
    .child(icon(glyph, 12.0, tokens.text_secondary))
}

fn entry_row(tokens: &Tokens, entry: &AuditEntry, index: usize) -> Column {
    let picture: Element = match &entry.actor {
        AuditActor::Member {
            avatar: picture, ..
        } => avatar(tokens, picture, AvatarLook::plain(ACTOR)).into(),
        AuditActor::Server => glyph_tile(tokens, Icon::Storage).into(),
    };
    let mut line = Row::new()
        .flex(1.0)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::LabelStrong, tokens.text, entry.actor.name()));
    for part in &entry.action {
        line = line.child(match part {
            AuditPart::Text(content) => text(TextRole::Detail, tokens.text_body, content),
            AuditPart::Code(content) => text(TextRole::CodeBody, tokens.text_body, content),
        });
    }
    let rule: Element = if index == 0 {
        Spacer::new().height(1.0).into()
    } else {
        Rect::new(FILL, 1.0).background(tokens.hairline).into()
    };
    Column::new().width(FILL).height(ENTRY).child(rule).child(
        Row::new()
            .id(format!("audit-entry-{index}"))
            .width(FILL)
            .flex(1.0)
            .spacing(12.0)
            .align_items(Alignment::Center)
            .child(picture)
            .child(line)
            .child(text(
                TextRole::Caption,
                tokens.text_muted,
                entry.category.label(),
            ))
            .child(
                Row::new()
                    .width(WHEN_WIDTH)
                    .justify(Justify::End)
                    .child(text(TextRole::Caption, tokens.text_muted, &entry.when)),
            ),
    )
}

/// "Audit log": the entries, newest first, and the filters by what they are
/// about.
pub(crate) fn audit_card(tokens: &Tokens, model: &ShellModel, audit: &AuditLog) -> Stack {
    // The filters go under the title where they do not fit beside it.
    let mut head = Row::new()
        .width(FILL)
        .min_height(HEAD)
        .spacing(8.0)
        .wrap()
        .align_items(Alignment::Center)
        .child(fixed(
            TextRole::HeadingPage,
            tokens.text,
            msg::audit_title(),
        ))
        .child(Spacer::new().flex(1.0));
    for filter in AuditFilter::ALL {
        head = head.child(
            filter_chip(
                tokens,
                format!("audit-filter-{}", filter.slug()),
                filter.label(),
                None,
                audit.filter == filter,
            )
            .on_click(model.admin(AdminCommand::SetAuditFilter(filter))),
        );
    }

    let visible = audit.visible();
    let mut log = Tall::new().push(head, HEAD).gap(12.0);
    for (index, entry) in visible.iter().enumerate() {
        log = log.push(entry_row(tokens, entry, index), ENTRY);
    }
    if visible.is_empty() {
        log = log.push(
            Row::new()
                .id("audit-empty")
                .width(FILL)
                .height(ENTRY)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(text(
                    TextRole::Detail,
                    tokens.text_muted,
                    msg::audit_nothing_of_kind(),
                )),
            ENTRY,
        );
    }
    if audit.has_older {
        let hover = tokens.control_hover.fill;
        log = log.gap(8.0).push(
            Row::new()
                .width(FILL)
                .height(HEAD)
                .justify(Justify::Center)
                .child(
                    surfaced!(
                        Row::new()
                            .id("audit-load-older")
                            .height(HEAD)
                            .padding_horizontal(11.0)
                            .align_items(Alignment::Center)
                            .cursor(CursorIcon::Pointer)
                            .pressable()
                            .hover_tint(hover)
                            .on_click(model.admin(AdminCommand::LoadOlderAudit)),
                        Surface {
                            radius: 10.0,
                            ..tokens.control
                        }
                    )
                    .child(text(
                        TextRole::Control,
                        tokens.text,
                        msg::common_load_older(),
                    )),
                ),
            HEAD,
        );
    }

    let (column, _) = log.finish();
    glass(&tokens.panel_reading, column.padding(PADDING))
        .id("audit-card")
        .width(FILL)
}

/// One ban. In a narrow window the row has two lines: the fingerprint
/// stands under the name, and who banned under the reason.
fn ban_row(tokens: &Tokens, model: &ShellModel, ban: &Ban, first: bool) -> Column {
    let (picture, name): (Element, &str) = match &ban.name {
        Some(name) => (
            avatar(tokens, &Avatar::monogram(name), AvatarLook::plain(ACTOR)).into(),
            name,
        ),
        None => (
            glyph_tile(tokens, Icon::Key).into(),
            msg::bans_unknown_key(),
        ),
    };
    let hover = tokens.control_hover.fill;
    let rule: Element = if first {
        Spacer::new().height(1.0).into()
    } else {
        Rect::new(FILL, 1.0).background(tokens.hairline).into()
    };
    let cells = Row::new()
        .id(format!("ban-{}", ban.id))
        .width(FILL)
        .flex(1.0)
        .spacing(if tokens.fit.narrow { 12.0 } else { 0.0 })
        .align_items(Alignment::Center);
    let cells = if tokens.fit.narrow {
        cells
            .child(picture)
            .child(
                Column::new()
                    .flex(1.0)
                    .spacing(1.0)
                    .child(text(TextRole::Label, tokens.text, name))
                    .child(text(TextRole::Code, tokens.text_muted, &ban.fingerprint)),
            )
            .child(
                Column::new()
                    .flex(1.0)
                    .spacing(1.0)
                    .child(text(TextRole::Detail, tokens.text_body, &ban.reason))
                    .child(text(TextRole::Caption, tokens.text_muted, &ban.by)),
            )
    } else {
        cells
            .child(
                Row::new()
                    .width(NAME_WIDTH)
                    .spacing(12.0)
                    .align_items(Alignment::Center)
                    .child(picture)
                    .child(text(TextRole::Label, tokens.text, name)),
            )
            .child(Row::new().width(FINGERPRINT_WIDTH).child(text(
                TextRole::CodeBody,
                tokens.text_body,
                &ban.fingerprint,
            )))
            .child(Row::new().flex(1.0).child(text(
                TextRole::Detail,
                tokens.text_body,
                &ban.reason,
            )))
            .child(Row::new().width(BY_WIDTH).child(text(
                TextRole::Detail,
                tokens.text_secondary,
                &ban.by,
            )))
    };
    Column::new()
        .width(FILL)
        .height(ban_height(tokens))
        .child(rule)
        .child(
            cells.child(
                Row::new().width(UNBAN_WIDTH).justify(Justify::End).child(
                    surfaced!(
                        Row::new()
                            .id(format!("ban-{}-unban", ban.id))
                            .height(28.0)
                            .padding_horizontal(10.0)
                            .align_items(Alignment::Center)
                            .cursor(CursorIcon::Pointer)
                            .pressable()
                            .hover_tint(hover)
                            .on_click(model.admin(AdminCommand::Unban(ban.id))),
                        Surface {
                            radius: RADIUS_CHIP,
                            ..tokens.control
                        }
                    )
                    .child(text(
                        TextRole::Control,
                        tokens.text,
                        msg::bans_unban(),
                    )),
                ),
            ),
        )
}

/// "Bans": the keys that may not join.
pub(crate) fn bans_card(tokens: &Tokens, model: &ShellModel, bans: &[Ban]) -> Stack {
    let head = |title: &str| text(TextRole::Control, tokens.text_muted, title);
    let mut table = Tall::new()
        .push(
            // The sentence goes under the title where the two do not
            // fit a line.
            Row::new()
                .width(FILL)
                .min_height(20.0)
                .spacing(10.0)
                .wrap()
                .align_items(Alignment::Center)
                .child(fixed(TextRole::HeadingPage, tokens.text, msg::bans_title()))
                .child(
                    fixed(TextRole::Detail, tokens.text_muted, &bans.len().to_string())
                        .id("bans-count"),
                )
                .child(Spacer::new().flex(1.0))
                .child(fixed(
                    TextRole::Caption,
                    tokens.text_muted,
                    msg::bans_hint(),
                )),
            20.0,
        )
        .gap(15.0);
    if bans.is_empty() {
        table = table.push(
            Row::new()
                .id("bans-empty")
                .width(FILL)
                .height(BAN)
                .align_items(Alignment::Center)
                .child(text(TextRole::Detail, tokens.text_muted, msg::bans_empty())),
            BAN,
        );
    } else {
        let headings = Row::new()
            .width(FILL)
            .height(16.0)
            .align_items(Alignment::Center);
        let headings = if tokens.fit.narrow {
            headings
                .spacing(12.0)
                .child(Spacer::new().width(ACTOR))
                .child(
                    Row::new()
                        .flex(1.0)
                        .child(head(msg::bans_column_name_fingerprint())),
                )
                .child(
                    Row::new()
                        .flex(1.0)
                        .child(head(msg::bans_column_reason_by())),
                )
        } else {
            headings
                .child(
                    Row::new()
                        .width(NAME_WIDTH)
                        .child(head(msg::bans_column_name())),
                )
                .child(
                    Row::new()
                        .width(FINGERPRINT_WIDTH)
                        .child(head(msg::bans_column_fingerprint())),
                )
                .child(Row::new().flex(1.0).child(head(msg::bans_column_reason())))
                .child(
                    Row::new()
                        .width(BY_WIDTH)
                        .child(head(msg::bans_column_by())),
                )
        };
        table = table
            .push(headings.child(Spacer::new().width(UNBAN_WIDTH)), 16.0)
            .gap(9.0)
            .push(Rect::new(FILL, 1.0).background(tokens.hairline), 1.0);
        for (index, ban) in bans.iter().enumerate() {
            table = table.push(ban_row(tokens, model, ban, index == 0), ban_height(tokens));
        }
    }

    let (column, _) = table.finish();
    glass(&tokens.panel_reading, column.padding(PADDING))
        .id("bans-card")
        .width(FILL)
}
