//! Where the world meets the permission engine.
//!
//! [`Perm`] builds the views `parties-perm` reads (member, server, channel)
//! from the world's state, in one place, so that every question about what
//! a member may do is answered by the same function over the same inputs.
//! `World::authorize` is the gate of
//! `docs/rust-rewrite/05-permissions-and-roles.md` section 7.1: it resolves
//! a [`Requirement`] and returns the proof a handler needs,
//! [`Authorized`]. Only this module can make one.
//!
//! [`Reject`] is how a handler refuses: a status, and for a conflict the
//! value the request lost against.

use parties_perm::{
    ChannelId, ChannelView, Denied, Hierarchy, HierarchyTarget, MemberView, Permissions, Role,
    RoleId, RoleLimits, ServerView, Timestamp, UserId, check_hierarchy, effective,
    effective_limits, require,
};
use std::collections::BTreeSet;

use parties_proto::ids::SessionId;
use parties_proto::text::TextError;
use parties_proto::v2::{self, Status, StatusCode, response::Payload};

use super::{NO_OWNER, World};
use crate::gate::{Place, Requirement, status_of_denied};
use crate::model::{ChannelState, Durable, MemberState};
use crate::storage::{MessageHead, Storage, StorageError, StoredMessage};

/// What stands in for `@everyone` if the role table ever lacks it: a role
/// that grants nothing, so that the error fails closed. `World::open`
/// refuses a database without the role, so this is never read.
static NOBODY: Role = Role {
    id: RoleId(0),
    position: 0,
    permissions: Permissions::EMPTY,
    limits: RoleLimits::NONE,
};

/// The members whose sessions are local sessions right now
/// ([`crate::local`]). While a member is in it, every session they have is
/// a local one: the admission keeps it so.
pub(super) type LocalUsers = BTreeSet<UserId>;

/// The server as the permission engine sees it when it answers about
/// `user`.
///
/// This is the one place where what a local session grants is carried out
/// (`docs/rust-rewrite/07-server-management.md` section 7): a member with a
/// local session stands where the owner stands, for as long as that session
/// lasts. Every permission, every limit and every hierarchy rule is then
/// answered for them as it is for the owner, by the permission engine's own
/// rule for the owner and by nothing written here. It grants nothing else:
/// the owner the server records does not change, no role is given, and the
/// rules the handlers keep about the recorded owner (H1: nobody acts on the
/// owner) hold against a local session as they hold against everyone.
pub(super) fn server_view<'a>(
    d: &'a Durable,
    everyone: RoleId,
    local: &LocalUsers,
    user: UserId,
) -> ServerView<'a> {
    ServerView {
        owner_id: if local.contains(&user) {
            user
        } else {
            // An identifier no member has: without an owner, nobody passes
            // as one.
            d.owner.unwrap_or(NO_OWNER)
        },
        everyone: d.roles.get(&everyone).map_or(&NOBODY, |role| &role.role),
        limit_caps: d.settings.limit_caps,
        new_members: d.settings.new_members,
    }
}

/// A channel as the permission engine sees it.
pub(super) fn channel_view(channel: &ChannelState) -> ChannelView<'_> {
    ChannelView {
        id: channel.id,
        overwrites: &channel.overwrites,
        limit_caps: channel.limit_caps,
    }
}

/// One member's standing, ready for questions to the permission engine.
pub(super) struct Perm<'a> {
    server: ServerView<'a>,
    roles: Vec<&'a Role>,
    user: UserId,
    joined_at: Timestamp,
    timeout_until: Option<Timestamp>,
}

impl<'a> Perm<'a> {
    /// The standing of `member`. The member does not have to be in `d`: a
    /// login that is being decided asks about a member who is not stored
    /// yet.
    pub(super) fn new(
        d: &'a Durable,
        everyone: RoleId,
        local: &LocalUsers,
        member: &MemberState,
    ) -> Self {
        Self {
            server: server_view(d, everyone, local, member.id),
            roles: member
                .roles
                .iter()
                .filter_map(|role| d.roles.get(role))
                .map(|role| &role.role)
                .collect(),
            user: member.id,
            joined_at: member.joined_at,
            timeout_until: member.timeout_until,
        }
    }

    /// The standing of someone who is not a member and has no role: the
    /// future holder of a join code, for the rules about the roles it
    /// grants.
    pub(super) fn stranger(d: &'a Durable, everyone: RoleId) -> Self {
        Self {
            // Nobody has the identifier 0, and so no local session either.
            server: server_view(d, everyone, &LocalUsers::new(), UserId(0)),
            roles: Vec::new(),
            user: UserId(0),
            joined_at: Timestamp(0),
            timeout_until: None,
        }
    }

    /// The member as the permission engine sees them.
    pub(super) fn member(&self) -> MemberView<'_> {
        MemberView {
            user_id: self.user,
            roles: &self.roles,
            joined_at: self.joined_at,
            timeout_until: self.timeout_until,
            // Temporary speak grants are given by a moderation request,
            // which the schema does not have yet.
            speak_grant: None,
        }
    }

    /// The server as the permission engine sees it.
    pub(super) const fn server(&self) -> &ServerView<'a> {
        &self.server
    }

    /// The effective permissions server-wide.
    pub(super) fn server_wide(&self, now: Timestamp) -> Permissions {
        effective(&self.member(), &self.server, None, now)
    }

    /// The effective permissions in `channel`.
    pub(super) fn in_channel(&self, channel: &ChannelState, now: Timestamp) -> Permissions {
        effective(
            &self.member(),
            &self.server,
            Some(&channel_view(channel)),
            now,
        )
    }

    /// The limits applied server-wide.
    pub(super) fn limits(&self) -> RoleLimits {
        effective_limits(&self.member(), &self.server, None)
    }

    /// The limits applied in `channel`.
    pub(super) fn limits_in(&self, channel: &ChannelState) -> RoleLimits {
        effective_limits(&self.member(), &self.server, Some(&channel_view(channel)))
    }
}

/// A refusal of a request: the status the client sees and, for a conflict,
/// the current value. Boxed, so that the many functions that can refuse
/// return something small.
#[derive(Debug)]
pub(super) struct Reject(Box<(Status, Option<Payload>)>);

impl Reject {
    fn new(code: StatusCode, message: &str) -> Self {
        Self(Box::new((
            Status {
                code: code as i32,
                message: message.to_owned(),
                ..Status::default()
            },
            None,
        )))
    }

    /// The request is malformed or a value failed validation. `message`
    /// names the field.
    pub(super) fn invalid(message: &str) -> Self {
        Self::new(StatusCode::Invalid, message)
    }

    /// The target does not exist, or the member may not see it. The two
    /// cases get the same answer.
    pub(super) fn not_found() -> Self {
        Self::new(StatusCode::NotFound, "not found")
    }

    /// The object changed since the revision the request was based on, or
    /// the request contradicts the current state.
    pub(super) fn conflict(message: &str) -> Self {
        Self::new(StatusCode::Conflict, message)
    }

    /// A role limit, a quota or a capacity would be exceeded.
    pub(super) fn limit(message: &str) -> Self {
        Self::new(StatusCode::LimitExceeded, message)
    }

    /// The request needs a state the session is not in.
    pub(super) fn precondition(message: &str) -> Self {
        Self::new(StatusCode::FailedPrecondition, message)
    }

    /// The server does not carry out this request.
    pub(super) fn unsupported(message: &str) -> Self {
        Self::new(StatusCode::Unsupported, message)
    }

    /// The server failed; nothing was changed.
    pub(super) fn internal() -> Self {
        Self::new(StatusCode::Internal, "the server failed")
    }

    /// The member is over a limit that time lifts: the slow mode of a
    /// channel. `retry_after_ms` says when to try again.
    pub(super) fn slow_down(retry_after_ms: u64) -> Self {
        let mut reject = Self::new(StatusCode::RateLimited, "the channel is in slow mode");
        reject.0.0.retry_after_ms = u32::try_from(retry_after_ms).unwrap_or(u32::MAX);
        reject
    }

    /// The session did this a moment ago and may do it again later: the
    /// preview of a track. `retry_after_ms` says when.
    pub(super) fn too_soon(message: &str, retry_after_ms: u64) -> Self {
        let mut reject = Self::new(StatusCode::RateLimited, message);
        reject.0.0.retry_after_ms = u32::try_from(retry_after_ms).unwrap_or(u32::MAX);
        reject
    }

    /// The member may not do this, for a reason that is neither a missing
    /// permission bit nor a hierarchy rule: the message is not theirs.
    pub(super) fn not_allowed(message: &str) -> Self {
        Self::new(StatusCode::PermissionDenied, message)
    }

    /// The status of the refusal, for a bulk stream or a transfer stream.
    pub(super) fn into_status(self) -> Status {
        self.0.0
    }

    /// Adds the current value to a conflict.
    pub(super) fn with_payload(mut self, payload: Option<Payload>) -> Self {
        self.0.1 = payload;
        self
    }

    /// The status and the payload of the response.
    pub(super) fn into_parts(self) -> (Status, Option<Payload>) {
        *self.0
    }
}

impl From<Denied> for Reject {
    fn from(denied: Denied) -> Self {
        Self(Box::new((status_of_denied(&denied), None)))
    }
}

/// What a request that was carried out answers with. A result that shows a
/// channel is made for the session only after the views are up to date.
pub(super) enum Reply {
    /// No typed result.
    Empty,
    /// A result that does not depend on what the session may see.
    Payload(Box<Payload>),
    /// The channel as it is now, in the result type of the request.
    Channel(ChannelId, fn(v2::ChannelResult) -> Payload),
    /// A chat message as it is now, in the result type of the request.
    Message(Box<StoredMessage>, fn(v2::MessageResult) -> Payload),
    /// The settings as they are now.
    Settings,
}

impl From<Payload> for Reply {
    fn from(payload: Payload) -> Self {
        Self::Payload(Box::new(payload))
    }
}

impl From<Option<Payload>> for Reply {
    fn from(payload: Option<Payload>) -> Self {
        payload.map_or(Self::Empty, Self::from)
    }
}

/// A text of a request, in its normal form; a text that breaks its rule
/// refuses the request as invalid and names the field.
pub(super) fn field<T: AsRef<str>>(
    name: &str,
    checked: Result<T, TextError>,
) -> Result<String, Reject> {
    checked
        .map(|text| text.as_ref().to_owned())
        .map_err(|error| Reject::invalid(&format!("{name}: {error}")))
}

/// Proof that a request passed the gate. A handler takes one by value;
/// only `World::authorize` makes one.
#[derive(Debug)]
pub(super) struct Authorized {
    session: SessionId,
    user: UserId,
    channel: Option<ChannelId>,
    message: Option<MessageHead>,
    held: Permissions,
}

impl Authorized {
    /// The message the request names, when its requirement was evaluated
    /// in the channel of a message.
    pub(super) const fn message(&self) -> Option<MessageHead> {
        self.message
    }

    /// The session that made the request.
    pub(super) const fn session(&self) -> SessionId {
        self.session
    }

    /// The member that session belongs to.
    pub(super) const fn user(&self) -> UserId {
        self.user
    }

    /// The channel the requirement was evaluated in: the one the request
    /// names, the one of the message it names, or the session's voice
    /// channel. `None` for a server-wide requirement and for one that was
    /// evaluated in the voice channels of another member.
    pub(super) const fn channel(&self) -> Option<ChannelId> {
        self.channel
    }

    /// What the member holds where the requirement was evaluated.
    pub(super) const fn held(&self) -> Permissions {
        self.held
    }
}

impl World {
    /// Whether `user` stands where the owner stands right now: the owner
    /// the server records, or the member of a live local session
    /// ([`server_view`]).
    pub(super) fn stands_as_owner(&self, user: UserId) -> bool {
        server_view(&self.d, self.everyone, &self.local, user).owner_id == user
    }

    /// The standing of a member, by id.
    pub(super) fn perm(&self, user: UserId) -> Option<Perm<'_>> {
        self.d
            .members
            .get(&user)
            .map(|member| Perm::new(&self.d, self.everyone, &self.local, member))
    }

    /// Reads from the database. On failure the error is kept for the
    /// outcome and the request is refused with `INTERNAL`.
    pub(super) fn read<T>(
        &mut self,
        read: impl FnOnce(&Storage) -> Result<T, StorageError>,
    ) -> Result<T, Reject> {
        match read(&self.storage) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.storage_error.get_or_insert(error);
                Err(Reject::internal())
            }
        }
    }

    /// The gate: resolves where the requirement applies, tests the
    /// permissions and the hierarchy rule it names, and returns the proof.
    pub(super) fn authorize(
        &mut self,
        session: SessionId,
        requirement: &Requirement,
    ) -> Result<Authorized, Reject> {
        // The one place a requirement needs the database for: the channel
        // of a message.
        let message = match requirement.place {
            Place::Message(id) => Some(
                self.read(|storage| storage.message_head(id))?
                    .ok_or_else(Reject::not_found)?,
            ),
            _ => None,
        };
        let live = self
            .sessions
            .get(&session)
            .ok_or_else(|| Reject::precondition("the session is not connected"))?;
        let user = live.user;
        let perm = self
            .perm(user)
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let now = self.now;

        // A channel the member may not view does not exist for them.
        let visible = |id: ChannelId| -> Result<Permissions, Reject> {
            let channel = self.d.channels.get(&id).ok_or_else(Reject::not_found)?;
            let held = perm.in_channel(channel, now);
            if held.contains(Permissions::VIEW_CHANNEL) {
                Ok(held)
            } else {
                Err(Reject::not_found())
            }
        };
        let (channel, held) =
            match requirement.place {
                Place::Server => (None, perm.server_wide(now)),
                Place::Channel(id) => (Some(id), visible(id)?),
                Place::Message(_) => {
                    let channel = message.map(|message| message.channel);
                    let id = channel.ok_or_else(Reject::not_found)?;
                    (channel, visible(id)?)
                }
                Place::VoiceChannel => {
                    let seat = live.seat.as_ref().ok_or_else(|| {
                        Reject::precondition("the session is in no voice channel")
                    })?;
                    let channel = self.d.channels.get(&seat.channel).ok_or_else(|| {
                        Reject::precondition("the session is in no voice channel")
                    })?;
                    (Some(seat.channel), perm.in_channel(channel, now))
                }
                Place::VoiceOf(target) => {
                    if !self.d.members.contains_key(&target) {
                        return Err(Reject::not_found());
                    }
                    // What the actor holds in every voice channel the member
                    // is in; server-wide when the member is in none.
                    let mut held: Option<Permissions> = None;
                    for seat in self
                        .sessions_of(target)
                        .iter()
                        .filter_map(|id| self.sessions.get(id))
                        .filter_map(|session| session.seat.as_ref())
                    {
                        let here = self
                            .d
                            .channels
                            .get(&seat.channel)
                            .map_or(Permissions::EMPTY, |channel| perm.in_channel(channel, now));
                        held = Some(held.map_or(here, |known| known & here));
                    }
                    (None, held.unwrap_or_else(|| perm.server_wide(now)))
                }
            };
        require(held, requirement.all_of)?;

        match requirement.hierarchy {
            Hierarchy::None => {}
            Hierarchy::TargetRole(id) => {
                let role = self.d.roles.get(&id).ok_or_else(Reject::not_found)?;
                check_hierarchy(
                    &perm.member(),
                    perm.server(),
                    HierarchyTarget::Role(&role.role),
                )?;
            }
            Hierarchy::TargetMember(id) => {
                let target = self.perm(id).ok_or_else(Reject::not_found)?;
                check_hierarchy(
                    &perm.member(),
                    perm.server(),
                    HierarchyTarget::Member(&target.member()),
                )?;
            }
        }
        Ok(Authorized {
            session,
            user,
            channel,
            message,
            held,
        })
    }
}
