//! The names, topics, descriptions and the like of a server, held to the
//! length they may have (`docs/architecture/03-protocol-v2.md` section 9,
//! "Text"; `docs/architecture/04-connection-security.md` section 7).
//!
//! A server refuses a longer one from a member, and a malicious one may send
//! what fits a frame. Everything the client does with a name, laying it out
//! first of all, is made for one of at most that length. A longer one is cut
//! and not refused: nothing else is wrong with the channel it names.
//!
//! The texts of messages, their files and what they answer are checked where
//! a message becomes a row ([`crate::chat::validate`]), the names of former
//! members where they are learned ([`super::former`]).

use parties_proto::limits::{
    MAX_AUDIT_VALUE_CHARS, MAX_DESCRIPTION_CHARS, MAX_DISPLAY_NAME_CHARS, MAX_JOIN_CODE_TEXT_LEN,
    MAX_LABEL_CHARS, MAX_NAME_CHARS, MAX_REASON_CHARS, MAX_TOPIC_CHARS,
};
use parties_proto::v2::event::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{
    AuditEntry, Ban, Channel, FetchServerStatsResult, JoinCode, Member, Ready, Response, Role,
    ServerSettings,
};
use parties_transport::handshake::client::ServerGreeting;

/// The longest address or version a server says of itself, in characters:
/// that of a host name with its port. The protocol names no bound.
const MAX_HOST_TEXT_CHARS: usize = 260;

/// Cuts `text` to its first `max` characters.
fn cut(text: &mut String, max: usize) {
    if let Some((end, _)) = text.char_indices().nth(max) {
        text.truncate(end);
    }
}

/// What a server says before it lets anybody in, with its name cut.
pub(crate) fn of_greeting(mut greeting: ServerGreeting) -> ServerGreeting {
    cut(&mut greeting.server_name, MAX_NAME_CHARS);
    greeting
}

/// A snapshot with its texts cut.
pub(super) fn of_snapshot(mut ready: Ready) -> Ready {
    ready.settings.iter_mut().for_each(settings);
    ready.me.iter_mut().for_each(member);
    ready.members.iter_mut().for_each(member);
    ready.roles.iter_mut().for_each(role);
    ready.channels.iter_mut().for_each(channel);
    ready
}

/// An event with its texts cut.
pub(super) fn of_event(mut body: Body) -> Body {
    match &mut body {
        Body::MemberJoined(joined) => joined.member.iter_mut().for_each(member),
        Body::MemberUpdated(updated) => updated.member.iter_mut().for_each(member),
        Body::ChannelCreated(created) => created.channel.iter_mut().for_each(channel),
        Body::ChannelUpdated(updated) => updated.channels.iter_mut().for_each(channel),
        Body::RoleCreated(created) => created.role.iter_mut().for_each(role),
        Body::RoleUpdated(updated) => updated.roles.iter_mut().for_each(role),
        Body::ServerUpdated(updated) => updated.settings.iter_mut().for_each(settings),
        Body::JoinCodeChanged(changed) => changed.join_code.iter_mut().for_each(join_code),
        Body::Removed(removed) => cut(&mut removed.reason, MAX_REASON_CHARS),
        // Without a text, or with those of a message.
        Body::MemberLeft(_)
        | Body::PresenceUpdated(_)
        | Body::PermissionsUpdated(_)
        | Body::VoiceStateUpdated(_)
        | Body::TrackPublished(_)
        | Body::TrackUpdated(_)
        | Body::TrackUnpublished(_)
        | Body::TrackPreviewChanged(_)
        | Body::SubscriberChanged(_)
        | Body::FramesRefused(_)
        | Body::MessageCreated(_)
        | Body::MessageUpdated(_)
        | Body::MessageDeleted(_)
        | Body::ReactionChanged(_)
        | Body::TypingStarted(_)
        | Body::ChannelDeleted(_)
        | Body::RoleDeleted(_) => {}
    }
    body
}

/// Cuts the texts in the result of a request.
pub(crate) fn of_result(response: &mut Response) {
    let Some(payload) = &mut response.payload else {
        return;
    };
    match payload {
        Payload::ListMembers(page) => page.members.iter_mut().for_each(member),
        Payload::BanMember(result) => result.ban.iter_mut().for_each(ban),
        Payload::ListBans(page) => page.bans.iter_mut().for_each(ban),
        Payload::CreateChannel(result)
        | Payload::UpdateChannel(result)
        | Payload::SetOverwrite(result)
        | Payload::DeleteOverwrite(result)
        | Payload::SyncChannelPermissions(result) => {
            result.channel.iter_mut().for_each(channel);
        }
        Payload::CreateRole(result) | Payload::UpdateRole(result) => {
            result.role.iter_mut().for_each(role);
        }
        Payload::UpdateServerSettings(result) => result.settings.iter_mut().for_each(settings),
        Payload::CreateJoinCode(result) => {
            result.join_code.iter_mut().for_each(join_code);
            cut(&mut result.code, MAX_JOIN_CODE_TEXT_LEN);
        }
        Payload::ListJoinCodes(page) => page.join_codes.iter_mut().for_each(join_code),
        Payload::ListKeys(result) => {
            let labels = result.keys.iter_mut().map(|key| &mut key.label);
            labels.for_each(|label| cut(label, MAX_LABEL_CHARS));
        }
        Payload::FetchAuditLog(page) => page.entries.iter_mut().for_each(audit_entry),
        Payload::FetchServerStats(stats) => server_stats(stats),
        // Without a text, or with those of messages.
        Payload::UpdateProfile(_)
        | Payload::LinkReport(_)
        | Payload::PublishTrack(_)
        | Payload::SendMessage(_)
        | Payload::EditMessage(_)
        | Payload::BeginUpload(_)
        | Payload::FetchHistory(_)
        | Payload::SearchMessages(_)
        | Payload::FetchPins(_)
        | Payload::FetchPicture(_)
        | Payload::FetchTrackPreview(_) => {}
    }
}

fn member(member: &mut Member) {
    cut(&mut member.display_name, MAX_DISPLAY_NAME_CHARS);
    cut(&mut member.nickname, MAX_DISPLAY_NAME_CHARS);
}

fn role(role: &mut Role) {
    cut(&mut role.name, MAX_NAME_CHARS);
}

fn channel(channel: &mut Channel) {
    cut(&mut channel.name, MAX_NAME_CHARS);
    cut(&mut channel.topic, MAX_TOPIC_CHARS);
}

fn settings(settings: &mut ServerSettings) {
    cut(&mut settings.name, MAX_NAME_CHARS);
    cut(&mut settings.description, MAX_DESCRIPTION_CHARS);
}

fn ban(ban: &mut Ban) {
    cut(&mut ban.display_name, MAX_DISPLAY_NAME_CHARS);
    cut(&mut ban.reason, MAX_REASON_CHARS);
}

fn join_code(code: &mut JoinCode) {
    cut(&mut code.label, MAX_LABEL_CHARS);
}

fn audit_entry(entry: &mut AuditEntry) {
    if let Some(target) = &mut entry.target {
        cut(&mut target.name, MAX_NAME_CHARS);
    }
    for change in &mut entry.changes {
        // The name of a field of the schema, which are all shorter.
        cut(&mut change.field, MAX_NAME_CHARS);
        cut(&mut change.before, MAX_AUDIT_VALUE_CHARS);
        cut(&mut change.after, MAX_AUDIT_VALUE_CHARS);
    }
    cut(&mut entry.reason, MAX_REASON_CHARS);
}

fn server_stats(stats: &mut FetchServerStatsResult) {
    cut(&mut stats.server_version, MAX_HOST_TEXT_CHARS);
    if let Some(host) = &mut stats.host {
        let addresses = host.listen_addresses.iter_mut();
        addresses
            .chain([&mut host.public_address])
            .for_each(|address| cut(address, MAX_HOST_TEXT_CHARS));
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::v2::{
        AccountKey, AuditChange, AuditTarget, CreateJoinCodeResult, HostConfiguration,
        ListKeysResult, Removed,
    };

    use super::*;

    /// Longer than any of the texts may be, of characters of three bytes.
    fn long() -> String {
        "\u{2003}".repeat(5000)
    }

    fn answer(payload: Payload) -> Payload {
        let mut response = Response {
            payload: Some(payload),
            ..Response::default()
        };
        of_result(&mut response);
        response.payload.expect("the payload stays")
    }

    #[test]
    fn a_text_is_cut_between_two_characters_and_a_short_one_stays() {
        for (text, cut_to) in [
            ("", ""),
            ("a\u{e9}", "a\u{e9}"),
            ("a\u{1f468}bc", "a\u{1f468}"),
        ] {
            let mut text = text.to_owned();
            cut(&mut text, 2);
            assert_eq!(text, cut_to);
        }
    }

    #[test]
    fn what_is_said_of_a_removal_a_ban_and_a_join_code_is_cut() {
        let Body::Removed(removed) = of_event(Body::Removed(Removed {
            reason: long(),
            ..Removed::default()
        })) else {
            panic!("the event stays what it is");
        };
        assert_eq!(removed.reason.chars().count(), MAX_REASON_CHARS);

        let mut banned = Ban {
            display_name: long(),
            reason: long(),
            ..Ban::default()
        };
        ban(&mut banned);
        let name = banned.display_name.chars().count();
        assert_eq!(name, MAX_DISPLAY_NAME_CHARS);
        assert_eq!(banned.reason.chars().count(), MAX_REASON_CHARS);

        let Payload::CreateJoinCode(made) = answer(Payload::CreateJoinCode(CreateJoinCodeResult {
            join_code: Some(JoinCode {
                label: long(),
                ..JoinCode::default()
            }),
            code: long(),
        })) else {
            panic!("the answer stays what it is");
        };
        assert_eq!(made.code.chars().count(), MAX_JOIN_CODE_TEXT_LEN);
        let label = made.join_code.expect("the code").label;
        assert_eq!(label.chars().count(), MAX_LABEL_CHARS);
    }

    #[test]
    fn the_pages_of_the_settings_are_cut() {
        let Payload::ListKeys(keys) = answer(Payload::ListKeys(ListKeysResult {
            keys: vec![AccountKey {
                label: long(),
                ..AccountKey::default()
            }],
        })) else {
            panic!("the answer stays what it is");
        };
        assert_eq!(keys.keys[0].label.chars().count(), MAX_LABEL_CHARS);

        let mut entry = AuditEntry {
            target: Some(AuditTarget {
                name: long(),
                ..AuditTarget::default()
            }),
            changes: vec![AuditChange {
                field: long(),
                before: long(),
                after: long(),
                secret: false,
            }],
            reason: long(),
            ..AuditEntry::default()
        };
        audit_entry(&mut entry);
        let target = entry.target.expect("the target").name;
        assert_eq!(target.chars().count(), MAX_NAME_CHARS);
        assert_eq!(entry.reason.chars().count(), MAX_REASON_CHARS);
        let change = &entry.changes[0];
        assert_eq!(change.field.chars().count(), MAX_NAME_CHARS);
        assert_eq!(change.before.chars().count(), MAX_AUDIT_VALUE_CHARS);
        assert_eq!(change.after.chars().count(), MAX_AUDIT_VALUE_CHARS);

        let mut stats = FetchServerStatsResult {
            server_version: long(),
            host: Some(HostConfiguration {
                listen_addresses: vec![long(), "[::]:7800".to_owned()],
                public_address: long(),
                ..HostConfiguration::default()
            }),
            ..FetchServerStatsResult::default()
        };
        server_stats(&mut stats);
        let host = stats.host.expect("the host");
        for text in [
            &stats.server_version,
            &host.listen_addresses[0],
            &host.public_address,
        ] {
            assert_eq!(text.chars().count(), MAX_HOST_TEXT_CHARS);
        }
        assert_eq!(host.listen_addresses[1], "[::]:7800");
    }
}
