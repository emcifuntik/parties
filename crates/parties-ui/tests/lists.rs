//! Headless tests of the lists behind the fields of Settings.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::{self, Pictures, ROLE_MEMBER},
    model::{
        JoinPolicy, ListField, NewJoinCode, OpenList, PartySettingsPage, Prompt, SettingsPage,
        ShellState,
    },
};

/// The fields of the pages of Settings.
const SETTINGS_FIELDS: [ListField; 8] = [
    ListField::InputDevice,
    ListField::OutputDevice,
    ListField::Camera,
    ListField::CameraResolution,
    ListField::CameraFrameRate,
    ListField::ShareResolution,
    ListField::ShareFrameRate,
    ListField::NotificationSound,
];

fn open(shell: &Harness) -> Option<OpenList> {
    shell.model.snapshot().open_list
}

/// The value the field `field` shows.
fn value(state: &ShellState, field: ListField) -> &str {
    match field {
        ListField::InputDevice => &state.voice.input_device,
        ListField::OutputDevice => &state.voice.output_device,
        ListField::Camera => &state.video.camera,
        ListField::CameraResolution => &state.video.camera_resolution,
        ListField::CameraFrameRate => &state.video.camera_frame_rate,
        ListField::ShareResolution => &state.video.share_resolution,
        ListField::ShareFrameRate => &state.video.share_frame_rate,
        ListField::NotificationSound => &state.app.notification_sound,
        other => panic!("{other:?} is not a field of Settings"),
    }
}

#[test]
fn a_press_on_a_field_hangs_its_list_under_it() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert!(!shell.exists("list-popup"));
    shell.click("voice-input-device");

    let list = open(&shell).expect("the list of microphones");
    assert_eq!(list.field, ListField::InputDevice);
    assert_eq!(list.options.len(), 4);
    let selected: Vec<_> = list
        .options
        .iter()
        .filter(|option| option.selected)
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(selected, ["Microphone (fifine SC3)"]);

    // As wide as the field, 4 px under it, a row for each choice.
    let field = shell.bounds("voice-input-device");
    let popup = shell.bounds("list-popup");
    assert!(close(popup.0, field.0), "{} is not {}", popup.0, field.0);
    assert!(close(popup.2, field.2), "{} is not {}", popup.2, field.2);
    assert!(close(popup.1, field.1 + field.3 + 4.0));
    assert!(close(popup.3, 4.0 * 32.0 + 12.0));
    for index in 0..4 {
        let row = shell.bounds(&format!("list-option-{index}"));
        assert!(close(row.1, popup.1 + 6.0 + index as f32 * 32.0));
        assert_eq!(
            shell.has_class(&format!("list-option-{index}"), "selected"),
            index == 1
        );
    }
    assert_eq!(shell.text("list-option-0-label"), "Default device");
}

#[test]
fn a_choice_becomes_the_value_of_the_field() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    shell.click("voice-output-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    shell.click("list-option-2");

    let state = shell.model.snapshot();
    assert_eq!(state.open_list, None);
    assert_eq!(state.voice.output_device, "Headphones (Arctis Nova 7)");
    // The other field keeps its value.
    assert_eq!(state.voice.input_device, "Microphone (fifine SC3)");

    // The next time the list opens, the new value is the marked one.
    shell.click("voice-output-device");
    let list = open(&shell).expect("the list again");
    assert!(list.options[2].selected && !list.options[1].selected);
}

#[test]
fn a_press_elsewhere_closes_the_list_and_chooses_nothing() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    let before = shell.model.snapshot().voice;
    shell.click("voice-input-device");
    assert!(open(&shell).is_some());

    shell.tree.mouse_down(700.0, 860.0, MouseButton::Left);
    shell.tree.mouse_up(700.0, 860.0, MouseButton::Left);
    shell.pass();
    assert_eq!(open(&shell), None);
    assert_eq!(shell.model.snapshot().voice, before);

    // A choice that is not on the list chooses nothing either.
    shell.click("voice-input-device");
    shell.model.dispatch(Command::ChooseListOption(40));
    assert_eq!(open(&shell), None);
    assert_eq!(shell.model.snapshot().voice, before);
}

#[test]
fn one_list_is_open_at_a_time() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    shell
        .model
        .dispatch(Command::OpenList(ListField::InputDevice));
    shell
        .model
        .dispatch(Command::OpenList(ListField::OutputDevice));
    shell.pass();
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    // Under this field the window has no room for the list: it hangs
    // above it instead, the same 4 px away.
    let field = shell.bounds("voice-output-device");
    let popup = shell.bounds("list-popup");
    assert!(field.1 + field.3 + 4.0 + popup.3 > common::HEIGHT as f32);
    assert!(close(popup.0, field.0));
    assert!(close(popup.1 + popup.3 + 4.0, field.1));

    // A list closes with the menus.
    shell.model.dispatch(Command::CloseMenus);
    assert_eq!(open(&shell), None);
}

/// Every choice of the open list is drawn whole: its words end inside its
/// row with the padding to spare, and its row inside the list.
fn reads_whole(shell: &mut Harness, list: &OpenList) {
    let popup = shell.bounds("list-popup");
    for index in 0..list.options.len().min(8) {
        let row = shell.bounds(&format!("list-option-{index}"));
        let label = shell.bounds(&format!("list-option-{index}-label"));
        let words = &list.options[index].label;
        assert!(
            label.0 >= row.0 + 8.0 - 0.01 && label.0 + label.2 <= row.0 + row.2 - 8.0 + 0.01,
            "{words}: the words at {label:?} leave the row at {row:?}"
        );
        assert!(
            row.0 >= popup.0 + 6.0 - 0.01 && row.0 + row.2 <= popup.0 + popup.2 - 6.0 + 0.01,
            "{words}: the row at {row:?} leaves the list at {popup:?}"
        );
    }
}

/// The owner's report: a second press on an open list did not close it.
#[test]
fn a_second_press_on_a_field_closes_its_list() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    let before = shell.model.snapshot().voice;
    shell.click("voice-input-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::InputDevice)
    );
    assert!(shell.exists("list-popup"));

    shell.click("voice-input-device");
    assert_eq!(open(&shell), None, "the second press closes the list");
    assert!(!shell.exists("list-popup"));
    assert_eq!(shell.model.snapshot().voice, before, "and chooses nothing");

    // The third opens it again, and so on.
    shell.click("voice-input-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::InputDevice)
    );
    assert!(shell.exists("list-popup"));
    shell.click("voice-input-device");
    assert_eq!(open(&shell), None);

    // A press on another field while a list is open opens the list of
    // that field in the same press, as one menu of a menu bar follows
    // another: the first list closes and chooses nothing.
    shell.click("voice-input-device");
    shell.click("voice-output-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    assert_eq!(shell.model.snapshot().voice, before);
    // And back, and to a third.
    shell.click("voice-input-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::InputDevice)
    );
    shell.click("voice-output-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    // A press on anything that is not a field still only closes the
    // list: the press is not a press on what lies under it.
    shell.click("settings-title");
    assert_eq!(open(&shell), None);
    shell.click("voice-output-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    shell.click("voice-output-device");
    assert_eq!(open(&shell), None);
    assert!(!shell.exists("list-popup"));
}

#[test]
fn escape_closes_the_list_and_chooses_nothing() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    let before = shell.model.snapshot().voice;
    shell.click("voice-input-device");
    assert!(open(&shell).is_some());

    shell.tree.key_down(
        "Escape".to_owned(),
        "Escape".to_owned(),
        false,
        false,
        false,
    );
    shell.pass();
    assert_eq!(open(&shell), None);
    assert!(!shell.exists("list-popup"));
    assert_eq!(shell.model.snapshot().voice, before);
    // The field opens its list again afterwards.
    shell.click("voice-input-device");
    assert!(open(&shell).is_some());
}

/// The owner's report: "120 fps (your roles allo" in a list as narrow as
/// its field. A list is as wide as its longest choice needs, and never
/// narrower than its field.
#[test]
fn a_list_is_as_wide_as_its_longest_choice_and_no_narrower_than_its_field() {
    for (page, id, longest) in [
        // A wide field: the list keeps the width of the field.
        (
            SettingsPage::VoiceAndAudio,
            "voice-input-device",
            "Microphone (a name that is long)",
        ),
        // Narrow fields at the right edge of the window: the list grows,
        // and stays inside the window.
        (
            SettingsPage::VideoAndSharing,
            "video-share-frame-rate",
            "120 fps (your roles allow 60)",
        ),
        (
            SettingsPage::Storage,
            "storage-picture-limit",
            "A limit that takes many words to say, and then some more",
        ),
    ] {
        let mut shell = Harness::settings(page);
        shell.click(id);
        let field = shell.bounds(id);
        let short = shell.bounds("list-popup");
        assert!(close(short.2, field.2), "{id}: as wide as its field");

        // The same list with a choice that is longer than the field.
        let mut state = shell.model.snapshot();
        let list = state.open_list.as_mut().expect("the list is open");
        list.options[1].label = longest.to_owned();
        let list = list.clone();
        shell.model.apply(state);
        shell.pass();

        let popup = shell.bounds("list-popup");
        assert!(popup.2 > field.2 - 0.01, "{id}: no narrower than its field");
        assert!(
            popup.0 >= 0.0 && popup.0 + popup.2 <= common::WIDTH as f32 + 0.01,
            "{id}: the list at {popup:?} leaves the window"
        );
        reads_whole(&mut shell, &list);
        // The mark of the choice in use has its room in every row: the
        // list is as wide whichever choice is in use.
        let mut state = shell.model.snapshot();
        let list = state.open_list.as_mut().expect("the list is open");
        for (index, option) in list.options.iter_mut().enumerate() {
            option.selected = index == 1;
        }
        shell.model.apply(state);
        shell.pass();
        assert!(close(shell.bounds("list-popup").2, popup.2), "{id}");
    }
}

/// A list of more choices than it shows scrolls, and is as wide as the
/// longest of all of them.
#[test]
fn a_list_that_scrolls_is_as_wide_as_its_longest_choice() {
    let mut shell = Harness::settings(SettingsPage::Storage);
    shell.click("storage-picture-limit");
    let field = shell.bounds("storage-picture-limit");
    let mut state = shell.model.snapshot();
    let list = state.open_list.as_mut().expect("the list is open");
    let mut options = list.options.clone();
    options.extend(list.options.clone());
    assert!(options.len() > 8);
    options[10].label = "The longest of them all, far down the list".to_owned();
    list.options = options;
    let list = list.clone();
    shell.model.apply(state);
    shell.pass();

    let popup = shell.bounds("list-popup");
    assert!(close(popup.3, 8.0 * 32.0 + 12.0), "eight rows are shown");
    assert!(popup.2 > field.2 + 100.0, "{popup:?}");
    reads_whole(&mut shell, &list);
    let far = shell.bounds("list-option-10");
    let label = shell.bounds("list-option-10-label");
    assert!(label.0 + label.2 <= far.0 + far.2 - 8.0 + 0.01);
    assert!(far.0 + far.2 <= popup.0 + popup.2 - 6.0 + 0.01);
}

#[test]
fn every_field_lists_its_value_among_its_choices() {
    let shell = Harness::settings(SettingsPage::VoiceAndAudio);
    for field in SETTINGS_FIELDS {
        shell.model.dispatch(Command::OpenList(field));
        let state = shell.model.snapshot();
        let list = state.open_list.clone().expect("a list for every field");
        assert_eq!(list.field, field);
        let marked: Vec<_> = list
            .options
            .iter()
            .filter(|option| option.selected)
            .collect();
        assert_eq!(marked.len(), 1, "{field:?} marks one choice");
        assert_eq!(marked[0].label, value(&state, field), "{field:?}");

        // The last choice of the list becomes the value.
        let last = list.options.len() - 1;
        shell.model.dispatch(Command::ChooseListOption(last));
        let state = shell.model.snapshot();
        assert_eq!(value(&state, field), list.options[last].label, "{field:?}");
    }
}

#[test]
fn the_fields_of_the_other_pages_open_their_lists() {
    for (page, fields) in [
        (
            SettingsPage::VideoAndSharing,
            vec![
                ("video-camera", ListField::Camera),
                ("video-camera-resolution", ListField::CameraResolution),
                ("video-camera-frame-rate", ListField::CameraFrameRate),
                ("video-share-resolution", ListField::ShareResolution),
                ("video-share-frame-rate", ListField::ShareFrameRate),
            ],
        ),
        (
            SettingsPage::AppAndNotifications,
            vec![("app-sound", ListField::NotificationSound)],
        ),
    ] {
        for (id, field) in fields {
            let mut shell = Harness::settings(page);
            shell.click(id);
            assert_eq!(open(&shell).map(|list| list.field), Some(field), "{id}");
            let anchor = shell.bounds(id);
            let popup = shell.bounds("list-popup");
            assert!(close(popup.2, anchor.2), "{id}: as wide as its field");
            assert!(close(popup.0, anchor.0), "{id}: under its field");
        }
    }
}

/// Opens the list of the field with `id`, checks that it is the list of
/// `field` with the value in use marked, and takes the choice at `index`.
/// Gives the label that was chosen.
fn choose(shell: &mut Harness, id: &str, field: ListField, index: usize) -> String {
    shell.click(id);
    let list = open(shell).unwrap_or_else(|| panic!("{id} opens no list"));
    assert_eq!(list.field, field, "{id}");
    assert_eq!(
        list.options.iter().filter(|option| option.selected).count(),
        1,
        "{id} marks the value in use"
    );
    // The list hangs from its field, below or above it, and is as wide
    // as the field or as its longest choice needs.
    let anchor = shell.bounds(id);
    let popup = shell.bounds("list-popup");
    assert!(
        close(popup.0, anchor.0) && popup.2 > anchor.2 - 0.01,
        "{id}"
    );
    reads_whole(shell, &list);
    assert!(
        close(popup.1, anchor.1 + anchor.3 + 4.0) || close(popup.1 + popup.3 + 4.0, anchor.1),
        "{id}: the list is at {popup:?}, the field at {anchor:?}"
    );
    shell.click(&format!("list-option-{index}"));
    assert_eq!(open(shell), None, "{id}: a choice closes the list");
    list.options[index].label.clone()
}

#[test]
fn the_overview_of_a_party_chooses_who_joins_and_where_they_land() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    assert_eq!(
        shell.model.snapshot().party_admin.join_policy,
        JoinPolicy::JoinCode
    );
    let chosen = choose(&mut shell, "party-join-policy", ListField::JoinPolicy, 0);
    assert_eq!(chosen, JoinPolicy::Open.label());
    assert_eq!(
        shell.model.snapshot().party_admin.join_policy,
        JoinPolicy::Open
    );

    // The text channels of the party are where it says who joined.
    let rooms: Vec<_> = shell
        .model
        .snapshot()
        .text_channels
        .iter()
        .map(|channel| channel.name.clone())
        .collect();
    let chosen = choose(
        &mut shell,
        "party-default-channel",
        ListField::DefaultChannel,
        rooms.len() - 1,
    );
    assert_eq!(Some(&chosen), rooms.last());
    assert_eq!(shell.model.snapshot().party_admin.default_channel, chosen);
}

#[test]
fn the_channels_page_chooses_the_limit_of_a_room() {
    let mut shell = Harness::party_settings(PartySettingsPage::Channels);
    // A channel has no voice bitrate of its own in the protocol, so the
    // page draws no list for one.
    assert!(!shell.exists("admin-channel-bitrate"));
    let limit = choose(
        &mut shell,
        "admin-channel-limit",
        ListField::ChannelUserLimit,
        3,
    );
    let channels = shell.model.snapshot().party_admin.channels;
    assert_eq!(limit.as_str(), "10");
    assert_eq!(channels.user_limit, limit);
}

#[test]
fn the_join_codes_page_chooses_its_limit_and_what_a_new_code_gives() {
    let mut shell = Harness::party_settings(PartySettingsPage::JoinCodes);
    // Whoever makes a code chooses how long it lives, in the dialog: the
    // page has no second lifetime that nothing would read.
    assert!(!shell.exists("codes-default-expiry"));
    let per_member = choose(&mut shell, "codes-per-member", ListField::CodesPerMember, 0);
    let codes = shell.model.snapshot().party_admin.join_codes;
    assert_eq!(per_member.as_str(), "1 code");
    assert_eq!(codes.unused_per_member, per_member);

    // A code that was made is shown as it was made: its lists do not open.
    if codes.created.as_ref().is_some_and(NewJoinCode::is_made) {
        shell.click("new-code-role");
        assert_eq!(open(&shell), None, "a made code has no list");
    }

    // A new code is asked about first: its role and how long it lives.
    shell
        .model
        .dispatch(Command::Admin(AdminCommand::CreateJoinCode));
    shell.pass();
    let created = |shell: &Harness| {
        shell
            .model
            .snapshot()
            .party_admin
            .join_codes
            .created
            .expect("the panel of a new code")
    };
    assert!(!created(&shell).is_made());
    let before = created(&shell).role;
    let role = choose(&mut shell, "new-code-role", ListField::NewCodeRole, 0);
    let after = created(&shell);
    assert_ne!(after.role, before, "{role} is another role");
    let lifetime = choose(&mut shell, "new-code-expires", ListField::NewCodeExpires, 2);
    assert_eq!(lifetime, "7 days");
    assert_eq!(created(&shell).expires, lifetime);
    assert!(!created(&shell).is_made(), "nothing is made by a choice");

    // "Create code" makes it with what was chosen.
    shell.click("new-code-make");
    let after = created(&shell);
    assert!(after.is_made());
    assert_ne!(after.role, before);
    assert_eq!(after.expires, "7 days");
    assert_eq!(after.validity, "Works once, within 7 days.");
}

#[test]
fn the_small_dialogs_open_their_lists_over_themselves() {
    let mut shell = Harness::new();
    shell
        .model
        .dispatch(Command::AskCreateChannel { voice: true });
    shell.pass();
    let limit = choose(
        &mut shell,
        "prompt-user-limit",
        ListField::NewRoomUserLimit,
        2,
    );
    let Some(Prompt::CreateChannel(create)) = shell.model.snapshot().prompt else {
        panic!("the dialog stays open under its list");
    };
    assert_eq!(create.user_limit, limit);
    shell.model.dispatch(Command::CancelPrompt);

    shell.model.dispatch(Command::CreatePartyJoinCode);
    shell.pass();
    let code = |shell: &Harness| match shell.model.snapshot().prompt {
        Some(Prompt::JoinCode(code)) => code,
        other => panic!("the join code dialog is open, not {other:?}"),
    };
    let before = code(&shell);
    assert!(!before.is_made(), "the dialog asks first");
    assert_eq!(before.role, ROLE_MEMBER);
    choose(&mut shell, "prompt-code-role", ListField::PromptCodeRole, 0);
    assert_ne!(code(&shell).role, before.role);
    let lifetime = choose(
        &mut shell,
        "prompt-code-expires",
        ListField::PromptCodeExpires,
        0,
    );
    assert_eq!(code(&shell).expires, lifetime);
    assert!(!code(&shell).is_made(), "nothing is made by a choice");

    // "Create code" makes it with what was chosen; then the lists are shut.
    shell.click("prompt-accept");
    let made = code(&shell);
    assert!(made.is_made());
    assert_eq!(made.expires, lifetime);
    assert_ne!(made.role, before.role);
    shell.click("prompt-code-role");
    assert_eq!(open(&shell), None, "a made code has no list");
}

#[test]
fn share_your_screen_chooses_how_the_share_goes_out() {
    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    let resolution = choose(
        &mut shell,
        "share-resolution",
        ListField::PickerResolution,
        2,
    );
    let frame_rate = choose(
        &mut shell,
        "share-frame-rate",
        ListField::PickerFrameRate,
        1,
    );
    let codec = choose(&mut shell, "share-codec", ListField::PickerCodec, 3);
    let share = shell.model.snapshot().share.expect("the dialog is open");
    assert_eq!(
        (share.resolution, share.frame_rate, share.codec),
        (resolution, frame_rate, codec)
    );

    // Whose sound a share carries is no choice: it follows from what is
    // shared, and the dialog says it in a line that opens nothing, with
    // the sound shared or not.
    for with_audio in [true, false] {
        shell.model.dispatch(Command::SetShareWithAudio(with_audio));
        shell.pass();
        shell.click("share-audio-scope");
        assert_eq!(open(&shell), None, "sound shared: {with_audio}");
    }
    assert_eq!(
        shell.model.snapshot().share.map(|share| share.audio_scope),
        Some("This window only".to_owned())
    );
}

#[test]
fn a_list_needs_what_its_field_belongs_to() {
    // No dialog is open: its lists have nothing to show.
    let shell = Harness::new();
    for field in [
        ListField::NewRoomUserLimit,
        ListField::PromptCodeRole,
        ListField::PromptCodeExpires,
        ListField::PickerResolution,
        ListField::PickerAudioScope,
    ] {
        shell.model.dispatch(Command::OpenList(field));
        assert_eq!(open(&shell), None, "{field:?}");
    }
}
