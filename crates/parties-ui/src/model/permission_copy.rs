//! The words the party settings use for each permission.
//!
//! [`parties_perm::CATALOGUE`] names the bits for the protocol and the
//! documents; a person reads these instead. The sections are the headings of
//! the role editor; the channel overrides show the channel-scoped part of
//! the same sections.
//!
//! The planned permissions ([`Permissions::PLANNED`]) have no words here:
//! nothing carries them out yet, so no editor offers them.

use parties_perm::{PermissionScope, Permissions};

use crate::msg;

/// A message without arguments, in the language of the moment.
type Message = fn() -> &'static str;

/// One permission as a page names it.
#[derive(Clone, Copy, Debug)]
pub struct PermissionCopy {
    pub flag: Permissions,
    /// The name and the line under it in the role editor.
    pub label: Message,
    pub hint: Message,
    /// The same two in the overrides of one channel, where they differ.
    pub in_channel: Option<(Message, Message)>,
}

impl PermissionCopy {
    const fn new(flag: Permissions, label: Message, hint: Message) -> Self {
        Self {
            flag,
            label,
            hint,
            in_channel: None,
        }
    }

    const fn in_channel(mut self, label: Message, hint: Message) -> Self {
        self.in_channel = Some((label, hint));
        self
    }

    /// The name and the line under it in the overrides of a channel.
    pub fn channel_copy(&self) -> (&'static str, &'static str) {
        let (label, hint) = self.in_channel.unwrap_or((self.label, self.hint));
        (label(), hint())
    }

    /// Whether a channel can allow or deny the permission.
    pub fn channel_scoped(&self) -> bool {
        self.flag
            .info()
            .is_some_and(|info| info.scope == PermissionScope::Channel)
    }

    /// A short name for element ids: the catalogue name in lower case.
    pub fn slug(&self) -> String {
        self.flag.name().unwrap_or("unknown").to_lowercase()
    }
}

/// A heading of the role editor and the permissions under it.
#[derive(Clone, Copy, Debug)]
pub struct PermissionSection {
    pub kind: SectionKind,
    pub entries: &'static [PermissionCopy],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SectionKind {
    General,
    Membership,
    Text,
    Voice,
    Streaming,
    Administration,
}

impl SectionKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::General => msg::permissions_general(),
            Self::Membership => msg::permissions_membership(),
            Self::Text => msg::permissions_text(),
            Self::Voice => msg::permissions_voice(),
            Self::Streaming => msg::permissions_streaming(),
            Self::Administration => msg::permissions_administration(),
        }
    }
}

const GENERAL: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::VIEW_CHANNEL,
        msg::permission_view_channel,
        msg::permission_view_channel_hint,
    )
    .in_channel(
        msg::permission_view_channel_in_channel,
        msg::permission_view_channel_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::MANAGE_CHANNELS,
        msg::permission_manage_channels,
        msg::permission_manage_channels_hint,
    )
    .in_channel(
        msg::permission_manage_channels_in_channel,
        msg::permission_manage_channels_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::MANAGE_ROLES,
        msg::permission_manage_roles,
        msg::permission_manage_roles_hint,
    )
    .in_channel(
        msg::permission_manage_roles_in_channel,
        msg::permission_manage_roles_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::MANAGE_SERVER,
        msg::permission_manage_server,
        msg::permission_manage_server_hint,
    ),
    PermissionCopy::new(
        Permissions::VIEW_AUDIT_LOG,
        msg::permission_view_audit_log,
        msg::permission_view_audit_log_hint,
    ),
];

const MEMBERSHIP: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::KICK_MEMBERS,
        msg::permission_kick_members,
        msg::permission_kick_members_hint,
    ),
    PermissionCopy::new(
        Permissions::BAN_MEMBERS,
        msg::permission_ban_members,
        msg::permission_ban_members_hint,
    ),
    PermissionCopy::new(
        Permissions::TIMEOUT_MEMBERS,
        msg::permission_timeout_members,
        msg::permission_timeout_members_hint,
    ),
    PermissionCopy::new(
        Permissions::CREATE_JOIN_CODES,
        msg::permission_create_join_codes,
        msg::permission_create_join_codes_hint,
    )
    .in_channel(
        msg::permission_create_join_codes_in_channel,
        msg::permission_create_join_codes_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::MANAGE_JOIN_CODES,
        msg::permission_manage_join_codes,
        msg::permission_manage_join_codes_hint,
    ),
    PermissionCopy::new(
        Permissions::CHANGE_NICKNAME,
        msg::permission_change_nickname,
        msg::permission_change_nickname_hint,
    ),
    PermissionCopy::new(
        Permissions::MANAGE_NICKNAMES,
        msg::permission_manage_nicknames,
        msg::permission_manage_nicknames_hint,
    ),
];

const TEXT: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::SEND_MESSAGES,
        msg::permission_send_messages,
        msg::permission_send_messages_hint,
    )
    .in_channel(
        msg::permission_send_messages_in_channel,
        msg::permission_send_messages_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::READ_MESSAGE_HISTORY,
        msg::permission_read_message_history,
        msg::permission_read_message_history_hint,
    ),
    PermissionCopy::new(
        Permissions::ATTACH_FILES,
        msg::permission_attach_files,
        msg::permission_attach_files_hint,
    ),
    PermissionCopy::new(
        Permissions::ADD_REACTIONS,
        msg::permission_add_reactions,
        msg::permission_add_reactions_hint,
    ),
    PermissionCopy::new(
        Permissions::MENTION_EVERYONE,
        msg::permission_mention_everyone,
        msg::permission_mention_everyone_hint,
    ),
    PermissionCopy::new(
        Permissions::MANAGE_MESSAGES,
        msg::permission_manage_messages,
        msg::permission_manage_messages_hint,
    ),
    PermissionCopy::new(
        Permissions::PIN_MESSAGES,
        msg::permission_pin_messages,
        msg::permission_pin_messages_hint,
    ),
    PermissionCopy::new(
        Permissions::BYPASS_SLOW_MODE,
        msg::permission_bypass_slow_mode,
        msg::permission_bypass_slow_mode_hint,
    ),
];

const VOICE: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::CONNECT,
        msg::permission_connect,
        msg::permission_connect_hint,
    )
    .in_channel(
        msg::permission_connect_in_channel,
        msg::permission_connect_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::SPEAK,
        msg::permission_speak,
        msg::permission_speak_hint,
    ),
    PermissionCopy::new(
        Permissions::MUTE_MEMBERS,
        msg::permission_mute_members,
        msg::permission_mute_members_hint,
    )
    .in_channel(
        msg::permission_mute_members_in_channel,
        msg::permission_mute_members_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::DEAFEN_MEMBERS,
        msg::permission_deafen_members,
        msg::permission_deafen_members_hint,
    )
    .in_channel(
        msg::permission_deafen_members_in_channel,
        msg::permission_deafen_members_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::MOVE_MEMBERS,
        msg::permission_move_members,
        msg::permission_move_members_hint,
    )
    .in_channel(
        msg::permission_move_members_in_channel,
        msg::permission_move_members_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::DISCONNECT_MEMBERS,
        msg::permission_disconnect_members,
        msg::permission_disconnect_members_hint,
    )
    .in_channel(
        msg::permission_disconnect_members_in_channel,
        msg::permission_disconnect_members_in_channel_hint,
    ),
    PermissionCopy::new(
        Permissions::BYPASS_USER_LIMIT,
        msg::permission_bypass_user_limit,
        msg::permission_bypass_user_limit_hint,
    )
    .in_channel(
        msg::permission_bypass_user_limit_in_channel,
        msg::permission_bypass_user_limit_in_channel_hint,
    ),
];

const STREAMING: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::STREAM_SCREEN,
        msg::permission_stream_screen,
        msg::permission_stream_screen_hint,
    ),
    PermissionCopy::new(
        Permissions::STREAM_CAMERA,
        msg::permission_stream_camera,
        msg::permission_stream_camera_hint,
    ),
    PermissionCopy::new(
        Permissions::USE_AUX_AUDIO,
        msg::permission_use_aux_audio,
        msg::permission_use_aux_audio_hint,
    ),
];

const ADMINISTRATION: &[PermissionCopy] = &[PermissionCopy::new(
    Permissions::ADMINISTRATOR,
    msg::permission_administrator,
    msg::permission_administrator_hint,
)];

pub const SECTION_GENERAL: PermissionSection = PermissionSection {
    kind: SectionKind::General,
    entries: GENERAL,
};
pub const SECTION_MEMBERSHIP: PermissionSection = PermissionSection {
    kind: SectionKind::Membership,
    entries: MEMBERSHIP,
};
pub const SECTION_TEXT: PermissionSection = PermissionSection {
    kind: SectionKind::Text,
    entries: TEXT,
};
pub const SECTION_VOICE: PermissionSection = PermissionSection {
    kind: SectionKind::Voice,
    entries: VOICE,
};
pub const SECTION_STREAMING: PermissionSection = PermissionSection {
    kind: SectionKind::Streaming,
    entries: STREAMING,
};
pub const SECTION_ADMINISTRATION: PermissionSection = PermissionSection {
    kind: SectionKind::Administration,
    entries: ADMINISTRATION,
};

/// The two columns of the role editor.
pub const ROLE_COLUMNS: [&[PermissionSection]; 2] = [
    &[SECTION_GENERAL, SECTION_MEMBERSHIP, SECTION_TEXT],
    &[SECTION_VOICE, SECTION_STREAMING, SECTION_ADMINISTRATION],
];

/// The two columns of the overrides of a voice room.
pub const VOICE_ROOM_COLUMNS: [&[PermissionSection]; 2] = [
    &[SECTION_GENERAL, SECTION_MEMBERSHIP, SECTION_STREAMING],
    &[SECTION_VOICE],
];

/// The two columns of the overrides of a text channel.
pub const TEXT_CHANNEL_COLUMNS: [&[PermissionSection]; 2] =
    [&[SECTION_GENERAL, SECTION_MEMBERSHIP], &[SECTION_TEXT]];

/// The channel-scoped permissions of `columns`: what the overrides of a
/// channel list, in order.
pub fn channel_entries(columns: &[&[PermissionSection]; 2]) -> Vec<PermissionCopy> {
    columns
        .iter()
        .flat_map(|column| column.iter())
        .flat_map(|section| section.entries.iter())
        .filter(|entry| entry.channel_scoped())
        .copied()
        .collect()
}

/// The words for one permission.
pub fn copy_of(flag: Permissions) -> Option<&'static PermissionCopy> {
    ROLE_COLUMNS
        .iter()
        .flat_map(|column| column.iter())
        .flat_map(|section| section.entries.iter())
        .find(|entry| entry.flag == flag)
}

#[cfg(test)]
mod tests {
    use parties_perm::{CATALOGUE, PermissionGroup};

    use super::*;

    fn role_entries() -> Vec<PermissionCopy> {
        ROLE_COLUMNS
            .iter()
            .flat_map(|column| column.iter())
            .flat_map(|section| section.entries.iter())
            .copied()
            .collect()
    }

    #[test]
    fn the_role_editor_names_every_permission_but_the_planned_ones_once() {
        let entries = role_entries();
        for info in CATALOGUE {
            let named = entries
                .iter()
                .filter(|entry| entry.flag == info.flag)
                .count();
            let expected = usize::from(!Permissions::PLANNED.contains(info.flag));
            assert_eq!(named, expected, "{}", info.name);
        }
        assert_eq!(
            entries.len(),
            CATALOGUE.len() - Permissions::PLANNED.iter().count()
        );
    }

    #[test]
    fn the_channel_pages_cover_every_channel_permission() {
        let voice = channel_entries(&VOICE_ROOM_COLUMNS);
        let text = channel_entries(&TEXT_CHANNEL_COLUMNS);
        for info in CATALOGUE {
            if Permissions::PLANNED.contains(info.flag) {
                assert!(copy_of(info.flag).is_none(), "{}", info.name);
                continue;
            }
            if info.scope != PermissionScope::Channel {
                assert!(voice.iter().all(|entry| entry.flag != info.flag));
                assert!(text.iter().all(|entry| entry.flag != info.flag));
                continue;
            }
            let in_voice = voice.iter().any(|entry| entry.flag == info.flag);
            let in_text = text.iter().any(|entry| entry.flag == info.flag);
            match info.group {
                PermissionGroup::Text => assert!(in_text && !in_voice, "{}", info.name),
                PermissionGroup::VoiceVideo => assert!(in_voice && !in_text, "{}", info.name),
                PermissionGroup::General | PermissionGroup::Special => {
                    assert!(in_voice && in_text, "{}", info.name);
                }
            }
        }
    }

    #[test]
    fn slugs_are_unique() {
        let mut slugs: Vec<_> = role_entries().iter().map(PermissionCopy::slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), role_entries().len());
    }
}
