//! What comes of a request on a session: what the party returned, and what
//! the window does about it.

use parties_proto::v2;

use super::PageKind;
use crate::live::view::MoveNumber;
use crate::model::{RoleId, Secret};

/// What a request returned.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Nothing the window reads: what changed arrives as an event.
    Done,
    Channel(v2::Channel),
    Role(v2::Role),
    JoinCode(Secret<v2::CreateJoinCodeResult>),
    Stats(v2::FetchServerStatsResult),
    /// The party has what was saved, at this revision.
    Saved(u64),
}

/// What the button of a page of the party settings saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSave {
    /// The name and the description of the party.
    Profile,
    Role(RoleId),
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
    /// The save is over ([`Saves`](crate::live::view::Saves)).
    Saved(SettingsSave),
    /// The move of a member to another voice room was answered
    /// ([`MovingMembers`](crate::live::view::MovingMembers)).
    Moved { user: u64, number: MoveNumber },
}
