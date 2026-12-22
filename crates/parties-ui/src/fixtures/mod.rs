//! Fixture data: the "Glass" chat window of `docs/design/glass-2026-11`,
//! and a small in-memory stand-in for the client core ([`FixtureCore`]) that
//! answers commands so the window can be clicked through.
//!
//! Nothing here is product logic. When the client core exists it feeds the
//! same [`ShellState`] and this module stays for tests and screenshots.

mod core;
pub mod diagnostics;
mod party_admin;

use std::path::{Path, PathBuf};

pub use self::{
    core::{FIXTURE_JOIN_CODE, FixtureCore, REFUSED_JOIN_CODE, WRONG_PIN},
    party_admin::{ROLE_ADMIN, ROLE_EVERYONE, ROLE_MEMBER, ROLE_MODERATOR, ROLE_OWNER},
};
use crate::{l10n, msg};
use crate::{
    model::{
        Access, AppSettings, AppSwitch, Attachment, Avatar, BackupPhrase, CameraChoice,
        CameraInset, CameraMenu, CenterView, ChannelId, Chat, ChatItem, CodecChoice, Corner,
        CreateIdentity, Delivery, FileKind, HardwareKeyName, Home, HotkeyAction, Hotkeys,
        IdentityCard, InputMode, JoinDialog, JoinHolds, JoinServer, KeyDialog, KeyEntry, KeyHome,
        KeyKind, KeyLinkState, KeyPin, KeyProblem, KeyStorage, KeyWait, Keys, Member, MemberGroup,
        MemberList, Message, MessageId, MusicChoice, MusicMenu, Onboarding, PHRASE_WORDS,
        PartyCard, PartyHeader, PartyIcon, PartyId, PartyLink, PartyLinkLine, PartyName,
        PartySettingsPage, PartyTab, Picture, PictureCrop, Presence, Profile, Reaction,
        Reconnecting, ReplyReference, RestoreIdentity, RoomActivity, RoomId, RoomMember,
        RoomPreview, RoomRef, RoomStream, SelfState, SettingsPage, ShareKind, SharePicker,
        ShareSource, ShellState, StorageSettings, StreamSource, StreamStats, StreamView, Streams,
        Switcher, SystemLine, SystemPart, TextChannel, Toast, ToastKind, Transfer, TrustDialog,
        TrustKind, UserId, VideoSettings, View, VoiceRoom, VoiceSettings,
    },
    theme::LightId,
};

pub const NIGHT_SHIFT: PartyId = PartyId(1);
pub const PARTY_OLD_GUILD: PartyId = PartyId(3);
pub const CHANNEL_GENERAL: ChannelId = ChannelId(1);
pub const CHANNEL_CLIPS: ChannelId = ChannelId(2);
pub const CHANNEL_OFF_TOPIC: ChannelId = ChannelId(3);
pub const ROOM_GENERAL: RoomId = RoomId(1);
pub const ROOM_LATE_NIGHT: RoomId = RoomId(2);
pub const ROOM_QUIET_FOCUS: RoomId = RoomId(3);
pub const USER_TUXICK: UserId = UserId(1);
pub const MESSAGE_SARA: MessageId = MessageId(3);
/// The file attached to ivan's message in the fixture chat.
pub const ATTACHMENT_CAPTURE: u64 = 1;
/// The picture attached to IceTroll's message in the fixture chat.
pub const ATTACHMENT_SCOREBOARD: u64 = 2;

/// Where the fixture finds pictures. The design's avatars are files that
/// Pencil generated into the repository's `images/` folder; they are not
/// part of the crate, so a missing file simply gives a monogram.
#[derive(Clone, Debug, Default)]
pub struct Pictures {
    dir: Option<PathBuf>,
}

impl Pictures {
    /// No pictures: every avatar is a monogram and the image attachment is
    /// an empty frame.
    pub fn none() -> Self {
        Self::default()
    }

    /// Pictures from the repository's `images/` folder.
    pub fn from_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
        }
    }

    fn load(&self, file: &str) -> Option<Picture> {
        let path = self.dir.as_deref().map(|dir: &Path| dir.join(file))?;
        std::fs::read(path).ok().map(Picture::from_bytes)
    }

    /// The picture the Glass frames use for `name`, when Pencil generated
    /// one, else the smaller picture of the earlier Graphite frames.
    fn avatar(&self, name: &str) -> Avatar {
        let glass = match name {
            "tuxick" => Some("generated-1794350652970.png"),
            "IceTroll" => Some("generated-1794350703839.png"),
            "ivan" => Some("generated-1794350711511.png"),
            "Sara" => Some("generated-1794350717599.png"),
            "Maks" => Some("generated-1794350722883.png"),
            _ => None,
        };
        let picture = glass
            .and_then(|file| self.load(file))
            .or_else(|| self.load(&format!("graphite-{}-80.png", name.to_lowercase())));
        Avatar::monogram(name).with_picture(picture)
    }
}

/// The chat window of the Glass design in the Night light.
pub fn glass_shell(pictures: &Pictures) -> ShellState {
    let tuxick = pictures.avatar("tuxick");
    let ice_troll = pictures.avatar("IceTroll");
    let ivan = pictures.avatar("ivan");
    let sara = pictures.avatar("Sara");
    let maks = pictures.avatar("Maks");
    let maya = pictures.avatar("Maya");
    // The design draws these four without a picture of ours.
    let liam = Avatar::monogram("Liam");
    let nadia = Avatar::monogram("Nadia");
    let oleg = Avatar::monogram("Oleg");
    let kai = Avatar::monogram("Kai");

    let room_member = |id: u64, name: &str, avatar: &Avatar, activity| RoomMember {
        user: UserId(id),
        name: name.to_owned(),
        avatar: avatar.clone(),
        activity,
    };
    let member = |id: u64, name: &str, avatar: &Avatar, presence, status: &str| Member {
        user: UserId(id),
        name: name.to_owned(),
        avatar: avatar.clone(),
        presence,
        status: status.to_owned(),
        speaking: false,
    };

    ShellState {
        light: LightId::Night,
        backdrop_blur: true,
        show_chat_images: true,
        reduce_motion: false,
        language: parties_l10n::language(),
        switcher: Switcher {
            view: View::Party(NIGHT_SHIFT),
            parties: vec![
                party_tab(NIGHT_SHIFT, "Night Shift", PartyIcon::Moon, true),
                party_tab(PartyId(2), "Cinema Sunday", PartyIcon::Film, true),
                party_tab(PARTY_OLD_GUILD, "Old Guild", PartyIcon::Shield, false),
                party_tab(PartyId(4), "Basement LAN", PartyIcon::Server, true),
            ],
            connected: Some(NIGHT_SHIFT),
        },
        onboarding: None,
        join: None,
        trust: None,
        home: Home {
            parties: vec![
                PartyCard {
                    id: NIGHT_SHIFT,
                    name: "Night Shift".to_owned(),
                    icon: PartyIcon::Moon,
                    picture: None,
                    address: "night.example.org:7800".to_owned(),
                    locked: true,
                    link: PartyLink::Connected {
                        online: 12,
                        capacity: 64,
                        latency_ms: 24,
                    },
                    rooms: vec![
                        RoomPreview {
                            name: "General".to_owned(),
                            avatars: vec![
                                tuxick.clone(),
                                ice_troll.clone(),
                                ivan.clone(),
                                sara.clone(),
                            ],
                            people: 5,
                        },
                        RoomPreview {
                            name: "Late night".to_owned(),
                            avatars: vec![maya.clone(), liam.clone()],
                            people: 2,
                        },
                    ],
                },
                party_card(
                    PartyId(2),
                    "Cinema Sunday",
                    PartyIcon::Film,
                    "cinema.example.org:7800",
                    PartyLink::Reachable {
                        online: Some(7),
                        capacity: 32,
                        latency_ms: 41,
                    },
                ),
                party_card(
                    PARTY_OLD_GUILD,
                    "Old Guild",
                    PartyIcon::Shield,
                    "guild.example.org:7800",
                    PartyLink::Offline {
                        last_seen: msg::ago_days(3),
                    },
                ),
                party_card(
                    PartyId(4),
                    "Basement LAN",
                    PartyIcon::Server,
                    "10.0.0.12:7800",
                    PartyLink::Reconnecting { attempt: 3 },
                ),
            ],
            identity: IdentityCard {
                fingerprint: FIXTURE_FINGERPRINT.to_owned(),
                key: KeyStorage::HardwareKey,
            },
        },
        settings_page: SettingsPage::default(),
        profile: Profile {
            picture: tuxick
                .picture
                .is_some()
                .then(|| "256 \u{d7} 256, JPEG, 41 KB".to_owned()),
            display_name: "tuxick".to_owned(),
            party_names: vec![
                PartyName {
                    party: NIGHT_SHIFT,
                    party_name: "Night Shift".to_owned(),
                    icon: PartyIcon::Moon,
                    connected: true,
                    nickname: Some("tuxick@night".to_owned()),
                },
                PartyName {
                    party: PartyId(2),
                    party_name: "Cinema Sunday".to_owned(),
                    icon: PartyIcon::Film,
                    connected: false,
                    nickname: None,
                },
            ],
        },
        keys: Keys {
            keys: vec![
                KeyEntry {
                    id: 1,
                    kind: KeyKind::Passkey,
                    name: "Passkey \u{b7} Windows Hello".to_owned(),
                    detail: "Added 11 Nov 2026 \u{b7} last used today".to_owned(),
                },
                KeyEntry {
                    id: 2,
                    kind: KeyKind::Passkey,
                    name: "Passkey \u{b7} iCloud Keychain".to_owned(),
                    detail: "Added 11 Nov 2026 on iPhone 17 Pro \u{b7} linked to 3 of 4 parties"
                        .to_owned(),
                },
                KeyEntry {
                    id: 3,
                    kind: KeyKind::HardwareKey,
                    name: "YubiKey 5C NFC".to_owned(),
                    detail: "Added 2 Nov 2026 \u{b7} last used yesterday".to_owned(),
                },
            ],
        },
        voice: VoiceSettings {
            input_device: "Microphone (fifine SC3)".to_owned(),
            no_microphone: false,
            output_device: "Speakers (fifine SC3)".to_owned(),
            input_mode: InputMode::VoiceActivity,
            input_level: 0.6,
            sensitivity_db: -36,
            noise_suppression: true,
            echo_cancellation: true,
            automatic_gain: false,
            output_volume: 80,
            microphone_test: false,
            output_test: false,
        },
        video: VideoSettings {
            camera: "Logitech C920 HD Pro".to_owned(),
            camera_resolution: "1280 \u{d7} 720 (720p)".to_owned(),
            camera_frame_rate: msg::common_fps(30),
            camera_preview: false,
            codec: CodecChoice::Automatic,
            encoder: msg::encoder_of_codec(
                "AV1",
                &msg::encoder_hardware_on("NVENC", "GeForce RTX 4070"),
            ),
            share_resolution: "Same as source (2560 \u{d7} 1440)".to_owned(),
            share_frame_rate: msg::common_fps(60),
            share_bitrate_mbps: 8,
            share_bitrate_limit_mbps: None,
            share_height_limit: None,
            share_audio: true,
        },
        hotkeys: glass_hotkeys(),
        app: AppSettings {
            switches: vec![
                AppSwitch::NotifyMentions,
                AppSwitch::NotifyRoomJoins,
                AppSwitch::StartWithSystem,
                AppSwitch::CloseToTray,
            ],
            language: (l10n::languages().len() > 1).then(|| l10n::name(parties_l10n::language())),
            notification_sound: msg::app_sound_chime().to_owned(),
            sounds: true,
            sound_volume: 100,
            do_not_disturb: false,
            version: "0.8.0".to_owned(),
            build: "Parties 0.8.0 \u{b7} protocol 2.0".to_owned(),
            updates: None,
        },
        storage: StorageSettings {
            picture_limit: StorageSettings::limit_label(256),
            pictures_kept: msg::storage_pictures_kept(412, "38.2 MB"),
            can_clear: true,
            keeps_pictures: true,
        },
        party: PartyHeader {
            name: "Night Shift".to_owned(),
            icon: PartyIcon::Moon,
            picture: None,
            locked: true,
            owned: true,
            access: Access::all(),
            online: 12,
            capacity: 64,
        },
        party_settings: None,
        party_admin: party_admin::party_admin(pictures),
        voice_rooms: vec![
            VoiceRoom {
                id: ROOM_GENERAL,
                name: "General".to_owned(),
                topic: "Hang out, no agenda. Streams welcome.".to_owned(),
                streams: vec![RoomStream {
                    owner: UserId(4),
                    source: StreamSource::Screen,
                    quality: "1440p, 60 fps, AV1".to_owned(),
                    watching: Some(3),
                    note: String::new(),
                    sound: false,
                    preview: pictures.load("graphite-scoreboard.png"),
                    preview_before: None,
                }],
                members: vec![
                    room_member(1, "tuxick", &tuxick, RoomActivity::Listening),
                    room_member(2, "IceTroll", &ice_troll, RoomActivity::Speaking),
                    room_member(4, "ivan", &ivan, RoomActivity::SharingScreen),
                    room_member(3, "Sara", &sara, RoomActivity::Listening),
                    room_member(5, "Maks", &maks, RoomActivity::Muted),
                ],
            },
            VoiceRoom {
                id: ROOM_LATE_NIGHT,
                name: "Late night".to_owned(),
                topic: "For the ones who are still up.".to_owned(),
                streams: Vec::new(),
                members: vec![
                    room_member(6, "Maya", &maya, RoomActivity::Listening),
                    room_member(7, "Liam", &liam, RoomActivity::Deafened),
                ],
            },
            VoiceRoom {
                id: ROOM_QUIET_FOCUS,
                name: "Quiet focus".to_owned(),
                topic: "Microphones off, heads down.".to_owned(),
                streams: Vec::new(),
                members: Vec::new(),
            },
        ],
        text_channels: vec![
            text_channel(CHANNEL_GENERAL, "general", false),
            text_channel(CHANNEL_CLIPS, "clips-and-links", false),
            text_channel(CHANNEL_OFF_TOPIC, "off-topic", true),
        ],
        selected_channel: CHANNEL_CLIPS,
        center: CenterView::Chat,
        stream_view: None,
        chat: clips_chat(pictures, &ice_troll, &ivan, &sara, &maks, &maya),
        draft: "Second round starts at 22:00, who is in?".to_owned(),
        members: MemberList {
            groups: vec![
                MemberGroup {
                    title: msg::role_owner().to_owned(),
                    count: None,
                    members: vec![member(
                        1,
                        "tuxick",
                        &tuxick,
                        Presence::Online,
                        &msg::member_in_room("General"),
                    )],
                },
                MemberGroup {
                    title: "Moderators".to_owned(),
                    count: Some(2),
                    members: vec![
                        Member {
                            speaking: true,
                            ..member(
                                2,
                                "IceTroll",
                                &ice_troll,
                                Presence::Online,
                                "Speaking in General",
                            )
                        },
                        member(
                            3,
                            "Sara",
                            &sara,
                            Presence::Online,
                            &msg::member_in_room("General"),
                        ),
                    ],
                },
                MemberGroup {
                    title: msg::party_stat_online().to_owned(),
                    count: Some(4),
                    members: vec![
                        member(
                            4,
                            "ivan",
                            &ivan,
                            Presence::Online,
                            msg::member_sharing_screen(),
                        ),
                        member(
                            5,
                            "Maks",
                            &maks,
                            Presence::Online,
                            &msg::member_in_room("General"),
                        ),
                        member(
                            6,
                            "Maya",
                            &maya,
                            Presence::Online,
                            &msg::member_in_room("Late night"),
                        ),
                        member(7, "Liam", &liam, Presence::Idle, "Idle, 12 min"),
                    ],
                },
                MemberGroup {
                    title: msg::members_filter_offline().to_owned(),
                    count: Some(24),
                    members: vec![
                        member(
                            8,
                            "Nadia",
                            &nadia,
                            Presence::Offline,
                            &msg::member_last_seen(&msg::ago_hours(2)),
                        ),
                        member(
                            9,
                            "Oleg",
                            &oleg,
                            Presence::Offline,
                            &msg::member_last_seen(msg::ago_yesterday()),
                        ),
                        member(
                            10,
                            "Kai",
                            &kai,
                            Presence::Offline,
                            &msg::member_last_seen(&msg::ago_days(3)),
                        ),
                    ],
                },
            ],
            hidden: 21,
        },
        member_search: String::new(),
        mention: None,
        members_panel_open: true,
        me: SelfState {
            user: USER_TUXICK,
            name: "tuxick".to_owned(),
            avatar: tuxick,
            presence: Presence::Online,
            room: Some(RoomRef {
                id: ROOM_GENERAL,
                name: "General".to_owned(),
                party: None,
            }),
            latency_ms: Some(24),
            muted: false,
            deafened: false,
            server_muted: false,
            server_deafened: false,
            streams: Streams::default(),
        },
        open_menu: None,
        party_menu_open: false,
        prompt: None,
        key_dialog: None,
        share: None,
        camera_menu: None,
        music_menu: None,
        music_heard: Vec::new(),
        channel_menu: None,
        home_menu: None,
        renaming: None,
        profile_card: None,
        reconnecting: None,
        toasts: Vec::new(),
        crop: None,
        open_list: None,
        diagnostics: diagnostics::none(),
        recent_emoji: Vec::new(),
        emoji_picker: None,
    }
}

/// The Home view of the Glass design: the same state on the Home view.
pub fn glass_home(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    state.switcher.view = View::Home;
    state
}

/// Home with `count` saved parties: the four of the design first, then as
/// many more as it takes, in every state a party can be in. Fewer than
/// four keeps the first ones. The switcher of the title bar keeps the
/// four of the design: this is for the list of Home.
pub fn glass_home_with(pictures: &Pictures, count: usize) -> ShellState {
    const NAMES: [&str; 8] = [
        "Tabletop Thursday",
        "Raid Night",
        "Study Hall",
        "Synth Lab",
        "Chess Club",
        "Film Crew",
        "Trail Runners",
        "Pixel Forge",
    ];
    const ICONS: [PartyIcon; 4] = [
        PartyIcon::Server,
        PartyIcon::Film,
        PartyIcon::Shield,
        PartyIcon::Moon,
    ];
    let mut state = glass_home(pictures);
    state.home.parties.truncate(count);
    let mut id = 100;
    while state.home.parties.len() < count {
        let at = state.home.parties.len();
        // A second round of the names is told apart by a number.
        let name = match at / NAMES.len() {
            0 => NAMES[at % NAMES.len()].to_owned(),
            round => format!("{} {}", NAMES[at % NAMES.len()], round + 1),
        };
        let link = match at % 4 {
            0 => PartyLink::Reachable {
                online: Some(u32::try_from(at).unwrap_or(0) % 9 + 1),
                capacity: 16,
                latency_ms: 20 + u32::try_from(at).unwrap_or(0) * 3 % 80,
            },
            1 => PartyLink::Offline {
                last_seen: msg::ago_days(at % 6 + 2),
            },
            2 => PartyLink::Reachable {
                online: None,
                capacity: 0,
                latency_ms: 35,
            },
            _ => PartyLink::Reconnecting { attempt: 2 },
        };
        let mut card = party_card(
            PartyId(id),
            &name,
            ICONS[at % ICONS.len()],
            &format!("party-{id}.example.org:7800"),
            link,
        );
        card.locked = at.is_multiple_of(3);
        state.home.parties.push(card);
        id += 1;
    }
    state
}

/// The shortcuts as the Hotkeys frame draws them: the defaults, with the
/// mute shortcut taken by another application and a capture running for the
/// camera.
fn glass_hotkeys() -> Hotkeys {
    let mut hotkeys = Hotkeys::defaults();
    for shortcut in &mut hotkeys.shortcuts {
        shortcut.conflict = shortcut.action == HotkeyAction::ToggleMute;
    }
    hotkeys.capturing = Some(HotkeyAction::ToggleCamera);
    hotkeys
}

/// The voice room of the Glass design: the party with the room the user is
/// in, in the middle panel.
pub fn glass_room(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    state.center = CenterView::Room;
    state
}

/// The streams grid of the Glass design: two screens and two cameras live
/// in the room, the user's own camera among them.
pub fn glass_streams(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    state.me.streams.camera = true;
    let user = state.me.user;
    let stream = |owner: u64, source, quality: &str, watching| RoomStream {
        owner: UserId(owner),
        source,
        quality: quality.to_owned(),
        watching: Some(watching),
        note: String::new(),
        sound: false,
        preview: None,
        preview_before: None,
    };
    if let Some(room) = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
    {
        // ivan's screen is there already; Sara shares one too, and tuxick
        // and IceTroll have their cameras on.
        room.streams
            .push(stream(3, StreamSource::Screen, "1080p, 30 fps, AV1", 1));
        room.streams
            .push(stream(user.0, StreamSource::Camera, "720p, 30 fps", 4));
        room.streams
            .push(stream(2, StreamSource::Camera, "1080p, 30 fps", 4));
    }
    state
}

/// The stills of [`glass_stream_previews`], with the size of each: a
/// screen, a screen twice as wide, and a phone held upright. They are
/// always there, pictures folder or not: a frame along the edges, which
/// a cut side takes along, and a circle in the middle, which stays one
/// only while nothing is squeezed.
pub fn stream_stills() -> [(Picture, (u32, u32)); 3] {
    let still = |bytes: &'static [u8]| {
        let picture = Picture::from_bytes(bytes);
        let size = picture_size(&picture);
        (picture, size)
    };
    [
        still(include_bytes!("still-16x9.png").as_slice()),
        still(include_bytes!("still-32x9.png").as_slice()),
        still(include_bytes!("still-9x16.png").as_slice()),
    ]
}

/// The room with three streams nobody opened yet, each with the preview
/// picture its owner sent: ivan's screen in 16:9, Sara's twice as wide
/// (32:9) and the camera of IceTroll's phone, held upright (9:16). Every
/// tile is filled by its picture; of the wide one the sides are cut off,
/// of the high one the top and the bottom.
pub fn glass_stream_previews(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    let [screen, wide, upright] = stream_stills();
    let stream =
        |owner: u64, source, quality: &str, (preview, _): (Picture, (u32, u32))| RoomStream {
            owner: UserId(owner),
            source,
            quality: quality.to_owned(),
            watching: None,
            note: String::new(),
            sound: false,
            preview: Some(preview),
            preview_before: None,
        };
    if let Some(room) = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
    {
        room.streams = vec![
            stream(4, StreamSource::Screen, "1440p, 60 fps, AV1", screen),
            stream(3, StreamSource::Screen, "1080p, 30 fps, AV1", wide),
            stream(2, StreamSource::Camera, "720p, 30 fps", upright),
        ];
    }
    state
}

/// The numbers the stream frame of the design shows.
pub(crate) fn stream_stats() -> StreamStats {
    StreamStats {
        fps: 60,
        bitrate: "8.2 Mbps".to_owned(),
        jitter: "3 ms".to_owned(),
        loss: "0.0 %".to_owned(),
        decode: "2.1 ms".to_owned(),
        rtt: "24 ms".to_owned(),
        sync: String::new(),
        freezes: String::new(),
    }
}

/// Watching a stream, as the stream frame of the design draws it: the room
/// with ivan's screen share in view, its diagnostics open and the members
/// panel closed.
pub fn glass_stream(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    state.members_panel_open = false;
    state.stream_view = Some(StreamView {
        owner: UserId(4),
        source: StreamSource::Screen,
        volume: 70,
        has_sound: true,
        muted: false,
        diagnostics_open: true,
        fullscreen: false,
        problem: String::new(),
        camera: None,
        popped_out: false,
        stats: stream_stats(),
    });
    diagnostics::sync(&mut state);
    state
}

/// The room with the diagnostics card of the user's own screen share open
/// over its tiles: the user shares a screen, and nothing is watched.
pub fn glass_share_diagnostics(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    diagnostics::open_share(&mut state);
    state
}

/// The party with the diagnostics overlay over its chat: "Show overlay" of
/// the App page is on.
pub fn glass_overlay(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    state.app.set(AppSwitch::DiagnosticsOverlay, true);
    diagnostics::sync(&mut state);
    state
}

/// Watching the screen of a member who has a camera on as well: ivan's
/// screen share in view, and his camera as a small picture in the bottom
/// right corner of it.
pub fn glass_stream_camera(pictures: &Pictures) -> ShellState {
    let mut state = glass_stream(pictures);
    if let Some(room) = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
    {
        room.streams.push(RoomStream {
            owner: UserId(4),
            source: StreamSource::Camera,
            quality: "720p, 30 fps".to_owned(),
            watching: None,
            note: String::new(),
            sound: false,
            preview: None,
            preview_before: None,
        });
    }
    if let Some(view) = &mut state.stream_view {
        view.diagnostics_open = false;
        view.camera = Some(CameraInset {
            hidden: false,
            corner: Corner::default(),
        });
    }
    state
}

/// A stream in a window of its own: ivan's screen share was popped out,
/// and the room says where it went. The other window draws
/// [`PopOut`](crate::PopOut) on the same state.
pub fn glass_pop_out(pictures: &Pictures) -> ShellState {
    let mut state = glass_stream(pictures);
    if let Some(view) = &mut state.stream_view {
        view.diagnostics_open = false;
        view.popped_out = true;
    }
    state
}

/// The cameras of the fixture's machine, as the camera menu and the Video
/// and sharing page list them.
pub(crate) const CAMERAS: [&str; 2] = ["Logitech C920 HD Pro", "OBS Virtual Camera"];

/// The camera menu on the fixture's cameras, for a camera that goes into
/// `room`: the camera the Video and sharing page names is the one chosen.
pub(crate) fn camera_menu(room: &str, video: &VideoSettings) -> CameraMenu {
    let cameras: Vec<CameraChoice> = (1..)
        .zip(CAMERAS)
        .map(|(id, name)| CameraChoice {
            id,
            name: name.to_owned(),
        })
        .collect();
    let selected = cameras
        .iter()
        .find(|camera| camera.name == video.camera)
        .or_else(|| cameras.first())
        .map(|camera| camera.id);
    CameraMenu {
        room: room.to_owned(),
        cameras,
        looking: false,
        selected,
        resolution: video.camera_resolution.clone(),
        frame_rate: video.camera_frame_rate.clone(),
    }
}

/// What plays sound on the fixture's machine, besides the machine itself.
pub(crate) const MUSIC_APPLICATIONS: [&str; 3] = ["Spotify", "foobar2000", "Firefox"];

/// The music menu on the fixture's applications, for music that goes into
/// `room`: everything the machine plays is chosen.
pub(crate) fn music_menu(room: &str) -> MusicMenu {
    let sources: Vec<MusicChoice> = (1..)
        .zip(std::iter::once(msg::music_everything()).chain(MUSIC_APPLICATIONS))
        .map(|(id, name)| MusicChoice {
            id,
            name: name.to_owned(),
            system: id == 1,
        })
        .collect();
    MusicMenu {
        room: room.to_owned(),
        sources,
        looking: false,
        selected: Some(1),
    }
}

/// The music menu of the Glass design: the voice room with "Share music"
/// over it.
pub fn glass_music_menu(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    state.music_menu = Some(music_menu("General"));
    state
}

/// The camera menu of the Glass design: the voice room with "Turn on your
/// camera" over it.
pub fn glass_camera_menu(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    state.camera_menu = Some(camera_menu("General", &state.video));
    state
}

/// Settings of the Glass design, open on `page`.
pub fn glass_settings(pictures: &Pictures, page: SettingsPage) -> ShellState {
    let mut state = glass_shell(pictures);
    state.switcher.view = View::Settings;
    state.settings_page = page;
    state
}

/// The settings of the party, as their frames of the Glass design draw
/// them: on `page`, with what each frame has open.
pub fn glass_party_settings(pictures: &Pictures, page: PartySettingsPage) -> ShellState {
    let mut state = glass_shell(pictures);
    state.party_settings = Some(page);
    let admin = &mut state.party_admin;
    match page {
        // The Roles frame: Ban members turned on for Moderator, not saved.
        PartySettingsPage::Roles => {
            admin.roles.draft.permissions |= parties_perm::Permissions::BAN_MEMBERS;
        }
        // The Members frame: the menu of Maks is open.
        PartySettingsPage::Members => admin.members.menu = Some(UserId(5)),
        // The Join codes frame: a code was just created.
        PartySettingsPage::JoinCodes => {
            admin.join_codes.created = Some(party_admin::new_join_code(
                7,
                ROLE_MEMBER,
                party_admin::FIXTURE_NEW_CODE,
            ));
        }
        PartySettingsPage::Overview
        | PartySettingsPage::Channels
        | PartySettingsPage::Bans
        | PartySettingsPage::AuditLog => {}
    }
    state
}

/// The fingerprint of the fixture's identity, as Settings shows it.
pub const FIXTURE_FINGERPRINT: &str = "5E:7A:91:C2:4D:3F:08:B1";

/// The recovery phrase of the fixture's identity, as the frames draw it.
pub const FIXTURE_PHRASE: [&str; PHRASE_WORDS] = [
    "amber", "vessel", "orbit", "meadow", "copper", "velvet", "island", "echo", "marble", "lunar",
    "gentle", "harbor",
];

/// The first run of the Glass design: "Create your identity", the key in
/// a passkey.
pub fn glass_welcome(pictures: &Pictures) -> ShellState {
    let mut state = glass_home(pictures);
    state.onboarding = Some(Onboarding::Create(CreateIdentity {
        name: "tuxick".to_owned(),
        picture: None,
        home: KeyHome::Passkey,
    }));
    state
}

/// "Restore your identity" as its frame draws it: the recovery phrase,
/// seven words in and the eighth being typed.
pub fn glass_restore(pictures: &Pictures) -> ShellState {
    let mut state = glass_welcome(pictures);
    state.onboarding = Some(Onboarding::Restore(RestoreIdentity {
        phrase: format!("{} ec", FIXTURE_PHRASE[..7].join(" ")),
        ..RestoreIdentity::new()
    }));
    state
}

/// "Save your recovery phrase" as its frame draws it: written down.
pub fn glass_backup(pictures: &Pictures) -> ShellState {
    let mut state = glass_welcome(pictures);
    state.onboarding = Some(Onboarding::Backup(BackupPhrase {
        words: FIXTURE_PHRASE.map(str::to_owned).to_vec(),
        written: true,
        in_passkey: false,
    }));
    state
}

/// The parties a new passkey is linked to, as its frame draws them.
pub(crate) fn passkey_links() -> Vec<PartyLinkLine> {
    [
        ("Night Shift", KeyLinkState::Linked),
        ("Cinema Sunday", KeyLinkState::Linked),
        ("Basement LAN", KeyLinkState::Linking),
        ("Old Guild", KeyLinkState::Later),
    ]
    .into_iter()
    .map(|(party, state)| PartyLinkLine {
        party: party.to_owned(),
        state,
    })
    .collect()
}

/// The passkey being asked for, as its frame draws it.
pub(crate) fn passkey_wait() -> KeyWait {
    KeyWait {
        kind: KeyKind::Passkey,
        title: msg::key_wait_unlock_passkey().to_owned(),
        line: "Windows Hello is asking for your face, fingerprint or PIN".to_owned(),
        note: "Needed once on this computer".to_owned(),
        another_key: true,
    }
}

/// The hardware key being asked for a touch, as its frame draws it.
pub(crate) fn hardware_key_wait() -> KeyWait {
    KeyWait {
        kind: KeyKind::HardwareKey,
        title: msg::key_wait_touch().to_owned(),
        line: "YubiKey 5C NFC is blinking".to_owned(),
        note: "Signing in to Night Shift".to_owned(),
        another_key: false,
    }
}

/// A picture that is always there, pictures folder or not: a low sun in
/// a night sky, wider than tall, so that a crop of it has something to
/// leave out.
pub fn sample_picture() -> Picture {
    Picture::from_bytes(include_bytes!("sample-picture.png").as_slice())
}

/// The size a PNG file says it has; a square for anything else, which a
/// fixture has no decoder for.
fn picture_size(picture: &Picture) -> (u32, u32) {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let bytes = &picture.bytes;
    let field = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|field| field.try_into().ok())
            .map(u32::from_be_bytes)
    };
    // The header chunk is the first one: its length and name, then the
    // width and the height.
    if bytes.starts_with(SIGNATURE)
        && bytes.get(12..16) == Some(b"IHDR".as_slice())
        && let (Some(width), Some(height)) = (field(16), field(20))
    {
        return (width, height);
    }
    (PictureCrop::SAVED_SIDE, PictureCrop::SAVED_SIDE)
}

/// The dialog that adjusts `source`, on the whole picture.
pub(crate) fn crop_of(source: Picture) -> PictureCrop {
    let size = picture_size(&source);
    PictureCrop::new(source, size)
}

/// The "Adjust your picture" dialog of the Glass design over the Profile
/// page: the user's picture, zoomed in a little.
pub fn glass_crop(pictures: &Pictures) -> ShellState {
    let mut state = glass_settings(pictures, SettingsPage::Profile);
    let source = state
        .me
        .avatar
        .picture
        .clone()
        .unwrap_or_else(sample_picture);
    state.crop = Some(crop_of(source).at(160, (0.5, 0.45)));
    state
}

/// One of the dialogs about keys of the Glass design over Home, by the
/// name of its frame: unlock, intro, linked, problem (a passkey), touch,
/// pin, name, no-key (a hardware key). `None` for another name.
pub fn glass_key_dialog(pictures: &Pictures, name: &str) -> Option<ShellState> {
    let dialog = match name {
        "unlock" => KeyDialog::Waiting(passkey_wait()),
        "intro" => KeyDialog::PasskeyIntro,
        "linked" => KeyDialog::PasskeyLinked(passkey_links()),
        "problem" => KeyDialog::Problem(KeyProblem::PASSKEY_UNSUPPORTED),
        "touch" => KeyDialog::Waiting(hardware_key_wait()),
        "pin" => KeyDialog::Pin(KeyPin {
            party: "Night Shift".to_owned(),
            pin: "482913".to_owned(),
            shown: false,
            attempts_left: 3,
        }),
        "name" => KeyDialog::NameHardwareKey(HardwareKeyName {
            name: "YubiKey 5C NFC".to_owned(),
        }),
        "no-key" => KeyDialog::Problem(KeyProblem::NO_HARDWARE_KEY),
        _ => return None,
    };
    let mut state = glass_home(pictures);
    state.key_dialog = Some(dialog);
    Some(state)
}

/// What the fixture can share: six windows and two screens. The dialog
/// opens on `tab`, with the window of the frame chosen.
pub(crate) fn share_picker(pictures: &Pictures, room: &str, tab: ShareKind) -> SharePicker {
    let source = |id, kind, title: &str, detail: &str, preview: Option<Picture>| ShareSource {
        id,
        kind,
        title: title.to_owned(),
        detail: detail.to_owned(),
        preview,
    };
    let window = ShareKind::Window;
    let sources = vec![
        source(1, window, "Orbit Browser", "Photo board", None),
        source(
            2,
            window,
            "Skyline Arena",
            "Full-screen game, 2560 \u{d7} 1440",
            pictures.load("graphite-scoreboard.png"),
        ),
        source(3, window, "Tern Editor", "parties, main.rs", None),
        source(4, window, "Relay Studio", "Preview", None),
        source(5, window, "Files", "Downloads", None),
        source(6, window, "Lumen Player", "Karaoke mix", None),
        // Screens by number, the main one first, as the engine lists them.
        source(
            7,
            ShareKind::Screen,
            "Screen 1",
            "2560 \u{d7} 1440, main",
            None,
        ),
        source(8, ShareKind::Screen, "Screen 2", "1920 \u{d7} 1080", None),
    ];
    let selected = match tab {
        ShareKind::Window => Some(2),
        ShareKind::Screen => Some(7),
    };
    SharePicker {
        room: room.to_owned(),
        tab,
        sources,
        withheld: false,
        selected,
        resolution: "1440p".to_owned(),
        frame_rate: msg::common_fps(60),
        codec: "Automatic (AV1)".to_owned(),
        share_audio: true,
        audio_scope: msg::share_sound_window().to_owned(),
        // As in the live window: the sound follows from what is shared, and
        // is no choice.
        audio_scope_fixed: true,
    }
}

/// The share dialog of the Glass design: the voice room with "Share your
/// screen" over it, on its windows.
pub fn glass_share(pictures: &Pictures) -> ShellState {
    let mut state = glass_room(pictures);
    state.share = Some(share_picker(pictures, "General", ShareKind::Window));
    state
}

/// What the window says without being asked, as the sheet of system states
/// of the Glass design draws it: the banner of a reconnect and the three
/// kinds of short notice.
pub fn glass_notices(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    state.reconnecting = Some(Reconnecting {
        party: "Night Shift".to_owned(),
        attempt: 2,
        next_try: msg::in_seconds(4),
        rejoin: Some("General".to_owned()),
    });
    let toast = |id, kind, text: &str| Toast {
        id,
        kind,
        text: text.to_owned(),
    };
    state.toasts = vec![
        toast(1, ToastKind::Done, msg::copied_join_code()),
        toast(
            2,
            ToastKind::Member(Avatar::monogram("Nadia")),
            "Nadia joined with your join code",
        ),
        toast(3, ToastKind::Failed, "Could not reach night.example.org"),
    ];
    state
}

/// The address of the party the fixture's join flow ends in.
pub(crate) const FIXTURE_PARTY_ADDRESS: &str = "night.example.org:7800";

/// The check of a party the client has not connected to before.
pub(crate) fn first_contact(address: String, matches_link: bool) -> TrustDialog {
    TrustDialog {
        party_name: "Night Shift".to_owned(),
        address,
        kind: TrustKind::FirstContact {
            fingerprint: "71:08:BB:6E:20:91:4F:3A".to_owned(),
            matches_link,
            remember: true,
        },
    }
}

/// The first form of the key check in the Glass design: Home with "Check
/// the key of Night Shift" over it, the key matching the invite link.
pub fn glass_trust(pictures: &Pictures) -> ShellState {
    let mut state = glass_home(pictures);
    state.trust = Some(first_contact(FIXTURE_PARTY_ADDRESS.to_owned(), true));
    state
}

/// The second form: a party the client knows presents another key.
pub fn glass_key_changed(pictures: &Pictures) -> ShellState {
    let mut state = glass_home(pictures);
    state.trust = Some(TrustDialog {
        party_name: "Night Shift".to_owned(),
        address: FIXTURE_PARTY_ADDRESS.to_owned(),
        kind: TrustKind::KeyChanged {
            known: "71:08:BB:6E:20:91:4F:3A".to_owned(),
            trusted_since: msg::date(14, 3, 2026),
            presented: "C4:1D:07:E2:9A:55:B0:6F".to_owned(),
        },
    });
    state
}

/// The join dialog of the Glass design: Home with the dialog over it, a
/// join code pasted, what it holds read from it, and the party's answer.
pub fn glass_join(pictures: &Pictures) -> ShellState {
    let mut state = glass_home(pictures);
    state.join = Some(JoinDialog {
        code: FIXTURE_JOIN_CODE.to_owned(),
        holds: JoinHolds::Party {
            address: FIXTURE_PARTY_ADDRESS.to_owned(),
            admits: true,
        },
        // The party is one the client has pinned: its key signed the
        // answer.
        server: JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: Some(12),
            needs_code: false,
        },
        name: "tuxick".to_owned(),
        error: None,
    });
    state
}

fn party_card(
    id: PartyId,
    name: &str,
    icon: PartyIcon,
    address: &str,
    link: PartyLink,
) -> PartyCard {
    PartyCard {
        id,
        name: name.to_owned(),
        icon,
        picture: None,
        address: address.to_owned(),
        locked: false,
        link,
        rooms: Vec::new(),
    }
}

fn party_tab(id: PartyId, name: &str, icon: PartyIcon, reachable: bool) -> PartyTab {
    PartyTab {
        id,
        name: name.to_owned(),
        icon,
        picture: None,
        reachable,
    }
}

fn text_channel(id: ChannelId, name: &str, unread: bool) -> TextChannel {
    TextChannel {
        id,
        name: name.to_owned(),
        unread,
        mentions: 0,
    }
}

fn message(id: u64, author: &str, avatar: &Avatar, time: &str, text: &str) -> Message {
    Message {
        id: MessageId(id),
        author: author.to_owned(),
        avatar: avatar.clone(),
        time: time.to_owned(),
        text: text.to_owned(),
        reply_to: None,
        attachments: Vec::new(),
        reactions: Vec::new(),
        // The user of the fixture is tuxick.
        mine: author == "tuxick",
        edited: false,
        pinned: false,
        delivery: Delivery::Sent,
        failure: String::new(),
        mentions_me: false,
    }
}

fn clips_chat(
    pictures: &Pictures,
    ice_troll: &Avatar,
    ivan: &Avatar,
    sara: &Avatar,
    maks: &Avatar,
    maya: &Avatar,
) -> Chat {
    let scoreboard = "Final scoreboard from last night. The 1v3 at the end still makes no sense.";
    let items = vec![
        ChatItem::DayDivider(msg::day_today().to_owned()),
        ChatItem::from(Message {
            pinned: true,
            attachments: vec![Attachment::Image {
                id: ATTACHMENT_SCOREBOARD,
                name: "scoreboard-final.png".to_owned(),
                size: "1.4 MB".to_owned(),
                picture: pictures.load("graphite-scoreboard.png"),
                download: Transfer::Idle,
            }],
            ..message(1, "IceTroll", ice_troll, "18:41", scoreboard)
        }),
        ChatItem::from(Message {
            reply_to: Some(ReplyReference {
                author: "IceTroll".to_owned(),
                avatar: ice_troll.clone(),
                excerpt: scoreboard.to_owned(),
            }),
            pinned: true,
            attachments: vec![Attachment::File {
                id: ATTACHMENT_CAPTURE,
                name: "capture-1440p60-av1.json".to_owned(),
                size: "4.2 KB".to_owned(),
                download: Transfer::Idle,
                kind: FileKind::Code,
                can_show: false,
            }],
            ..message(
                2,
                "ivan",
                ivan,
                "18:43",
                "Recorded the whole thing. These are the capture settings I used for 1440p at 60 fps.",
            )
        }),
        ChatItem::from(Message {
            reactions: vec![
                Reaction {
                    emoji: Reaction::THUMBS_UP.to_owned(),
                    count: 4,
                    mine: true,
                },
                Reaction {
                    emoji: Reaction::FIRE.to_owned(),
                    count: 2,
                    mine: false,
                },
            ],
            ..message(
                MESSAGE_SARA.0,
                "Sara",
                sara,
                "18:44",
                "Pinned both so they do not get buried. Keep them coming.",
            )
        }),
        ChatItem::System(SystemLine {
            parts: vec![
                SystemPart::Name("Nadia".to_owned()),
                SystemPart::Text("joined with a join code from".to_owned()),
                SystemPart::Name("Sara".to_owned()),
            ],
            time: "19:02".to_owned(),
        }),
        ChatItem::NewMessages,
        ChatItem::from(message(
            4,
            "Maks",
            maks,
            "21:14",
            "Welcome, Nadia. Voice is in General whenever you want to drop in.",
        )),
        ChatItem::from(message(
            5,
            "Maya",
            maya,
            "21:16",
            "Adding the map callouts here too, so everything lives in one place.",
        )),
    ];
    Chat {
        // The user owns the party: every message is theirs to pin or
        // delete.
        can_moderate: true,
        has_older: true,
        ..Chat::new(
            CHANNEL_CLIPS,
            "clips-and-links",
            "Clips, screenshots and links worth keeping.",
            items,
        )
    }
}

/// The chats of the channels the design does not draw: short, so that
/// selecting a channel visibly changes the chat panel.
fn other_chat(channel: &TextChannel) -> Chat {
    let (topic, line) = match channel.id {
        CHANNEL_GENERAL => (
            "Everything that has no better place.",
            "Server restart went fine, everyone is back.",
        ),
        CHANNEL_OFF_TOPIC => (
            "Anything goes, within reason.",
            "Who left the kettle on again?",
        ),
        _ => ("", "Nothing here yet."),
    };
    Chat {
        can_moderate: true,
        ..Chat::new(
            channel.id,
            &channel.name,
            topic,
            vec![
                ChatItem::DayDivider(msg::day_today().to_owned()),
                ChatItem::from(message(
                    100 + channel.id.0,
                    "Sara",
                    &Avatar::monogram("Sara"),
                    "17:20",
                    line,
                )),
            ],
        )
    }
}

/// A name of 64 characters, the longest a party admits, in one word: it
/// cannot wrap. Every second one is Cyrillic, so that both scripts are
/// laid out.
fn long_name(index: usize) -> String {
    let word = if index.is_multiple_of(2) {
        "Maximilian-Alexander-von-Hohenzollern-Sigmaringen-zu-Rechberg"
    } else {
        "\u{41a}\u{43e}\u{43d}\u{441}\u{442}\u{430}\u{43d}\u{442}\u{438}\u{43d}-\u{410}\u{43b}\u{435}\u{43a}\u{441}\u{430}\u{43d}\u{434}\u{440}\u{43e}\u{432}\u{438}\u{447}-\u{412}\u{43e}\u{441}\u{43a}\u{440}\u{435}\u{441}\u{435}\u{43d}\u{441}\u{43a}\u{438}\u{439}-\u{41c}\u{43b}\u{430}\u{434}\u{448}\u{438}\u{439}"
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
    const PARTY: &str = "Donaudampfschifffahrtsgesellschaft \u{2013} \u{41d}\u{43e}\u{447}\u{43d}\u{430}\u{44f} \u{441}\u{43c}\u{435}\u{43d}\u{430} der Kapit\u{e4}ne";
    const TOPIC: &str = "Besprechung der Geschwindigkeitsbegrenzungen und Rechtsschutzversicherungsgesellschaften, \u{431}\u{435}\u{437} \u{43f}\u{43e}\u{432}\u{435}\u{441}\u{442}\u{43a}\u{438} \u{434}\u{43d}\u{44f}";
    let mut next = 0;
    let mut name = || {
        next += 1;
        long_name(next)
    };
    state.party.name = PARTY.to_owned();
    state.party_admin.name = PARTY.to_owned();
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
