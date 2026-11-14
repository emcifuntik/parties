//! The words the party settings use for each permission.
//!
//! [`parties_perm::CATALOGUE`] names the bits for the protocol and the
//! documents; a person reads these instead. The sections are the headings of
//! the role editor; the channel overrides show the channel-scoped part of
//! the same sections.

use parties_perm::{PermissionScope, Permissions};

/// One permission as a page names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionCopy {
    pub flag: Permissions,
    /// The name and the line under it in the role editor.
    pub label: &'static str,
    pub hint: &'static str,
    /// The same two in the overrides of one channel, where they differ.
    pub in_channel: Option<(&'static str, &'static str)>,
}

impl PermissionCopy {
    const fn new(flag: Permissions, label: &'static str, hint: &'static str) -> Self {
        Self {
            flag,
            label,
            hint,
            in_channel: None,
        }
    }

    const fn in_channel(mut self, label: &'static str, hint: &'static str) -> Self {
        self.in_channel = Some((label, hint));
        self
    }

    /// The name and the line under it in the overrides of a channel.
    pub const fn channel_copy(&self) -> (&'static str, &'static str) {
        match self.in_channel {
            Some(copy) => copy,
            None => (self.label, self.hint),
        }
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Membership => "Membership",
            Self::Text => "Text",
            Self::Voice => "Voice",
            Self::Streaming => "Streaming",
            Self::Administration => "Administration",
        }
    }
}

const GENERAL: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::VIEW_CHANNEL,
        "View channels",
        "See channels, their members and activity",
    )
    .in_channel("View channel", "See the channel, its members and activity"),
    PermissionCopy::new(
        Permissions::MANAGE_CHANNELS,
        "Manage channels",
        "Create, edit, reorder and delete channels",
    )
    .in_channel("Manage channel", "Rename, change settings or delete it"),
    PermissionCopy::new(
        Permissions::MANAGE_ROLES,
        "Manage roles",
        "Create and edit roles below their own",
    )
    .in_channel("Manage permissions", "Edit the overrides of this channel"),
    PermissionCopy::new(
        Permissions::MANAGE_SERVER,
        "Manage party",
        "Edit the settings of the party",
    ),
    PermissionCopy::new(
        Permissions::VIEW_AUDIT_LOG,
        "View audit log",
        "Read what changed and who changed it",
    ),
    PermissionCopy::new(
        Permissions::MANAGE_EXPRESSIONS,
        "Manage emoji and sounds",
        "Add and remove custom emoji and soundboard clips",
    ),
];

const MEMBERSHIP: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::KICK_MEMBERS,
        "Kick members",
        "Remove a member from the party",
    ),
    PermissionCopy::new(
        Permissions::BAN_MEMBERS,
        "Ban members",
        "Ban and unban people and keys",
    ),
    PermissionCopy::new(
        Permissions::TIMEOUT_MEMBERS,
        "Time out members",
        "Silence a member for a while",
    ),
    PermissionCopy::new(
        Permissions::APPROVE_MEMBERS,
        "Approve members",
        "Let in or turn away people who ask to join",
    ),
    PermissionCopy::new(
        Permissions::CREATE_JOIN_CODES,
        "Create join codes",
        "Create single-use codes for new people",
    )
    .in_channel("Create join codes", "Create codes that land people here"),
    PermissionCopy::new(
        Permissions::MANAGE_JOIN_CODES,
        "Manage join codes",
        "List and revoke codes made by others",
    ),
    PermissionCopy::new(
        Permissions::CHANGE_NICKNAME,
        "Change own nickname",
        "Go by another name in this party",
    ),
    PermissionCopy::new(
        Permissions::MANAGE_NICKNAMES,
        "Manage nicknames",
        "Change the nicknames of others",
    ),
];

const TEXT: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::SEND_MESSAGES,
        "Send messages",
        "Post in text channels",
    )
    .in_channel("Send messages", "Post in this channel"),
    PermissionCopy::new(
        Permissions::READ_MESSAGE_HISTORY,
        "Read message history",
        "Read earlier messages, search and download files",
    ),
    PermissionCopy::new(Permissions::ATTACH_FILES, "Attach files", "Upload files"),
    PermissionCopy::new(
        Permissions::EMBED_LINKS,
        "Embed links",
        "Have links shown with a preview",
    ),
    PermissionCopy::new(
        Permissions::ADD_REACTIONS,
        "Add reactions",
        "Add new reactions to messages",
    ),
    PermissionCopy::new(
        Permissions::MENTION_EVERYONE,
        "Mention everyone",
        "Notify everyone or a whole role",
    ),
    PermissionCopy::new(
        Permissions::MANAGE_MESSAGES,
        "Manage messages",
        "Delete others' messages and remove reactions",
    ),
    PermissionCopy::new(
        Permissions::PIN_MESSAGES,
        "Pin messages",
        "Pin and unpin messages",
    ),
    PermissionCopy::new(
        Permissions::BYPASS_SLOW_MODE,
        "Bypass slow mode",
        "Post without waiting in a slowed channel",
    ),
];

const VOICE: &[PermissionCopy] = &[
    PermissionCopy::new(Permissions::CONNECT, "Connect", "Join voice rooms")
        .in_channel("Connect", "Join this voice room"),
    PermissionCopy::new(
        Permissions::SPEAK,
        "Speak",
        "Have their voice forwarded to the room",
    ),
    PermissionCopy::new(
        Permissions::USE_VOICE_ACTIVITY,
        "Use voice activity",
        "Transmit without push to talk",
    ),
    PermissionCopy::new(
        Permissions::PRIORITY_SPEAKER,
        "Priority speaker",
        "Others get quieter while they speak",
    ),
    PermissionCopy::new(
        Permissions::MUTE_MEMBERS,
        "Mute members",
        "Server-mute others in voice",
    )
    .in_channel("Mute members", "Server-mute others in this room"),
    PermissionCopy::new(
        Permissions::DEAFEN_MEMBERS,
        "Deafen members",
        "Server-deafen others in voice",
    )
    .in_channel("Deafen members", "Server-deafen others in this room"),
    PermissionCopy::new(
        Permissions::MOVE_MEMBERS,
        "Move members",
        "Move others between voice rooms",
    )
    .in_channel("Move members", "Move others out of this room"),
    PermissionCopy::new(
        Permissions::DISCONNECT_MEMBERS,
        "Disconnect members",
        "Remove others from voice",
    )
    .in_channel("Disconnect members", "Remove others from this room"),
    PermissionCopy::new(
        Permissions::BYPASS_USER_LIMIT,
        "Bypass user limit",
        "Join a room that is full",
    )
    .in_channel("Bypass user limit", "Join this room when it is full"),
    PermissionCopy::new(
        Permissions::REQUEST_TO_SPEAK,
        "Request to speak",
        "Raise a hand in a moderated room",
    ),
    PermissionCopy::new(
        Permissions::SET_CHANNEL_STATUS,
        "Set room status",
        "Set the status line of a voice room",
    )
    .in_channel("Set room status", "Set the status line of this room"),
];

const STREAMING: &[PermissionCopy] = &[
    PermissionCopy::new(
        Permissions::STREAM_SCREEN,
        "Share screen",
        "Publish a screen share and its audio",
    ),
    PermissionCopy::new(
        Permissions::STREAM_CAMERA,
        "Share camera",
        "Publish a camera",
    ),
    PermissionCopy::new(
        Permissions::USE_AUX_AUDIO,
        "Use soundboard and music",
        "Soundboard, music and application audio",
    ),
];

const ADMINISTRATION: &[PermissionCopy] = &[PermissionCopy::new(
    Permissions::ADMINISTRATOR,
    "Administrator",
    "Every permission, in every channel",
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
    fn the_role_editor_names_every_permission_once() {
        let entries = role_entries();
        assert_eq!(entries.len(), CATALOGUE.len());
        for info in CATALOGUE {
            let named = entries.iter().filter(|entry| entry.flag == info.flag);
            assert_eq!(named.count(), 1, "{} is named once", info.name);
        }
    }

    #[test]
    fn the_channel_pages_cover_every_channel_permission() {
        let voice = channel_entries(&VOICE_ROOM_COLUMNS);
        let text = channel_entries(&TEXT_CHANNEL_COLUMNS);
        for info in CATALOGUE {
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
        assert_eq!(slugs.len(), CATALOGUE.len());
    }
}
