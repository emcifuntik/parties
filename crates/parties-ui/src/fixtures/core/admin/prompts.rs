//! The small dialogs in the fixture core: what opens one, and what going
//! through with one does.

use super::code_draft;
use super::{
    super::leave_room, AdminCore, ban_member, delete_role, log, lowest_role, remove_member,
    role_name,
};
use crate::{
    commands::Command,
    model::{
        AdminChannel, AuditCategory, CenterView, ChannelId, Confirm, ConfirmAction, CreateChannel,
        Nickname, NicknameOf, Prompt, RenameChannel, RoleKind, ShellState, UserId, View,
    },
};

impl AdminCore {
    /// Opens the dialog `command` asks for.
    pub(in crate::fixtures::core) fn ask(&mut self, state: &mut ShellState, command: Command) {
        state.prompt = match command {
            // The dialog asks what the code is to be; nothing is made yet.
            Command::CreatePartyJoinCode => Some(Prompt::JoinCode(code_draft(state))),
            Command::AskCreateChannel { voice } => {
                Some(Prompt::CreateChannel(CreateChannel::new(voice)))
            }
            Command::AskRenameChannel(channel) => channel_name(state, channel)
                .map(|name| Prompt::RenameChannel(RenameChannel { channel, name })),
            Command::AskDeleteChannel(channel) => channel_name(state, channel).map(|name| {
                let (title, body) = match channel {
                    AdminChannel::Voice(_) => (
                        format!("Delete {name}?"),
                        "Everyone in the room is disconnected from it. Its settings and its \
                         overrides are gone for good.",
                    ),
                    AdminChannel::Text(_) => (
                        format!("Delete #{name}?"),
                        "Its messages and files are deleted for everyone. This cannot be \
                         undone.",
                    ),
                };
                confirm(ConfirmAction::DeleteChannel(channel), title, body, "Delete")
            }),
            // An owner cannot leave a party. The fixture's party can always
            // be reached.
            Command::AskLeaveParty => {
                (!state.party.owned).then(|| Prompt::Confirm(Confirm::leave(&state.party.name)))
            }
            Command::AskForgetParty(party) => state
                .home
                .parties
                .iter()
                .find(|card| card.id == party)
                .map(|card| Prompt::Confirm(Confirm::forget(party, &card.name))),
            _ => return,
        };
    }

    /// Goes through with the open dialog. Returns the text channel to open
    /// in the chat, when the one that was open is gone.
    pub(in crate::fixtures::core) fn accept(
        &mut self,
        state: &mut ShellState,
    ) -> Option<ChannelId> {
        match state.prompt.take()? {
            Prompt::CreateChannel(create) => {
                let name = clean_name(&create.name, create.voice);
                if name.is_empty() {
                    // Nothing to create yet: the dialog stays.
                    state.prompt = Some(Prompt::CreateChannel(create));
                } else {
                    self.new_channel(state, create.voice, name);
                }
                None
            }
            Prompt::RenameChannel(rename) => {
                let voice = matches!(rename.channel, AdminChannel::Voice(_));
                let name = clean_name(&rename.name, voice);
                if name.is_empty() {
                    state.prompt = Some(Prompt::RenameChannel(rename));
                } else {
                    rename_channel(state, rename.channel, &name);
                }
                None
            }
            // The code is in the list of the Join codes page from now on;
            // its full text is in the dialog and nowhere else.
            Prompt::JoinCode(draft) if !draft.is_made() => {
                self.create_code(state, &draft);
                state.prompt = state
                    .party_admin
                    .join_codes
                    .created
                    .take()
                    .map(Prompt::JoinCode);
                None
            }
            // The code was shown; closing the dialog is all that is left.
            Prompt::JoinCode(_) | Prompt::JoinQr(_) => None,
            Prompt::Pick(picker) => {
                super::picks::accept(state, picker);
                None
            }
            Prompt::Nickname(nickname) => {
                set_nickname(state, nickname);
                None
            }
            Prompt::Confirm(confirm) => match confirm.action {
                // The shell restarts the client.
                ConfirmAction::RestartToUpdate => None,
                ConfirmAction::LeaveParty => {
                    leave_party(state);
                    None
                }
                ConfirmAction::RemoveIdentity => {
                    state.onboarding = Some(crate::fixtures::core::first_step());
                    None
                }
                ConfirmAction::RemoveKey(key) => {
                    state.keys.remove(key);
                    None
                }
                ConfirmAction::ForgetParty(party) => {
                    if state.switcher.connected == Some(party) {
                        leave_party(state);
                    } else {
                        state.switcher.parties.retain(|tab| tab.id != party);
                        state.home.parties.retain(|card| card.id != party);
                    }
                    None
                }
                ConfirmAction::Kick(user) => {
                    if let Some(name) = remove_member(state, user) {
                        log(state, &format!("kicked {name}"), AuditCategory::Members);
                    }
                    None
                }
                ConfirmAction::Ban(user) => {
                    ban_member(state, user);
                    None
                }
                ConfirmAction::DeleteMessage(message) => {
                    super::super::chat::delete(state, message);
                    None
                }
                ConfirmAction::DeleteRole => {
                    delete_role(state);
                    None
                }
                ConfirmAction::DeleteChannel(channel) => self.delete_channel(state, channel),
            },
        }
    }

    fn delete_channel(
        &mut self,
        state: &mut ShellState,
        channel: AdminChannel,
    ) -> Option<ChannelId> {
        let mut open = None;
        let name = match channel {
            AdminChannel::Voice(id) => {
                let at = state.voice_rooms.iter().position(|room| room.id == id)?;
                if state.me.room.as_ref().is_some_and(|own| own.id == id) {
                    leave_room(state);
                    state.center = CenterView::Chat;
                    state.stream_view = None;
                }
                let stats = &mut state.party_admin.stats;
                stats.voice_rooms = stats.voice_rooms.saturating_sub(1);
                state.voice_rooms.remove(at).name
            }
            AdminChannel::Text(id) => {
                // A party keeps one text channel.
                if state.text_channels.len() <= 1 {
                    return None;
                }
                let at = state
                    .text_channels
                    .iter()
                    .position(|entry| entry.id == id)?;
                let removed = state.text_channels.remove(at);
                let stats = &mut state.party_admin.stats;
                stats.text_channels = stats.text_channels.saturating_sub(1);
                if state.selected_channel == id {
                    open = state.text_channels.first().map(|entry| entry.id);
                }
                format!("#{}", removed.name)
            }
        };
        // The editor of the Channels page moves to a channel that is left.
        if state.party_admin.channels.selected == channel {
            let next = state
                .voice_rooms
                .first()
                .map(|room| AdminChannel::Voice(room.id))
                .or_else(|| {
                    state
                        .text_channels
                        .first()
                        .map(|entry| AdminChannel::Text(entry.id))
                });
            if let Some(next) = next {
                self.select_channel(state, next);
            }
        }
        self.parked_overrides.remove(&channel);
        log(state, &format!("deleted {name}"), AuditCategory::Channels);
        open
    }
}

fn confirm(action: ConfirmAction, title: String, body: &str, accept: &str) -> Prompt {
    Prompt::Confirm(Confirm {
        action,
        title,
        body: body.to_owned(),
        accept: accept.to_owned(),
    })
}

/// The name of a channel as the party has it.
fn channel_name(state: &ShellState, channel: AdminChannel) -> Option<String> {
    match channel {
        AdminChannel::Voice(id) => state
            .voice_rooms
            .iter()
            .find(|room| room.id == id)
            .map(|room| room.name.clone()),
        AdminChannel::Text(id) => state
            .text_channels
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.name.clone()),
    }
}

/// A name as a channel takes it: trimmed, and for a text channel in lower
/// case with dashes for spaces.
fn clean_name(typed: &str, voice: bool) -> String {
    let name = typed.trim();
    if voice {
        name.to_owned()
    } else {
        name.to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
    }
}

fn rename_channel(state: &mut ShellState, channel: AdminChannel, name: &str) {
    let before = match channel {
        AdminChannel::Voice(id) => {
            let Some(room) = state.voice_rooms.iter_mut().find(|room| room.id == id) else {
                return;
            };
            let before = std::mem::replace(&mut room.name, name.to_owned());
            if let Some(own) = state.me.room.as_mut().filter(|own| own.id == id) {
                name.clone_into(&mut own.name);
            }
            before
        }
        AdminChannel::Text(id) => {
            let Some(text) = state.text_channels.iter_mut().find(|entry| entry.id == id) else {
                return;
            };
            let before = std::mem::replace(&mut text.name, name.to_owned());
            if state.chat.channel == id {
                name.clone_into(&mut state.chat.name);
            }
            format!("#{before}")
        }
    };
    let channels = &mut state.party_admin.channels;
    if channels.selected == channel {
        name.clone_into(&mut channels.name);
    }
    if before.trim_start_matches('#') == name {
        return;
    }
    let (what, after) = match channel {
        AdminChannel::Voice(_) => ("room", name.to_owned()),
        AdminChannel::Text(_) => ("channel", format!("#{name}")),
    };
    log(
        state,
        &format!("renamed {what} {before} to {after}"),
        AuditCategory::Channels,
    );
}

/// The user leaves the party in view: it is gone from the switcher and from
/// Home, and the window shows Home.
fn leave_party(state: &mut ShellState) {
    let Some(party) = state.switcher.connected.take() else {
        return;
    };
    leave_room(state);
    state.stream_view = None;
    state.center = CenterView::Chat;
    state.party_settings = None;
    state.switcher.parties.retain(|tab| tab.id != party);
    state.home.parties.retain(|card| card.id != party);
    state.switcher.view = View::Home;
}

/// The name of a member the Members page lists, unless it is the user.
fn other_member(state: &ShellState, user: UserId) -> Option<String> {
    state
        .party_admin
        .members
        .rows
        .iter()
        .find(|row| row.user == user && !row.is_self)
        .map(|row| row.name.clone())
}

/// Opens the dialog that changes the name `user` goes by in the party.
pub(super) fn ask_nickname(state: &mut ShellState, user: UserId) {
    let Some(row) = state
        .party_admin
        .members
        .rows
        .iter()
        .find(|row| row.user == user)
    else {
        return;
    };
    state.prompt = Some(Prompt::Nickname(Nickname {
        of: NicknameOf::Member {
            user,
            current: row.name.clone(),
        },
        name: row.name.clone(),
    }));
}

/// Goes through with the dialog of a name in a party.
fn set_nickname(state: &mut ShellState, nickname: Nickname) {
    match nickname.of {
        NicknameOf::Own { party, .. } => {
            super::super::set_own_name(state, party, &nickname.name);
        }
        NicknameOf::Member { user, current } => {
            // A fixture knows no other name of a member: an empty field
            // keeps the one they have.
            let name = nickname.name.trim();
            if name.is_empty() || name == current {
                return;
            }
            if user == state.me.user {
                if let Some(party) = state.switcher.connected {
                    super::super::set_own_name(state, party, name);
                }
            } else {
                super::super::show_name(state, user, name);
            }
            log(
                state,
                &format!("changed the nickname of {current} to {name}"),
                AuditCategory::Members,
            );
        }
    }
}

pub(super) fn ask_kick(state: &mut ShellState, user: UserId) {
    state.party_admin.members.menu = None;
    if let Some(name) = other_member(state, user) {
        state.prompt = Some(confirm(
            ConfirmAction::Kick(user),
            format!("Kick {name}?"),
            "They leave the party now. They can come back with a new join code.",
            "Kick",
        ));
    }
}

pub(super) fn ask_ban(state: &mut ShellState, user: UserId) {
    state.party_admin.members.menu = None;
    if let Some(name) = other_member(state, user) {
        state.prompt = Some(confirm(
            ConfirmAction::Ban(user),
            format!("Ban {name}?"),
            "They leave the party now, and their key cannot join again, even with a valid \
             join code.",
            "Ban",
        ));
    }
}

pub(super) fn ask_delete_role(state: &mut ShellState) {
    let admin = &state.party_admin;
    let draft = &admin.roles.draft;
    if draft.kind != RoleKind::Custom || admin.roles.get(draft.id).is_none() {
        return;
    }
    let fallback = lowest_role(
        &admin
            .roles
            .list
            .iter()
            .filter(|role| role.id != draft.id)
            .cloned()
            .collect::<Vec<_>>(),
    );
    let body = if draft.member_count == 0 {
        "Nobody holds it. Channels lose the overrides they have for it.".to_owned()
    } else {
        format!(
            "Its {} holders keep {}. Channels lose the overrides they have for it.",
            draft.member_count,
            role_name(admin, fallback)
        )
    };
    state.prompt = Some(confirm(
        ConfirmAction::DeleteRole,
        format!("Delete {}?", draft.name),
        &body,
        "Delete",
    ));
}
