//! What comes of a request on a session: what the party returned, and what
//! the window does about it.

use parties_proto::v2;

use super::PageKind;
use crate::model::RoleId;

/// What a request returned.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Nothing the window reads: what changed arrives as an event.
    Done,
    Channel(v2::Channel),
    Role(v2::Role),
    JoinCode(v2::CreateJoinCodeResult),
    Stats(v2::FetchServerStatsResult),
}

/// What the window does once a request has been answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    /// Nothing on success; a notice when it was refused.
    Nothing,
    /// Show the new join code in the dialog of the party menu.
    ShowCodeInPrompt,
    /// Show the new join code in the panel of the Join codes page.
    ShowCodeOnPage,
    /// Put the new role into the role editor.
    EditNewRole,
    /// Put the new channel into the editor of the Channels page.
    NewChannel,
    /// Keep the statistics for Overview.
    KeepStats,
    /// Fetch the list again: the request changed a row of it.
    Refetch(PageKind),
    /// The user's nickname in the party changed: keep it on the record.
    KeepNickname(Option<String>),
    /// The save of the party's profile is over.
    ProfileSaved,
    /// The save of this role is over.
    RoleSaved(RoleId),
    /// The move of this member to another voice room was answered.
    Moved(u64),
}
