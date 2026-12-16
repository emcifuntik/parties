//! The settings of a party: what its owner and the members with the right
//! permissions manage from the client.
//!
//! Permission sets are [`parties_perm::Permissions`], the type the server
//! enforces with; the names and the one-line descriptions the pages show for
//! each bit are in [`super::permission_copy`].

use parties_perm::Permissions;

use super::{Avatar, ChannelId, Presence, RoomId, UserId, permission_copy::copy_of};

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
    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Channels => "Channels",
            Self::Roles => "Roles",
            Self::Members => "Members",
            Self::JoinCodes => "Join codes",
            Self::Bans => "Bans",
            Self::AuditLog => "Audit log",
        }
    }

    /// The title of the page. The audit log lists the bans under it.
    pub const fn title(self) -> &'static str {
        match self {
            Self::AuditLog => "Audit log and bans",
            _ => self.label(),
        }
    }

    /// The line under the title.
    pub const fn summary(self) -> &'static str {
        match self {
            Self::Overview => "Name, picture and how people reach this party.",
            Self::Channels => "Rooms, their settings and who can do what in each.",
            Self::Roles => "Group permissions into roles and decide who outranks whom.",
            Self::Members => "Everyone who has joined, with their roles and keys.",
            Self::JoinCodes => {
                "A join code lets one new person in, once. After that the party remembers their key."
            }
            Self::Bans => "Keys that are kept out, and who banned them.",
            Self::AuditLog => "What changed, who changed it, and who is kept out.",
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
    /// The name of the channel new members land in first.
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
    pub const DESCRIPTION_MAX: usize = 240;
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
    pub const fn label(self) -> &'static str {
        match self {
            Self::Open => "Anyone",
            Self::Password => "Password required",
            Self::JoinCode => "Join code required",
            Self::Approval => "Approval required",
        }
    }

    /// The line next to the list.
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Open => "Anyone with the address can join",
            Self::Password => "New people need the party's password",
            Self::JoinCode => "New people need a code from a member",
            Self::Approval => "A moderator lets new people in",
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
        let switched = |on: bool| if on { "on" } else { "off" };
        let mut changes = Vec::new();
        for flag in self.changed_permissions().iter() {
            let label = copy_of(flag).map_or("A permission", |copy| copy.label);
            changes.push(format!(
                "{label} turned {}",
                switched(draft.permissions.contains(flag))
            ));
        }
        if draft.name.trim() != saved.name {
            changes.push("A new name".to_owned());
        }
        if draft.color != saved.color {
            changes.push("A new colour".to_owned());
        }
        if draft.hoisted != saved.hoisted {
            changes.push(format!(
                "Separate listing turned {}",
                switched(draft.hoisted)
            ));
        }
        if draft.mentionable != saved.mentionable {
            changes.push(format!("Mentions turned {}", switched(draft.mentionable)));
        }
        match changes.as_slice() {
            [] => None,
            [change] => Some(format!("{change} for {}", saved.name)),
            changes => Some(format!("{} changes to {}", changes.len(), saved.name)),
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Online => "Online",
            Self::Offline => "Offline",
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
}

/// Where a member keeps the key they sign in with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberKey {
    Hardware,
    Software,
}

impl MemberKey {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hardware => "Hardware key",
            Self::Software => "Software key",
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
    /// How long a code lives when its creator does not pick: "7 days".
    pub default_expiry: String,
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Unused => "Unused",
            Self::Used => "Used",
            Self::Mine => "Created by me",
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
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unused => "Unused",
            Self::Used => "Used",
            Self::Expired => "Expired",
            Self::Revoked => "Revoked",
        }
    }
}

/// A join code right after it was created.
#[derive(Clone, Debug, PartialEq)]
pub struct NewJoinCode {
    /// The row it became in the list.
    pub id: u32,
    /// The whole code, without its hyphens: the party's address and key
    /// and the secret that admits.
    pub code: String,
    /// The same as a `parties://` link: what the QR code holds.
    pub link: String,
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
    /// Symbols in one group of a code as it is written.
    pub const GROUP: usize = 5;

    /// Groups on one line where the views show the code: what fits their
    /// box in the code face.
    pub const GROUPS_PER_LINE: usize = 5;

    /// The code as it is handed on and read out: in groups of five with a
    /// hyphen between two, "17000-0G73S-...". This is what "Copy code"
    /// copies.
    pub fn grouped(&self) -> String {
        let symbols: Vec<char> = self.code.chars().filter(|symbol| *symbol != '-').collect();
        symbols
            .chunks(Self::GROUP)
            .map(|group| group.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("-")
    }

    /// The code on the lines the views show it on: five groups to a line,
    /// with the hyphen that follows a line at its end.
    pub fn lines(&self) -> Vec<String> {
        let grouped = self.grouped();
        let groups: Vec<&str> = grouped.split('-').collect();
        let last = groups.len().div_ceil(Self::GROUPS_PER_LINE).max(1) - 1;
        groups
            .chunks(Self::GROUPS_PER_LINE)
            .enumerate()
            .map(|(line, groups)| {
                let mut text = groups.join("-");
                if line < last {
                    text.push('-');
                }
                text
            })
            .collect()
    }

    /// How often a code works and until when, in the words of the views.
    /// `uses` is how often it can be redeemed (0 counts as once); `ends`
    /// says when it stops working, as the end of the sentence ("until 11
    /// Nov 2026 21:40", "within 24 hours"), and is empty for a code that
    /// does not expire.
    pub fn validity_text(uses: u32, ends: &str) -> String {
        let often = match uses {
            0 | 1 => "Works once".to_owned(),
            uses => format!("Works {uses} times"),
        };
        if ends.is_empty() {
            format!("{often}.")
        } else {
            format!("{often}, {ends}.")
        }
    }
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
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
    pub const fn label(self) -> &'static str {
        match self {
            Self::Members => "Members",
            Self::Roles => "Roles",
            Self::Channels => "Channels",
            Self::JoinCodes => "Join codes",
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
            Self::Server => "Server",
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
    /// "96 kbps". Voice rooms only.
    pub bitrate: String,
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Deny => "Deny",
            Self::Inherit => "Inherit",
            Self::Allow => "Allow",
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
            code: code.to_owned(),
            link: String::new(),
            role: RoleId(4),
            expires: String::new(),
            note: String::new(),
            validity: String::new(),
        }
    }

    #[test]
    fn a_new_code_is_written_in_groups_of_five_on_lines_of_five_groups() {
        // 79 symbols: the code of an IPv4 address.
        let symbols: String = "17KQ2".repeat(16).chars().take(79).collect();
        let code = new_code(&symbols);
        let grouped = code.grouped();
        assert_eq!(grouped.len(), 79 + 15);
        assert!(grouped.starts_with("17KQ2-17KQ2-"));
        assert!(grouped.split('-').take(15).all(|group| group.len() == 5));
        assert_eq!(grouped.split('-').next_back().map(str::len), Some(4));
        assert_eq!(grouped.replace('-', ""), symbols);
        // Hyphens that came along are not doubled.
        assert_eq!(new_code(&grouped).grouped(), grouped);

        let lines = code.lines();
        assert_eq!(lines.len(), 4, "sixteen groups, five to a line");
        assert_eq!(lines[0].len(), 5 * 5 + 5, "five groups and their hyphens");
        assert!(lines[..3].iter().all(|line| line.ends_with('-')));
        assert!(!lines[3].ends_with('-'));
        assert_eq!(lines[3].len(), 4, "the last group, which is the shortest");
        assert_eq!(lines.concat(), grouped, "the lines are the code");

        // Ten groups fill two lines; nothing follows them.
        let even = new_code(&"1".repeat(50));
        assert_eq!(even.lines().len(), 2);
        assert!(!even.lines()[1].ends_with('-'));
        assert_eq!(new_code("").lines(), [String::new()]);
    }

    #[test]
    fn how_often_a_code_works_is_said_in_ordinary_words() {
        assert_eq!(
            NewJoinCode::validity_text(1, "until 11 Nov 2026 21:40"),
            "Works once, until 11 Nov 2026 21:40."
        );
        assert_eq!(
            NewJoinCode::validity_text(0, "until 11 Nov 2026 21:40"),
            "Works once, until 11 Nov 2026 21:40."
        );
        assert_eq!(
            NewJoinCode::validity_text(5, "within 7 days"),
            "Works 5 times, within 7 days."
        );
        assert_eq!(NewJoinCode::validity_text(1, ""), "Works once.");
        assert_eq!(NewJoinCode::validity_text(20, ""), "Works 20 times.");
    }
}
