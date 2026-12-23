//! Visibility (`docs/architecture/03-protocol-v2.md` section 5.3,
//! `docs/architecture/05-permissions-and-roles.md` sections 7.3 and 7.5): a
//! member never receives the name, the members or the activity of a channel
//! it may not view, in the snapshot or in an event.
//!
//! Every client in these tests has a mirror that refuses an event naming a
//! channel the client was never told about, and `Harness::check` compares
//! each mirror with the channels the permission engine says the member may
//! view. On top of that, the tests here look at the bytes: the name of a
//! hidden channel appears in nothing its non-viewers were sent, and neither
//! does a word that was said in it.

mod common;

use common::{Client, Harness, Mirror, code, comparable};
use parties_perm::{ChannelId, Permissions, RoleId};
use parties_proto::prost::Message;
use parties_proto::v2::{self, StatusCode, client_frame::Body, event, response::Payload};

/// A server with a private voice channel: `@everyone` is denied
/// `ViewChannel` there, the role "Staff" is allowed it. `insider` has the
/// role, `outsider` does not.
struct Private {
    h: Harness,
    owner: Client,
    insider: Client,
    outsider: Client,
    staff: RoleId,
    secret: ChannelId,
}

const SECRET_NAME: &str = "war-room-7f3a";

fn private() -> Private {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let insider = h.join(2, "Insider");
    let outsider = h.join(3, "Outsider");
    h.assign(owner, insider, staff);
    let secret = h.create_channel(owner, v2::ChannelKind::Voice, SECRET_NAME, None);
    hide(&mut h, owner, secret, staff);
    h.check();
    Private {
        h,
        owner,
        insider,
        outsider,
        staff,
        secret,
    }
}

/// Makes a channel private to a role.
fn hide(h: &mut Harness, owner: Client, channel: ChannelId, staff: RoleId) {
    h.overwrite_role(
        owner,
        channel,
        staff,
        Permissions::VIEW_CHANNEL,
        Permissions::EMPTY,
    );
    let everyone = h.everyone();
    h.overwrite_role(
        owner,
        channel,
        everyone,
        Permissions::EMPTY,
        Permissions::VIEW_CHANNEL,
    );
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Whether anything a client was sent since `from` carries `text`.
fn sent_text(mirror: &Mirror, from: usize, text: &str) -> bool {
    mirror.events[from..]
        .iter()
        .any(|event| contains(&event.encode_to_vec(), text.as_bytes()))
}

/// A member with "Manage channels" and nothing else makes a private
/// channel in one request: nobody else is ever told of it, and the creator,
/// who is no administrator, sees it through their own role.
#[test]
fn a_private_channel_is_private_from_its_first_moment() {
    const NAME: &str = "plans-4c1d";
    let (mut h, owner) = Harness::open();
    let builders = h.create_role(owner, "Builders", Permissions::MANAGE_CHANNELS);
    let builder = h.join(2, "Builder");
    let other = h.join(3, "Other");
    h.assign(owner, builder, builders);
    let everyone = h.everyone();
    let mark = h.mark(other);
    let hidden_from = |role: RoleId, deny: Permissions| v2::Overwrite {
        target: Some(v2::overwrite::Target::RoleId(role.0)),
        allow: 0,
        deny: deny.bits(),
    };
    h.ok(
        builder,
        Body::CreateChannel(v2::CreateChannel {
            kind: v2::ChannelKind::Text as i32,
            name: NAME.to_owned(),
            overwrites: vec![hidden_from(everyone, Permissions::VIEW_CHANNEL)],
            ..Default::default()
        }),
    );
    let channel = h.channel(NAME);
    assert!(!sent_text(h.mirror(other), mark, NAME), "never told of it");
    assert!(!h.mirror(other).channels.contains_key(&channel.0));
    assert!(h.mirror(builder).channels.contains_key(&channel.0));
    let stored = &h.durable().channels[&channel];
    let masks = |target| {
        stored
            .overwrite_for(target)
            .map(|overwrite| (overwrite.allow(), overwrite.deny()))
    };
    assert_eq!(
        masks(parties_perm::OverwriteTarget::Role(builders)),
        Some((Permissions::VIEW_CHANNEL, Permissions::EMPTY)),
        "the creator's highest role is allowed to see it"
    );
    assert_eq!(
        masks(parties_perm::OverwriteTarget::Role(everyone)),
        Some((Permissions::EMPTY, Permissions::VIEW_CHANNEL))
    );
    h.check();

    // Any other bit needs what `SetOverwrite` needs, "Manage roles" among
    // it: the request is refused and nothing is made.
    let channels = h.durable().channels.len();
    h.refused(
        builder,
        Body::CreateChannel(v2::CreateChannel {
            kind: v2::ChannelKind::Text as i32,
            name: "quiet".to_owned(),
            overwrites: vec![hidden_from(everyone, Permissions::SEND_MESSAGES)],
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );
    assert_eq!(h.durable().channels.len(), channels);
    h.check();
}

#[test]
fn a_snapshot_holds_nothing_of_a_channel_the_member_may_not_view() {
    let mut p = private();
    // Things happen in the private channel.
    p.h.join_voice(p.insider, p.secret);
    p.h.publish(p.insider, v2::TrackKind::Voice, None);
    p.h.publish(p.insider, v2::TrackKind::Screen, None);
    p.h.check();

    // A session that connects now.
    let late = p.h.join(4, "Late");
    let snapshot = p.h.world.snapshot(late.session).expect("connected");
    let bytes = snapshot.encode_to_vec();
    assert!(!contains(&bytes, SECRET_NAME.as_bytes()), "not the name");
    assert!(
        snapshot
            .channels
            .iter()
            .all(|channel| channel.id != p.secret.0)
    );
    assert!(
        snapshot
            .channel_permissions
            .iter()
            .all(|entry| entry.channel_id != p.secret.0)
    );
    assert!(snapshot.voice_states.is_empty(), "not who is in it");
    assert!(snapshot.tracks.is_empty(), "not what goes on in it");
    // The member directory is not channel data: the insider is listed.
    assert!(
        snapshot
            .members
            .iter()
            .any(|member| member.user_id == p.insider.user.0)
    );

    // The insider's snapshot has all of it.
    let snapshot = p.h.world.snapshot(p.insider.session).expect("connected");
    assert!(
        snapshot
            .channels
            .iter()
            .any(|channel| channel.name == SECRET_NAME)
    );
    assert_eq!(snapshot.voice_states.len(), 1);
    assert_eq!(snapshot.tracks.len(), 2);
    p.h.check();
}

#[test]
fn nothing_that_happens_in_a_hidden_channel_reaches_a_member_who_may_not_view_it() {
    let mut p = private();
    let mark = p.h.mark(p.outsider);
    let insider_mark = p.h.mark(p.insider);

    p.h.join_voice(p.insider, p.secret);
    let voice = p.h.publish(p.insider, v2::TrackKind::Voice, None);
    let screen = p.h.publish(p.insider, v2::TrackKind::Screen, None);
    p.h.publish(p.insider, v2::TrackKind::ScreenAudio, Some(screen));
    p.h.ok(
        p.insider,
        Body::SetVoiceState(v2::SetVoiceState {
            self_muted: Some(true),
            self_deafened: None,
        }),
    );
    p.h.join_voice(p.owner, p.secret);
    p.h.ok(
        p.owner,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
    );
    p.h.ok(
        p.insider,
        Body::UpdateTrack(v2::UpdateTrack {
            track_id: screen.0,
            codec: v2::VideoCodec::Av1 as i32,
            width: 1280,
            height: 720,
        }),
    );
    p.h.ok(
        p.insider,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: voice.0 }),
    );
    // The channel itself changes too.
    let base_revision = p.h.revision(p.secret);
    p.h.ok(
        p.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: p.secret.0,
            base_revision,
            topic: Some(format!("the topic of {SECRET_NAME}")),
            user_limit: Some(5),
            ..Default::default()
        }),
    );
    p.h.overwrite_role(
        p.owner,
        p.secret,
        p.staff,
        Permissions::VIEW_CHANNEL | Permissions::PRIORITY_SPEAKER,
        Permissions::EMPTY,
    );
    p.h.ok(p.insider, Body::LeaveVoice(v2::LeaveVoice {}));
    p.h.disconnect(p.owner);
    p.h.check();

    assert!(
        p.h.mirror(p.outsider).kinds_since(mark).is_empty(),
        "the outsider heard nothing: {:?}",
        p.h.mirror(p.outsider).kinds_since(mark)
    );
    assert!(
        p.h.mirror(p.insider).kinds_since(insider_mark).len() >= 10,
        "the insider heard all of it"
    );
    assert!(sent_text(p.h.mirror(p.insider), 0, SECRET_NAME));
    assert!(!sent_text(p.h.mirror(p.outsider), mark, SECRET_NAME));
}

#[test]
fn a_channel_made_private_while_someone_watches_disappears_for_them() {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let insider = h.join(2, "Insider");
    let watcher = h.join(3, "Watcher");
    h.assign(owner, insider, staff);
    let channel = h.create_channel(owner, v2::ChannelKind::Voice, SECRET_NAME, None);
    // So far everyone sees it, with the insider talking in it.
    h.join_voice(insider, channel);
    let track = h.publish(insider, v2::TrackKind::Voice, None);
    assert!(h.mirror(watcher).channels.contains_key(&channel.0));
    assert!(h.mirror(watcher).tracks.contains_key(&track.0));
    assert_eq!(h.mirror(watcher).voice.len(), 1);

    let mark = h.mark(watcher);
    hide(&mut h, owner, channel, staff);
    // Opening the channel for the staff is an update like any other. Then
    // the channel is deleted for the watcher, and with it what was in it;
    // the overwrite that hides it is not shown to them.
    assert_eq!(
        h.mirror(watcher).kinds_since(mark),
        ["ChannelUpdated", "ChannelDeleted"]
    );
    assert!(!h.mirror(watcher).channels.contains_key(&channel.0));
    assert!(h.mirror(watcher).tracks.is_empty());
    assert!(h.mirror(watcher).voice.is_empty());
    // The insider stays where they are.
    assert_eq!(
        h.world.session_voice_channel(insider.session),
        Some(channel)
    );
    h.check();

    // From here on the watcher hears nothing of it.
    let mark = h.mark(watcher);
    h.publish(insider, v2::TrackKind::Camera, None);
    h.ok(
        insider,
        Body::SetVoiceState(v2::SetVoiceState {
            self_muted: Some(true),
            self_deafened: Some(true),
        }),
    );
    let base_revision = h.revision(channel);
    h.ok(
        owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: channel.0,
            base_revision,
            name: Some(format!("{SECRET_NAME}-renamed")),
            ..Default::default()
        }),
    );
    h.disconnect(insider);
    assert!(h.mirror(watcher).kinds_since(mark).is_empty());
    assert!(!sent_text(h.mirror(watcher), mark, SECRET_NAME));

    // Nor can the watcher act on it: the channel does not exist for them.
    let response = h.request(
        watcher,
        Body::JoinVoice(v2::JoinVoice {
            channel_id: channel.0,
            ..Default::default()
        }),
    );
    assert_eq!(code(&response), StatusCode::NotFound);

    // Deleting a channel the watcher cannot see tells them nothing either.
    h.ok(
        owner,
        Body::DeleteChannel(v2::DeleteChannel {
            channel_id: channel.0,
        }),
    );
    assert!(h.mirror(watcher).kinds_since(mark).is_empty());
    h.check();
}

#[test]
fn a_member_who_gains_view_is_told_the_channel_and_what_goes_on_in_it() {
    let mut p = private();
    p.h.join_voice(p.insider, p.secret);
    let voice = p.h.publish(p.insider, v2::TrackKind::Voice, None);
    let camera = p.h.publish(p.insider, v2::TrackKind::Camera, None);

    let mark = p.h.mark(p.outsider);
    p.h.assign(p.owner, p.outsider, p.staff);
    assert_eq!(
        p.h.mirror(p.outsider).kinds_since(mark),
        [
            "MemberUpdated",
            "ChannelCreated",
            "VoiceStateUpdated",
            "TrackPublished",
            "TrackPublished",
            "PermissionsUpdated",
        ]
    );
    let mirror = p.h.mirror(p.outsider);
    assert_eq!(mirror.channels[&p.secret.0].name, SECRET_NAME);
    assert_eq!(mirror.voice[&p.insider.session.0].channel_id, p.secret.0);
    assert!(mirror.tracks.contains_key(&voice.0) && mirror.tracks.contains_key(&camera.0));
    assert!(
        Permissions::from_bits_truncate(mirror.channel_permissions[&p.secret.0])
            .contains(Permissions::VIEW_CHANNEL | Permissions::CONNECT)
    );
    p.h.check();

    // And losing the role takes it all away again.
    let mark = p.h.mark(p.outsider);
    p.h.ok(
        p.owner,
        Body::RevokeRole(v2::RevokeRole {
            user_id: p.outsider.user.0,
            role_id: p.staff.0,
        }),
    );
    assert_eq!(
        p.h.mirror(p.outsider).kinds_since(mark),
        ["MemberUpdated", "ChannelDeleted"]
    );
    assert!(p.h.mirror(p.outsider).tracks.is_empty());
    p.h.check();
}

#[test]
fn a_member_inside_a_channel_that_becomes_hidden_for_them_is_removed_from_it() {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let insider = h.join(2, "Insider");
    let guest = h.join(3, "Guest");
    h.assign(owner, insider, staff);
    let channel = h.create_channel(owner, v2::ChannelKind::Voice, SECRET_NAME, None);
    h.join_voice(insider, channel);
    h.join_voice(guest, channel);
    let guest_voice = h.publish(guest, v2::TrackKind::Voice, None);
    let insider_camera = h.publish(insider, v2::TrackKind::Camera, None);
    h.ok(
        guest,
        Body::Subscribe(v2::Subscribe {
            track_id: insider_camera.0,
            audio_only: false,
        }),
    );

    let guest_mark = h.mark(guest);
    let insider_mark = h.mark(insider);
    hide(&mut h, owner, channel, staff);

    // The guest leaves voice: their track ends, their subscription ends,
    // their voice state says so, and then the channel is gone for them.
    assert_eq!(h.world.session_voice_channel(guest.session), None);
    assert_eq!(
        h.mirror(guest).kinds_since(guest_mark),
        [
            "ChannelUpdated",
            "TrackUnpublished",
            "VoiceStateUpdated",
            "ChannelDeleted"
        ]
    );
    assert_eq!(
        h.mirror(insider).kinds_since(insider_mark),
        [
            "ChannelUpdated",
            "TrackUnpublished",
            "SubscriberChanged",
            "VoiceStateUpdated",
            "ChannelUpdated",
        ]
    );
    let routing = h.world.routing();
    assert!(
        routing.track(guest_voice).is_none(),
        "the guest's track is gone"
    );
    assert!(
        routing
            .track(insider_camera)
            .expect("still published")
            .recipients
            .is_empty(),
        "and so is their subscription"
    );
    h.check();
}

#[test]
fn a_session_that_moves_into_a_hidden_channel_is_in_no_channel_for_a_non_viewer() {
    let mut p = private();
    let lobby = p.h.channel("General");
    p.h.join_voice(p.insider, lobby);
    p.h.publish(p.insider, v2::TrackKind::Voice, None);
    assert_eq!(
        p.h.mirror(p.outsider).voice[&p.insider.session.0].channel_id,
        lobby.0
    );

    let outsider_mark = p.h.mark(p.outsider);
    let owner_mark = p.h.mark(p.owner);
    p.h.join_voice(p.insider, p.secret);
    // The outsider learns that the insider left the lobby, and not where
    // to.
    assert_eq!(
        p.h.mirror(p.outsider).kinds_since(outsider_mark),
        ["TrackUnpublished", "VoiceStateUpdated"]
    );
    let last =
        p.h.mirror(p.outsider)
            .events
            .last()
            .expect("an event")
            .clone();
    let Some(event::Body::VoiceStateUpdated(updated)) = last.body else {
        panic!("a voice state");
    };
    let state = updated.state.expect("a state");
    assert_eq!(state.channel_id, 0);
    assert_eq!(state.session_id, p.insider.session.0);
    assert!(
        !p.h.mirror(p.outsider)
            .voice
            .contains_key(&p.insider.session.0)
    );
    // The owner, who sees both channels, sees one move.
    assert_eq!(
        p.h.mirror(p.owner).kinds_since(owner_mark),
        ["TrackUnpublished", "VoiceStateUpdated"]
    );
    assert_eq!(
        p.h.mirror(p.owner).voice[&p.insider.session.0].channel_id,
        p.secret.0
    );

    // Coming back out: a join, as far as the outsider can tell.
    p.h.join_voice(p.insider, lobby);
    assert_eq!(
        p.h.mirror(p.outsider).voice[&p.insider.session.0].channel_id,
        lobby.0
    );
    p.h.check();
}

#[test]
fn a_hidden_category_is_not_named_as_the_parent_of_a_channel_inside_it() {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let member = h.join(2, "Member");
    let category = h.create_channel(owner, v2::ChannelKind::Category, "Back office", None);
    let inside = h.create_channel(owner, v2::ChannelKind::Text, "inside", Some(category));
    assert_eq!(h.mirror(member).channels[&inside.0].parent_id, category.0);

    // The category is hidden; the channel inside it stays visible. Its
    // overwrites were synced with the category's, so the edit of the
    // category reaches it too: it is hidden first and then opened again.
    let everyone = h.everyone();
    h.overwrite_role(
        owner,
        category,
        everyone,
        Permissions::EMPTY,
        Permissions::VIEW_CHANNEL,
    );
    assert!(!h.mirror(member).channels.contains_key(&inside.0), "synced");
    h.overwrite_role(
        owner,
        inside,
        everyone,
        Permissions::VIEW_CHANNEL,
        Permissions::EMPTY,
    );
    let seen = &h.mirror(member).channels[&inside.0];
    assert_eq!(
        seen.parent_id, 0,
        "the member is not told about the category"
    );
    assert_eq!(h.mirror(owner).channels[&inside.0].parent_id, category.0);
    assert!(!h.mirror(member).channels.contains_key(&category.0));
    h.check();

    // When the category appears, the channel inside it is sent again, now
    // with its parent.
    let mark = h.mark(member);
    h.assign(owner, member, staff);
    h.overwrite_role(
        owner,
        category,
        staff,
        Permissions::VIEW_CHANNEL,
        Permissions::EMPTY,
    );
    let kinds = h.mirror(member).kinds_since(mark);
    assert_eq!(
        kinds,
        [
            "MemberUpdated",
            "ChannelCreated",
            "ChannelUpdated",
            "PermissionsUpdated"
        ]
    );
    assert_eq!(h.mirror(member).channels[&inside.0].parent_id, category.0);
    h.check();

    // And when it disappears again, the parent is taken back.
    h.ok(
        owner,
        Body::RevokeRole(v2::RevokeRole {
            user_id: member.user.0,
            role_id: staff.0,
        }),
    );
    assert_eq!(h.mirror(member).channels[&inside.0].parent_id, 0);
    h.check();
}

#[test]
fn the_settings_name_a_channel_only_to_members_who_see_it() {
    let mut p = private();
    // A private text channel: where the server says who joined.
    let backroom =
        p.h.create_channel(p.owner, v2::ChannelKind::Text, "backroom", None);
    hide(&mut p.h, p.owner, backroom, p.staff);
    let base_revision = p.h.durable().settings.revision;
    p.h.ok(
        p.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            default_channel_id: Some(backroom.0),
            ..Default::default()
        }),
    );
    assert_eq!(
        p.h.mirror(p.insider).settings.default_channel_id,
        backroom.0
    );
    assert_eq!(p.h.mirror(p.outsider).settings.default_channel_id, 0);

    // A new session of the outsider is told the same.
    let late = p.h.join(3, "Outsider");
    assert_eq!(p.h.mirror(late).settings.default_channel_id, 0);

    // When the channel becomes visible, so does the reference.
    let mark = p.h.mark(p.outsider);
    p.h.assign(p.owner, p.outsider, p.staff);
    assert!(
        p.h.mirror(p.outsider)
            .kinds_since(mark)
            .contains(&"ServerUpdated")
    );
    assert_eq!(
        p.h.mirror(p.outsider).settings.default_channel_id,
        backroom.0
    );

    // A member cannot make the settings point at a channel they cannot
    // see: that would be a way to ask whether it exists.
    let manager = p.h.join(5, "Manager");
    let role =
        p.h.create_role(p.owner, "Manager", Permissions::MANAGE_SERVER);
    p.h.assign(p.owner, manager, role);
    let base_revision = p.h.durable().settings.revision;
    p.h.refused(
        manager,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            default_channel_id: Some(p.secret.0),
            ..Default::default()
        }),
        StatusCode::NotFound,
    );

    // Deleting the channel clears the setting, for everyone.
    p.h.ok(
        p.owner,
        Body::DeleteChannel(v2::DeleteChannel {
            channel_id: backroom.0,
        }),
    );
    assert_eq!(p.h.durable().settings.default_channel, None);
    assert_eq!(p.h.mirror(p.insider).settings.default_channel_id, 0);
    p.h.check();
}

#[test]
fn reordering_moves_only_the_channels_the_member_sees() {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let manager = h.join(2, "Manager");
    let role = h.create_role(owner, "Channels", Permissions::MANAGE_CHANNELS);
    h.assign(owner, manager, role);
    // Top level: general, General, hidden, last.
    let hidden = h.create_channel(owner, v2::ChannelKind::Text, SECRET_NAME, None);
    let last = h.create_channel(owner, v2::ChannelKind::Text, "last", None);
    hide(&mut h, owner, hidden, staff);
    let (text, voice) = (h.channel("general"), h.channel("General"));
    let order = |h: &Harness| -> Vec<ChannelId> {
        h.durable()
            .children(None)
            .iter()
            .map(|channel| channel.id)
            .collect()
    };
    assert_eq!(order(&h), [text, voice, hidden, last]);
    let mark = h.mark(manager);

    // Naming the hidden channel, or leaving a visible one out, is a
    // conflict with what the member can know.
    let reorder = |ids: &[ChannelId]| {
        Body::ReorderChannels(v2::ReorderChannels {
            parent_id: 0,
            channel_ids: ids.iter().map(|id| id.0).collect(),
        })
    };
    h.refused(
        manager,
        reorder(&[last, voice, hidden, text]),
        StatusCode::Conflict,
    );
    h.refused(manager, reorder(&[last, voice]), StatusCode::Conflict);
    h.refused(
        manager,
        reorder(&[last, last, voice, text]),
        StatusCode::Invalid,
    );

    // The three visible channels are permuted among their three places;
    // the hidden one keeps its own.
    h.ok(manager, reorder(&[last, text, voice]));
    assert_eq!(order(&h), [last, text, hidden, voice]);
    // The owner, who sees all four, names all four.
    h.refused(owner, reorder(&[last, text, voice]), StatusCode::Conflict);
    h.ok(owner, reorder(&[hidden, voice, text, last]));
    assert_eq!(order(&h), [hidden, voice, text, last]);
    assert!(!sent_text(h.mirror(manager), mark, SECRET_NAME));
    h.check();
}

#[test]
fn a_response_does_not_hand_back_a_channel_the_request_just_hid() {
    let (mut h, owner) = Harness::open();
    let editor = h.join(2, "Editor");
    let role = h.create_role(owner, "Editor", Permissions::MANAGE_ROLES);
    h.assign(owner, editor, role);
    let channel = h.channel("general");
    let everyone = h.everyone();

    // The editor denies `@everyone` the channel, and with it themself. The
    // server allows it: the owner can repair it.
    let mark = h.mark(editor);
    let base_revision = h.revision(channel);
    let response = h.request(
        editor,
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: channel.0,
            base_revision,
            overwrite: Some(v2::Overwrite {
                allow: 0,
                deny: Permissions::VIEW_CHANNEL.bits(),
                target: Some(v2::overwrite::Target::RoleId(everyone.0)),
            }),
        }),
    );
    assert_eq!(code(&response), StatusCode::Ok);
    // The channel was the server's default channel: the settings no longer
    // name it to someone who cannot see it.
    assert_eq!(
        h.mirror(editor).kinds_since(mark),
        ["ChannelDeleted", "ServerUpdated"]
    );
    assert_eq!(h.mirror(editor).settings.default_channel_id, 0);
    assert_eq!(h.mirror(owner).settings.default_channel_id, channel.0);
    match response.payload {
        Some(Payload::SetOverwrite(result)) => {
            assert_eq!(
                result.channel, None,
                "the channel is no longer theirs to see"
            );
        }
        other => panic!("a channel result, not {other:?}"),
    }
    // The owner still gets the channel in such a response.
    let base_revision = h.revision(channel);
    let response = h.request(
        owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: channel.0,
            base_revision,
            topic: Some("still here".to_owned()),
            ..Default::default()
        }),
    );
    assert!(
        matches!(response.payload, Some(Payload::UpdateChannel(result))
        if result.channel.as_ref().is_some_and(|channel| channel.topic == "still here"))
    );
    h.check();
}

#[test]
fn editing_a_category_reaches_the_channels_that_are_synced_with_it() {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let member = h.join(2, "Member");
    let category = h.create_channel(owner, v2::ChannelKind::Category, "Area", None);
    let synced = h.create_channel(owner, v2::ChannelKind::Text, "synced", Some(category));
    let own = h.create_channel(owner, v2::ChannelKind::Text, "own-rules", Some(category));
    // One channel gets rules of its own.
    h.overwrite_role(
        owner,
        own,
        staff,
        Permissions::EMBED_LINKS,
        Permissions::EMPTY,
    );

    let mark = h.mark(member);
    let everyone = h.everyone();
    h.overwrite_role(
        owner,
        category,
        everyone,
        Permissions::EMPTY,
        Permissions::VIEW_CHANNEL,
    );
    // The category and the synced channel are hidden; the other keeps its
    // overwrites and stays, without its parent.
    let mirror = h.mirror(member);
    assert!(!mirror.channels.contains_key(&category.0));
    assert!(!mirror.channels.contains_key(&synced.0));
    assert_eq!(mirror.channels[&own.0].parent_id, 0);
    assert_eq!(
        mirror.kinds_since(mark),
        ["ChannelDeleted", "ChannelDeleted", "ChannelUpdated"]
    );
    assert_eq!(
        h.durable().channels[&synced].overwrites,
        h.durable().channels[&category].overwrites
    );
    assert_eq!(h.durable().channels[&own].overwrites.len(), 1);

    // `SyncChannelPermissions` brings the other one back in line.
    let base_revision = h.revision(own);
    h.ok(
        owner,
        Body::SyncChannelPermissions(v2::SyncChannelPermissions {
            channel_id: own.0,
            base_revision,
        }),
    );
    assert!(!h.mirror(member).channels.contains_key(&own.0));
    assert_eq!(
        h.durable().channels[&own].overwrites,
        h.durable().channels[&category].overwrites
    );
    h.check();
}

#[test]
fn deleting_a_category_moves_its_channels_to_the_top_level() {
    let (mut h, owner) = Harness::open();
    let member = h.join(2, "Member");
    let category = h.create_channel(owner, v2::ChannelKind::Category, "Area", None);
    let first = h.create_channel(owner, v2::ChannelKind::Text, "first", Some(category));
    let second = h.create_channel(owner, v2::ChannelKind::Voice, "second", Some(category));
    h.join_voice(member, second);

    h.ok(
        owner,
        Body::DeleteChannel(v2::DeleteChannel {
            channel_id: category.0,
        }),
    );
    let top: Vec<ChannelId> = h
        .durable()
        .children(None)
        .iter()
        .map(|channel| channel.id)
        .collect();
    assert_eq!(
        top,
        [h.channel("general"), h.channel("General"), first, second]
    );
    assert_eq!(h.mirror(member).channels[&first.0].parent_id, 0);
    assert_eq!(
        h.world.session_voice_channel(member.session),
        Some(second),
        "nobody was moved"
    );
    h.check();

    // Deleting a voice channel empties it first.
    let mark = h.mark(member);
    h.publish(member, v2::TrackKind::Voice, None);
    h.ok(
        owner,
        Body::DeleteChannel(v2::DeleteChannel {
            channel_id: second.0,
        }),
    );
    assert_eq!(h.world.session_voice_channel(member.session), None);
    assert_eq!(
        h.mirror(member).kinds_since(mark),
        [
            "TrackPublished",
            "TrackUnpublished",
            "VoiceStateUpdated",
            "ChannelDeleted"
        ]
    );
    assert!(h.world.routing().is_empty());
    h.check();
}

// ----------------------------------------------------------------------
// The chat of a channel
// ----------------------------------------------------------------------

const SECRET_WORD: &str = "xylophone-93c1";

fn say(channel: ChannelId, text: &str) -> Body {
    Body::SendMessage(v2::SendMessage {
        channel_id: channel.0,
        text: text.to_owned(),
        ..Default::default()
    })
}

fn search(h: &mut Harness, client: Client, query: &str) -> Vec<u64> {
    match h.page(
        client,
        Body::SearchMessages(v2::SearchMessages {
            query: query.to_owned(),
            ..Default::default()
        }),
    ) {
        Payload::SearchMessages(page) => page.messages.iter().map(|message| message.id).collect(),
        other => panic!("not a search page: {other:?}"),
    }
}

/// Whether anything a bulk request is answered with carries `text`.
fn answered_text(h: &mut Harness, client: Client, body: Body, text: &str) -> bool {
    let handled = h.world.handle_bulk(
        client.session,
        v2::ClientFrame {
            request_id: 1,
            reason: String::new(),
            body: Some(body),
        },
        h.now,
    );
    h.absorb(handled.outcome);
    handled
        .frames
        .iter()
        .any(|frame| contains(&frame.encode_to_vec(), text.as_bytes()))
}

#[test]
fn nothing_said_in_a_hidden_channel_reaches_a_member_who_may_not_view_it() {
    let mut p = private();
    let mark = p.h.mark(p.outsider);
    let insider_mark = p.h.mark(p.insider);

    // A conversation in the private channel: a message with a file, an
    // edit, a reaction, a pin, typing, a reply, a deletion.
    let file = p.h.upload(p.insider, p.secret, "plans.txt", 10);
    let message = p.h.send_with(
        p.insider,
        v2::SendMessage {
            channel_id: p.secret.0,
            text: format!("the word is {SECRET_WORD}"),
            attachment_ids: vec![file.id],
            mentions: Some(v2::Mentions {
                user_ids: vec![p.outsider.user.0],
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    p.h.ok(
        p.insider,
        Body::EditMessage(v2::EditMessage {
            message_id: message.id,
            text: format!("the word is still {SECRET_WORD}"),
            mentions: None,
        }),
    );
    p.h.ok(
        p.owner,
        Body::AddReaction(v2::AddReaction {
            message_id: message.id,
            emoji: "\u{1F44D}".to_owned(),
        }),
    );
    p.h.ok(
        p.owner,
        Body::PinMessage(v2::PinMessage {
            message_id: message.id,
        }),
    );
    p.h.ok(
        p.insider,
        Body::Typing(v2::Typing {
            channel_id: p.secret.0,
        }),
    );
    let reply = p.h.send_with(
        p.owner,
        v2::SendMessage {
            channel_id: p.secret.0,
            text: "noted".to_owned(),
            reply_to_id: message.id,
            ..Default::default()
        },
    );
    p.h.ok(
        p.owner,
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: reply.id,
        }),
    );

    // The insider heard all of it; the outsider nothing at all.
    assert_eq!(
        p.h.mirror(p.insider).kinds_since(insider_mark),
        [
            "MessageCreated",
            "MessageUpdated",
            "ReactionChanged",
            "MessageUpdated",
            "MessageCreated",
            "MessageDeleted"
        ],
        "everything but their own typing"
    );
    assert!(p.h.mirror(p.outsider).kinds_since(mark).is_empty());
    assert!(!sent_text(p.h.mirror(p.outsider), 0, SECRET_WORD));

    // Asking does not help: the channel does not exist for them, and
    // neither does anything in it.
    let outsider = p.outsider;
    p.h.refused(outsider, say(p.secret, "hello?"), StatusCode::NotFound);
    for body in [
        Body::EditMessage(v2::EditMessage {
            message_id: message.id,
            text: "mine".to_owned(),
            mentions: None,
        }),
        Body::DeleteMessage(v2::DeleteMessage {
            message_id: message.id,
        }),
        Body::AddReaction(v2::AddReaction {
            message_id: message.id,
            emoji: "\u{1F44D}".to_owned(),
        }),
        Body::RemoveReaction(v2::RemoveReaction {
            message_id: message.id,
            emoji: "\u{1F44D}".to_owned(),
            user_id: p.owner.user.0,
        }),
        Body::PinMessage(v2::PinMessage {
            message_id: message.id,
        }),
        Body::UnpinMessage(v2::UnpinMessage {
            message_id: message.id,
        }),
        Body::AckRead(v2::AckRead {
            channel_id: p.secret.0,
            message_id: message.id,
        }),
        Body::Typing(v2::Typing {
            channel_id: p.secret.0,
        }),
        Body::BeginUpload(v2::BeginUpload {
            channel_id: p.secret.0,
            name: "a".to_owned(),
            size: 1,
            sha512: parties_proto::bytes::Bytes::from(vec![0; 64]),
            ..Default::default()
        }),
    ] {
        let hidden = p.h.refused(outsider, body, StatusCode::NotFound);
        assert_eq!(hidden.missing_permissions, 0);
    }
    // A reply cannot reach into the channel either.
    let general = p.h.channel("general");
    p.h.refused(
        outsider,
        Body::SendMessage(v2::SendMessage {
            channel_id: general.0,
            text: "what did they say?".to_owned(),
            reply_to_id: message.id,
            ..Default::default()
        }),
        StatusCode::NotFound,
    );
    for body in [
        Body::FetchHistory(v2::FetchHistory {
            channel_id: p.secret.0,
            ..Default::default()
        }),
        Body::FetchPins(v2::FetchPins {
            channel_id: p.secret.0,
        }),
        Body::SearchMessages(v2::SearchMessages {
            query: "word".to_owned(),
            channel_id: p.secret.0,
            ..Default::default()
        }),
    ] {
        p.h.bulk_refused(outsider, body, StatusCode::NotFound);
    }
    // A search of everything finds what the member may read, and no more.
    assert_eq!(search(&mut p.h, p.insider, "word"), [message.id]);
    assert!(search(&mut p.h, outsider, "word").is_empty());
    assert!(!answered_text(
        &mut p.h,
        outsider,
        Body::SearchMessages(v2::SearchMessages {
            query: SECRET_WORD.to_owned(),
            ..Default::default()
        }),
        "still"
    ));
    // The file is not theirs to download.
    let attachment = parties_proto::ids::AttachmentId(file.id);
    let (ticket, _) =
        p.h.world
            .download_ticket(outsider.session, attachment, p.h.now);
    assert_eq!(
        ticket.expect_err("not readable").code,
        StatusCode::NotFound as i32
    );
    let (ticket, _) =
        p.h.world
            .download_ticket(p.insider.session, attachment, p.h.now);
    ticket.expect("the insider reads it");

    // A snapshot says nothing about the channel's chat: no marker, though
    // a message there mentions the outsider.
    for client in [outsider, p.h.join(4, "Late")] {
        let snapshot = p.h.world.snapshot(client.session).expect("connected");
        assert!(
            snapshot
                .read_states
                .iter()
                .all(|state| state.channel_id != p.secret.0)
        );
        assert!(!contains(&snapshot.encode_to_vec(), SECRET_WORD.as_bytes()));
    }
    let insider = p.h.world.snapshot(p.insider.session).expect("connected");
    assert!(
        insider
            .read_states
            .iter()
            .any(|state| state.channel_id == p.secret.0 && state.last_message_id == message.id)
    );
    p.h.check();
    p.h.check_chat();
}

#[test]
fn a_member_who_may_not_read_history_hears_new_messages_and_reads_no_old_ones() {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    let general = h.channel("general");
    let old = h.send(owner, general, format!("old {SECRET_WORD}").as_str());
    let file = h.upload(owner, general, "old.txt", 10);
    h.send_with(
        owner,
        v2::SendMessage {
            channel_id: general.0,
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    let everyone = h.everyone();
    h.overwrite_role(
        owner,
        general,
        everyone,
        Permissions::EMPTY,
        Permissions::READ_MESSAGE_HISTORY,
    );

    // What is said now reaches whoever sees the channel.
    let mark = h.mark(ada);
    let live = h.send(owner, general, "said while you were here");
    assert_eq!(h.mirror(ada).kinds_since(mark), ["MessageCreated"]);
    // What was said cannot be read back, found, or downloaded.
    for body in [
        Body::FetchHistory(v2::FetchHistory {
            channel_id: general.0,
            ..Default::default()
        }),
        Body::FetchPins(v2::FetchPins {
            channel_id: general.0,
        }),
        Body::SearchMessages(v2::SearchMessages {
            query: "old".to_owned(),
            channel_id: general.0,
            ..Default::default()
        }),
    ] {
        let response = h.bulk(ada, body);
        assert_eq!(code(&response), StatusCode::PermissionDenied);
        assert_eq!(
            response.status.expect("a status").missing_permissions,
            Permissions::READ_MESSAGE_HISTORY.bits()
        );
    }
    assert!(search(&mut h, ada, "old").is_empty());
    assert_eq!(search(&mut h, owner, "old"), [old.id]);
    let (ticket, _) = h.world.download_ticket(
        ada.session,
        parties_proto::ids::AttachmentId(file.id),
        h.now,
    );
    assert!(ticket.is_err());
    // She may still take part in what she hears.
    h.ok(
        ada,
        Body::AddReaction(v2::AddReaction {
            message_id: live.id,
            emoji: "\u{1F44D}".to_owned(),
        }),
    );
    h.check();
    h.check_chat();
}

/// A reply carries the start of the message it answers. That is history: a
/// member who may not read it can neither answer an old message to be shown
/// it, nor is shown it when somebody else answers one.
#[test]
fn a_reply_shows_its_quote_only_to_who_may_read_history() {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let general = h.channel("general");
    let old = h.send(owner, general, format!("old {SECRET_WORD}").as_str());
    let quoting = |text: &str| v2::SendMessage {
        channel_id: general.0,
        text: text.to_owned(),
        reply_to_id: old.id,
        ..Default::default()
    };
    // Ada answered it while she could read.
    let hers = h.send_with(ada, quoting("indeed"));
    assert!(hers.reply_to.is_some());

    h.ok(
        owner,
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: general.0,
            base_revision: h.revision(general),
            overwrite: Some(v2::Overwrite {
                allow: 0,
                deny: Permissions::READ_MESSAGE_HISTORY.bits(),
                target: Some(v2::overwrite::Target::UserId(ada.user.0)),
            }),
        }),
    );
    let (ada_mark, bob_mark) = (h.mark(ada), h.mark(bob));
    let refused = h.refused(
        ada,
        Body::SendMessage(quoting("what was it?")),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        refused.missing_permissions,
        Permissions::READ_MESSAGE_HISTORY.bits()
    );

    // Somebody else answers it: Bob sees the quote, and Ada the answer.
    h.send_with(bob, quoting("so it was"));
    assert!(sent_text(h.mirror(ada), ada_mark, "so it was"));
    assert!(!sent_text(h.mirror(ada), ada_mark, SECRET_WORD));
    assert!(sent_text(h.mirror(bob), bob_mark, SECRET_WORD));

    // The answer to her own edit, of a text that changed and one that did
    // not.
    for text in ["indeed!", "indeed!"] {
        let edited = h.ok(
            ada,
            Body::EditMessage(v2::EditMessage {
                message_id: hers.id,
                text: text.to_owned(),
                mentions: None,
            }),
        );
        let edited = match edited {
            Some(Payload::EditMessage(result)) => result.message.expect("the message"),
            other => panic!("the message: {other:?}"),
        };
        assert_eq!(edited.text, text);
        assert_eq!(edited.reply_to, None);
    }
    assert!(!sent_text(h.mirror(ada), ada_mark, SECRET_WORD));
    h.check();
    h.check_chat();
}

/// A new channel in a category keeps what the category denies. An entry of
/// `CreateChannel` that is about seeing the channel changes who sees it, and
/// an entry that says nothing changes nothing else.
#[test]
fn a_new_channel_keeps_the_denials_of_its_category() {
    let (mut h, owner) = Harness::open();
    let builders = h.create_role(owner, "Builders", Permissions::MANAGE_CHANNELS);
    let builder = h.join(2, "Builder");
    h.assign(owner, builder, builders);
    let everyone = h.everyone();
    let category = h.create_channel(owner, v2::ChannelKind::Category, "Area", None);
    let quiet = Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES;
    h.overwrite_role(
        owner,
        category,
        everyone,
        Permissions::ADD_REACTIONS,
        quiet | Permissions::VIEW_CHANNEL,
    );
    h.overwrite_role(
        owner,
        category,
        builders,
        Permissions::VIEW_CHANNEL,
        Permissions::EMPTY,
    );
    let view = Permissions::VIEW_CHANNEL;
    let none = Permissions::EMPTY;
    for (name, (allow, deny), denied) in [
        ("opened", (view, none), quiet),
        ("hidden", (none, view), quiet | view),
        ("neither", (none, none), quiet),
    ] {
        h.ok(
            builder,
            Body::CreateChannel(v2::CreateChannel {
                kind: v2::ChannelKind::Text as i32,
                parent_id: category.0,
                name: name.to_owned(),
                overwrites: vec![v2::Overwrite {
                    target: Some(v2::overwrite::Target::RoleId(everyone.0)),
                    allow: allow.bits(),
                    deny: deny.bits(),
                }],
                ..Default::default()
            }),
        );
        let channel = h.channel(name);
        let stored = h.durable().channels[&channel]
            .overwrite_for(parties_perm::OverwriteTarget::Role(everyone))
            .expect("the entry of the category");
        assert_eq!(stored.allow(), Permissions::ADD_REACTIONS | allow, "{name}");
        assert_eq!(stored.deny(), denied, "{name}");
    }
    h.check();
}

#[test]
fn a_chat_goes_quiet_for_who_loses_its_channel_and_is_all_there_when_it_comes_back() {
    let (mut h, owner) = Harness::open();
    let staff = h.create_role(owner, "Staff", Permissions::EMPTY);
    let insider = h.join(2, "Insider");
    let outsider = h.join(3, "Outsider");
    h.assign(owner, insider, staff);
    let room = h.create_channel(owner, v2::ChannelKind::Text, "room", None);
    let before = h.send(insider, room, "before");
    assert!(h.mirror(outsider).messages.contains_key(&room.0));

    // The room becomes private to the staff.
    hide(&mut h, owner, room, staff);
    assert!(
        !h.mirror(outsider).messages.contains_key(&room.0),
        "the client drops the chat with the channel"
    );
    let mark = h.mark(outsider);
    let during = h.send(insider, room, format!("during {SECRET_WORD}").as_str());
    h.ok(
        insider,
        Body::EditMessage(v2::EditMessage {
            message_id: before.id,
            text: "before, edited".to_owned(),
            mentions: None,
        }),
    );
    assert!(h.mirror(outsider).kinds_since(mark).is_empty());
    h.bulk_refused(
        outsider,
        Body::FetchHistory(v2::FetchHistory {
            channel_id: room.0,
            ..Default::default()
        }),
        StatusCode::NotFound,
    );
    h.check();
    h.check_chat();

    // The outsider joins the staff: the channel is there again, and its
    // history is theirs to read, including what was said meanwhile.
    h.assign(owner, outsider, staff);
    assert!(h.mirror(outsider).channels.contains_key(&room.0));
    assert!(
        !sent_text(h.mirror(outsider), mark, SECRET_WORD),
        "a channel that appears brings no messages by itself"
    );
    let history = h.history(outsider, room);
    assert_eq!(
        history
            .iter()
            .map(|message| (message.id, message.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (before.id, "before, edited"),
            (during.id, format!("during {SECRET_WORD}").as_str())
        ]
    );
    // From here on they hear what is said, like the insider.
    let after = h.send(owner, room, "after");
    let heard = |h: &Harness, client: Client| {
        h.mirror(client).messages[&room.0]
            .values()
            .cloned()
            .map(comparable)
            .collect::<Vec<_>>()
    };
    assert_eq!(heard(&h, outsider), [comparable(after.clone())]);
    assert_eq!(heard(&h, insider).len(), 3);
    h.check();
    h.check_chat();
}
