//! The settings of a party: what its owner and the members with the right
//! permissions manage from the client.
//!
//! Permission sets are [`parties_perm::Permissions`], the type the server
//! enforces with; the names and the one-line descriptions the pages show for
//! each bit are in [`super::permission_copy`].

use parties_perm::Permissions;

use super::{Avatar, ChannelId, Presence, RoomId, Secret, UserId, permission_copy::copy_of};
use crate::msg;

/// A role of the party in view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RoleId(pub u64);

/// The pages of the party settings, in the order of their navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PartySettingsPage {
    #[default]
    Overview,
    Channels,
    Roles,
    Members,
    JoinCodes,
    Bans,
    AuditLog,
}

impl PartySettingsPage {
    pub const ALL: [PartySettingsPage; 7] = [
        Self::Overview,
        Self::Channels,
        Self::Roles,
        Self::Members,
        Self::JoinCodes,
        Self::Bans,
        Self::AuditLog,
    ];

    /// The name in the navigation.
    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => msg::party_page_overview(),
            Self::Channels => msg::party_page_channels(),
            Self::Roles => msg::party_page_roles(),
            Self::Members => msg::party_page_members(),
            Self::JoinCodes => msg::party_page_codes(),
            Self::Bans => msg::party_page_bans(),
            Self::AuditLog => msg::party_page_audit(),
        }
    }

    /// The title of the page. The audit log lists the bans under it.
    pub fn title(self) -> &'static str {
        match self {
            Self::AuditLog => msg::party_page_audit_title(),
            _ => self.label(),
        }
    }

    /// The line under the title.
    pub fn summary(self) -> &'static str {
        match self {
            Self::Overview => msg::party_page_overview_summary(),
            Self::Channels => msg::party_page_channels_summary(),
            Self::Roles => msg::party_page_roles_summary(),
            Self::Members => msg::party_page_members_summary(),
            Self::JoinCodes => msg::party_page_codes_summary(),
            Self::Bans => msg::party_page_bans_summary(),
            Self::AuditLog => msg::party_page_audit_summary(),
        }
    }

    /// A short name for element ids: "join-codes".
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Channels => "channels",
            Self::Roles => "roles",
            Self::Members => "members",
            Self::JoinCodes => "join-codes",
            Self::Bans => "bans",
            Self::AuditLog => "audit-log",
        }
    }
}

/// What the party settings show and edit.
#[derive(Clone, Debug, PartialEq)]
pub struct PartyAdmin {
    pub stats: PartyStats,
    /// The text in the party name field. It becomes the name when the field
    /// is committed.
    pub name: String,
    /// The text in the description field, shown to people before they join.
    pub description: String,
    /// Host and port. Read-only here: it is set on the server host.
    pub address: String,
    /// The short form of the fingerprint of the party's key.
    pub fingerprint: String,
    pub join_policy: JoinPolicy,
    /// The name of the text channel where the party says who joined.
    pub default_channel: String,
    pub roles: Roles,
    pub members: PartyMembers,
    pub join_codes: JoinCodes,
    pub audit: AuditLog,
    pub bans: Vec<Ban>,
    pub channels: ChannelSettings,
}

impl PartyAdmin {
    /// The longest description a party may have, in characters.
    pub const DESCRIPTION_MAX: usize = parties_proto::limits::MAX_DESCRIPTION_CHARS;
}

// --- Overview ---

/// The numbers at the top of the Overview page.
#[derive(Clone, Debug, PartialEq)]
pub struct PartyStats {
    pub members: u32,
    pub joined_this_month: u32,
    pub online: u32,
    pub in_voice: u32,
    pub voice_rooms: u32,
    pub voice_rooms_in_use: u32,
    pub text_channels: u32,
    /// Storage used and available, ready to show: "48 GB", "100 GB".
    pub storage_used: String,
    pub storage_total: String,
    /// The used share of the storage, from 0 to 1.
    pub storage_fraction: f32,
}

/// How a new identity becomes a member of the party.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinPolicy {
    /// Anyone who connects.
    Open,
    /// Anyone who knows the password.
    Password,
    /// Anyone with a join code from a member.
    JoinCode,
    /// Anyone a moderator approves.
    Approval,
}

impl JoinPolicy {
    /// The name in the "Who can join" list.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => msg::join_policy_open(),
            Self::Password => msg::join_policy_password(),
            Self::JoinCode => msg::join_policy_code(),
            Self::Approval => msg::join_policy_approval(),
        }
    }

    /// The line next to the list.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Open => msg::join_policy_open_hint(),
            Self::Password => msg::join_policy_password_hint(),
            Self::JoinCode => msg::join_policy_code_hint(),
            Self::Approval => msg::join_policy_approval_hint(),
        }
    }
}

// --- Roles ---

/// The roles of the party and the one in the editor.
#[derive(Clone, Debug, PartialEq)]
pub struct Roles {
    /// The roles as the party has them, highest first: the owner's row
    /// leads and `everyone` ends the list.
    pub list: Vec<Role>,
    /// The role in the editor, as the user has edited it. It is saved when
    /// it equals the role of the same id in `list`.
    pub draft: Role,
}

impl Roles {
    pub fn get(&self, id: RoleId) -> Option<&Role> {
        self.list.iter().find(|role| role.id == id)
    }

    /// The role in the editor as the party has it.
    pub fn saved(&self) -> Option<&Role> {
        self.get(self.draft.id)
    }

    /// Whether the editor holds changes that are not saved.
    pub fn unsaved(&self) -> bool {
        self.change_summary().is_some()
    }

    /// The place in the list the role `id` would swap with on a move up
    /// or down. Only the roles the party made move, and only among
    /// themselves: the owner's stays first and `everyone` last.
    pub fn move_target(&self, id: RoleId, up: bool) -> Option<(usize, usize)> {
        let at = self.list.iter().position(|role| role.id == id)?;
        let to = if up { at.checked_sub(1)? } else { at + 1 };
        let movable = |place: usize| {
            self.list
                .get(place)
                .is_some_and(|role| role.kind == RoleKind::Custom)
        };
        (movable(at) && movable(to)).then_some((at, to))
    }

    /// What the editor would change, in one line: "Ban members turned on
    /// for Moderator". `None` when it holds no changes.
    pub fn change_summary(&self) -> Option<String> {
        let saved = self.saved()?;
        let draft = &self.draft;
        let role = saved.name.as_str();
        let mut changes = Vec::new();
        for flag in self.changed_permissions().iter() {
            let label =
                copy_of(flag).map_or_else(msg::roles_change_a_permission, |copy| (copy.label)());
            changes.push(if draft.permissions.contains(flag) {
                msg::roles_change_permission_on(label, role)
            } else {
                msg::roles_change_permission_off(label, role)
            });
        }
        if draft.name.trim() != saved.name {
            changes.push(msg::roles_change_name(role));
        }
        if draft.color != saved.color {
            changes.push(msg::roles_change_colour(role));
        }
        if draft.hoisted != saved.hoisted {
            changes.push(if draft.hoisted {
                msg::roles_change_hoisted_on(role)
            } else {
                msg::roles_change_hoisted_off(role)
            });
        }
        if draft.mentionable != saved.mentionable {
            changes.push(if draft.mentionable {
                msg::roles_change_mentionable_on(role)
            } else {
                msg::roles_change_mentionable_off(role)
            });
        }
        match changes.len() {
            0 | 1 => changes.pop(),
            count => Some(msg::roles_changes(count, role)),
        }
    }

    /// The permissions the draft turned on or off.
    pub fn changed_permissions(&self) -> Permissions {
        self.saved().map_or(Permissions::EMPTY, |saved| {
            saved.permissions ^ self.draft.permissions
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Role {
    pub id: RoleId,
    pub name: String,
    pub color: RoleColor,
    pub kind: RoleKind,
    /// How many members hold the role.
    pub member_count: u32,
    /// Its holders are listed under their own heading in the member list.
    pub hoisted: bool,
    /// Anyone may mention the role.
    pub mentionable: bool,
    pub permissions: Permissions,
    /// The holders the editor lists. Empty for `everyone`, which everybody
    /// holds.
    pub holders: Vec<RoleHolder>,
}

/// What sets a role apart from one the party made for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleKind {
    /// The owner of the party: above every role, with every permission.
    /// Shown in the list, never edited.
    Owner,
    /// A role of the party.
    Custom,
    /// What every member has. It keeps its name and its place at the end.
    Everyone,
}

impl RoleKind {
    /// The role keeps its place in the order.
    pub const fn pinned(self) -> bool {
        !matches!(self, Self::Custom)
    }
}

/// The colours a role can take: the swatches of the role editor, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoleColor {
    Amber,
    Pink,
    Blue,
    Violet,
    Teal,
    Green,
    Red,
    Grey,
}

impl RoleColor {
    pub const ALL: [RoleColor; 8] = [
        Self::Amber,
        Self::Pink,
        Self::Blue,
        Self::Violet,
        Self::Teal,
        Self::Green,
        Self::Red,
        Self::Grey,
    ];

    /// A short name for element ids.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Amber => "amber",
            Self::Pink => "pink",
            Self::Blue => "blue",
            Self::Violet => "violet",
            Self::Teal => "teal",
            Self::Green => "green",
            Self::Red => "red",
            Self::Grey => "grey",
        }
    }

    /// The name of the colour, for a swatch that only shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Amber => msg::role_color_amber(),
            Self::Pink => msg::role_color_pink(),
            Self::Blue => msg::role_color_blue(),
            Self::Violet => msg::role_color_violet(),
            Self::Teal => msg::role_color_teal(),
            Self::Green => msg::role_color_green(),
            Self::Red => msg::role_color_red(),
            Self::Grey => msg::role_color_grey(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoleHolder {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
}

// --- Members ---

/// The Members page.
#[derive(Clone, Debug, PartialEq)]
pub struct PartyMembers {
    /// The members the page has loaded, in the order it sorts them.
    pub rows: Vec<MemberRow>,
    /// How many members the party has, and how many of them are online.
    pub total: u32,
    pub online: u32,
    pub filter: MemberFilter,
    /// Only the holders of this role are listed.
    pub role_filter: Option<RoleId>,
    /// The text in the search field.
    pub search: String,
    /// The member whose menu is open.
    pub menu: Option<UserId>,
}

impl PartyMembers {
    /// The loaded rows the filters and the search leave.
    pub fn visible(&self) -> Vec<&MemberRow> {
        let needle = self.search.trim().to_lowercase();
        self.rows
            .iter()
            .filter(|row| match self.filter {
                MemberFilter::All => true,
                MemberFilter::Online => row.presence != Presence::Offline,
                MemberFilter::Offline => row.presence == Presence::Offline,
            })
            .filter(|row| self.role_filter.is_none_or(|role| row.role == role))
            .filter(|row| {
                needle.is_empty()
                    || row.name.to_lowercase().contains(&needle)
                    || row.fingerprint.to_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Whether the list is narrowed by a filter or by the search.
    pub fn narrowed(&self) -> bool {
        self.filter != MemberFilter::All
            || self.role_filter.is_some()
            || !self.search.trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemberFilter {
    #[default]
    All,
    Online,
    Offline,
}

impl MemberFilter {
    pub const ALL: [MemberFilter; 3] = [Self::All, Self::Online, Self::Offline];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => msg::members_filter_all(),
            Self::Online => msg::members_filter_online(),
            Self::Offline => msg::members_filter_offline(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Online => "online",
            Self::Offline => "offline",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberRow {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    pub presence: Presence,
    /// The row of the user themself.
    pub is_self: bool,
    /// The highest role the member holds.
    pub role: RoleId,
    /// When and how they joined: "14 Mar 2026, join code from tuxick".
    pub joined: String,
    /// "Online now", "Idle, 12 min", "Yesterday".
    pub last_seen: String,
    pub key: MemberKey,
    /// The short fingerprint of their key, for the search.
    pub fingerprint: String,
    /// A moderator muted them for everyone.
    pub server_muted: bool,
    /// What the user may do to them.
    pub actions: MemberActions,
}

/// What the user may do to one member, as far as the permissions and the
/// rank the session mirrors tell: nothing to the owner, nor to a member of
/// the same rank or a higher one. The party checks again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemberActions {
    pub roles: bool,
    pub nickname: bool,
    pub mute: bool,
    pub kick: bool,
    pub ban: bool,
}

impl MemberActions {
    /// Everything: what an owner may do to anybody else.
    pub const ALL: Self = Self {
        roles: true,
        nickname: true,
        mute: true,
        kick: true,
        ban: true,
    };

    /// Whether there is anything to offer: a menu with no row is no menu.
    pub const fn any(self) -> bool {
        self.roles || self.nickname || self.mute || self.kick || self.ban
    }

    /// Whether any of the moderation, which removes or silences, is
    /// offered.
    pub const fn moderates(self) -> bool {
        self.mute || self.kick || self.ban
    }
}

/// What the user may see and do in the settings of the party in view, as
/// the session mirrors the permissions: a page without its permission is
/// not offered, and a list the party refused says so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    /// The pages the user may open, in the order of the navigation. None:
    /// the party menu offers no settings.
    pub pages: Vec<PartySettingsPage>,
    /// Whether the user may create join codes.
    pub create_codes: bool,
    /// Whether the user may add, rename, move and delete channels.
    pub manage_channels: bool,
    /// The pages whose list the party refused to send.
    pub refused: Vec<PartySettingsPage>,
}

impl Access {
    /// Every page and every action, nothing refused: an owner's.
    pub fn all() -> Self {
        Self {
            pages: PartySettingsPage::ALL.to_vec(),
            create_codes: true,
            manage_channels: true,
            refused: Vec::new(),
        }
    }

    /// Nothing: a member without a permission of the settings.
    pub const fn none() -> Self {
        Self {
            pages: Vec::new(),
            create_codes: false,
            manage_channels: false,
            refused: Vec::new(),
        }
    }

    pub fn opens(&self, page: PartySettingsPage) -> bool {
        self.pages.contains(&page)
    }

    /// Whether the party refused the list of `page`.
    pub fn refused(&self, page: PartySettingsPage) -> bool {
        self.refused.contains(&page)
    }
}

/// Where a member keeps the key they sign in with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberKey {
    Hardware,
    Software,
}

impl MemberKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hardware => msg::member_key_hardware(),
            Self::Software => msg::member_key_software(),
        }
    }
}

// --- Join codes ---

/// The Join codes page.
#[derive(Clone, Debug, PartialEq)]
pub struct JoinCodes {
    /// Newest first.
    pub codes: Vec<JoinCodeRow>,
    pub filter: CodeFilter,
    /// The code that was just created. Its full text is shown this once.
    pub created: Option<NewJoinCode>,
    /// How many unused codes one member may hold: "5 codes".
    pub unused_per_member: String,
}

impl JoinCodes {
    pub fn count(&self, filter: CodeFilter) -> usize {
        self.codes.iter().filter(|code| filter.admits(code)).count()
    }

    pub fn visible(&self) -> Vec<&JoinCodeRow> {
        self.codes
            .iter()
            .filter(|code| self.filter.admits(code))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CodeFilter {
    #[default]
    All,
    Unused,
    Used,
    /// The codes the user created.
    Mine,
}

impl CodeFilter {
    pub const ALL: [CodeFilter; 4] = [Self::All, Self::Unused, Self::Used, Self::Mine];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => msg::codes_filter_all(),
            Self::Unused => msg::codes_filter_unused(),
            Self::Used => msg::codes_filter_used(),
            Self::Mine => msg::codes_filter_mine(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Unused => "unused",
            Self::Used => "used",
            Self::Mine => "mine",
        }
    }

    /// Whether the chip shows how many codes it admits.
    pub const fn counted(self) -> bool {
        !matches!(self, Self::Mine)
    }

    pub fn admits(self, code: &JoinCodeRow) -> bool {
        match self {
            Self::All => true,
            Self::Unused => code.status == CodeStatus::Unused,
            Self::Used => code.status == CodeStatus::Used,
            Self::Mine => code.mine,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct JoinCodeRow {
    pub id: u32,
    /// The first half of the code; the party stores the rest only hashed.
    pub prefix: String,
    pub creator: String,
    pub creator_avatar: Avatar,
    /// The user created it.
    pub mine: bool,
    /// The role the code grants.
    pub role: RoleId,
    /// "in 24 hours", "5 Nov"; empty once the code is used or revoked.
    pub expires: String,
    pub status: CodeStatus,
    /// Who it is for, or what became of it: "For Nadia, just now",
    /// "by Oleg, 8 days ago", "Never used".
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeStatus {
    Unused,
    Used,
    Expired,
    Revoked,
}

impl CodeStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unused => msg::code_unused(),
            Self::Used => msg::code_used(),
            Self::Expired => msg::code_expired(),
            Self::Revoked => msg::code_revoked(),
        }
    }
}

/// A join code: first what it is to be (its role, its lifetime and its
/// note, which the dialog asks before anything is sent), then, once the
/// party made it, the code itself. A code cannot be changed once it
/// exists; another role or lifetime is another code, made on purpose.
#[derive(Clone, Debug, PartialEq)]
pub struct NewJoinCode {
    /// The row it became in the list; 0 before it was made.
    pub id: u32,
    /// The whole code, in one piece: the party's address, the hash of its
    /// key and the secret that admits. This is what "Copy code" copies.
    /// Empty while the dialog asks how the code is to be made.
    pub code: Secret<String>,
    /// The same as a `parties://` link: what the QR code holds.
    pub link: Secret<String>,
    pub role: RoleId,
    /// "24 hours".
    pub expires: String,
    /// The text in the note field: who the code is for.
    pub note: String,
    /// How often the code works and until when, in one sentence:
    /// "Works once, until 11 Nov 2026 21:40."
    pub validity: String,
}

impl NewJoinCode {
    /// A code the dialog asks about before it is made: for `role`, to live
    /// `expires` ("7 days").
    pub fn draft(role: RoleId, expires: impl Into<String>) -> Self {
        Self {
            id: 0,
            code: Secret::default(),
            link: Secret::default(),
            role,
            expires: expires.into(),
            note: String::new(),
            validity: String::new(),
        }
    }

    /// Whether the party made the code: then it is shown, and its role and
    /// lifetime are what it was made with.
    pub fn is_made(&self) -> bool {
        !self.code.is_empty()
    }

    /// The most characters of the code on one line where the views show
    /// it: what fits their box in the code face.
    pub const LINE: usize = 30;

    /// The code on the lines the views show it on: as few lines as hold
    /// it with at most [`Self::LINE`] characters each, and those of even
    /// length (no line is more than a character longer than another), so
    /// that the last line is not a stub. A code has no groups and no
    /// place where it breaks better than at another: the lines are for
    /// the eye, and what is copied is the code in one piece.
    pub fn lines(&self) -> Vec<String> {
        let characters: Vec<char> = self.code.chars().collect();
        let count = characters.len().div_ceil(Self::LINE).max(1);
        let (short, longer) = (characters.len() / count, characters.len() % count);
        let mut rest = characters.as_slice();
        (0..count)
            .map(|line| {
                let (now, later) = rest.split_at(short + usize::from(line < longer));
                rest = later;
                now.iter().collect()
            })
            .collect()
    }

    /// How often a code works and until when, in the words of the views.
    /// `uses` is how often it can be redeemed (0 counts as once).
    pub fn validity_text(uses: u32, ends: CodeEnds<'_>) -> String {
        let uses = uses.max(1);
        match ends {
            CodeEnds::Never => msg::code_works(uses),
            CodeEnds::Until(date) => msg::code_works_until(uses, date),
            CodeEnds::Within(time) => msg::code_works_within(uses, time),
        }
    }
}

/// When a join code stops working.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeEnds<'a> {
    Never,
    /// The date and the time: "11 Nov 2026 21:40".
    Until(&'a str),
    /// How long from now: "24 hours".
    Within(&'a str),
}

// --- Audit log and bans ---

#[derive(Clone, Debug, PartialEq)]
pub struct AuditLog {
    /// Newest first.
    pub entries: Vec<AuditEntry>,
    pub filter: AuditFilter,
    /// The party has entries older than the loaded ones.
    pub has_older: bool,
}

impl AuditLog {
    pub fn visible(&self) -> Vec<&AuditEntry> {
        self.entries
            .iter()
            .filter(|entry| self.filter.admits(entry.category))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AuditFilter {
    #[default]
    All,
    Only(AuditCategory),
}

impl AuditFilter {
    pub const ALL: [AuditFilter; 5] = [
        Self::All,
        Self::Only(AuditCategory::Members),
        Self::Only(AuditCategory::Roles),
        Self::Only(AuditCategory::Channels),
        Self::Only(AuditCategory::JoinCodes),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => msg::audit_filter_all(),
            Self::Only(category) => category.label(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Only(AuditCategory::Members) => "members",
            Self::Only(AuditCategory::Roles) => "roles",
            Self::Only(AuditCategory::Channels) => "channels",
            Self::Only(AuditCategory::JoinCodes) => "join-codes",
        }
    }

    pub fn admits(self, category: AuditCategory) -> bool {
        match self {
            Self::All => true,
            Self::Only(only) => only == category,
        }
    }
}

/// What an entry of the audit log is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditCategory {
    Members,
    Roles,
    Channels,
    JoinCodes,
}

impl AuditCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Members => msg::audit_filter_members(),
            Self::Roles => msg::audit_filter_roles(),
            Self::Channels => msg::audit_filter_channels(),
            Self::JoinCodes => msg::audit_filter_codes(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub actor: AuditActor,
    /// What they did, after their name: "muted Maks in General".
    pub action: Vec<AuditPart>,
    pub category: AuditCategory,
    /// "Just now", "Yesterday 22:14", "6 Nov 23:30".
    pub when: String,
}

/// Who made a change.
#[derive(Clone, Debug, PartialEq)]
pub enum AuditActor {
    Member {
        name: String,
        avatar: Avatar,
    },
    /// The server itself, by one of its rules.
    Server,
}

impl AuditActor {
    pub fn name(&self) -> &str {
        match self {
            Self::Member { name, .. } => name,
            Self::Server => msg::audit_server(),
        }
    }
}

/// A piece of the text of an audit entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditPart {
    Text(String),
    /// A key or another value shown in the code face.
    Code(String),
}

/// A key that may not join.
#[derive(Clone, Debug, PartialEq)]
pub struct Ban {
    pub id: u32,
    /// The name the key went by; `None` for a key that never joined.
    pub name: Option<String>,
    pub fingerprint: String,
    /// Why, and until when if the ban ends: "Harassment in voice, until 21
    /// Nov 2026".
    pub reason: String,
    /// Who banned it and when: "IceTroll, 6 Nov 2026".
    pub by: String,
}

// --- Channels ---

/// A channel of the party, as the Channels page names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdminChannel {
    Voice(RoomId),
    Text(ChannelId),
}

/// The Channels page: the channel in the editor and its overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelSettings {
    pub selected: AdminChannel,
    /// The texts in the name and topic fields.
    pub name: String,
    pub topic: String,
    /// "No limit". Voice rooms only.
    pub user_limit: String,
    /// How many people are in the room right now.
    pub people_now: u32,
    /// The roles that have overrides in this channel. `everyone` leads and
    /// is always there.
    pub overrides: Vec<ChannelOverride>,
    /// The role whose overrides the page shows.
    pub target: RoleId,
    pub effective: EffectiveCheck,
}

impl ChannelSettings {
    /// The overrides of the role in view.
    pub fn current(&self) -> Option<&ChannelOverride> {
        self.overrides
            .iter()
            .find(|entry| entry.role == self.target)
    }
}

/// What a channel changes for one role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelOverride {
    pub role: RoleId,
    pub allow: Permissions,
    pub deny: Permissions,
}

impl ChannelOverride {
    pub fn state(&self, permission: Permissions) -> OverrideState {
        if self.deny.contains(permission) {
            OverrideState::Deny
        } else if self.allow.contains(permission) {
            OverrideState::Allow
        } else {
            OverrideState::Inherit
        }
    }

    pub fn set(&mut self, permission: Permissions, state: OverrideState) {
        self.allow -= permission;
        self.deny -= permission;
        match state {
            OverrideState::Deny => self.deny |= permission,
            OverrideState::Inherit => {}
            OverrideState::Allow => self.allow |= permission,
        }
    }

    /// How many of `shown` this override decides.
    pub fn overridden(&self, shown: Permissions) -> u32 {
        ((self.allow | self.deny) & shown).count()
    }
}

/// What a channel says about one permission of one role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverrideState {
    Deny,
    /// The role's own permission decides.
    Inherit,
    Allow,
}

impl OverrideState {
    pub const ALL: [OverrideState; 3] = [Self::Deny, Self::Inherit, Self::Allow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Deny => msg::override_deny(),
            Self::Inherit => msg::override_inherit(),
            Self::Allow => msg::override_allow(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Inherit => "inherit",
            Self::Allow => "allow",
        }
    }
}

/// What one member may do in the channel, and which rule decided it.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveCheck {
    pub member: String,
    pub avatar: Avatar,
    /// The permission that is checked, by its name on the page: "Speak".
    pub permission: String,
    pub allowed: bool,
    /// "Decided by the everyone override in this channel".
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_its_own_slug() {
        let mut slugs: Vec<_> = PartySettingsPage::ALL
            .iter()
            .map(|page| page.slug())
            .collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), PartySettingsPage::ALL.len());
    }

    #[test]
    fn an_override_holds_one_state_per_permission() {
        let mut entry = ChannelOverride {
            role: RoleId(1),
            allow: Permissions::EMPTY,
            deny: Permissions::EMPTY,
        };
        entry.set(Permissions::SPEAK, OverrideState::Allow);
        assert_eq!(entry.state(Permissions::SPEAK), OverrideState::Allow);
        entry.set(Permissions::SPEAK, OverrideState::Deny);
        assert_eq!(entry.state(Permissions::SPEAK), OverrideState::Deny);
        assert!(!entry.allow.contains(Permissions::SPEAK));
        assert_eq!(entry.overridden(Permissions::VOICE_VIDEO), 1);
        entry.set(Permissions::SPEAK, OverrideState::Inherit);
        assert_eq!(entry.state(Permissions::SPEAK), OverrideState::Inherit);
        assert_eq!(entry.overridden(Permissions::ALL), 0);
    }

    fn new_code(code: &str) -> NewJoinCode {
        NewJoinCode {
            id: 1,
            code: code.to_owned().into(),
            link: Secret::default(),
            role: RoleId(4),
            expires: String::new(),
            note: String::new(),
            validity: String::new(),
        }
    }

    #[test]
    fn a_new_code_is_laid_out_on_as_few_even_lines_as_hold_it() {
        // (characters of the code, lines, the longest line): the code of
        // an IPv4 address without and with a secret, of a name of 15
        // characters, of an IPv6 address, of names of 63 and of 253
        // characters.
        for (length, count, longest) in [
            (35, 2, 18),
            (44, 2, 22),
            (55, 2, 28),
            (60, 2, 30),
            (61, 3, 21),
            (103, 4, 26),
            (292, 10, 30),
        ] {
            let text: String = "Ec_-AAgceeDz".chars().cycle().take(length).collect();
            let code = new_code(&text);
            let lines = code.lines();
            assert_eq!(lines.len(), count, "{length}");
            assert_eq!(
                lines.iter().map(String::len).max(),
                Some(longest),
                "{length}"
            );
            assert!(lines.iter().all(|line| line.len() <= NewJoinCode::LINE));
            // Even: no line is more than a character longer than another.
            let shortest = lines.iter().map(String::len).min().unwrap_or(0);
            assert!(longest - shortest <= 1, "{length}: {shortest} to {longest}");
            assert_eq!(
                lines.concat(),
                text,
                "the lines are the code, and nothing else"
            );
        }
        // A code that fits a line stands on one; nothing is one empty line.
        assert_eq!(new_code(&"F".repeat(30)).lines(), ["F".repeat(30)]);
        assert_eq!(new_code("").lines(), [String::new()]);
    }

    #[test]
    fn how_often_a_code_works_is_said_in_ordinary_words() {
        assert_eq!(
            NewJoinCode::validity_text(1, CodeEnds::Until("11 Nov 2026 21:40")),
            "Works once, until 11 Nov 2026 21:40."
        );
        assert_eq!(
            NewJoinCode::validity_text(0, CodeEnds::Until("11 Nov 2026 21:40")),
            "Works once, until 11 Nov 2026 21:40."
        );
        assert_eq!(
            NewJoinCode::validity_text(5, CodeEnds::Within("7 days")),
            "Works 5 times, within 7 days."
        );
        assert_eq!(
            NewJoinCode::validity_text(1, CodeEnds::Never),
            "Works once."
        );
        assert_eq!(
            NewJoinCode::validity_text(20, CodeEnds::Never),
            "Works 20 times."
        );
    }
}
