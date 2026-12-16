//! What routing asks the driver to do ([`Effect`]), and what comes back
//! ([`Outcome`]). Both are plain values, so that routing and the handling of
//! outcomes are tested without an engine.

use parties_core::video::{Codec, Scale};
use parties_core::{
    AudioSettings, ChatError, ChatMessage, KeyChange, PictureHash, RequestError, ServerAnswer,
    ShareEnd, ShareKind as VideoKind, ShareSettings, ShareSource, ShareTargets, TransferError,
    VideoError,
};
use parties_identity::{PublicKey, Zeroizing};
use parties_proto::v2;
use parties_store::{PartyAddress, Settings};

use super::source::SessionKey;
use super::view::Picked;
use crate::model::{Picture, PictureCrop};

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
    /// Disconnect from a party and take its record out of the list.
    LeaveParty {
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
    /// Bring an identity back from its recovery phrase.
    RestoreIdentity { phrase: String },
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
    /// List what can be shared: the share dialog opened, or asks again.
    ListShareTargets,
    /// Share a source into the voice room the session is in.
    Share {
        session: SessionKey,
        source: ShareSource,
        settings: ShareSettings,
    },
    /// Change settings of a share that runs: the Video and sharing page
    /// changed them.
    UpdateShare {
        session: SessionKey,
        kind: VideoKind,
        change: ShareChange,
    },
    /// Stop a share.
    StopShare {
        session: SessionKey,
        kind: VideoKind,
    },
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
    /// set of the engine's audio, which waits for nothing, and a change of
    /// the settings of a share that runs, which is made on the settings
    /// the change before it left.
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
                | Self::SetUserVolume { .. }
                | Self::SetUserMuted { .. }
                | Self::SetStreamVolume { .. }
                | Self::SetStreamMuted { .. }
                | Self::UpdateShare { .. }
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
                | Self::SetUserVolume { .. }
                | Self::SetUserMuted { .. }
                | Self::SetStreamVolume { .. }
                | Self::SetStreamMuted { .. }
        )
    }
}

/// Where the join dialog connects to.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinTarget {
    /// A join link, or a host and port: as typed, trimmed.
    pub address: String,
    /// The ten characters of the join code, when one was typed.
    pub code: Option<String>,
    /// The name the user wants in this party.
    pub name: Option<String>,
    /// The key the user has already accepted for this address: a join that
    /// is tried again does not ask about it twice.
    pub accepted_key: Option<PublicKey>,
    /// The ownership claim token of a new server, when one was typed in
    /// place of a join code.
    pub claim: Option<ClaimSecret>,
}

/// The ownership claim token of a new server, on its way from the join
/// dialog to the one connect it is for. A secret: it is wiped when dropped,
/// left out of `Debug`, never kept in the view state and never written
/// anywhere.
#[derive(Clone)]
pub struct ClaimSecret(Zeroizing<[u8; ClaimSecret::LEN]>);

impl ClaimSecret {
    /// The bytes of a token.
    pub const LEN: usize = 32;

    /// The token a text is, when it is one: 64 hexadecimal digits, as a
    /// server prints them at its first start. White space around them is
    /// not part of it.
    pub fn parse(typed: &str) -> Option<Self> {
        let digits = typed.trim().as_bytes();
        if digits.len() != 2 * Self::LEN {
            return None;
        }
        let mut bytes = Zeroizing::new([0_u8; Self::LEN]);
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
            let high = char::from(pair[0]).to_digit(16)?;
            let low = char::from(pair[1]).to_digit(16)?;
            *byte = u8::try_from(high * 16 + low).ok()?;
        }
        Some(Self(bytes))
    }

    /// The bytes, to present them.
    pub fn expose(&self) -> &[u8; Self::LEN] {
        &self.0
    }
}

impl PartialEq for ClaimSecret {
    fn eq(&self, other: &Self) -> bool {
        self.0[..] == other.0[..]
    }
}

impl Eq for ClaimSecret {}

impl core::fmt::Debug for ClaimSecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ClaimSecret(..)")
    }
}

/// The join code and the claim token stay out of logs and test output.
impl core::fmt::Debug for JoinTarget {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("JoinTarget")
            .field("code", &self.code.as_ref().map(|_| "..."))
            .field("claim", &self.claim.as_ref().map(|_| "..."))
            .field("name", &self.name)
            .field("accepted_key", &self.accepted_key)
            .finish_non_exhaustive()
    }
}

/// The party the address field of the join dialog names, to ask how it
/// is before the user connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    /// What the field holds, trimmed: what an answer is matched with.
    pub text: String,
    /// Where the party is asked.
    pub address: PartyAddress,
    /// The key a join link brought: an answer counts only when it signed
    /// it. `None` for a typed address: nobody vouches for its answer.
    pub key: Option<PublicKey>,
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
    /// It answered. Without a key (a typed address) the answer is whatever
    /// answers there says about itself: text for one line of the dialog,
    /// and nothing else.
    Found(ServerAnswer),
    /// Nothing answered there, or not the party the link names.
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

/// What changes of the settings of a share that runs: only what the Video
/// and sharing page changed. Everything else stays as the share has it,
/// which is what the share dialog chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShareChange {
    pub scale: Option<Scale>,
    /// The highest picture, in pixels.
    pub max_height: Option<u32>,
    pub fps: Option<u32>,
    pub bitrate_bps: Option<u32>,
    pub codec: Option<Codec>,
    /// Whether the sound of what is shared goes with it: the engine starts
    /// or stops its capture while the share runs.
    pub audio: Option<bool>,
}

impl ShareChange {
    /// Whether nothing changes.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The settings with the change made.
    #[must_use]
    pub fn applied_to(&self, mut settings: ShareSettings) -> ShareSettings {
        if let Some(scale) = self.scale {
            settings.scale = scale;
        }
        if let Some(height) = self.max_height {
            settings.max_height = Some(height);
        }
        if let Some(fps) = self.fps {
            settings.fps = fps;
        }
        if let Some(bitrate) = self.bitrate_bps {
            settings.bitrate_bps = bitrate;
        }
        if let Some(codec) = self.codec {
            settings.codec = codec;
        }
        if let Some(audio) = self.audio {
            settings.audio = audio;
        }
        settings
    }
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
        emoji: &'static str,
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
    Refused { doing: String, error: ChatError },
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
    /// What the user was doing, for the notice of a refusal: "create the
    /// channel".
    pub doing: String,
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
    /// Put the new channel into the editor of the Channels page; a
    /// private one is then hidden from `everyone`.
    NewChannel { private: bool },
    /// Keep the statistics for Overview.
    KeepStats,
    /// Fetch the list again: the request changed a row of it.
    Refetch(PageKind),
    /// The user's nickname in the party changed: keep it on the record.
    KeepNickname(Option<String>),
    /// The code that was just created was made again with another role or
    /// lifetime: show the new one in its place, and revoke the one it
    /// replaces, by its identifier.
    ReplaceCode { old: u64, in_prompt: bool },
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
    Join {
        result: Connected,
        /// The key the user accepted on the way, when they did.
        accepted_key: Option<PublicKey>,
    },
    /// A request was answered.
    Request {
        party: u64,
        doing: String,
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
    VoiceRefused { doing: String, error: RequestError },
    /// The identity was made; these are the words of its recovery phrase.
    IdentityCreated { words: Vec<String> },
    /// The identity is back from its phrase.
    IdentityRestored,
    /// Making or restoring the identity failed, as a sentence.
    IdentityFailed(String),
    /// A write to the client database failed, as a sentence.
    NotSaved(String),
    /// The party's record is gone from the list.
    PartyLeft { party: u64 },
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
    /// What can be shared, as the engine listed it.
    ShareTargets(ShareTargets),
    /// Something about video was refused: "share your screen", and why.
    VideoRefused { doing: String, error: VideoError },
    /// The stream the window wanted to watch could not be watched.
    WatchRefused {
        stream: StreamKey,
        error: VideoError,
    },
    /// A share of the user ended without the user stopping it.
    ShareEnded { kind: VideoKind, reason: ShareEnd },
    /// A stream on show delivers pictures the window cannot draw: they
    /// live on the graphics card.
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
