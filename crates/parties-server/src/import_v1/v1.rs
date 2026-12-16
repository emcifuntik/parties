//! What a 1.x server is, as far as the import needs to know it: the fixed
//! roles and what each number means, the permission bits and how they were
//! checked, the configuration, and the rows of its database.
//!
//! Everything here is a plain value. The constants and the two functions
//! are the ones of `common/include/parties/permissions.h` and
//! `common/src/permissions.cpp`; the configuration is `server/include/
//! server/config.h`; the rows are the tables `server/src/database.cpp`
//! creates.

/// The fixed role "Owner": every permission, in every channel.
pub const ROLE_OWNER: i64 = 0;
/// The fixed role "Admin".
pub const ROLE_ADMIN: i64 = 1;
/// The fixed role "Moderator".
pub const ROLE_MODERATOR: i64 = 2;
/// The fixed role "User": what every new identity got.
pub const ROLE_USER: i64 = 3;

/// The permission bits of 1.x, `enum class Permission`.
pub mod permission {
    /// Join a voice channel. The only bit a row of `channel_permissions`
    /// ever decided.
    pub const JOIN_CHANNEL: u32 = 1 << 0;
    /// Speak. Never asked for: who was in a channel could speak.
    pub const SPEAK: u32 = 1 << 1;
    /// Mute others. No request used it: nobody could.
    pub const MUTE_OTHERS: u32 = 1 << 2;
    /// Deafen others. No request used it: nobody could.
    pub const DEAFEN_OTHERS: u32 = 1 << 3;
    /// Named after removing someone from a voice channel, which no request
    /// did; what it gated was deleting the messages of others.
    pub const KICK_FROM_CHANNEL: u32 = 1 << 4;
    /// Disconnect someone from the server.
    pub const KICK_FROM_SERVER: u32 = 1 << 5;
    /// Create and rename voice and text channels.
    pub const CREATE_CHANNEL: u32 = 1 << 6;
    /// Delete voice and text channels.
    pub const DELETE_CHANNEL: u32 = 1 << 7;
    /// Manage channel permissions. No request used it.
    pub const MANAGE_PERMISSIONS: u32 = 1 << 8;
    /// Change the role of users below one's own.
    pub const MANAGE_ROLES: u32 = 1 << 9;
    /// Manage the server. No request used it.
    pub const MANAGE_SERVER: u32 = 1 << 10;
    /// Send text. Never asked for: every user could write.
    pub const SEND_TEXT: u32 = 1 << 11;
    /// Upload files. Never asked for: every user could upload.
    pub const UPLOAD_FILES: u32 = 1 << 12;
    /// Share a screen. Never asked for: who was in a channel could share.
    pub const SHARE_SCREEN: u32 = 1 << 13;
    /// Share a camera. Never asked for: who was in a channel could share.
    pub const SHARE_WEBCAM: u32 = 1 << 14;

    /// Every bit, with its 1.x name, in ascending order.
    pub const ALL: [(u32, &str); 15] = [
        (JOIN_CHANNEL, "JoinChannel"),
        (SPEAK, "Speak"),
        (MUTE_OTHERS, "MuteOthers"),
        (DEAFEN_OTHERS, "DeafenOthers"),
        (KICK_FROM_CHANNEL, "KickFromChannel"),
        (KICK_FROM_SERVER, "KickFromServer"),
        (CREATE_CHANNEL, "CreateChannel"),
        (DELETE_CHANNEL, "DeleteChannel"),
        (MANAGE_PERMISSIONS, "ManagePermissions"),
        (MANAGE_ROLES, "ManageRoles"),
        (MANAGE_SERVER, "ManageServer"),
        (SEND_TEXT, "SendText"),
        (UPLOAD_FILES, "UploadFiles"),
        (SHARE_SCREEN, "ShareScreen"),
        (SHARE_WEBCAM, "ShareWebcam"),
    ];

    /// What every user could do whatever their mask said, because the
    /// server never asked for the bit: speak, write, upload and share.
    pub const UNGATED: u32 = SPEAK | SEND_TEXT | UPLOAD_FILES | SHARE_SCREEN | SHARE_WEBCAM;
}

/// `DEFAULT_OWNER_PERMS`.
pub const DEFAULT_OWNER_PERMISSIONS: u32 = 0xFFFF_FFFF;
/// `DEFAULT_ADMIN_PERMS`: the bits 0 to 10.
pub const DEFAULT_ADMIN_PERMISSIONS: u32 = 0x0000_07FF;
/// `DEFAULT_MODERATOR_PERMS`: the bits 0 to 4.
pub const DEFAULT_MODERATOR_PERMISSIONS: u32 = 0x0000_001F;
/// `DEFAULT_USER_PERMS`: join and speak.
pub const DEFAULT_USER_PERMISSIONS: u32 = 0x0000_0003;

/// The name 1.x showed for a role number; `None` for a number it had no
/// name for.
#[must_use]
pub const fn role_name(role: i64) -> Option<&'static str> {
    match role {
        ROLE_OWNER => Some("Owner"),
        ROLE_ADMIN => Some("Admin"),
        ROLE_MODERATOR => Some("Moderator"),
        ROLE_USER => Some("User"),
        _ => None,
    }
}

/// `default_permissions`: the mask of a role. A number that is none of the
/// four roles has no permission at all; the request that set a role took
/// any number below the actor's rank, so such rows exist.
#[must_use]
pub const fn default_permissions(role: i64) -> u32 {
    match role {
        ROLE_OWNER => DEFAULT_OWNER_PERMISSIONS,
        ROLE_ADMIN => DEFAULT_ADMIN_PERMISSIONS,
        ROLE_MODERATOR => DEFAULT_MODERATOR_PERMISSIONS,
        ROLE_USER => DEFAULT_USER_PERMISSIONS,
        _ => 0,
    }
}

/// `has_permission`: the owner may do everything; for everyone else a row
/// of `channel_permissions` replaces the whole mask of the role in that
/// channel.
#[must_use]
pub const fn has_permission(role: i64, permission: u32, channel_override: Option<u32>) -> bool {
    if role == ROLE_OWNER {
        return true;
    }
    let mask = match channel_override {
        Some(mask) => mask,
        None => default_permissions(role),
    };
    mask & permission != 0
}

/// The `[chat]` table of the 1.x `server.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatConfig {
    /// `max_message_length`: the longest message, in bytes.
    pub max_message_length: i64,
    /// `max_file_size`: the largest upload, in bytes.
    pub max_file_size: i64,
    /// `max_total_file_storage`: what the file store was kept under when
    /// `file_retention` was "ring", in bytes.
    pub max_total_file_storage: i64,
    /// `file_retention`: "none", "time" or "ring".
    pub file_retention: String,
    /// `file_retention_days`: the age files were removed at under "time".
    pub file_retention_days: i64,
    /// `message_retention_days`: the age messages were removed at; 0 kept
    /// them.
    pub message_retention_days: i64,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            max_message_length: 4000,
            max_file_size: 50 * 1024 * 1024,
            max_total_file_storage: 1024 * 1024 * 1024,
            file_retention: "time".to_owned(),
            file_retention_days: 30,
            message_retention_days: 0,
        }
    }
}

/// The settings of a 1.x server that the import looks at, as the server
/// had them after reading `server.toml` and the `PARTIES_*` environment
/// variables. The default is what 1.x used without a configuration file.
///
/// The settings that only said where things are (`[database] path`,
/// `[chat] file_storage_path`) are [`super::Source`]; the ones a 2.0 host
/// sets in its own bootstrap file (the address, the port, the log level)
/// are not here, and the report says so.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// `[server] name`.
    pub server_name: String,
    /// `[server] password`; empty for none. It is never printed.
    pub server_password: String,
    /// `[server] max_clients`.
    pub max_clients: i64,
    /// `[identity] root_fingerprints`: whoever signed in with a key that
    /// has one of these fingerprints (`SHA-256(public key)`, 32 bytes as
    /// colon-separated hex) was made Owner at that login.
    pub root_fingerprints: Vec<String>,
    /// `[voice] max_users_per_channel`: the limit of a voice channel that
    /// sets none of its own.
    pub max_users_per_channel: i64,
    /// `[chat]`.
    pub chat: ChatConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_name: "Parties Server".to_owned(),
            server_password: String::new(),
            max_clients: 64,
            root_fingerprints: Vec::new(),
            max_users_per_channel: 32,
            chat: ChatConfig::default(),
        }
    }
}

impl core::fmt::Debug for Config {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Config")
            .field("server_name", &self.server_name)
            .field("has_password", &!self.server_password.is_empty())
            .field("max_clients", &self.max_clients)
            .field("root_fingerprints", &self.root_fingerprints.len())
            .field("max_users_per_channel", &self.max_users_per_channel)
            .field("chat", &self.chat)
            .finish()
    }
}

/// A row of `users`. A column the database does not have, or that holds
/// nothing, is `None` or empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct User {
    /// `id`.
    pub id: i64,
    /// `public_key`: the Ed25519 key, 32 bytes when 1.x wrote it.
    pub public_key: Option<Vec<u8>>,
    /// `display_name`.
    pub display_name: String,
    /// `fingerprint`: what 1.x stored beside the key. Nothing is decided
    /// on it: `root_fingerprints` is compared with the fingerprint of
    /// `public_key`, computed here.
    pub fingerprint: String,
    /// `role`.
    pub role: Option<i64>,
    /// `created_at`: `YYYY-MM-DD HH:MM:SS`, UTC.
    pub created_at: Option<String>,
    /// `last_login`, in the same form.
    pub last_login: Option<String>,
    /// `is_bot`: an account of the plugin API that some builds had.
    pub is_bot: bool,
    /// A text of the row was not UTF-8 and has U+FFFD where it was not.
    pub not_utf8: bool,
}

/// Which of the two tables a channel is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChannelTable {
    /// `channels`: the voice channels.
    Voice,
    /// `text_channels`.
    Text,
}

/// A row of `channels` or of `text_channels`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    /// The table the row is from.
    pub table: ChannelTable,
    /// `id`. The two tables count separately.
    pub id: i64,
    /// `name`.
    pub name: String,
    /// `max_users`: voice only; 0 and below stand for the server's default.
    pub max_users: i64,
    /// `sort_order`.
    pub sort_order: i64,
    /// `created_at`: `YYYY-MM-DD HH:MM:SS`, UTC.
    pub created_at: Option<String>,
    /// A text of the row was not UTF-8 and has U+FFFD where it was not.
    pub not_utf8: bool,
}

/// A row of `channel_permissions`: in one voice channel, the mask that
/// replaces the default mask of one role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelPermission {
    /// `channel_id`.
    pub channel_id: i64,
    /// `role`.
    pub role: i64,
    /// `permission`.
    pub permission: i64,
}

/// A row of `messages`. The text of a deleted message is not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    /// `id`.
    pub id: i64,
    /// `channel_id`: a row of `text_channels`.
    pub channel_id: Option<i64>,
    /// `sender_id`: a row of `users`.
    pub sender_id: Option<i64>,
    /// `text`.
    pub text: String,
    /// `pinned`.
    pub pinned: bool,
    /// `created_at`: seconds since the Unix epoch.
    pub created_at: Option<i64>,
    /// `deleted`.
    pub deleted: bool,
    /// A text of the row was not UTF-8 and has U+FFFD where it was not.
    pub not_utf8: bool,
}

/// A row of `file_attachments`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attachment {
    /// `id`.
    pub id: i64,
    /// `message_id`.
    pub message_id: Option<i64>,
    /// `file_name`: the name the uploader gave.
    pub file_name: String,
    /// `file_size`: the size the uploader announced.
    pub file_size: Option<i64>,
    /// `mime_type`: the type the uploader claimed.
    pub mime_type: String,
    /// `disk_path`: where the file is, relative to the upload directory.
    pub disk_path: String,
    /// `uploaded`: the bytes arrived.
    pub uploaded: bool,
    /// A text of the row was not UTF-8 and has U+FFFD where it was not.
    pub not_utf8: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_masks_are_the_ones_of_the_cpp_header() {
        assert_eq!(default_permissions(ROLE_OWNER), 0xFFFF_FFFF);
        assert_eq!(default_permissions(ROLE_ADMIN), 0x7FF);
        assert_eq!(default_permissions(ROLE_MODERATOR), 0x1F);
        assert_eq!(default_permissions(ROLE_USER), 0x3);
        assert_eq!(default_permissions(4), 0);
        assert_eq!(default_permissions(-1), 0);
        let all = permission::ALL.iter().fold(0, |mask, (bit, _)| mask | bit);
        assert_eq!(all, 0x7FFF);
    }

    #[test]
    fn a_channel_row_replaces_the_mask_and_the_owner_ignores_it() {
        use permission::{JOIN_CHANNEL, KICK_FROM_SERVER};
        assert!(has_permission(ROLE_USER, JOIN_CHANNEL, None));
        assert!(!has_permission(ROLE_USER, JOIN_CHANNEL, Some(0)));
        assert!(!has_permission(ROLE_ADMIN, JOIN_CHANNEL, Some(0)));
        assert!(has_permission(ROLE_OWNER, JOIN_CHANNEL, Some(0)));
        assert!(has_permission(ROLE_USER, KICK_FROM_SERVER, Some(0x7FF)));
        assert!(!has_permission(ROLE_MODERATOR, KICK_FROM_SERVER, None));
        assert!(!has_permission(7, JOIN_CHANNEL, None));
    }

    #[test]
    fn the_password_is_not_printed() {
        let config = Config {
            server_password: "hunter2".to_owned(),
            ..Config::default()
        };
        assert!(!format!("{config:?}").contains("hunter2"));
    }
}
