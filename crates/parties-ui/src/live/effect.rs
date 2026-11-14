//! What routing asks the driver to do ([`Effect`]), and what comes back
//! ([`Outcome`]). Both are plain values, so that routing and the handling of
//! outcomes are tested without an engine.

use parties_core::{AudioSettings, KeyChange, RequestError};
use parties_identity::PublicKey;
use parties_proto::v2;
use parties_store::Settings;

use super::source::SessionKey;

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
}

impl Effect {
    /// Whether the effect runs in its turn: one after the other, in the
    /// order they were asked for. Those are the writes to the client
    /// database, each of which is the whole of what it writes, and what
    /// is set of the engine's audio, which waits for nothing.
    pub const fn in_order(&self) -> bool {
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
        )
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
}

/// The join code stays out of logs and test output.
impl core::fmt::Debug for JoinTarget {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("JoinTarget")
            .field("code", &self.code.as_ref().map(|_| "..."))
            .field("name", &self.name)
            .field("accepted_key", &self.accepted_key)
            .finish_non_exhaustive()
    }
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
    /// The queue of effects is full: nothing of the command was done.
    Busy,
    /// Time passed.
    Tick,
}
