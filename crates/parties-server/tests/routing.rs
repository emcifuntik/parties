//! The routing table after each kind of change
//! (`docs/rust-rewrite/06-server-design.md` section 5.3,
//! `docs/rust-rewrite/05-permissions-and-roles.md` sections 7.4, 7.5 and
//! 8): who owns a track, whether its owner may send, who receives it; and
//! timeouts, server mutes and the new-member period with a clock.

mod common;

use std::sync::Arc;

use common::{Client, Harness, SECOND};
use parties_perm::{ChannelId, Permissions, Timestamp};
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::v2::{self, StatusCode, client_frame::Body};
use parties_server::audit::AuditAction;
use parties_server::routing::{RoutingTable, TrackKind};
use parties_server::world::HostError;

/// Three members in the voice channel: `a` publishes, `b` and `c` listen.
struct Room {
    h: Harness,
    owner: Client,
    a: Client,
    b: Client,
    c: Client,
    channel: ChannelId,
}

fn room() -> Room {
    let (mut h, owner) = Harness::open();
    let channel = h.channel("General");
    let a = h.join(2, "A");
    let b = h.join(3, "B");
    let c = h.join(4, "C");
    for client in [a, b, c] {
        h.join_voice(client, channel);
    }
    h.check();
    Room {
        h,
        owner,
        a,
        b,
        c,
        channel,
    }
}

fn recipients(table: &RoutingTable, track: TrackId) -> Vec<SessionId> {
    table
        .track(track)
        .expect("the track is routed")
        .recipients
        .to_vec()
}

fn may_send(h: &Harness, track: TrackId) -> bool {
    h.world
        .routing()
        .track(track)
        .expect("the track is routed")
        .may_send
}

fn mute(h: &mut Harness, client: Client, muted: Option<bool>, deafened: Option<bool>) {
    h.ok(
        client,
        Body::SetVoiceState(v2::SetVoiceState {
            self_muted: muted,
            self_deafened: deafened,
        }),
    );
}

#[test]
fn a_voice_track_goes_to_everyone_else_in_the_channel() {
    let mut r = room();
    assert!(r.h.world.routing().is_empty());
    let epoch = r.h.world.routing().epoch();

    let track = r.h.publish(r.a, v2::TrackKind::Voice, None);
    let table = r.h.world.routing();
    assert!(table.epoch() > epoch, "a new table was published");
    assert_eq!(
        r.h.published_routing.as_ref().map(Arc::as_ptr),
        Some(Arc::as_ptr(&table)),
        "the outcome carried the table the world holds"
    );
    let route = table.track(track).expect("routed");
    assert_eq!(route.owner, r.a.session);
    assert_eq!(route.owner_user, r.a.user);
    assert_eq!(route.channel, r.channel);
    assert_eq!(route.kind, TrackKind::Voice);
    assert!(route.may_send);
    assert_eq!(route.recipients.to_vec(), [r.b.session, r.c.session]);
    assert_eq!(table.speaker_limit(), 8);

    // Someone joins: one more recipient. Someone leaves: one less.
    let d = r.h.join(5, "D");
    r.h.join_voice(d, r.channel);
    assert_eq!(
        recipients(&r.h.world.routing(), track),
        [r.b.session, r.c.session, d.session]
    );
    r.h.ok(r.b, Body::LeaveVoice(v2::LeaveVoice {}));
    r.h.disconnect(r.c);
    assert_eq!(recipients(&r.h.world.routing(), track), [d.session]);

    // The publisher leaves: the track is gone.
    r.h.ok(r.a, Body::LeaveVoice(v2::LeaveVoice {}));
    assert!(r.h.world.routing().is_empty());
    r.h.check();
}

#[test]
fn a_change_that_does_not_affect_routing_publishes_no_table() {
    let mut r = room();
    r.h.publish(r.a, v2::TrackKind::Voice, None);
    let before = r.h.world.routing();
    r.h.published_routing = None;

    r.h.create_role(r.owner, "Decoration", Permissions::EMPTY);
    r.h.create_channel(r.owner, v2::ChannelKind::Text, "elsewhere", None);
    let base_revision = r.h.revision(r.channel);
    r.h.ok(
        r.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: r.channel.0,
            base_revision,
            name: Some("Lounge".to_owned()),
            ..Default::default()
        }),
    );
    // A permission change that leaves every route as it is.
    let everyone = r.h.everyone();
    r.h.overwrite_role(
        r.owner,
        r.channel,
        everyone,
        Permissions::EMBED_LINKS,
        Permissions::EMPTY,
    );
    r.h.ok(
        r.a,
        Body::SetPresence(v2::SetPresence {
            presence: v2::Presence::Idle as i32,
        }),
    );
    r.h.advance(60 * SECOND);

    assert!(
        r.h.published_routing.is_none(),
        "no outcome carried a table"
    );
    assert!(
        Arc::ptr_eq(&before, &r.h.world.routing()),
        "the table is the same one"
    );
    r.h.check();
}

#[test]
fn self_mute_stops_the_track_and_self_deafen_stops_the_listener() {
    let mut r = room();
    let track = r.h.publish(r.a, v2::TrackKind::Voice, None);
    let aux = r.h.publish(r.a, v2::TrackKind::AuxAudio, None);

    mute(&mut r.h, r.a, Some(true), None);
    assert!(
        !may_send(&r.h, track),
        "a muted microphone is not forwarded"
    );
    assert!(may_send(&r.h, aux), "the mute is the microphone's");
    mute(&mut r.h, r.a, Some(false), None);
    assert!(may_send(&r.h, track));

    mute(&mut r.h, r.b, None, Some(true));
    assert_eq!(recipients(&r.h.world.routing(), track), [r.c.session]);
    assert_eq!(recipients(&r.h.world.routing(), aux), [r.c.session]);
    mute(&mut r.h, r.b, None, Some(false));
    assert_eq!(
        recipients(&r.h.world.routing(), track),
        [r.b.session, r.c.session]
    );

    // A session can join muted and deafened.
    r.h.ok(
        r.c,
        Body::JoinVoice(v2::JoinVoice {
            channel_id: r.channel.0,
            self_muted: true,
            self_deafened: true,
            ..Default::default()
        }),
    );
    assert_eq!(recipients(&r.h.world.routing(), track), [r.b.session]);
    r.h.check();
}

#[test]
fn a_server_mute_stops_all_audio_of_the_member_and_a_server_deafen_all_they_hear() {
    let mut r = room();
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    let aux = r.h.publish(r.a, v2::TrackKind::AuxAudio, None);
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let screen_audio = r.h.publish(r.a, v2::TrackKind::ScreenAudio, Some(screen));
    r.h.ok(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
    );

    let mark = r.h.mark(r.b);
    let (result, outcome) = r.h.world.set_server_mute(r.a.user, true, "loud", r.h.now);
    result.expect("muted");
    assert!(outcome.routing.is_some(), "the mute published a table");
    r.h.absorb(outcome);
    assert!(!may_send(&r.h, voice));
    assert!(!may_send(&r.h, aux));
    assert!(!may_send(&r.h, screen_audio));
    assert!(may_send(&r.h, screen), "a mute is about audio");
    // Everyone sees the mute on the member.
    assert_eq!(r.h.mirror(r.b).kinds_since(mark), ["MemberUpdated"]);
    assert!(r.h.mirror(r.b).members[&r.a.user.0].server_muted);
    assert!(r.h.durable().members[&r.a.user].server_muted);
    // The mute is the member's, in every channel and across sessions.
    r.h.ok(r.a, Body::LeaveVoice(v2::LeaveVoice {}));
    let other =
        r.h.create_channel(r.owner, v2::ChannelKind::Voice, "other", None);
    r.h.join_voice(r.a, other);
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    assert!(!may_send(&r.h, voice));
    let (result, outcome) = r.h.world.set_server_mute(r.a.user, false, "", r.h.now);
    result.expect("lifted");
    r.h.absorb(outcome);
    assert!(may_send(&r.h, voice));
    // Setting what is already set does nothing and logs nothing.
    let entries = r.h.world.storage().audit_len().expect("audit log");
    let (result, outcome) = r.h.world.set_server_mute(r.a.user, false, "", r.h.now);
    assert_eq!(result, Ok(()));
    assert!(outcome.is_empty());
    assert_eq!(r.h.world.storage().audit_len().expect("audit log"), entries);

    // Deafened: the member is no recipient of audio; video still comes.
    let b_voice = r.h.publish(r.b, v2::TrackKind::Voice, None);
    let b_screen = r.h.publish(r.b, v2::TrackKind::Screen, None);
    let b_screen_audio = r.h.publish(r.b, v2::TrackKind::ScreenAudio, Some(b_screen));
    r.h.ok(
        r.c,
        Body::Subscribe(v2::Subscribe {
            track_id: b_screen.0,
            audio_only: false,
        }),
    );
    assert_eq!(recipients(&r.h.world.routing(), b_voice), [r.c.session]);
    assert_eq!(
        recipients(&r.h.world.routing(), b_screen_audio),
        [r.c.session]
    );
    let (result, outcome) = r.h.world.set_server_deafen(r.c.user, true, "", r.h.now);
    result.expect("deafened");
    r.h.absorb(outcome);
    assert!(recipients(&r.h.world.routing(), b_voice).is_empty());
    assert!(recipients(&r.h.world.routing(), b_screen_audio).is_empty());
    assert_eq!(recipients(&r.h.world.routing(), b_screen), [r.c.session]);

    // Rule H1: not the owner.
    let (result, _) = r.h.world.set_server_mute(r.owner.user, true, "", r.h.now);
    assert_eq!(result, Err(HostError::OwnerIsTarget));
    let actions: Vec<AuditAction> =
        r.h.world
            .storage()
            .audit_log(4)
            .expect("audit log")
            .iter()
            .map(|entry| entry.action)
            .collect();
    assert!(actions.contains(&AuditAction::MemberServerMuted));
    assert!(actions.contains(&AuditAction::MemberServerDeafened));
    r.h.check();
}

#[test]
fn video_goes_to_subscribers_and_screen_audio_follows_the_screen() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let audio = r.h.publish(r.a, v2::TrackKind::ScreenAudio, Some(screen));
    let camera = r.h.publish(r.a, v2::TrackKind::Camera, None);
    let table = r.h.world.routing();
    assert!(
        recipients(&table, screen).is_empty(),
        "video needs a subscription"
    );
    assert!(recipients(&table, audio).is_empty());
    assert_eq!(table.track(screen).expect("routed").kind, TrackKind::Screen);
    assert!(table.track(screen).expect("routed").kind.is_video());

    let mark = r.h.mark(r.a);
    r.h.ok(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
    );
    r.h.ok(
        r.c,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
    );
    r.h.ok(
        r.c,
        Body::Subscribe(v2::Subscribe {
            track_id: camera.0,
            audio_only: false,
        }),
    );
    // The publisher is told who watches.
    assert_eq!(
        r.h.mirror(r.a).kinds_since(mark),
        [
            "SubscriberChanged",
            "SubscriberChanged",
            "SubscriberChanged"
        ]
    );
    let table = r.h.world.routing();
    assert_eq!(recipients(&table, screen), [r.b.session, r.c.session]);
    assert_eq!(recipients(&table, audio), [r.b.session, r.c.session]);
    assert_eq!(recipients(&table, camera), [r.c.session]);

    // Subscribing twice changes nothing; a deafened subscriber still gets
    // the picture.
    let before = r.h.world.routing();
    r.h.ok(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
    );
    assert!(Arc::ptr_eq(&before, &r.h.world.routing()));
    mute(&mut r.h, r.b, None, Some(true));
    let table = r.h.world.routing();
    assert_eq!(recipients(&table, screen), [r.b.session, r.c.session]);
    assert_eq!(recipients(&table, audio), [r.c.session]);

    r.h.ok(
        r.c,
        Body::Unsubscribe(v2::Unsubscribe { track_id: screen.0 }),
    );
    assert_eq!(recipients(&r.h.world.routing(), screen), [r.b.session]);
    // A subscriber who leaves the channel is no subscriber any more.
    r.h.ok(r.b, Body::LeaveVoice(v2::LeaveVoice {}));
    assert!(recipients(&r.h.world.routing(), screen).is_empty());

    // What cannot be subscribed to.
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    r.h.refused(
        r.c,
        Body::Subscribe(v2::Subscribe {
            track_id: voice.0,
            audio_only: false,
        }),
        StatusCode::Invalid,
    );
    r.h.refused(
        r.a,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
        StatusCode::Invalid,
    );
    r.h.refused(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
        StatusCode::FailedPrecondition,
    );
    let other =
        r.h.create_channel(r.owner, v2::ChannelKind::Voice, "other", None);
    r.h.join_voice(r.b, other);
    r.h.refused(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
        StatusCode::NotFound,
    );
    r.h.check();
}

#[test]
fn a_subscriber_that_takes_the_audio_only_is_sent_no_frame() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let audio = r.h.publish(r.a, v2::TrackKind::ScreenAudio, Some(screen));
    let subscribe = |audio_only: bool| {
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only,
        })
    };

    // B watches the stream; C only listens to it from the start.
    let mark = r.h.mark(r.a);
    r.h.ok(r.b, subscribe(false));
    r.h.ok(r.c, subscribe(true));
    assert_eq!(
        r.h.mirror(r.a).kinds_since(mark),
        ["SubscriberChanged", "SubscriberChanged"],
        "the publisher counts both"
    );
    let table = r.h.world.routing();
    assert_eq!(recipients(&table, screen), [r.b.session]);
    assert_eq!(recipients(&table, audio), [r.b.session, r.c.session]);

    // B's window shows something else: the frames stop, the sound goes
    // on, and the publisher is told nothing.
    let mark = r.h.mark(r.a);
    r.h.ok(r.b, subscribe(true));
    let table = r.h.world.routing();
    assert!(recipients(&table, screen).is_empty());
    assert_eq!(recipients(&table, audio), [r.b.session, r.c.session]);
    // Asked for again as it is, nothing changes.
    r.h.ok(r.b, subscribe(true));
    assert!(Arc::ptr_eq(&table, &r.h.world.routing()));
    // And back.
    r.h.ok(r.b, subscribe(false));
    let table = r.h.world.routing();
    assert_eq!(recipients(&table, screen), [r.b.session]);
    assert_eq!(recipients(&table, audio), [r.b.session, r.c.session]);
    assert!(r.h.mirror(r.a).kinds_since(mark).is_empty());

    // A listener that is deafened gets neither.
    mute(&mut r.h, r.c, None, Some(true));
    assert_eq!(recipients(&r.h.world.routing(), audio), [r.b.session]);
    mute(&mut r.h, r.c, None, Some(false));

    // The end of a subscription ends the listening with it: a new one
    // takes the frames again unless it says otherwise.
    r.h.ok(
        r.c,
        Body::Unsubscribe(v2::Unsubscribe { track_id: screen.0 }),
    );
    let table = r.h.world.routing();
    assert_eq!(recipients(&table, audio), [r.b.session]);
    r.h.ok(r.c, subscribe(false));
    assert_eq!(
        recipients(&r.h.world.routing(), screen),
        [r.b.session, r.c.session]
    );

    // A track without sound can be held the same way: nothing is sent.
    let camera = r.h.publish(r.a, v2::TrackKind::Camera, None);
    r.h.ok(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: camera.0,
            audio_only: true,
        }),
    );
    assert!(recipients(&r.h.world.routing(), camera).is_empty());
    r.h.check();
}

#[test]
fn losing_speak_stops_the_voice_and_losing_a_stream_permission_ends_the_track() {
    let mut r = room();
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let audio = r.h.publish(r.a, v2::TrackKind::ScreenAudio, Some(screen));
    let camera = r.h.publish(r.a, v2::TrackKind::Camera, None);
    let everyone = r.h.everyone();

    // A moderated channel: `@everyone` is denied `Speak` there. The track
    // stays published and is not forwarded; the member is told why through
    // their permissions.
    let mark = r.h.mark(r.a);
    r.h.overwrite_role(
        r.owner,
        r.channel,
        everyone,
        Permissions::EMPTY,
        Permissions::SPEAK,
    );
    assert!(!may_send(&r.h, voice));
    assert!(may_send(&r.h, camera));
    assert_eq!(
        r.h.mirror(r.a).kinds_since(mark),
        ["ChannelUpdated", "PermissionsUpdated"]
    );
    assert!(
        !Permissions::from_bits_truncate(r.h.mirror(r.a).channel_permissions[&r.channel.0])
            .contains(Permissions::SPEAK)
    );
    // A speaker role is allowed it again.
    let speaker = r.h.create_role(r.owner, "Speaker", Permissions::EMPTY);
    r.h.overwrite_role(
        r.owner,
        r.channel,
        speaker,
        Permissions::SPEAK,
        Permissions::EMPTY,
    );
    assert!(!may_send(&r.h, voice));
    r.h.assign(r.owner, r.a, speaker);
    assert!(
        may_send(&r.h, voice),
        "the role lifts the denial in the same step"
    );

    // Losing `StreamScreen`: the server unpublishes the screen and its
    // audio; the camera stays.
    let mark = r.h.mark(r.b);
    r.h.overwrite_role(
        r.owner,
        r.channel,
        everyone,
        Permissions::EMPTY,
        Permissions::SPEAK | Permissions::STREAM_SCREEN,
    );
    let table = r.h.world.routing();
    assert!(table.track(screen).is_none() && table.track(audio).is_none());
    assert!(table.track(camera).is_some() && table.track(voice).is_some());
    assert_eq!(
        r.h.mirror(r.b).kinds_since(mark),
        [
            "TrackUnpublished",
            "TrackUnpublished",
            "ChannelUpdated",
            "PermissionsUpdated"
        ]
    );
    // And it cannot be published again.
    let status = r.h.refused(
        r.a,
        Body::PublishTrack(v2::PublishTrack {
            kind: v2::TrackKind::Screen as i32,
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        status.missing_permissions,
        Permissions::STREAM_SCREEN.bits()
    );

    // Losing `Connect`: the member is removed from the channel.
    r.h.overwrite_role(
        r.owner,
        r.channel,
        everyone,
        Permissions::EMPTY,
        Permissions::CONNECT,
    );
    assert!(r.h.world.routing().is_empty());
    for client in [r.a, r.b, r.c] {
        assert_eq!(r.h.world.session_voice_channel(client.session), None);
    }
    r.h.check();
}

#[test]
fn a_timeout_removes_the_member_from_voice_and_ends_by_itself() {
    let mut r = room();
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    let until = Timestamp(r.h.now.0 + 60 * SECOND);

    let mark_a = r.h.mark(r.a);
    let mark_b = r.h.mark(r.b);
    let (result, outcome) =
        r.h.world
            .set_timeout(r.a.user, Some(until), "cool off", r.h.now);
    result.expect("timed out");
    r.h.absorb(outcome);
    // A timed-out member keeps `ViewChannel` and `ReadMessageHistory` and
    // nothing else: without `Connect` they leave voice at once.
    assert_eq!(r.h.world.session_voice_channel(r.a.session), None);
    assert!(r.h.world.routing().track(voice).is_none());
    assert_eq!(
        r.h.mirror(r.b).kinds_since(mark_b),
        ["MemberUpdated", "TrackUnpublished", "VoiceStateUpdated"]
    );
    assert_eq!(
        r.h.mirror(r.b).members[&r.a.user.0].timeout_until_ms,
        until.0
    );
    assert_eq!(
        r.h.mirror(r.a).kinds_since(mark_a),
        [
            "MemberUpdated",
            "TrackUnpublished",
            "VoiceStateUpdated",
            "PermissionsUpdated"
        ]
    );
    let kept = Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY;
    assert_eq!(r.h.mirror(r.a).server_permissions, kept.bits());
    assert!(
        r.h.mirror(r.a).channels.contains_key(&r.channel.0),
        "still visible"
    );
    let status = r.h.refused(
        r.a,
        Body::JoinVoice(v2::JoinVoice {
            channel_id: r.channel.0,
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );
    assert_eq!(status.missing_permissions, Permissions::CONNECT.bits());
    assert_eq!(r.h.world.next_deadline(), Some(until));
    r.h.check();

    // A timeout until T has ended at T.
    r.h.advance(60 * SECOND - 1);
    assert_eq!(r.h.mirror(r.a).server_permissions, kept.bits());
    let mark_a = r.h.mark(r.a);
    r.h.advance(1);
    assert_eq!(
        r.h.mirror(r.a).kinds_since(mark_a),
        ["MemberUpdated", "PermissionsUpdated"]
    );
    assert_eq!(r.h.durable().members[&r.a.user].timeout_until, None);
    assert_eq!(r.h.mirror(r.b).members[&r.a.user.0].timeout_until_ms, 0);
    r.h.join_voice(r.a, r.channel);
    let entries = r.h.world.storage().audit_log(3).expect("audit log");
    assert!(
        entries.iter().any(|entry| {
            entry.action == AuditAction::MemberTimeoutEnded && entry.actor.is_none()
        })
    );
    assert!(entries.iter().any(|entry| {
        entry.action == AuditAction::MemberTimedOut && entry.reason == "cool off"
    }));

    // A timeout can be lifted early, must end in the future, and never
    // hits the owner (H1). On an administrator it has no effect while
    // they hold `Administrator`.
    let later = Timestamp(r.h.now.0 + 3600 * SECOND);
    let (result, outcome) = r.h.world.set_timeout(r.a.user, Some(later), "", r.h.now);
    result.expect("timed out");
    r.h.absorb(outcome);
    let (result, outcome) = r.h.world.set_timeout(r.a.user, None, "", r.h.now);
    result.expect("lifted");
    r.h.absorb(outcome);
    r.h.join_voice(r.a, r.channel);
    let (result, _) = r.h.world.set_timeout(r.a.user, Some(r.h.now), "", r.h.now);
    assert_eq!(result, Err(HostError::Invalid));
    let (result, _) =
        r.h.world
            .set_timeout(r.owner.user, Some(later), "", r.h.now);
    assert_eq!(result, Err(HostError::OwnerIsTarget));
    let admin = r.h.role("Admin");
    r.h.assign(r.owner, r.b, admin);
    let (result, outcome) = r.h.world.set_timeout(r.b.user, Some(later), "", r.h.now);
    result.expect("recorded");
    r.h.absorb(outcome);
    assert_eq!(
        r.h.world.session_voice_channel(r.b.session),
        Some(r.channel)
    );
    assert_eq!(r.h.mirror(r.b).server_permissions, Permissions::ALL.bits());
    r.h.check();
}

#[test]
fn a_new_member_is_restricted_until_the_period_is_over() {
    let (mut h, owner) = Harness::open();
    let channel = h.channel("General");
    let base_revision = h.durable().settings.revision;
    let restricted = Permissions::SPEAK | Permissions::STREAM_SCREEN;
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            new_members: Some(v2::NewMemberPolicy {
                period_ms: 10 * 60 * SECOND,
                require_role: false,
                restricted: restricted.bits(),
            }),
            ..Default::default()
        }),
    );
    let old = h.join(2, "Old");
    h.advance(9 * 60 * SECOND);
    let new = h.join(3, "New");
    for client in [old, new] {
        h.join_voice(client, channel);
    }
    let old_voice = h.publish(old, v2::TrackKind::Voice, None);
    let new_voice = h.publish(new, v2::TrackKind::Voice, None);
    assert!(!may_send(&h, old_voice), "nine minutes are not ten");
    assert!(!may_send(&h, new_voice));
    h.refused(
        new,
        Body::PublishTrack(v2::PublishTrack {
            kind: v2::TrackKind::Screen as i32,
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );

    // At exactly the period the restriction is over, by the clock alone.
    let mark = h.mark(old);
    h.published_routing = None;
    h.advance(60 * SECOND - 1);
    assert!(!may_send(&h, old_voice));
    assert_eq!(
        h.world.next_deadline(),
        Some(Timestamp(h.now.0 + 1)),
        "the world says when to call again"
    );
    h.advance(1);
    assert!(may_send(&h, old_voice));
    assert!(!may_send(&h, new_voice), "the newer member waits on");
    assert!(h.published_routing.is_some(), "the tick published a table");
    assert_eq!(h.mirror(old).kinds_since(mark), ["PermissionsUpdated"]);
    h.check();

    // Changing the policy takes effect at once.
    let base_revision = h.durable().settings.revision;
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            new_members: Some(v2::NewMemberPolicy::default()),
            ..Default::default()
        }),
    );
    assert!(may_send(&h, new_voice));
    h.check();
}

#[test]
fn the_speaker_limit_travels_with_the_table() {
    let mut r = room();
    r.h.publish(r.a, v2::TrackKind::Voice, None);
    r.h.published_routing = None;
    let base_revision = r.h.durable().settings.revision;
    r.h.ok(
        r.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            speaker_limit: Some(3),
            ..Default::default()
        }),
    );
    let published = r.h.published_routing.clone().expect("a new table");
    assert_eq!(published.speaker_limit(), 3);
    assert_eq!(published.len(), 1);
    r.h.check();
}

#[test]
fn track_identifiers_are_small_and_not_reused_at_once() {
    let mut r = room();
    let first = r.h.publish(r.a, v2::TrackKind::Voice, None);
    assert_eq!(first, TrackId(1));
    r.h.ok(
        r.a,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: first.0 }),
    );
    let second = r.h.publish(r.a, v2::TrackKind::Voice, None);
    assert_eq!(
        second,
        TrackId(2),
        "a late packet of track 1 is not taken for this one"
    );
    r.h.check();
}

#[test]
fn refused_frames_are_told_to_the_publisher_and_nobody_else() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    r.h.ok(
        r.b,
        Body::Subscribe(v2::Subscribe {
            track_id: screen.0,
            audio_only: false,
        }),
    );
    let everyone = [r.a, r.b, r.c, r.owner];
    let marks = everyone.map(|client| r.h.mark(client));
    let refused = |h: &mut Harness, publisher: SessionId, track: TrackId| {
        let outcome = h.world.frames_refused(
            publisher,
            track,
            v2::FrameRefusalReason::FrameRate,
            12,
            300,
            h.now,
        );
        let told = outcome.events.len();
        h.absorb(outcome);
        told
    };

    // The network part refused twelve frames of A's screen: A is told what
    // was refused and why, and neither the viewer nor anyone else is.
    assert_eq!(refused(&mut r.h, r.a.session, screen), 1);
    assert_eq!(r.h.mirror(r.a).kinds_since(marks[0]), ["FramesRefused"]);
    let event = r.h.mirror(r.a).events.last().expect("the event");
    assert_eq!(
        event.body,
        Some(v2::event::Body::FramesRefused(v2::FramesRefused {
            track_id: screen.0,
            reason: v2::FrameRefusalReason::FrameRate as i32,
            count: 12,
            last_frame_seq: 300,
        }))
    );
    for (client, mark) in everyone.into_iter().zip(marks).skip(1) {
        assert!(r.h.mirror(client).kinds_since(mark).is_empty());
    }

    // A session that does not publish the track, a track nobody has, and a
    // track that ended meanwhile: nobody is told.
    assert_eq!(refused(&mut r.h, r.b.session, screen), 0);
    assert_eq!(refused(&mut r.h, r.a.session, TrackId(9_999)), 0);
    r.h.ok(
        r.a,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: screen.0 }),
    );
    assert_eq!(refused(&mut r.h, r.a.session, screen), 0);
    r.h.check();
}
