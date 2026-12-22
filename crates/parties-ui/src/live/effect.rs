//! What routing asks the driver to do ([`Effect`]), and what comes back
//! ([`Outcome`]). Both are plain values, so that routing and the handling of
//! outcomes are tested without an engine.

use parties_core::video::{Codec, SourceError};
use parties_core::{
    AudioSettings, Camera, CameraFormat, ChatError, ChatMessage, KeyChange, LeaveCause, MusicEnd,
    MusicSource, NamedKey, PictureHash, RequestError, ServerAnswer, ShareEnd,
    ShareKind as VideoKind, ShareSettings, ShareSource, ShareTargets, TransferError, VideoError,
};
use parties_identity::{Fingerprint, KeyHash, PublicKey};
use parties_proto::v2;
use parties_store::{PartyAddress, Settings};

use super::authenticator::AuthenticatorError;
use super::source::SessionKey;
use super::view::Picked;
use crate::model::{KeyKind, KeyTask, PartyLinkLine, Picture, PictureCrop};

/// Something outside the view state that a command asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Connect to a party of the list.
    Connect { party: u64 },
    /// Connect to what the join dialog holds.
    Join(JoinTarget),
    /// Answer the trust prompt the engine is waiting with.
    AnswerTrust { accept: bool, remember: bool },
    /// Ask a session to connect again now.
    Reconnect { session: SessionKey },
    /// Disconnect a session and remove it from the engine.
    Disconnect { session: SessionKey },
    /// Ask the party to end the user's membership (`LeaveServer`); once it
    /// has, disconnect and take the party's record out of the list. A
    /// refusal leaves both as they are.
    LeaveParty { party: u64, session: SessionKey },
    /// Disconnect from a party and take its record out of the list. Nothing
    /// is sent to the party: the membership stays.
    ForgetParty {
        party: u64,
        session: Option<SessionKey>,
    },
    /// Send a request on a session. Boxed: a request is several times the
    /// size of the other effects.
    Request(Box<Ask>),
    /// Run a bulk request on a session.
    Fetch {
        session: SessionKey,
        party: u64,
        page: Page,
    },
    /// Join a voice room; the session gets the microphone.
    JoinVoice {
        session: SessionKey,
        party: u64,
        channel: u64,
    },
    /// Leave the voice room.
    LeaveVoice { session: SessionKey, party: u64 },
    /// Mute or unmute the user.
    SetMuted {
        session: SessionKey,
        party: u64,
        muted: bool,
    },
    /// Deafen or undeafen the user.
    SetDeafened {
        session: SessionKey,
        party: u64,
        deafened: bool,
    },
    /// Write the settings to the client database.
    SaveSettings(Box<Settings>),
    /// Keep the name the user goes by in a party on its record.
    SaveNickname {
        party: u64,
        nickname: Option<String>,
    },
    /// Remember the text channel that is open in a party.
    SaveLastChannel { party: u64, channel: u64 },
    /// Make an identity on this device, with a new recovery phrase.
    CreateIdentity { name: String },
    /// Read a recovery phrase as a key, to show its fingerprint. Nothing
    /// is stored.
    CheckPhrase { phrase: String },
    /// Bring an identity back from its recovery phrase, after the user
    /// saw the fingerprint of its key.
    RestoreIdentity { phrase: String },
    /// Put the key of the identity on record back into this device's
    /// keystore from its recovery phrase. The phrase of another key is
    /// refused.
    RestoreSecret { phrase: String },
    /// Make a passkey, or set up a hardware key, and make the identity
    /// whose key it gives: the first run with a key that is not kept on
    /// this device. The system's dialog opens.
    CreateKeyIdentity { name: String, kind: KeyKind },
    /// Ask a passkey or a hardware key for the identity it holds, on a
    /// device that has none: "I already have a key". The user chooses the
    /// credential in the system's dialog.
    RestoreKeyIdentity { kind: KeyKind },
    /// Ask the passkey or the hardware key on record for the key of the
    /// identity: the passkey gives it back to this device's keystore, the
    /// hardware key to this run. A key of another identity is refused.
    UnlockKey { kind: KeyKind },
    /// Make one more key of the identity in a passkey or on a hardware
    /// key, and link it to the parties that are connected.
    AddKey { kind: KeyKind },
    /// End the request the system's dialog is open for.
    CancelKey,
    /// The client is signed in to a party: link the keys of the identity it does
    /// not hold yet.
    LinkKeys { session: SessionKey },
    /// Give a key of the identity another name.
    NameKey { key: u32, name: String },
    /// Take a key of the identity away: unlink it from every party it is
    /// linked to, then remove it from this device.
    RemoveKey { key: u32 },
    /// Remove the identity from this device: "Use another identity". The
    /// sessions end first.
    RemoveIdentity,
    /// Close the client and start the update that is ready
    /// ([`LiveOptions::restart_to_update`](super::LiveOptions::restart_to_update)).
    RestartToUpdate,
    /// Put a text on the clipboard, and say so with `said` once it is
    /// there. Nothing happens when the shell gave the core no clipboard.
    Copy { text: String, said: String },
    /// Read the recovery phrase of the identity from this device's
    /// keystore, to show it.
    ReadRecoveryPhrase,
    /// Set what the Voice and audio page sets of the engine's audio. The
    /// engine keeps it between runs itself.
    SetAudio(AudioSettings),
    /// Choose the microphone (`input`) or the speakers, by the identifier
    /// of the device; `None` follows the system's default.
    SetDevice { input: bool, device: Option<String> },
    /// Read the lists of devices again: a list of them is about to open.
    RefreshDevices,
    /// Turn the input meter on outside a voice room, or off: the Voice and
    /// audio page came into view, or left it.
    SetMonitoring(bool),
    /// Turn the microphone test on or off: the user hears their own
    /// microphone on the output device, as a room would.
    SetMicrophoneTest(bool),
    /// Play the test sound once, on the output device, at the output
    /// volume.
    PlayTestSound,
    /// How loud one member is for the user, between 0 and 2.
    SetUserVolume {
        session: SessionKey,
        user: u64,
        volume: f32,
    },
    /// Do not hear one member, or hear them again.
    SetUserMuted {
        session: SessionKey,
        user: u64,
        muted: bool,
    },
    /// How loud the sound of the stream one member shares is for the
    /// user, between 0 and 2. It is apart from the member's voice.
    SetStreamVolume {
        session: SessionKey,
        user: u64,
        volume: f32,
    },
    /// Do not hear the sound of the stream one member shares, or hear it
    /// again.
    SetStreamMuted {
        session: SessionKey,
        user: u64,
        muted: bool,
    },
    /// How loud the music one member shares is for the user, between 0
    /// and 2. It is apart from the member's voice.
    SetMusicVolume {
        session: SessionKey,
        user: u64,
        volume: f32,
    },
    /// Do not hear the music one member shares, or hear it again.
    SetMusicMuted {
        session: SessionKey,
        user: u64,
        muted: bool,
    },
    /// Something of the chat of a channel. Boxed: a call of the chat is
    /// several times the size of the other effects.
    Chat(Box<ChatAsk>),
    /// Ask the shell for a picture file and read it, to adjust it.
    ChoosePicture,
    /// Cut the square that is kept out of the picture being adjusted, scale
    /// and encode it, and make it the user's profile picture.
    SavePicture(Box<PictureCrop>),
    /// Go back to having no profile picture.
    RemovePicture,
    /// Cut the square that is kept out of the picture being adjusted, scale
    /// and encode it, and make it the picture of the party of a session.
    SavePartyPicture {
        session: SessionKey,
        crop: Box<PictureCrop>,
    },
    /// Go back to a party without a picture.
    RemovePartyPicture { session: SessionKey },
    /// List what can be shared: the share dialog opened, or asks again.
    ListShareTargets,
    /// List the cameras with what each offers: the Video and sharing page
    /// came into view, or its list of cameras opens.
    ListCameras,
    /// Open a camera for the preview of the Video and sharing page, in
    /// place of the one that is open for it.
    StartCameraPreview {
        camera: Box<Camera>,
        format: CameraFormat,
    },
    /// End the camera preview: its camera is released.
    StopCameraPreview,
    /// Share a source into the voice room the session is in.
    Share {
        session: SessionKey,
        source: ShareSource,
        settings: ShareSettings,
    },
    /// Share the window the user works in into the voice room the session
    /// is in.
    ShareActiveWindow {
        session: SessionKey,
        settings: ShareSettings,
    },
    /// Stop a share.
    StopShare {
        session: SessionKey,
        kind: VideoKind,
    },
    /// Share music into the voice room the session is in: what an
    /// application plays, or the whole computer.
    ShareMusic {
        session: SessionKey,
        source: MusicSource,
    },
    /// Stop the music.
    StopMusic { session: SessionKey },
    /// Tell the engine whether somebody looks at the saved parties: Home
    /// came on show, or left it. The engine asks them how they are only
    /// while somebody does.
    WatchParties(bool),
    /// Remove every picture the engine keeps, on disk and in memory.
    ClearPictures,
}

impl Effect {
    /// Whether the effect runs in its turn: one after the other, in the
    /// order they were asked for. Those are the writes to the client
    /// database, each of which is the whole of what it writes, what is
    /// set of the engine's audio, which waits for nothing.
    ///
    /// Starting a share is not among them: a capture may take seconds to
    /// open, and nothing else waits for it.
    pub fn in_order(&self) -> bool {
        matches!(
            self,
            Self::SaveSettings(_)
                | Self::SaveNickname { .. }
                | Self::SaveLastChannel { .. }
                | Self::SetAudio(_)
                | Self::SetDevice { .. }
                | Self::RefreshDevices
                | Self::SetMonitoring(_)
                | Self::SetMicrophoneTest(_)
                | Self::PlayTestSound
                // Neither waits for the camera: a thread of the engine
                // opens and releases it. In order, so that the preview
                // that was asked for last is the one that runs.
                | Self::StartCameraPreview { .. }
                | Self::StopCameraPreview
                | Self::SetUserVolume { .. }
                | Self::SetUserMuted { .. }
                | Self::SetStreamVolume { .. }
                | Self::SetStreamMuted { .. }
                | Self::SetMusicVolume { .. }
                | Self::SetMusicMuted { .. }
                | Self::WatchParties(_)
                // After a limit that was set before it, and before one
                // that is set after it.
                | Self::ClearPictures
        ) || matches!(self, Self::Chat(ask) if ask.call.in_order())
    }

    /// Whether the effect sets something of the engine's audio that the
    /// window shows as set at once. While one is queued the engine still
    /// has the value from before: the window keeps its own until the
    /// effect ran.
    pub const fn sets_audio(&self) -> bool {
        matches!(
            self,
            Self::SetAudio(_)
                | Self::SetDevice { .. }
                | Self::SetMicrophoneTest(_)
                | Self::SetUserVolume { .. }
                | Self::SetUserMuted { .. }
                | Self::SetStreamVolume { .. }
                | Self::SetStreamMuted { .. }
                | Self::SetMusicVolume { .. }
                | Self::SetMusicMuted { .. }
        )
    }
}

/// Why a passkey or a hardware key was of no use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyFailure {
    /// The system or the authenticator said no, or the user did.
    Asked(AuthenticatorError),
    /// The key it gave is not the key of the identity on record.
    WrongKey,
    /// It gave a key and the client could not keep it, as a sentence.
    NotKept(String),
}

/// What the join dialog joins with.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinTarget {
    /// The text of the dialog's one field, trimmed: a join code, or its
    /// link. It names the party's address and key and, usually, the
    /// secret that admits.
    pub code: String,
    /// The name the user wants in this party.
    pub name: Option<String>,
    /// The user chose the key the code names over the key this device
    /// trusts for the party at its address: "Trust the new key". The pin
    /// is replaced once the server proved the code's key.
    pub new_key: bool,
}

/// The join code stays out of logs and test output.
impl core::fmt::Debug for JoinTarget {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("JoinTarget")
            .field("name", &self.name)
            .field("new_key", &self.new_key)
            .finish_non_exhaustive()
    }
}

/// The party the join code in the join dialog names, to ask how it is
/// before the user joins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    /// What the field holds, trimmed: what an answer is matched with.
    pub text: String,
    /// Where the party is asked.
    pub address: PartyAddress,
    /// The hash the code names the party's key by. An answer names the key
    /// it is signed with: it counts when that key has this hash and the
    /// signature holds under it. The pin of a saved party at the address
    /// goes before it (`parties_core::Lookups::ask`).
    pub key_hash: KeyHash,
    /// Which time this is that the dialog asks: the same address is asked
    /// about anew after the line about it was taken away
    /// ([`ViewState::join_asks`](super::view::ViewState::join_asks)).
    pub serial: u32,
}

/// What became of asking the party the join dialog names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Looked {
    /// It is being asked.
    Looking,
    /// It answered, signed by the key the code names (or the pin of the
    /// saved party at the address).
    Found(ServerAnswer),
    /// Something answered with another key than the code names, or with a
    /// signature that does not hold: whatever it says is not shown, and
    /// the dialog says only that somebody answers.
    OtherKey,
    /// Nothing answered there.
    Nobody,
}

/// The chat that is open in the window: the channel, and the session it
/// belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatKey {
    pub session: SessionKey,
    pub party: u64,
    pub channel: u64,
}

/// A stream of a voice room: the track, and the session whose room it is
/// in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StreamKey {
    pub session: SessionKey,
    pub track: u32,
}

/// A stream whose pictures the window draws right now, and where: the
/// window knows a stream by who shares it and what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShownStream {
    pub stream: StreamKey,
    /// Who shares it.
    pub owner: u64,
    /// A screen or a camera.
    pub kind: VideoKind,
    /// It is a share of the user: its pictures are what was captured.
    pub own: bool,
}

/// A call of the chat of one channel.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatAsk {
    pub chat: ChatKey,
    pub call: ChatCall,
}

/// What the window asks of a chat. A message is named by the number of its
/// key (`MessageKey::get`), or by its id on the server where only a
/// delivered message will do; a transfer by its number.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatCall {
    /// Fetch the page before the first message of the window.
    LoadOlder,
    /// Move the window to a message that it does not hold.
    JumpTo(u64),
    /// Move the window back to the newest messages.
    JumpToLatest,
    /// The user read the channel up to this message.
    MarkRead(u64),
    /// Send a message. `text` is what goes out, with the place of each
    /// mention as the protocol writes it; `mentions` lists who it names.
    /// `latest_first` moves the window back to the newest messages before
    /// it: the user sent while reading older ones.
    Send {
        text: String,
        mentions: v2::Mentions,
        /// What the composer held, for when the party does not take it.
        draft: Draft,
        reply_to: Option<u64>,
        uploads: Vec<u64>,
        latest_first: bool,
    },
    /// Replace the text of one of the user's messages. The mentions are
    /// those that were taken from the list, and those the message had
    /// whose place is still in the text.
    Edit {
        message: u64,
        text: String,
        mentions: v2::Mentions,
        /// What the composer held, for when the party does not take it.
        draft: Draft,
    },
    /// Send a failed message again, by its key.
    Retry(u64),
    /// Drop a message that was not delivered, by its key.
    Discard(u64),
    /// Delete a message for everyone.
    Delete(u64),
    /// Add the user's reaction with an emoji, or take it back.
    React {
        message: u64,
        emoji: String,
        add: bool,
    },
    /// Pin a message in its channel, or remove the pin.
    Pin { message: u64, pinned: bool },
    /// Fetch the pinned messages of the channel.
    Pinned,
    /// Search the channel for these words.
    Search(String),
    /// Ask the shell for files and add them to the message being written;
    /// `room` is how many more the message takes.
    Attach { room: usize },
    /// Cancel a transfer, or take the row of one that ended away.
    CancelTransfer(u64),
    /// Ask the shell where to save an attachment and fetch it there.
    /// `again` is the transfer of an earlier attempt, whose row goes
    /// first.
    Download {
        attachment: Box<v2::Attachment>,
        again: Option<u64>,
    },
}

impl ChatCall {
    /// Whether the call runs in its turn, in the order it was asked for:
    /// what the engine takes at once and where the order is what the user
    /// meant. Two messages sent one after the other arrive in that order.
    /// The calls that wait for the server, or for the user in a dialog of
    /// the shell, run beside each other.
    pub const fn in_order(&self) -> bool {
        matches!(
            self,
            Self::Send { .. }
                | Self::Retry(_)
                | Self::Discard(_)
                | Self::MarkRead(_)
                | Self::CancelTransfer(_)
        )
    }
}

/// What the composer held when a message went out: its text as the user
/// saw it, and the mentions that were taken from the list for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub picked: Vec<Picked>,
}

/// An image of the chat on show whose picture the window wants: the
/// session to ask, the hash its file is known by, and its record.
#[derive(Clone, Debug, PartialEq)]
pub struct WantedPreview {
    pub session: SessionKey,
    pub hash: PictureHash,
    pub attachment: v2::Attachment,
}

/// What a call of the chat led to, where the window has something to do
/// about it. What a call changes in the chat itself arrives as state.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatDone {
    /// The chat was opened; an error when its first page could not be
    /// fetched.
    Opened(Result<(), ChatError>),
    /// A call was refused: "load older messages", and why.
    Refused { failed: String, error: ChatError },
    /// A message was not taken: nothing was queued, and no row was made.
    /// What the composer held goes back to it.
    NotSent {
        draft: Draft,
        reply_to: Option<u64>,
        error: ChatError,
    },
    /// The new text of a message was not taken.
    NotEdited {
        message: u64,
        draft: Draft,
        error: ChatError,
    },
    /// The window was moved to a message, or could not be.
    Jumped {
        message: u64,
        result: Result<(), ChatError>,
    },
    /// The pinned messages of the channel, newest first.
    Pins(Result<Vec<ChatMessage>, ChatError>),
    /// What a search found, newest first.
    Found {
        query: String,
        result: Result<Vec<ChatMessage>, ChatError>,
    },
    /// A message was pinned, or its pin removed.
    PinSet { pinned: bool },
    /// A file could not be attached, or an attachment not be fetched: the
    /// transfer never started.
    FileRefused { upload: bool, error: TransferError },
}

/// A request on a session, with what the window does about its answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub session: SessionKey,
    pub party: u64,
    pub request: PartyRequest,
    /// What a refusal says first: "Could not create the channel."
    pub failed: String,
    pub then: Then,
}

/// The requests the window sends: the messages of the schema.
#[derive(Clone, Debug, PartialEq)]
pub enum PartyRequest {
    SetPresence(v2::SetPresence),
    SetNickname(v2::SetNickname),
    UpdateProfile(v2::UpdateProfile),
    CreateChannel(v2::CreateChannel),
    UpdateChannel(v2::UpdateChannel),
    DeleteChannel(v2::DeleteChannel),
    SetOverwrite(v2::SetOverwrite),
    DeleteOverwrite(v2::DeleteOverwrite),
    CreateRole(v2::CreateRole),
    UpdateRole(v2::UpdateRole),
    DeleteRole(v2::DeleteRole),
    RevokeRole(v2::RevokeRole),
    AssignRole(v2::AssignRole),
    ReorderRoles(v2::ReorderRoles),
    ReorderChannels(v2::ReorderChannels),
    KickMember(v2::KickMember),
    BanMember(v2::BanMember),
    UnbanMember(v2::UnbanMember),
    ServerMute(v2::ServerMute),
    /// Boxed: it is several times the size of the other requests.
    UpdateServerSettings(Box<v2::UpdateServerSettings>),
    CreateJoinCode(v2::CreateJoinCode),
    RevokeJoinCode(v2::RevokeJoinCode),
    FetchServerStats(v2::FetchServerStats),
}

/// What a request returned.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Nothing the window reads: what changed arrives as an event.
    Done,
    Channel(v2::Channel),
    Role(v2::Role),
    JoinCode(v2::CreateJoinCodeResult),
    Stats(v2::FetchServerStatsResult),
}

/// What the window does once a request has been answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    /// Nothing on success; a notice when it was refused.
    Nothing,
    /// Show the new join code in the dialog of the party menu.
    ShowCodeInPrompt,
    /// Show the new join code in the panel of the Join codes page.
    ShowCodeOnPage,
    /// Put the new role into the role editor.
    EditNewRole,
    /// Put the new channel into the editor of the Channels page.
    NewChannel,
    /// Keep the statistics for Overview.
    KeepStats,
    /// Fetch the list again: the request changed a row of it.
    Refetch(PageKind),
    /// The user's nickname in the party changed: keep it on the record.
    KeepNickname(Option<String>),
}

/// The lists of the party settings that a bulk request fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    Members,
    JoinCodes,
    Bans,
    Audit,
}

/// One bulk request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Members with an id greater than this one.
    Members {
        after: u64,
    },
    /// Every join code the user may see, the used ones included.
    JoinCodes,
    Bans,
    /// Audit entries before this one; 0 for the newest.
    Audit {
        before: u64,
    },
}

/// The rows a bulk request brought.
#[derive(Clone, Debug, PartialEq)]
pub enum Rows {
    Members { after: u64, page: v2::MemberPage },
    JoinCodes(v2::JoinCodePage),
    Bans(v2::BanPage),
    Audit { before: u64, page: v2::AuditPage },
}

/// How a connect ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Connected {
    /// A session is signed in.
    Session { party: Option<u64> },
    /// The engine waits for the user to accept the server's key.
    TrustNeeded {
        /// The six words of the key.
        words: String,
        /// Host and port the client connected to.
        address: String,
        /// The name the server gave itself; empty when it gave none.
        name: String,
    },
    /// The server presents another key than the trusted one.
    KeyChanged(KeyChange),
    /// The join code names another key than the one this device trusts
    /// for the party at its address. Nothing was sent; the user may trust
    /// the code's key instead.
    CodeNamesNewKey {
        /// The key this device trusts.
        known: Fingerprint,
        /// The key the code names, as it names it.
        named: NamedKey,
    },
    /// A join credential is needed, or the one given was not taken.
    JoinRequired {
        /// The key the server proved to hold: accepted already when the
        /// user went through the trust dialog.
        server_key: PublicKey,
        name: String,
    },
    /// Anything else, as a sentence.
    Failed(String),
}

/// A picture file the user chose, with its size in pixels.
pub type ChosenPicture = (Picture, (u32, u32));

/// What an effect led to.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// A connect to a party of the list ended.
    Connect { party: u64, result: Connected },
    /// A connect of the join dialog, or the answer to a trust prompt,
    /// ended.
    Join { result: Connected },
    /// A request was answered.
    Request {
        party: u64,
        failed: String,
        then: Then,
        result: Result<Answer, RequestError>,
    },
    /// A bulk request returned, or failed.
    Fetched {
        party: u64,
        kind: PageKind,
        result: Result<Rows, RequestError>,
    },
    /// A voice request (join, leave, mute, deafen) was refused.
    VoiceRefused { failed: String, error: RequestError },
    /// The identity was made; these are the words of its recovery phrase.
    IdentityCreated { words: Vec<String> },
    /// The words of `phrase` were read: the fingerprint of the key they
    /// make, or why they are no phrase.
    PhraseChecked {
        words: Vec<String>,
        read: Result<String, String>,
    },
    /// The identity is back from its phrase.
    IdentityRestored,
    /// Making or restoring the identity failed, as a sentence.
    IdentityFailed(String),
    /// The identity was made, and its key is in a passkey or on a hardware
    /// key. `words`: the recovery phrase of a key in a passkey, which the
    /// passkey just gave and the user writes down next; `None` for a
    /// hardware key, whose key has no phrase (doc 13, 6.7).
    KeyIdentityCreated { words: Option<Vec<String>> },
    /// A passkey or a hardware key did not do what it was asked for.
    KeyFailed {
        kind: KeyKind,
        task: KeyTask,
        failure: KeyFailure,
    },
    /// One more key of the identity was made: its id, and how far each
    /// party is with it.
    KeyAdded {
        kind: KeyKind,
        key: u32,
        links: Vec<PartyLinkLine>,
    },
    /// A key of the identity is gone from every party and from this
    /// device, or the sentence that says why it is not.
    KeyRemoved(Result<(), String>),
    /// "Use another identity": the identity is gone from this device, or
    /// why it is not.
    IdentityRemoved(Result<(), String>),
    /// A write to the client database failed, as a sentence.
    NotSaved(String),
    /// The party's record is gone from the list.
    PartyLeft { party: u64 },
    /// The party did not end the membership: nothing was forgotten.
    LeaveRefused { party: u64, error: RequestError },
    /// A text is on the clipboard.
    Copied { said: String },
    /// The words of the recovery phrase, or the sentence that says why
    /// they cannot be shown.
    RecoveryPhrase(Result<Vec<String>, String>),
    /// A call of the chat of a channel ended.
    Chat { chat: ChatKey, done: ChatDone },
    /// The shell handed over a picture file with its size in pixels, the
    /// user chose none (`Ok(None)`), or the file could not be read, as a
    /// sentence.
    PictureChosen(Result<Option<ChosenPicture>, String>),
    /// The user's picture was stored; the number is how many connected
    /// parties did not take it. Or the sentence that says why it was not
    /// stored.
    PictureSaved(Result<usize, String>),
    /// The user's picture is gone, or could not be removed.
    PictureRemoved(Result<(), String>),
    /// The party took its new picture, or the sentence that says why not.
    PartyPictureSaved(Result<(), String>),
    /// The party has no picture any more, or the sentence that says why
    /// it still has.
    PartyPictureRemoved(Result<(), String>),
    /// What can be shared, as the engine listed it.
    ShareTargets(ShareTargets),
    /// The cameras, as the engine listed them, each with what it offers.
    Cameras(Vec<Camera>),
    /// The engine did not start the camera preview: nothing was opened.
    CameraPreviewRefused(SourceError),
    /// The window in front is none that can be shared: the desktop, or a
    /// window of the client.
    NoActiveWindow,
    /// Something about video was refused: "share your screen", and why.
    VideoRefused { failed: String, error: VideoError },
    /// The stream the window wanted to watch could not be watched.
    WatchRefused {
        stream: StreamKey,
        error: VideoError,
    },
    /// A share of the user ended without the user stopping it.
    ShareEnded { kind: VideoKind, reason: ShareEnd },
    /// The music of the user ended without the user stopping it.
    MusicEnded { reason: MusicEnd },
    /// The session left its voice room, and why
    /// ([`Change::LeftRoom`](parties_core::Change::LeftRoom)).
    LeftRoom {
        session: SessionKey,
        /// The room left, by name: a deleted one is gone from the state.
        room: String,
        /// The room a move took the user to.
        to: Option<u64>,
        cause: LeaveCause,
        /// The shares that ended with the room.
        shares: Vec<VideoKind>,
    },
    /// A stream on show delivers pictures the window cannot draw: the
    /// capture's own texture, or a size no window draws.
    Undrawable { own: bool },
    /// A watched stream has had no decoder on this machine for longer than
    /// a switch of its codec takes.
    Undecodable { codec: Codec },
    /// The party the join dialog names was asked how it is: `address` is
    /// the text of the field it was asked for.
    Looked { address: String, found: Looked },
    /// The queue of effects is full: nothing of the command was done.
    Busy,
    /// Time passed.
    Tick,
}
