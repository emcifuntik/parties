//! The runtime settings of a server as keys and values of a command line
//! (`docs/rust-rewrite/06-server-design.md` section 8).
//!
//! A key is the name of its field in `ServerSettings` of the schema, so the
//! names `settings get` prints, the names `settings set` takes and the
//! names of the `--json` output are the same. Three settings are not plain
//! values and have commands of their own: the join password (a secret), the
//! restrictions on new members and the server-wide caps.

use parties_proto::v2;

use crate::text;

/// How the value of a setting is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// Free text.
    Text,
    /// A count or a size.
    Number,
    /// A number of seconds; a duration with a unit is accepted (`5m`).
    Seconds,
    /// The id of a channel; `none` for no channel.
    Channel,
    /// `true` or `false`.
    Flag,
    /// `open`, `password`, `join_code` or `approval`.
    JoinPolicy,
    /// `off`, `basic` or `full`.
    Visibility,
}

impl SettingKind {
    /// What a value of this kind looks like, for help texts and errors.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "a number",
            Self::Seconds => "seconds, or a duration such as 5m",
            Self::Channel => "a channel id, or none",
            Self::Flag => "true or false",
            Self::JoinPolicy => "open, password, join_code or approval",
            Self::Visibility => "off, basic or full",
        }
    }
}

/// The value of a setting, read from the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingValue {
    /// Free text.
    Text(String),
    /// A number: a count, a size, seconds.
    Number(u32),
    /// The id of a channel; 0 for none.
    Channel(u64),
    /// A switch.
    Flag(bool),
    /// How a new identity becomes a member.
    JoinPolicy(v2::JoinPolicy),
    /// What the server query reveals.
    Visibility(v2::QueryVisibility),
}

macro_rules! settings {
    ($( $variant:ident, $field:ident, $kind:ident, $help:literal; )+) => {
        /// A runtime setting that is a plain value.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum SettingKey {
            $(
                #[doc = $help]
                $variant,
            )+
        }

        impl SettingKey {
            /// Every key, in the order of the schema.
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            /// The name of the key: the name of its field in the schema.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($field),)+
                }
            }

            /// How its value is written.
            #[must_use]
            pub const fn kind(self) -> SettingKind {
                match self {
                    $(Self::$variant => SettingKind::$kind,)+
                }
            }

            /// One line that says what the setting is.
            #[must_use]
            pub const fn help(self) -> &'static str {
                match self {
                    $(Self::$variant => $help,)+
                }
            }

            /// The value of the setting in the settings of a server.
            #[must_use]
            pub fn read(self, settings: &v2::ServerSettings) -> SettingValue {
                match self {
                    $(Self::$variant => settings.$field.clone().into_value(SettingKind::$kind),)+
                }
            }

            /// Writes a value into a change of the settings.
            pub fn apply(self, value: &SettingValue, update: &mut v2::UpdateServerSettings) {
                match self {
                    $(Self::$variant => update.$field = FromValue::from_value(value),)+
                }
            }
        }
    };
}

settings! {
    Name, name, Text, "The name of the server";
    Description, description, Text, "A description of the server";
    DefaultChannel, default_channel_id, Channel, "The channel a new member lands in";
    AfkChannel, afk_channel_id, Channel, "The voice channel idle participants are moved to";
    AfkTimeout, afk_timeout_seconds, Seconds, "Idle time after which a participant is moved to the AFK channel";
    JoinPolicy, join_policy, JoinPolicy, "How a new identity becomes a member";
    MinIdentityLevel, min_identity_level, Number, "The identity level a new identity needs; the server takes only 0 until a client can meet a level";
    MaxMembers, max_members, Number, "How many members the server admits; 0 for no limit";
    MaxSessions, max_sessions, Number, "How many sessions may be connected at once; 0 for the host's ceiling";
    MaxSessionsPerMember, max_sessions_per_member, Number, "How many sessions one member may have at once; 0 for no limit";
    QueryVisibility, query_visibility, Visibility, "What the connectionless server query reveals";
    SpeakerLimit, speaker_limit, Number, "How many speakers are forwarded at once in a large voice channel; 0 for no limit";
    PicturesEnabled, pictures_enabled, Flag, "Whether members may have profile pictures";
    ShowLastSeen, show_last_seen, Flag, "Whether \"last seen\" is shown for offline members";
    MaxJoinCodeLifetime, max_join_code_lifetime_seconds, Seconds, "The longest lifetime a join code may be given";
    MaxUnusedJoinCodesPerMember, max_unused_join_codes_per_member, Number, "How many unused join codes one member may hold; 0 for no limit";
    MaxMessageChars, max_message_chars, Number, "The longest chat message in characters";
    DefaultSlowMode, default_slow_mode_seconds, Seconds, "The slow mode a new text channel starts with; 0 for off";
    MessageRetentionDays, message_retention_days, Number, "Messages older than this many days are removed; 0 keeps them";
    FileRetentionDays, file_retention_days, Number, "Attachments older than this many days are removed; 0 keeps them";
    FileStorageQuota, file_storage_quota, Number, "The size the file store is kept under, in MiB: the oldest attachments are removed while it is over, and uploads beyond it are refused; 0 removes nothing";
    AuditRetentionDays, audit_retention_days, Number, "Audit entries older than this many days are removed; 0 keeps them";
}

/// A field of `ServerSettings` as a [`SettingValue`].
trait IntoValue {
    fn into_value(self, kind: SettingKind) -> SettingValue;
}

impl IntoValue for String {
    fn into_value(self, _: SettingKind) -> SettingValue {
        SettingValue::Text(self)
    }
}

impl IntoValue for u32 {
    fn into_value(self, _: SettingKind) -> SettingValue {
        SettingValue::Number(self)
    }
}

impl IntoValue for u64 {
    fn into_value(self, _: SettingKind) -> SettingValue {
        SettingValue::Channel(self)
    }
}

impl IntoValue for bool {
    fn into_value(self, _: SettingKind) -> SettingValue {
        SettingValue::Flag(self)
    }
}

/// An enumeration travels as its number; which one it is comes from the
/// kind of the key.
impl IntoValue for i32 {
    fn into_value(self, kind: SettingKind) -> SettingValue {
        match kind {
            SettingKind::Visibility => SettingValue::Visibility(
                v2::QueryVisibility::try_from(self).unwrap_or(v2::QueryVisibility::Unspecified),
            ),
            _ => SettingValue::JoinPolicy(
                v2::JoinPolicy::try_from(self).unwrap_or(v2::JoinPolicy::Unspecified),
            ),
        }
    }
}

/// A [`SettingValue`] as the optional field of `UpdateServerSettings`. A
/// value of another kind than the field's leaves the field unset; the
/// parser never makes one.
trait FromValue: Sized {
    fn from_value(value: &SettingValue) -> Option<Self>;
}

impl FromValue for String {
    fn from_value(value: &SettingValue) -> Option<Self> {
        match value {
            SettingValue::Text(text) => Some(text.clone()),
            _ => None,
        }
    }
}

impl FromValue for u32 {
    fn from_value(value: &SettingValue) -> Option<Self> {
        match value {
            SettingValue::Number(number) => Some(*number),
            _ => None,
        }
    }
}

impl FromValue for u64 {
    fn from_value(value: &SettingValue) -> Option<Self> {
        match value {
            SettingValue::Channel(id) => Some(*id),
            _ => None,
        }
    }
}

impl FromValue for bool {
    fn from_value(value: &SettingValue) -> Option<Self> {
        match value {
            SettingValue::Flag(flag) => Some(*flag),
            _ => None,
        }
    }
}

impl FromValue for i32 {
    fn from_value(value: &SettingValue) -> Option<Self> {
        match value {
            SettingValue::JoinPolicy(policy) => Some(*policy as Self),
            SettingValue::Visibility(visibility) => Some(*visibility as Self),
            _ => None,
        }
    }
}

impl SettingKey {
    /// Looks a key up by its name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|key| key.name() == name)
    }

    /// Reads a value of this key.
    ///
    /// # Errors
    ///
    /// A sentence for the user that names the key and what its value looks
    /// like.
    pub fn parse(self, text: &str) -> Result<SettingValue, String> {
        let bad = || {
            format!(
                "`{text}` is not a value of {}: it takes {}",
                self.name(),
                self.kind().describe()
            )
        };
        Ok(match self.kind() {
            SettingKind::Text => SettingValue::Text(text.to_owned()),
            SettingKind::Number => SettingValue::Number(text.parse().map_err(|_| bad())?),
            SettingKind::Seconds => {
                SettingValue::Number(text::parse_seconds(text).map_err(|_| bad())?)
            }
            SettingKind::Channel => SettingValue::Channel(match text {
                "none" => 0,
                id => id.parse().map_err(|_| bad())?,
            }),
            SettingKind::Flag => SettingValue::Flag(parse_flag(text).ok_or_else(bad)?),
            SettingKind::JoinPolicy => {
                SettingValue::JoinPolicy(join_policy_from_name(text).ok_or_else(bad)?)
            }
            SettingKind::Visibility => {
                SettingValue::Visibility(visibility_from_name(text).ok_or_else(bad)?)
            }
        })
    }
}

/// Reads `true` or `false`.
#[must_use]
pub fn parse_flag(text: &str) -> Option<bool> {
    match text {
        "true" | "yes" | "on" => Some(true),
        "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// The name of a join policy on the command line and in the output.
#[must_use]
pub const fn join_policy_name(policy: v2::JoinPolicy) -> &'static str {
    match policy {
        v2::JoinPolicy::Unspecified => "unspecified",
        v2::JoinPolicy::Open => "open",
        v2::JoinPolicy::Password => "password",
        v2::JoinPolicy::JoinCode => "join_code",
        v2::JoinPolicy::Approval => "approval",
    }
}

fn join_policy_from_name(name: &str) -> Option<v2::JoinPolicy> {
    [
        v2::JoinPolicy::Open,
        v2::JoinPolicy::Password,
        v2::JoinPolicy::JoinCode,
        v2::JoinPolicy::Approval,
    ]
    .into_iter()
    .find(|policy| join_policy_name(*policy) == name)
}

/// The name of a query visibility on the command line and in the output.
#[must_use]
pub const fn visibility_name(visibility: v2::QueryVisibility) -> &'static str {
    match visibility {
        v2::QueryVisibility::Unspecified => "unspecified",
        v2::QueryVisibility::Off => "off",
        v2::QueryVisibility::Basic => "basic",
        v2::QueryVisibility::Full => "full",
    }
}

fn visibility_from_name(name: &str) -> Option<v2::QueryVisibility> {
    [
        v2::QueryVisibility::Off,
        v2::QueryVisibility::Basic,
        v2::QueryVisibility::Full,
    ]
    .into_iter()
    .find(|visibility| visibility_name(*visibility) == name)
}

/// One of the numeric limits of a role, which are also the caps a channel
/// or the server puts on them
/// (`docs/rust-rewrite/05-permissions-and-roles.md` section 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitName {
    /// kbit/s.
    MaxVideoBitrate,
    /// Pixels.
    MaxVideoHeight,
    /// Frames per second.
    MaxVideoFps,
    /// kbit/s.
    MaxAuxAudioBitrate,
    /// MiB.
    MaxUploadSize,
    /// MiB.
    DailyUploadQuota,
    /// Count.
    MaxPublishedVideoTracks,
}

impl LimitName {
    /// Every limit, in the order of the schema.
    pub const ALL: [Self; 7] = [
        Self::MaxVideoBitrate,
        Self::MaxVideoHeight,
        Self::MaxVideoFps,
        Self::MaxAuxAudioBitrate,
        Self::MaxUploadSize,
        Self::DailyUploadQuota,
        Self::MaxPublishedVideoTracks,
    ];

    /// The name of the limit: the name of its field in the schema.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::MaxVideoBitrate => "max_video_bitrate",
            Self::MaxVideoHeight => "max_video_height",
            Self::MaxVideoFps => "max_video_fps",
            Self::MaxAuxAudioBitrate => "max_aux_audio_bitrate",
            Self::MaxUploadSize => "max_upload_size",
            Self::DailyUploadQuota => "daily_upload_quota",
            Self::MaxPublishedVideoTracks => "max_published_video_tracks",
        }
    }

    /// The limit in the limits of a role.
    #[must_use]
    pub const fn of_role(self, limits: &v2::RoleLimits) -> u32 {
        match self {
            Self::MaxVideoBitrate => limits.max_video_bitrate,
            Self::MaxVideoHeight => limits.max_video_height,
            Self::MaxVideoFps => limits.max_video_fps,
            Self::MaxAuxAudioBitrate => limits.max_aux_audio_bitrate,
            Self::MaxUploadSize => limits.max_upload_size,
            Self::DailyUploadQuota => limits.daily_upload_quota,
            Self::MaxPublishedVideoTracks => limits.max_published_video_tracks,
        }
    }

    /// Sets the limit in the limits of a role.
    pub const fn set_role(self, limits: &mut v2::RoleLimits, value: u32) {
        match self {
            Self::MaxVideoBitrate => limits.max_video_bitrate = value,
            Self::MaxVideoHeight => limits.max_video_height = value,
            Self::MaxVideoFps => limits.max_video_fps = value,
            Self::MaxAuxAudioBitrate => limits.max_aux_audio_bitrate = value,
            Self::MaxUploadSize => limits.max_upload_size = value,
            Self::DailyUploadQuota => limits.daily_upload_quota = value,
            Self::MaxPublishedVideoTracks => limits.max_published_video_tracks = value,
        }
    }

    /// The cap on the limit; `None` when it is not capped.
    #[must_use]
    pub const fn of_caps(self, caps: &v2::LimitCaps) -> Option<u32> {
        match self {
            Self::MaxVideoBitrate => caps.max_video_bitrate,
            Self::MaxVideoHeight => caps.max_video_height,
            Self::MaxVideoFps => caps.max_video_fps,
            Self::MaxAuxAudioBitrate => caps.max_aux_audio_bitrate,
            Self::MaxUploadSize => caps.max_upload_size,
            Self::DailyUploadQuota => caps.daily_upload_quota,
            Self::MaxPublishedVideoTracks => caps.max_published_video_tracks,
        }
    }

    /// Sets or removes the cap on the limit.
    pub const fn set_cap(self, caps: &mut v2::LimitCaps, value: Option<u32>) {
        match self {
            Self::MaxVideoBitrate => caps.max_video_bitrate = value,
            Self::MaxVideoHeight => caps.max_video_height = value,
            Self::MaxVideoFps => caps.max_video_fps = value,
            Self::MaxAuxAudioBitrate => caps.max_aux_audio_bitrate = value,
            Self::MaxUploadSize => caps.max_upload_size = value,
            Self::DailyUploadQuota => caps.daily_upload_quota = value,
            Self::MaxPublishedVideoTracks => caps.max_published_video_tracks = value,
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|limit| limit.name() == name)
    }
}

/// The names of the limits, for help texts and errors.
#[must_use]
pub fn limit_names() -> String {
    LimitName::ALL.map(LimitName::name).join(", ")
}

/// Reads `NAME=VALUE`, a limit of a role.
///
/// # Errors
///
/// A sentence for the user.
pub fn parse_limit(text: &str) -> Result<(LimitName, u32), String> {
    let (name, value) = split_assignment(text)?;
    let value = value
        .parse()
        .map_err(|_| format!("`{value}` is not a number (in `{text}`)"))?;
    Ok((name, value))
}

/// Reads `NAME=VALUE` or `NAME=none`, a cap on a limit.
///
/// # Errors
///
/// A sentence for the user.
pub fn parse_cap(text: &str) -> Result<(LimitName, Option<u32>), String> {
    let (name, value) = split_assignment(text)?;
    let value = match value {
        "none" => None,
        number => Some(
            number
                .parse()
                .map_err(|_| format!("`{number}` is neither a number nor `none` (in `{text}`)"))?,
        ),
    };
    Ok((name, value))
}

fn split_assignment(text: &str) -> Result<(LimitName, &str), String> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("`{text}` is not NAME=VALUE"))?;
    let name = LimitName::from_name(name)
        .ok_or_else(|| format!("`{name}` is not a limit; the limits are {}", limit_names()))?;
    Ok((name, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_reads_what_it_wrote() {
        let samples = |kind| match kind {
            SettingKind::Text => "Night Shift",
            SettingKind::Number => "42",
            SettingKind::Seconds => "5m",
            SettingKind::Channel => "77",
            SettingKind::Flag => "true",
            SettingKind::JoinPolicy => "approval",
            SettingKind::Visibility => "basic",
        };
        for key in SettingKey::ALL {
            assert_eq!(SettingKey::from_name(key.name()), Some(*key));
            assert!(!key.help().is_empty());
            let value = key.parse(samples(key.kind())).expect("a value");
            let mut update = v2::UpdateServerSettings::default();
            key.apply(&value, &mut update);
            assert_ne!(
                update,
                v2::UpdateServerSettings::default(),
                "{} sets its field",
                key.name()
            );
        }
    }

    #[test]
    fn a_change_sets_the_field_of_its_key_only() {
        let mut update = v2::UpdateServerSettings::default();
        SettingKey::Name.apply(&SettingValue::Text("Night Shift".into()), &mut update);
        SettingKey::AfkTimeout.apply(&SettingValue::Number(300), &mut update);
        SettingKey::JoinPolicy.apply(
            &SettingValue::JoinPolicy(v2::JoinPolicy::JoinCode),
            &mut update,
        );
        assert_eq!(
            update,
            v2::UpdateServerSettings {
                name: Some("Night Shift".into()),
                afk_timeout_seconds: Some(300),
                join_policy: Some(v2::JoinPolicy::JoinCode as i32),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_key_reads_its_field() {
        let settings = v2::ServerSettings {
            name: "Night Shift".into(),
            afk_channel_id: 9,
            query_visibility: v2::QueryVisibility::Full as i32,
            join_policy: v2::JoinPolicy::Password as i32,
            pictures_enabled: true,
            max_message_chars: 4000,
            ..Default::default()
        };
        assert_eq!(
            SettingKey::Name.read(&settings),
            SettingValue::Text("Night Shift".into())
        );
        assert_eq!(
            SettingKey::AfkChannel.read(&settings),
            SettingValue::Channel(9)
        );
        assert_eq!(
            SettingKey::QueryVisibility.read(&settings),
            SettingValue::Visibility(v2::QueryVisibility::Full)
        );
        assert_eq!(
            SettingKey::JoinPolicy.read(&settings),
            SettingValue::JoinPolicy(v2::JoinPolicy::Password)
        );
        assert_eq!(
            SettingKey::PicturesEnabled.read(&settings),
            SettingValue::Flag(true)
        );
        assert_eq!(
            SettingKey::MaxMessageChars.read(&settings),
            SettingValue::Number(4000)
        );
    }

    #[test]
    fn values_are_checked_against_their_kind() {
        assert_eq!(
            SettingKey::AfkTimeout.parse("5m"),
            Ok(SettingValue::Number(300))
        );
        assert_eq!(
            SettingKey::DefaultChannel.parse("none"),
            Ok(SettingValue::Channel(0))
        );
        assert_eq!(
            SettingKey::JoinPolicy.parse("join_code"),
            Ok(SettingValue::JoinPolicy(v2::JoinPolicy::JoinCode))
        );
        assert_eq!(
            SettingKey::ShowLastSeen.parse("off"),
            Ok(SettingValue::Flag(false))
        );
        let error = SettingKey::MaxMembers.parse("many").expect_err("refused");
        assert!(error.contains("max_members") && error.contains("a number"));
        assert!(SettingKey::MaxMembers.parse("4294967296").is_err());
        assert!(SettingKey::MaxMembers.parse("-1").is_err());
        assert!(SettingKey::JoinPolicy.parse("unspecified").is_err());
        assert!(SettingKey::QueryVisibility.parse("everything").is_err());
        assert!(SettingKey::PicturesEnabled.parse("maybe").is_err());
        assert!(SettingKey::AfkChannel.parse("lobby").is_err());
    }

    #[test]
    fn limits_and_caps_are_read() {
        assert_eq!(
            parse_limit("max_video_height=1080"),
            Ok((LimitName::MaxVideoHeight, 1080))
        );
        assert_eq!(
            parse_cap("max_upload_size=none"),
            Ok((LimitName::MaxUploadSize, None))
        );
        assert_eq!(
            parse_cap("daily_upload_quota=500"),
            Ok((LimitName::DailyUploadQuota, Some(500)))
        );
        assert!(parse_limit("max_video_height").is_err());
        assert!(parse_limit("max_video_height=none").is_err());
        assert!(
            parse_limit("height=5")
                .expect_err("refused")
                .contains("max_video_fps")
        );
        assert!(parse_cap("max_video_fps=fast").is_err());

        let mut limits = v2::RoleLimits::default();
        let mut caps = v2::LimitCaps::default();
        for (index, limit) in LimitName::ALL.into_iter().enumerate() {
            let value = u32::try_from(index).expect("small") + 1;
            limit.set_role(&mut limits, value);
            limit.set_cap(&mut caps, Some(value));
            assert_eq!(limit.of_role(&limits), value);
            assert_eq!(limit.of_caps(&caps), Some(value));
        }
        assert_eq!(limits.max_published_video_tracks, 7);
        LimitName::MaxVideoFps.set_cap(&mut caps, None);
        assert_eq!(caps.max_video_fps, None);
    }
}
