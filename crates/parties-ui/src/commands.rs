//! What the user can ask for from the main window.
//!
//! A control never changes state itself: it sends a [`Command`] through
//! [`ShellModel::dispatch`](crate::view_model::ShellModel::dispatch). Whoever
//! owns the state (the client core later, the fixture core today) answers by
//! applying a new state to the view model.

use parties_perm::Permissions;
use parties_update::FeatureName;

use crate::{
    model::{
        AdminChannel, AppSwitch, AuditFilter, ChannelId, CodeFilter, CodecChoice, Corner,
        HotkeyAction, InputMode, KeyChord, KeyHome, ListField, MemberFilter, MentionQuery,
        MessageId, OverrideState, PartyId, PartySettingsPage, Pasted, PictureStep, Presence,
        RestoreMethod, RoleColor, RoleId, RoomId, SettingsPage, ShareKind, StreamSource,
        UpdateChannel, UserId, View,
    },
    theme::LightId,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Show Home, Settings or a party (the switcher in the title bar).
    ShowView(View),
    /// Go back to the place the window was on before this one, or forward
    /// again to the one it went back from (`model::history`).
    GoBack,
    GoForward,
    /// Open a text channel in the chat panel.
    SelectChannel(ChannelId),
    /// Open the menu of a message of the chat.
    OpenMessageMenu(MessageId),
    /// Answer a message: the next message the composer sends refers to it.
    ReplyTo(MessageId),
    /// Stop answering; the draft stays.
    CancelReply,
    /// Put one of the user's messages into the composer to change it.
    EditMessage(MessageId),
    /// Stop editing and keep the message as it was.
    CancelEdit,
    /// Add the user's reaction with an emoji to a message, or take it
    /// away. Any one emoji.
    React {
        message: MessageId,
        emoji: String,
    },
    /// An emoji of the picker was taken: it becomes the first of the
    /// recent ones. What it was taken for is done apart from this: the
    /// composer put it into the text where the caret was, or
    /// [`Command::React`] made it a reaction.
    EmojiUsed(String),
    /// Pin a message of the channel, or unpin it.
    TogglePin(MessageId),
    /// Copy the text of a message.
    CopyMessage(MessageId),
    /// Open an address in the browser of the system. It is taken only if it
    /// is one link and nothing else ([`parties_proto::links::is_link`]).
    OpenLink(String),
    /// Copy the address of a link.
    CopyLink(String),
    /// Ask before a message is deleted for everyone.
    AskDeleteMessage(MessageId),
    /// Send a message again that the party did not take.
    RetryMessage(MessageId),
    /// Load the messages before the first one listed.
    LoadOlderMessages,
    /// Open the list of the pinned messages of the chat, or close it.
    TogglePinned,
    /// Open the search of the chat, or close it.
    ToggleSearch,
    /// Search the chat for the text in the search field.
    RunSearch,
    /// Close whichever list hangs from the header of the chat.
    CloseChatDrawer,
    /// The end of the chat, where its newest message is, came into the view
    /// of the panel or left it. The panel says so by itself, when it
    /// changes.
    ChatEndInView {
        channel: ChannelId,
        in_view: bool,
    },
    /// Go to the end of the chat, where its newest message is, from
    /// wherever the user reads.
    ShowNewestMessages,
    /// Go to a message a list of the header shows.
    JumpToMessage(MessageId),
    /// Choose a file to attach to the message being written.
    AttachFile,
    /// Attach what was pasted to the message being written: files, or a
    /// picture that is no file yet.
    AttachPasted(Pasted),
    /// Take a file off the message being written, by its id.
    RemoveUpload(u64),
    /// Save a file of a message to this device, or ask for it again
    /// after it broke off. By the id of the attachment.
    DownloadAttachment(u64),
    /// Stop saving a file.
    CancelDownload(u64),
    /// Show an image of a message where the message is, for a user who
    /// turned "Show images in chat" off. By the id of the attachment.
    ShowImage(u64),
    /// Open the menu of a picture: of a message, or of the one in the
    /// viewer. By the id of the attachment.
    OpenPictureMenu(u64),
    /// Look at a picture of a message at its full size. By the id of the
    /// attachment.
    OpenPicture(u64),
    /// Close the viewer.
    ClosePicture,
    /// Look at the picture before or after the one in the viewer, of the
    /// same message.
    StepPicture(PictureStep),
    /// Ask again for the full picture in the viewer that did not come.
    RetryPicture,
    /// Show the images of a chat by themselves, or only the ones the user
    /// asks for ("Show images in chat" on the Appearance page).
    SetShowChatImages(bool),
    /// The composer is writing a mention: the `@` and what was typed behind
    /// it, up to the caret. `None` when the text at the caret is no mention
    /// any more. The composer sends it when that changed, not with every
    /// key.
    SetMentionQuery(Option<MentionQuery>),
    /// Move the choice of the mention list one row up (a negative number)
    /// or down.
    MoveMention(i32),
    /// Take a row of the mention list, by its place; `None` takes the
    /// chosen one. Its name takes the place of what was typed.
    PickMention(Option<usize>),
    /// Close the mention list and leave the text as it is.
    CloseMentions,
    /// Join a voice room, leaving the current one.
    JoinRoom(RoomId),
    /// Leave the current voice room.
    LeaveRoom,
    /// Show the voice room the user is in, in the middle panel.
    ShowRoom,
    /// Show the chat of the selected text channel there.
    ShowChat,
    /// Show neither: a phone has only lists of the party in front. The chat
    /// is not looked at from then on, and does not come back by itself.
    ShowLists,
    /// Watch a stream of the user's room: the screen or the camera of the
    /// member who shares it. A member may share both.
    WatchStream(UserId, StreamSource),
    /// Open or close the diagnostics card of the watched stream.
    SetStreamDiagnostics(bool),
    /// Open the diagnostics card of a share of the user over the room
    /// (the screen or the camera), or close the one that is open.
    SetShareDiagnostics(Option<StreamSource>),
    /// Do not hear the sound of the watched stream, or hear it again.
    SetStreamMuted(bool),
    /// Move the watched stream to a window of its own: a small one that
    /// stays above the others. The main window says where the stream is.
    PopOutStream,
    /// Put the stream that is in a window of its own back into the main
    /// window.
    ReturnStream,
    /// Stop watching the stream on show: the control that closes its own
    /// window. The room shows its tiles again.
    CloseStream,
    /// Show the camera of the member whose screen is watched as a small
    /// picture on the stream, or put it away.
    SetStreamCameraShown(bool),
    /// Let that small picture rest in a corner of the stream: where a drag
    /// let it go.
    MoveStreamCamera(Corner),
    /// Show the watched stream on the whole screen, or back in the window.
    SetStreamFullscreen(bool),
    ToggleMute,
    /// Mute the user, or lift their mute. For who decided by a state that may
    /// be of a moment ago: said twice it is the same, and a toggle is not.
    SetMuted(bool),
    ToggleDeafen,
    /// Open the Stream menu, or close it when it is open.
    ToggleStreamMenu,
    /// Open the presence menu, or close it when it is open.
    TogglePresenceMenu,
    /// Close whichever menu is open above the voice block.
    CloseMenus,
    /// Start or stop sharing one source.
    ToggleStream(StreamSource),
    SetPresence(Presence),
    /// The "Change picture" row of the presence menu.
    ChangePicture,
    SetLight(LightId),
    /// Blur what is behind the glass, or draw solid panels ("Reduce
    /// transparency" on the Appearance page is the opposite of this).
    SetBackdropBlur(bool),
    /// Move less ("Reduce motion" on the Appearance page), or as designed.
    SetReduceMotion(bool),
    /// Open a page of Settings.
    ShowSettingsPage(SettingsPage),
    /// Remove every picture kept on this computer ("Clear" on the Storage
    /// page): the profile pictures of others and the images of chats.
    ClearPictureCache,
    /// Go back to having no picture.
    RemovePicture,
    /// Open the list of a field that shows one of several choices.
    OpenList(ListField),
    /// Take a choice of the open list, by its place in it.
    ChooseListOption(usize),
    /// Choose another file in place of the picture being adjusted.
    ChooseAnotherPicture,
    /// Zoom the picture being adjusted in (a positive number of percent)
    /// or out. The slider itself is edited in place.
    NudgeCropZoom(i32),
    /// Show the whole picture again, around its middle.
    ResetCrop,
    /// Take what is in the frame as the user's picture.
    SaveCrop,
    /// Close the dialog and keep the picture the user had.
    CancelCrop,
    /// Take the text of the display name field as the user's name.
    CommitDisplayName,
    /// Change the name the user goes by in one party.
    EditPartyName(PartyId),
    /// Remove one of the user's keys, by its id.
    RemoveKey(u32),
    AddPasskey,
    AddHardwareKey,
    ShowRecoveryPhrase,
    SetInputMode(InputMode),
    SetNoiseSuppression(bool),
    SetEchoCancellation(bool),
    SetAutomaticGain(bool),
    /// Turn the test of the microphone on, or off again: while it is on
    /// the user hears their own microphone on the output device.
    TestMicrophone,
    /// Play the test sound once on the output device.
    TestOutput,
    /// Start or stop the camera preview on the Video and sharing page.
    SetCameraPreview(bool),
    /// The codec a screen share asks for.
    SetPreferredCodec(CodecChoice),
    /// Whether a screen share sends the sound of what is shared.
    SetShareAudio(bool),
    /// Start capturing a new shortcut for an action: the next keys the user
    /// presses become it.
    CaptureHotkey(HotkeyAction),
    /// Stop capturing without changing the shortcut.
    CancelHotkeyCapture,
    /// Give an action a shortcut, or take it away.
    SetHotkey(HotkeyAction, Option<KeyChord>),
    /// Put every shortcut back to what a new installation has.
    ResetHotkeys,
    /// The keys captured for `action` are the shortcut of
    /// `holder`: the page asks which of the two keeps them. The shell sends
    /// it.
    HotkeyClash {
        action: HotkeyAction,
        holder: HotkeyAction,
        keys: KeyChord,
    },
    /// The shortcuts work only while the window is in front, or everywhere
    /// again. The shell sends it.
    SetHotkeysHeldBack(bool),
    /// Let the shortcuts work everywhere: the system asks, or shows where
    /// it keeps the answer.
    AllowHotkeysEverywhere,
    /// The answer to a clash: this action keeps the keys, the other has none
    /// any more, or the capture is dropped when it is the action that had
    /// them.
    KeepHotkeyFor(HotkeyAction),
    /// Turn a setting of the App and notifications page on or off.
    SetAppSwitch(AppSwitch, bool),
    /// Update to the releases of this channel from now on, and look for
    /// one. A feature that is followed is left.
    SetUpdateChannel(UpdateChannel),
    /// Open the dialog of features and ask the feed for them.
    OpenFeatures,
    /// Ask for the features again, in the dialog.
    LoadFeatures,
    /// Close the dialog of features; what is followed stays.
    CloseFeatures,
    /// Follow this feature from now on, look for its build, and close the
    /// dialog.
    FollowFeature(FeatureName),
    /// Look for an update now.
    CheckForUpdates,
    /// Restart into the update that is ready. In a voice room it asks
    /// first.
    RestartToUpdate,
    /// Open the folder with the log files in the file manager.
    OpenLogsFolder,
    /// Switch to the next light of the table.
    CycleLight,
    /// Add or remove the user's own reaction; `index` is the reaction's
    /// position under the message.
    ToggleReaction {
        message: MessageId,
        index: usize,
    },
    /// Show or hide the members panel.
    ToggleMembersPanel,
    /// Send the composer's draft to the open channel.
    SendDraft,
    /// Try again to reach a party that is offline.
    RetryParty(PartyId),
    /// Open the menu of a party card of Home, or close it when it is open.
    ToggleHomeMenu(PartyId),
    /// Ask before a party is taken off this device's list. The membership
    /// stays: nothing is sent to the party.
    AskForgetParty(PartyId),
    /// Open the join dialog with its field empty, the only field a join
    /// code is pasted into. A join code names the party's address and key:
    /// there is no other way to add a party, and none is needed.
    JoinWithCode,
    /// Close the join dialog without joining.
    CancelJoin,
    /// Join with what the dialog holds.
    ContinueJoin,
    /// Trust the key the user was shown, and enter: the six words of the
    /// key a party presents, or the hash a join code names its key by
    /// ([`TrustKind::asks_about`](crate::model::TrustKind::asks_about)). It
    /// does nothing when another key is asked about by now.
    TrustParty(String),
    /// Leave the check of a party's key without trusting it.
    CancelTrust,
    /// Whether the key becomes the party's pin when it is trusted.
    SetRememberKey(bool),
    /// Copy the fingerprint of the party's key.
    CopyPartyKey,
    /// Copy the user's key fingerprint to the clipboard.
    CopyFingerprint,
    /// Open the settings of the party in view, on a page.
    ShowPartySettings(PartySettingsPage),
    /// Go back from the party's settings to its channels.
    ClosePartySettings,
    /// Open the menu of the party, or close it when it is open.
    TogglePartyMenu,
    /// Open the dialog of a new join code from the party menu: it asks the
    /// role, the lifetime and the note, makes the code, and shows it once.
    CreatePartyJoinCode,
    /// Ask for the name of a new voice room (`true`) or text channel.
    AskCreateChannel {
        voice: bool,
    },
    /// Ask for a new name for a channel.
    AskRenameChannel(AdminChannel),
    /// Ask before a channel is deleted.
    AskDeleteChannel(AdminChannel),
    /// Ask before the user leaves the party in view.
    AskLeaveParty,
    /// Whether the text channel being created is private.
    SetPromptPrivate(bool),
    /// Open the menu of a channel of the channel list.
    OpenChannelMenu(AdminChannel),
    /// Open the settings of the party on a channel.
    ShowChannelSettings(AdminChannel),
    /// Open the card of a member of the members panel, or close it when it
    /// is theirs that is open.
    ToggleProfileCard(UserId),
    /// Do not hear the member of the open card, or hear them again.
    SetMutedForMe(bool),
    /// Copy the fingerprint of the member of the open card.
    CopyMemberFingerprint,
    /// Stop trying to get back to the party that was lost.
    CancelReconnect,
    /// Leave the voice room for sure: as [`Command::LeaveRoom`], and when
    /// the party of the room is lost, stop trying to get back to it, or the
    /// user would be in the room again.
    GiveUpRoom,
    /// Send a short notice away, by its id.
    DismissToast(u32),
    /// Start sharing a source after asking what exactly, or stop sharing
    /// it. A screen asks in the share dialog, a camera in the camera menu,
    /// music in the music menu.
    ChooseShare(StreamSource),
    /// Share the window the user works in at once, as the last screen or
    /// window was shared, or stop sharing the screen.
    ShareActiveWindow,
    /// Show the sources of one kind in the share dialog.
    SetShareKind(ShareKind),
    /// Choose a source in the share dialog, by its id.
    SelectShareSource(u32),
    /// Whether the sound of what is shared goes with it.
    SetShareWithAudio(bool),
    /// Look again for what can be shared.
    RefreshShareSources,
    /// Share the chosen source into the room.
    StartSharing,
    /// Close the share dialog without sharing.
    CancelShare,
    /// Choose a camera in the camera menu, by its id.
    SelectCamera(u32),
    /// Look again for the cameras of the machine.
    RefreshCameras,
    /// Turn the chosen camera on: it becomes a stream of the room.
    StartCamera,
    /// Close the camera menu without turning a camera on.
    CloseCameraMenu,
    /// Choose what to share as music in the music menu, by its id.
    SelectMusicSource(u32),
    /// Look again for what can be shared as music.
    RefreshMusicSources,
    /// Share what is chosen in the music menu into the room.
    StartMusic,
    /// Close the music menu without sharing.
    CloseMusicMenu,
    /// Do not hear the music a member shares, or hear it again.
    SetMusicMuted(UserId, bool),
    /// How loud the music a member shares is for the user, in percent.
    SetMusicVolume(UserId, i32),
    /// Choose where the new key will live.
    SetKeyHome(KeyHome),
    /// Make an identity with the name in the field.
    CreateIdentity,
    /// Go from creating an identity to bringing one back.
    ShowRestore,
    /// Choose how the key to bring back was kept.
    SetRestoreMethod(RestoreMethod),
    /// Choose the key file to restore from.
    ChooseKeyFile,
    /// Go back from restoring to creating an identity.
    BackToCreate,
    /// Bring the identity back with what the step holds: read the phrase
    /// and show the fingerprint of its key first, then store it once the
    /// user says it is theirs.
    RestoreIdentity,
    /// Ask whether to remove the identity from this device, to make or
    /// bring back another.
    UseAnotherIdentity,
    /// Copy the recovery phrase.
    CopyRecoveryPhrase,
    /// Save the recovery phrase as a file.
    SaveRecoveryPhrase,
    /// The user says they wrote the recovery phrase down, or takes it back.
    SetPhraseWritten(bool),
    /// Leave the recovery phrase behind and enter the application.
    FinishBackup,
    /// Go on from the dialog about a key: make the passkey, add the key,
    /// give the PIN, try again.
    KeyDialogAccept,
    /// Take the way around the dialog offers: another key, this device, the
    /// recovery phrase.
    KeyDialogAlternative,
    /// Close the dialog about a key and change nothing.
    KeyDialogCancel,
    /// Show the PIN as it is typed, or hide it again.
    SetPinShown(bool),
    /// Edit the user's own name in this party, in place.
    StartRename,
    /// Take the edited name as the user's name in this party.
    CommitRename,
    /// Stop editing the name and keep the old one.
    CancelRename,
    /// Go through with what the small dialog holds.
    AcceptPrompt,
    /// Close the small dialog and change nothing.
    CancelPrompt,
    /// Move a channel one place up in the list of its kind, or one down.
    MoveChannel {
        channel: AdminChannel,
        up: bool,
    },
    /// A press on a row of the dialog that picks people or roles, by the
    /// number of the row's id: the pick itself, or a tick where several
    /// rows are chosen.
    Pick(u64),
    /// Something the settings of the party ask for.
    Admin(AdminCommand),
}

/// What the settings of a party ask for. The party is the one in view.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminCommand {
    /// Choose a new picture for the party: a file, then the dialog that
    /// cuts it to a square.
    ChangePartyPicture,
    /// Go back to a party without a picture.
    RemovePartyPicture,
    /// Copy the fingerprint of the party's key.
    CopyPartyKey,
    /// Take the party name and description fields as the party's. Nothing
    /// happens while the party would refuse one of them: the page says why.
    CommitPartyProfile,
    /// Put the name and the description back as the party has them.
    ResetPartyProfile,
    /// Copy the address of the party.
    CopyPartyAddress,
    /// Put a role into the role editor. Unsaved changes of the role that
    /// was there are dropped.
    SelectRole(RoleId),
    /// Give the role in the editor a colour.
    SetRoleColor(RoleColor),
    /// List the holders of the role in the editor under their own heading.
    SetRoleHoisted(bool),
    /// Let anyone mention the role in the editor.
    SetRoleMentionable(bool),
    /// Turn one permission of the role in the editor on or off.
    SetRolePermission(Permissions, bool),
    /// Drop the unsaved changes of the role editor.
    ResetRole,
    /// Save the role editor: the name field and every change.
    SaveRole,
    /// Add a role above `everyone` and put it into the editor.
    NewRole,
    /// Ask before the role in the editor is deleted.
    DeleteRole,
    /// Move the role in the editor one place up in the order of the
    /// roles, or one down. A role outranks the roles under it.
    MoveRole { up: bool },
    /// Take the role in the editor away from a member.
    RemoveRoleHolder(UserId),
    /// Choose a member to give the role in the editor to.
    AddRoleHolder,
    /// Show all members of the party, or the ones online or offline.
    SetMemberFilter(MemberFilter),
    /// Narrow the Members page to the next role, and after the last one
    /// back to any role.
    CycleMemberRoleFilter,
    /// Open the menu of a member of the Members page, or close it.
    ToggleMemberMenu(UserId),
    /// Close the menu of the Members page.
    CloseMemberMenu,
    /// Choose the roles of a member.
    ChangeMemberRoles(UserId),
    /// Change the name a member goes by in the party.
    ChangeMemberNickname(UserId),
    /// Mute a member for everyone, or lift that.
    SetServerMute(UserId, bool),
    /// Take a member of the party to another voice room.
    MoveMember { user: UserId, room: RoomId },
    /// Ask before a member is removed from the party. They may join again.
    KickMember(UserId),
    /// Ask before a member is removed and their key kept out.
    BanMember(UserId),
    /// Load the members the Members page does not list yet.
    LoadMoreMembers,
    /// Choose which join codes the Join codes page lists.
    SetCodeFilter(CodeFilter),
    /// Open the panel of a new join code, which asks its role, its lifetime
    /// and its note before it is made.
    CreateJoinCode,
    /// Make the join code the panel asked about.
    MakeJoinCode,
    /// Make an unused join code useless.
    RevokeJoinCode(u32),
    /// Copy the join code that was just created.
    CopyNewJoinCode,
    /// Copy the code that was just created in its other spelling, the
    /// `parties://` link: from the dialog of its QR code.
    CopyJoinLink,
    /// Show the code that was just created as a QR code.
    ShowJoinQr,
    /// Close the panel of the code that was just created. Its full text
    /// is gone after that.
    CloseNewJoinCode,
    /// Choose which entries the audit log lists.
    SetAuditFilter(AuditFilter),
    /// Load the entries before the oldest one listed.
    LoadOlderAudit,
    /// Lift a ban, by its id.
    Unban(u32),
    /// Put a channel into the editor of the Channels page.
    SelectAdminChannel(AdminChannel),
    /// Take the name and topic fields as the channel's.
    CommitChannel,
    /// Show the overrides of a role in the channel in the editor.
    SelectOverrideRole(RoleId),
    /// Allow or deny a permission for the role in view, in the channel in
    /// the editor, or leave it to the role.
    SetOverride(Permissions, OverrideState),
    /// Choose another role to override in the channel in the editor.
    AddOverrideRole,
    /// Choose the member whose permission the Channels page explains.
    PickEffectiveMember,
}

impl Command {
    /// Whether the user goes on typing after it, wherever they gave it.
    pub(crate) const fn typing_goes_on(&self) -> bool {
        matches!(
            self,
            Self::SendDraft
                | Self::PickMention(_)
                | Self::RetryMessage(_)
                | Self::ShowNewestMessages
        )
    }
}
