//! Splitting a state snapshot into `Ready` frames
//! (`docs/rust-rewrite/03-protocol-v2.md` section 5.3): what
//! `ReadyFrames::split` produces is exactly what
//! `parties_proto::snapshot::ReadyAssembler` accepts, and puts back
//! together into the snapshot it started from.

mod common;

use common::{large_snapshot, member, snapshot};
use parties_proto::bytes::BytesMut;
use parties_proto::frame::FrameCodec;
use parties_proto::limits::{MAX_CONTROL_FRAME_LEN, MAX_READY_FRAMES, MAX_READY_ITEMS};
use parties_proto::snapshot::ReadyAssembler;
use parties_proto::v2::{
    Channel, ChannelPermissions, Ready, Role, ServerHandshake, ServerSettings, Track, VoiceState,
    server_handshake,
};
use parties_transport::{ReadyFrames, SnapshotSplitError};

/// Decodes the frames the way a client reads them off the control stream.
fn parts(frames: &ReadyFrames, max_frame_len: usize) -> Vec<Ready> {
    let codec = FrameCodec::new(max_frame_len);
    let mut stream = BytesMut::new();
    for frame in frames.frames() {
        stream.extend_from_slice(frame);
    }
    let mut parts = Vec::new();
    while let Some(message) = codec
        .decode_message::<ServerHandshake>(&mut stream)
        .expect("every frame is within the limit and decodes")
    {
        let Some(server_handshake::Kind::Ready(part)) = message.kind else {
            panic!("every frame is a Ready");
        };
        parts.push(part);
    }
    assert!(stream.is_empty());
    parts
}

/// Puts the parts back together with the client's assembler.
fn assemble(parts: Vec<Ready>) -> Ready {
    let mut assembler = ReadyAssembler::new();
    let count = parts.len();
    for (index, part) in parts.into_iter().enumerate() {
        match assembler.push(part).expect("within the client's limits") {
            Some(ready) => {
                assert_eq!(index, count - 1, "only the last frame completes");
                return ready;
            }
            None => assert!(index < count - 1, "the last frame completes"),
        }
    }
    panic!("no frame completed the snapshot");
}

#[test]
fn a_small_snapshot_is_one_frame() {
    let frames = ReadyFrames::split(snapshot()).expect("within the limits");
    assert_eq!(frames.len(), 1);
    assert!(!frames.is_empty());
    assert_eq!(frames.wire_len(), frames.frames()[0].len());
    let parts = parts(&frames, MAX_CONTROL_FRAME_LEN);
    assert_eq!(parts, [snapshot()]);
    assert!(!parts[0].more);

    // Even an empty snapshot is a frame: the client waits for one.
    let empty = ReadyFrames::split(Ready::default()).expect("within the limits");
    assert_eq!(empty.len(), 1);
    assert_eq!(
        assemble(self::parts(&empty, MAX_CONTROL_FRAME_LEN)),
        Ready::default()
    );
}

#[test]
fn a_large_snapshot_is_split_and_assembles_to_itself() {
    let snapshot = large_snapshot(5000);
    let frames = ReadyFrames::split(snapshot.clone()).expect("within the limits");
    assert!(frames.len() > 1);
    assert!(frames.len() <= MAX_READY_FRAMES);

    // No frame is longer than a control frame may be, and none is wasted:
    // every frame but the last is full to within the one entry that no
    // longer fitted and the byte per entry the splitter keeps in reserve.
    let lengths: Vec<usize> = frames.frames().iter().map(|frame| frame.len()).collect();
    for (index, &len) in lengths.iter().enumerate() {
        assert!(len <= MAX_CONTROL_FRAME_LEN + 4, "frame {index}: {len}");
        if index + 1 < lengths.len() {
            assert!(len > MAX_CONTROL_FRAME_LEN - 1024, "frame {index}: {len}");
        }
    }

    let parts = parts(&frames, MAX_CONTROL_FRAME_LEN);
    assert_eq!(parts.len(), frames.len());
    // Every frame but the last says that more follows.
    let more: Vec<bool> = parts.iter().map(|part| part.more).collect();
    let mut expected = vec![true; parts.len()];
    *expected.last_mut().expect("a frame") = false;
    assert_eq!(more, expected);

    // The fields that are sent once are in the first frame only.
    assert_eq!(parts[0].seq, snapshot.seq);
    assert_eq!(parts[0].settings, snapshot.settings);
    assert_eq!(parts[0].me, snapshot.me);
    assert_eq!(parts[0].limits, snapshot.limits);
    assert_eq!(parts[0].member_count, snapshot.member_count);
    for part in &parts[1..] {
        let mut bare = part.clone();
        bare.more = false;
        bare.members.clear();
        assert_eq!(bare, Ready::default(), "later frames carry entries only");
    }

    assert_eq!(assemble(parts), snapshot);
}

#[test]
fn entries_keep_their_order_across_frames() {
    // A small frame size spreads every repeated field over several frames.
    let snapshot = Ready {
        seq: 9,
        owner_id: 100,
        everyone_role_id: 1,
        server_permissions: 0x33,
        members_partial: true,
        member_count: 40,
        settings: Some(ServerSettings {
            name: "Order".to_owned(),
            ..ServerSettings::default()
        }),
        roles: (1..=40)
            .map(|id| Role {
                id,
                name: format!("role {id}"),
                ..Role::default()
            })
            .collect(),
        channels: (1..=40)
            .map(|id| Channel {
                id,
                name: format!("channel {id}"),
                ..Channel::default()
            })
            .collect(),
        channel_permissions: (1..=40)
            .map(|channel_id| ChannelPermissions {
                channel_id,
                permissions: channel_id * 3,
            })
            .collect(),
        voice_states: (1..=40)
            .map(|session_id| VoiceState {
                session_id,
                user_id: session_id + 1000,
                ..VoiceState::default()
            })
            .collect(),
        tracks: (1..=40)
            .map(|id| Track {
                id,
                session_id: u64::from(id),
                ..Track::default()
            })
            .collect(),
        members: (1..=40)
            .map(|id| member(id, &format!("member {id}")))
            .collect(),
        ..Ready::default()
    };
    let max_frame_len = 600;
    let frames = ReadyFrames::split_with(snapshot.clone(), max_frame_len).expect("splits");
    assert!(frames.len() > 6, "{} frames", frames.len());
    for frame in frames.frames() {
        assert!(frame.len() <= max_frame_len + 2, "{}", frame.len());
    }
    assert_eq!(assemble(parts(&frames, max_frame_len)), snapshot);
}

#[test]
fn a_snapshot_a_client_would_refuse_is_refused_before_it_is_sent() {
    // More entries than a client accepts.
    let mut too_many = snapshot();
    too_many.voice_states = vec![VoiceState::default(); MAX_READY_ITEMS];
    // Besides the voice states: two roles, a channel, its permissions, a
    // track and two members.
    let found = MAX_READY_ITEMS + 7;
    assert_eq!(
        ReadyFrames::split(too_many),
        Err(SnapshotSplitError::TooManyItems { found })
    );

    // Exactly the limit is fine.
    let at_the_limit = Ready {
        voice_states: vec![VoiceState::default(); MAX_READY_ITEMS],
        ..Ready::default()
    };
    let frames = ReadyFrames::split(at_the_limit.clone()).expect("at the limit");
    assert_eq!(
        assemble(parts(&frames, MAX_CONTROL_FRAME_LEN)),
        at_the_limit
    );

    // More frames than a client accepts: sixteen thousand members of 120
    // bytes are well over sixteen frames of 64 KiB.
    assert_eq!(
        ReadyFrames::split(large_snapshot(16_000)),
        Err(SnapshotSplitError::TooManyFrames)
    );

    // One entry that does not fit a frame by itself.
    let mut huge_entry = snapshot();
    huge_entry.channels.push(Channel {
        id: 51,
        topic: "t".repeat(70_000),
        ..Channel::default()
    });
    assert!(matches!(
        ReadyFrames::split(huge_entry),
        Err(SnapshotSplitError::PartTooLarge { len }) if len > 70_000
    ));

    // The fields that are sent once do not fit a frame.
    let mut huge_head = snapshot();
    huge_head.settings = Some(ServerSettings {
        description: "d".repeat(70_000),
        ..ServerSettings::default()
    });
    assert!(matches!(
        ReadyFrames::split(huge_head),
        Err(SnapshotSplitError::PartTooLarge { len }) if len > 70_000
    ));
}

#[test]
fn a_frame_size_above_the_control_streams_is_lowered_to_it() {
    let snapshot = large_snapshot(2000);
    let frames = ReadyFrames::split_with(snapshot.clone(), usize::MAX).expect("splits");
    assert_eq!(
        frames,
        ReadyFrames::split(snapshot).expect("within the limits")
    );
    assert!(frames.len() > 1);
}
