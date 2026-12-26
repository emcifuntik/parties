//! What `--open` and the step `open:` show: the dialogs, menus and cards the
//! example can start with.

use std::path::Path;

use parties_ui::{
    Command, ShellModel,
    commands::AdminCommand,
    fixtures::{self, MESSAGE_SARA, Pictures, ROOM_LATE_NIGHT},
    model::{AdminChannel, AppSwitch, ListField, Pasted, StreamSource, Unseen, UserId},
};

use crate::usage;

#[path = "open/viewer.rs"]
mod viewer;

/// The design's pictures: files Pencil generated into the repository's
/// `images/` folder. Without them the fixture falls back to monograms.
pub fn pictures() -> Pictures {
    Pictures::from_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../images"))
}

/// Opens what `--open` names, the way a person would: with commands.
pub fn open_at_start(model: &ShellModel, what: &str) {
    let typed = |name: &str| model.prompt_name_signal().set(name.to_owned());
    match what {
        "party-menu" => model.dispatch(Command::TogglePartyMenu),
        "create-room" => {
            model.dispatch(Command::AskCreateChannel { voice: true });
            typed("Strategy");
        }
        "create-channel" => {
            model.dispatch(Command::AskCreateChannel { voice: false });
            typed("strategy-notes");
        }
        "rename" => model.dispatch(Command::AskRenameChannel(AdminChannel::Voice(
            ROOM_LATE_NIGHT,
        ))),
        // The dialog that asks about a new code, and the code it made.
        "join-code-ask" => model.dispatch(Command::CreatePartyJoinCode),
        "join-code" => {
            model.dispatch(Command::CreatePartyJoinCode);
            model.dispatch(Command::AcceptPrompt);
        }
        "profile" => model.dispatch(Command::ToggleProfileCard(UserId(2))),
        // The room while members share music, and the card of one of them.
        "music" => model.apply(fixtures::glass_music(&pictures())),
        "music-card" => {
            model.apply(fixtures::glass_music(&pictures()));
            model.dispatch(Command::ToggleProfileCard(UserId(2)));
        }
        // "people-3", "people-12-music": the room with so many people in it.
        people if people.starts_with("people-") => {
            let (count, music) = match people["people-".len()..].split_once('-') {
                Some((count, "music")) => (count, true),
                Some(_) => ("", false),
                None => (&people["people-".len()..], false),
            };
            match count.parse() {
                Ok(count) => model.apply(fixtures::glass_people(&pictures(), count, music)),
                Err(_) => usage("--open people-<count> or people-<count>-music"),
            }
        }
        // A chat whose messages hold links.
        "links" => model.apply(fixtures::glass_links(&pictures())),
        // "strip-3-2", "strip-3-2-popped": a stream that is watched over a
        // strip of three streams and two people.
        strip if strip.starts_with("strip-") => {
            let mut parts = strip["strip-".len()..].split('-');
            let mut count = || parts.next()?.parse().ok();
            let (Some(streams), Some(people)) = (count(), count()) else {
                usage("--open strip-<streams>-<people> or strip-<streams>-<people>-popped");
            };
            let mut state = fixtures::glass_strip(&pictures(), streams, people);
            if let (Some("popped"), Some(view)) = (parts.next(), &mut state.stream_view) {
                view.popped_out = true;
            }
            model.apply(state);
        }
        // Members of whom nothing is told under their names.
        "quiet-members" => model.apply(fixtures::glass_quiet_members(&pictures())),
        "channel-menu" => model.dispatch(Command::OpenChannelMenu(AdminChannel::Voice(
            ROOM_LATE_NIGHT,
        ))),
        "kick" => model.dispatch(Command::Admin(AdminCommand::KickMember(UserId(5)))),
        // The join dialog as Home's button opens it: its field empty.
        "join" => model.dispatch(Command::JoinWithCode),
        "crop" => {
            model.dispatch(Command::ChangePicture);
            model.crop_zoom_signal().set(160);
            model.crop_center_signal().set((0.5, 0.45));
        }
        "phrase" => model.dispatch(Command::ShowRecoveryPhrase),
        // The link of the code the Join codes page just created.
        "qr" => model.dispatch(Command::Admin(AdminCommand::ShowJoinQr)),
        "list" => model.dispatch(Command::OpenList(ListField::InputDevice)),
        "pick-holder" => model.dispatch(Command::Admin(AdminCommand::AddRoleHolder)),
        "pick-roles" => model.dispatch(Command::Admin(AdminCommand::ChangeMemberRoles(UserId(4)))),
        "nickname" => model.dispatch(Command::Admin(AdminCommand::ChangeMemberNickname(UserId(
            4,
        )))),
        // "newest-quiet", "newest-some", "newest-12": the button down to the
        // newest message, and what it says.
        newest if newest.starts_with("newest-") => {
            let unseen = match &newest["newest-".len()..] {
                "quiet" => Unseen::Nothing,
                "some" => Unseen::Unknown,
                count => count.parse().map(Unseen::Count).unwrap_or_else(|_| {
                    usage("--open newest-quiet, newest-some or newest-<count>")
                }),
            };
            model.apply(fixtures::glass_chat_behind(&pictures(), unseen));
        }
        "message-menu" => model.dispatch(Command::OpenMessageMenu(MESSAGE_SARA)),
        "pinned" => model.dispatch(Command::TogglePinned),
        "search" => {
            model.dispatch(Command::ToggleSearch);
            model.chat_search_signal().set("the".to_owned());
            model.dispatch(Command::RunSearch);
        }
        // The composer answering a message, with two files attached.
        "reply" => {
            model.dispatch(Command::ReplyTo(MESSAGE_SARA));
            model.dispatch(Command::AttachFile);
            model.dispatch(Command::AttachFile);
            model
                .draft_signal()
                .set("Both are in the pins now".to_owned());
        }
        // The card of the stream the user watches: ivan's screen.
        "diagnostics" => {
            model.dispatch(Command::WatchStream(UserId(4), StreamSource::Screen));
            model.dispatch(Command::SetStreamDiagnostics(true));
        }
        // The card of the user's own screen share, over the tiles.
        "share-diagnostics" => {
            let mut now = model.snapshot();
            fixtures::diagnostics::open_share(&mut now);
            model.apply(now);
        }
        // Ten files on the message being written: as many as it takes.
        "ten-files" => {
            let files = (1..=10).map(|n| format!("Match report {n}.pdf").into());
            model.dispatch(Command::AttachPasted(Pasted::Files(files.collect())));
        }
        // The overlay, as the switch of the App page and the hotkey show it.
        "overlay" => model.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true)),
        // The App page with the sound "Off", and of a user who asked not to
        // be disturbed.
        "sound-off" => model.apply(fixtures::app::with_sound_off(model.snapshot())),
        "do-not-disturb" => model.apply(fixtures::app::with_do_not_disturb(model.snapshot())),
        // "key-unlock", "key-pin" and the others: a dialog about a key.
        key if key.starts_with("key-") => {
            let name = &key["key-".len()..];
            match fixtures::glass_key_dialog(&Pictures::none(), name) {
                Some(state) => {
                    let mut now = model.snapshot();
                    now.key_dialog = state.key_dialog;
                    model.apply(now);
                }
                None => usage(&format!("unknown dialog about a key: {name}")),
            }
        }
        other if fixtures::app::show_updates(model, other) => {}
        other if viewer::open(model, other) => {}
        other => usage(&format!(
            "unknown --open {other}: use party-menu, channel-menu, profile, create-room, create-channel, rename, \
             join-code-ask, join-code, kick, join, crop, phrase, qr, list, pick-holder, pick-roles, nickname, \
             message-menu, picture-menu[-corner], viewer[-<state>], music, music-card, people-<count>, \
             people-<count>-music, strip-<streams>-<people>[-popped], quiet-members, newest-<count>, newest-quiet, \
             newest-some, pinned, search, reply, ten-files, diagnostics, \
             share-diagnostics, overlay, sound-off, do-not-disturb or key-<name>"
        )),
    }
}
