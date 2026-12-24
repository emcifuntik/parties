//! The longest names a party admits, for the audit of the layout.

use crate::model::{ChatItem, ShellState};

/// A name of 64 characters, the longest a party admits, in one word: it
/// cannot wrap. Every second one is Cyrillic, so that both scripts are
/// laid out.
fn long_name(index: usize) -> String {
    let word = if index.is_multiple_of(2) {
        "Maximilian-Alexander-von-Hohenzollern-Sigmaringen-zu-Rechberg"
    } else {
        "\u{41a}\u{43e}\u{43d}\u{441}\u{442}\u{430}\u{43d}\u{442}\u{438}\u{43d}-\u{410}\
             \u{43b}\u{435}\u{43a}\u{441}\u{430}\u{43d}\u{434}\u{440}\u{43e}\u{432}\u{438}\
             \u{447}-\u{412}\u{43e}\u{441}\u{43a}\u{440}\u{435}\u{441}\u{435}\u{43d}\u{441}\
             \u{43a}\u{438}\u{439}-\u{41c}\u{43b}\u{430}\u{434}\u{448}\u{438}\u{439}"
    };
    let mut name: String = word.chars().take(62).collect();
    name.push_str(&format!("{:02}", index % 100));
    name
}

/// `state` with the longest names everywhere a name is drawn: the party,
/// its rooms and channels, the user and every member, and with labels as
/// long as German makes them. For the audit of the layout and for a look
/// at it (`glass_shell --long-names`).
pub fn with_long_names(mut state: ShellState) -> ShellState {
    const PARTY: &str = "Donaudampfschifffahrtsgesellschaft \u{2013} \u{41d}\u{43e}\u{447}\
         \u{43d}\u{430}\u{44f} \u{441}\u{43c}\u{435}\u{43d}\u{430} der Kapit\u{e4}ne";
    const TOPIC: &str = "Besprechung der Geschwindigkeitsbegrenzungen und Rechtsschut\
         zversicherungsgesellschaften, \u{431}\u{435}\u{437} \u{43f}\u{43e}\u{432}\u{435}\
         \u{441}\u{442}\u{43a}\u{438} \u{434}\u{43d}\u{44f}";
    let mut next = 0;
    let mut name = || {
        next += 1;
        long_name(next)
    };
    state.party.name = PARTY.to_owned();
    state.party_admin.name = PARTY.to_owned();
    state.party_admin.saved_profile.name = PARTY.to_owned();
    for tab in &mut state.switcher.parties {
        tab.name = PARTY.to_owned();
    }
    state.me.name = name();
    state.profile.display_name = state.me.name.clone();
    for room in &mut state.voice_rooms {
        room.name = format!(
            "\u{413}\u{43e}\u{43b}\u{43e}\u{441}\u{43e}\u{432}\u{430}\u{44f}-{}",
            name()
        );
        room.topic = TOPIC.to_owned();
        for member in &mut room.members {
            member.name = name();
        }
    }
    for channel in &mut state.text_channels {
        channel.name = format!("\u{43a}\u{430}\u{43d}\u{430}\u{43b}-{}", name());
    }
    state.chat.name = state
        .text_channels
        .first()
        .map_or_else(String::new, |channel| channel.name.clone());
    state.chat.topic = TOPIC.to_owned();
    for group in &mut state.members.groups {
        for member in &mut group.members {
            member.name = name();
        }
    }
    for row in &mut state.party_admin.members.rows {
        row.name = name();
    }
    for item in &mut state.chat.items {
        if let ChatItem::Message(message) = item {
            message.author = name();
        }
    }
    state
}
