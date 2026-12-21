//! Carrying a command out against a signed-in session.
//!
//! [`execute`] is the one place where a [`Command`] becomes requests of the
//! protocol. It sends what the window sends, through the same engine
//! ([`parties_core::SessionHandle`]), and hands every result to the caller
//! as an [`Output`]: it prints nothing itself.
//!
//! What a command needs to know about the server before it asks (the
//! current revision of a channel, the permissions a role has now, the id
//! of `@everyone`) comes from the mirror of the server's state, which is
//! the snapshot the server sent when the session signed in. An object the
//! mirror does not hold is asked about anyway where there is a request to
//! send, so that the answer is the server's; where there is none (`channel
//! show`), the command fails as NOT_FOUND.

use core::fmt::Write as _;
use core::time::Duration;

use parties_core::{
    BulkRequest, PictureError, PictureHash, PictureLookup, Request, RequestError, SessionHandle,
    SessionState,
};
use parties_identity::Zeroizing;
use parties_identity::handshake::{PasswordKdfParams, PasswordKey};
use parties_perm::{CATALOGUE, PermissionScope};
use parties_proto::bytes::Bytes;
use parties_proto::v2;

use crate::command::{
    AuditQuery, ChannelEdit, Command, NewBan, NewChannel, NewRole, OverwriteTarget, PermissionEdit,
    RoleEdit, RoleRef,
};
use crate::connect;
use crate::error::CtlError;
use crate::output::{Names, Output, PermissionRow, ServerPicture, Status};
use crate::settings::LimitName;

/// The most rows `--all` collects before it stops: a listing is held in
/// memory until it is printed.
pub const MAX_ROWS: usize = 100_000;

/// How long `audit tail --follow` waits between two looks at the log.
pub const FOLLOW_INTERVAL: Duration = Duration::from_secs(2);

/// The length of the random salt of a new join password, in bytes.
const SALT_LEN: usize = 16;

/// How long `settings picture show` waits for the server to send the
/// picture its settings name.
pub const PICTURE_WAIT: Duration = Duration::from_secs(20);

/// What the caller does with a result. The flag says that the result
/// continues the one before it: a later batch of `audit tail --follow`.
pub type Emit<'a> = &'a mut dyn FnMut(&Output, &Names, bool) -> Result<(), CtlError>;

/// The secrets a command needs besides the join credential, read before
/// anything was sent.
#[derive(Default)]
pub struct Secrets {
    /// The new join password of `settings password`.
    pub new_password: Option<Zeroizing<String>>,
    /// The file of `settings picture set`, checked to be a picture.
    pub picture: Option<Bytes>,
}

/// The names a table shows next to ids, from the mirror.
#[must_use]
pub fn names(state: &SessionState) -> Names {
    Names {
        roles: state
            .roles
            .values()
            .map(|role| (role.id, role.name.clone()))
            .collect(),
        channels: state
            .channels
            .values()
            .map(|channel| (channel.id, channel.name.clone()))
            .collect(),
        members: state
            .members
            .values()
            .map(|member| (member.user_id, SessionState::member_name(member).to_owned()))
            .collect(),
    }
}

/// The permission catalogue as rows: `permissions`.
#[must_use]
pub fn permission_rows() -> Vec<PermissionRow> {
    CATALOGUE
        .iter()
        .map(|info| PermissionRow {
            name: info.name,
            bit: info.bit,
            group: info.group.title(),
            scope: match info.scope {
                PermissionScope::Server => "server",
                PermissionScope::Channel => "channel",
            },
            grants: info.grants,
        })
        .collect()
}

/// A command under way: the session, and the reason of the command line.
struct Run<'a> {
    session: &'a SessionHandle,
    reason: &'a str,
}

impl Run<'_> {
    /// Sends an administrative request with the reason of the command
    /// line.
    async fn ask<R: Request>(&self, request: R) -> Result<R::Response, CtlError> {
        self.session
            .request_with_reason(request, self.reason)
            .await
            .map_err(CtlError::from)
    }

    async fn fetch<B: BulkRequest>(&self, request: B) -> Result<B::Page, CtlError> {
        self.session.fetch(request).await.map_err(CtlError::from)
    }

    fn state(&self) -> std::sync::Arc<SessionState> {
        self.session.state()
    }

    fn role_id(&self, role: RoleRef) -> u64 {
        match role {
            RoleRef::Id(id) => id,
            RoleRef::Everyone => self.state().everyone_role_id,
        }
    }
}

impl Run<'_> {
    /// The picture the settings of the server name, as the server sends
    /// it: asked for, and waited for at most [`PICTURE_WAIT`].
    async fn server_picture(&self) -> Result<Option<Box<ServerPicture>>, CtlError> {
        let deadline = tokio::time::Instant::now() + PICTURE_WAIT;
        // Listened to before the first look, so that the picture cannot
        // come in between.
        let mut changes = self.session.reader().changes();
        loop {
            match self.session.server_picture() {
                PictureLookup::None => return Ok(None),
                PictureLookup::Ready(picture) => {
                    return Ok(Some(Box::new(ServerPicture {
                        sha512: hex(PictureHash::of(&picture.bytes).as_bytes()),
                        format: picture_format(&picture.bytes),
                        bytes: picture.bytes,
                    })));
                }
                PictureLookup::Unavailable => {
                    return Err(CtlError::Local(
                        "the server did not send the picture its settings name".to_owned(),
                    ));
                }
                PictureLookup::Pending => {}
            }
            match tokio::time::timeout_at(deadline, changes.next()).await {
                Ok(Some(_)) => {}
                Ok(None) => return Err(RequestError::Disconnected.into()),
                Err(_) => return Err(RequestError::TimedOut.into()),
            }
        }
    }
}

/// A picture the server refused is the server's answer; anything else is
/// a failure on this side (the file was checked before it was sent).
fn picture_error(error: PictureError) -> CtlError {
    match error {
        PictureError::Request(error) => CtlError::Request(error),
        other => CtlError::Local(other.to_string()),
    }
}

/// `jpeg` or `png`, as the content of a picture says.
fn picture_format(bytes: &[u8]) -> &'static str {
    match parties_core::pictures::check_own(bytes) {
        Ok(v2::PictureFormat::Jpeg) => "jpeg",
        Ok(v2::PictureFormat::Png) => "png",
        _ => "unknown",
    }
}

/// Lower-case hex digits.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn caps_of(base: Option<v2::LimitCaps>, edits: &[(LimitName, Option<u32>)]) -> v2::LimitCaps {
    let mut caps = base.unwrap_or_default();
    for (limit, value) in edits {
        limit.set_cap(&mut caps, *value);
    }
    caps
}

fn limits_of(base: Option<v2::RoleLimits>, edits: &[(LimitName, u32)]) -> v2::RoleLimits {
    let mut limits = base.unwrap_or_default();
    for (limit, value) in edits {
        limit.set_role(&mut limits, *value);
    }
    limits
}

fn status(state: &SessionState) -> Status {
    Status {
        name: state.server_name().to_owned(),
        address: state.address.to_string(),
        server_key: state.server_key.to_string(),
        fingerprint: state.server_key.fingerprint().to_string(),
        words: state.server_key.fingerprint().words().to_string(),
        user_id: state.user_id,
        user_name: SessionState::member_name(&state.me).to_owned(),
        session_id: state.server_session_id,
        is_owner: state.owner_id != 0 && state.owner_id == state.user_id,
        owner_id: state.owner_id,
        permissions: state.server_permissions.bits(),
        settings_revision: state.settings.revision,
        members: state.member_count,
        channels: state.channels.len(),
        roles: state.roles.len(),
        join_policy: v2::JoinPolicy::try_from(state.settings.join_policy)
            .unwrap_or(v2::JoinPolicy::Unspecified),
    }
}

/// Derives the verifier of a new join password with a fresh salt and the
/// recommended parameters. Argon2id takes its time and its memory, so this
/// runs on the blocking pool.
async fn join_password(password: Zeroizing<String>) -> Result<v2::JoinPassword, CtlError> {
    let failed = |what: &dyn core::fmt::Display| {
        CtlError::Local(format!("the join password could not be processed: {what}"))
    };
    let mut salt = [0u8; SALT_LEN];
    getrandom::fill(&mut salt).map_err(|error| failed(&error))?;
    let params = PasswordKdfParams::recommended(&salt).map_err(|error| failed(&error))?;
    let kdf = v2::PasswordKdf {
        algorithm: v2::KdfAlgorithm::Argon2id as i32,
        salt: Bytes::copy_from_slice(params.salt()),
        memory_kib: params.memory_kib(),
        iterations: params.iterations(),
        parallelism: params.parallelism(),
    };
    let key = tokio::task::spawn_blocking(move || PasswordKey::derive(&password, &params))
        .await
        .map_err(|error| failed(&error))?
        .map_err(|error| failed(&error))?;
    Ok(v2::JoinPassword {
        kdf: Some(kdf),
        key: Bytes::copy_from_slice(key.expose()),
    })
}

impl Run<'_> {
    async fn update_settings(
        &self,
        revision: Option<u64>,
        change: impl FnOnce(&mut v2::UpdateServerSettings, &v2::ServerSettings),
    ) -> Result<Output, CtlError> {
        let state = self.state();
        let mut update = v2::UpdateServerSettings {
            base_revision: revision.unwrap_or(state.settings.revision),
            ..Default::default()
        };
        change(&mut update, &state.settings);
        let settings = self.ask(update).await?;
        Ok(Output::Settings(Box::new(settings)))
    }

    async fn create_channel(&self, new: &NewChannel) -> Result<Output, CtlError> {
        let channel = self
            .ask(v2::CreateChannel {
                kind: new.kind as i32,
                parent_id: new.parent,
                name: new.name.clone(),
                topic: new.topic.clone(),
                user_limit: new.user_limit,
                limit_caps: (!new.caps.is_empty()).then(|| caps_of(None, &new.caps)),
                slow_mode_seconds: new.slow_mode,
                // Overwrites are set afterwards, with `overwrite set`.
                overwrites: Vec::new(),
            })
            .await?;
        Ok(Output::Channel(Box::new(channel)))
    }

    /// The revision a change to a channel is based on: the one the command
    /// line names, or the one in the mirror. A channel the mirror does not
    /// hold gets 0, and the server answers for it.
    fn channel_revision(&self, id: u64, revision: Option<u64>) -> u64 {
        revision.unwrap_or_else(|| {
            self.state()
                .channels
                .get(id)
                .map_or(0, |channel| channel.revision)
        })
    }

    async fn update_channel(
        &self,
        id: u64,
        edit: &ChannelEdit,
        revision: Option<u64>,
    ) -> Result<Output, CtlError> {
        let current = self.state().channels.get(id).cloned();
        let channel = self
            .ask(v2::UpdateChannel {
                channel_id: id,
                base_revision: self.channel_revision(id, revision),
                name: edit.name.clone(),
                topic: edit.topic.clone(),
                parent_id: edit.parent,
                user_limit: edit.user_limit,
                // The request replaces all caps, so the ones that are not
                // named are sent as they are.
                limit_caps: (!edit.caps.is_empty()).then(|| {
                    caps_of(
                        current.as_ref().and_then(|channel| channel.limit_caps),
                        &edit.caps,
                    )
                }),
                slow_mode_seconds: edit.slow_mode,
            })
            .await?;
        Ok(Output::Channel(Box::new(channel)))
    }

    fn overwrite_target(&self, target: OverwriteTarget) -> v2::overwrite::Target {
        match target {
            OverwriteTarget::Role(role) => v2::overwrite::Target::RoleId(self.role_id(role)),
            OverwriteTarget::Member(member) => v2::overwrite::Target::UserId(member),
        }
    }

    async fn create_role(&self, new: &NewRole) -> Result<Output, CtlError> {
        let role = self
            .ask(v2::CreateRole {
                name: new.name.clone(),
                color: new.color,
                permissions: new.permissions.bits(),
                limits: (!new.limits.is_empty()).then(|| limits_of(None, &new.limits)),
                hoisted: new.hoisted,
                mentionable: new.mentionable,
                requires_hardware_key: new.requires_hardware_key,
            })
            .await?;
        Ok(Output::Role(Box::new(role)))
    }

    async fn update_role(
        &self,
        role: RoleRef,
        edit: &RoleEdit,
        revision: Option<u64>,
    ) -> Result<Output, CtlError> {
        let id = self.role_id(role);
        let current = self.state().roles.get(id).cloned();
        // A role the mirror does not hold has no bits to keep: the request
        // goes out all the same, and the server answers for the role.
        let held = current.as_ref().map_or(0, |role| role.permissions);
        let permissions = edit.permissions.map(|edit| match edit {
            PermissionEdit::Set(set) => set.bits(),
            // On the raw mask, so that bits this version does not know
            // stay as they are.
            PermissionEdit::Change { grant, revoke } => (held | grant.bits()) & !revoke.bits(),
        });
        let updated = self
            .ask(v2::UpdateRole {
                role_id: id,
                base_revision: revision
                    .unwrap_or_else(|| current.as_ref().map_or(0, |role| role.revision)),
                name: edit.name.clone(),
                color: edit.color,
                permissions,
                // The request replaces all limits, so the ones that are
                // not named are sent as they are.
                limits: (!edit.limits.is_empty()).then(|| {
                    limits_of(current.as_ref().and_then(|role| role.limits), &edit.limits)
                }),
                hoisted: edit.hoisted,
                mentionable: edit.mentionable,
                requires_hardware_key: edit.requires_hardware_key,
            })
            .await?;
        Ok(Output::Role(Box::new(updated)))
    }

    async fn list_members(
        &self,
        query: &str,
        role: u64,
        mut after: u64,
        limit: u32,
        all: bool,
    ) -> Result<Output, CtlError> {
        let mut members = Vec::new();
        loop {
            let page = self
                .fetch(v2::ListMembers {
                    after_id: after,
                    limit,
                    query: query.to_owned(),
                    role_id: role,
                    user_ids: Vec::new(),
                })
                .await?;
            let last = page.members.last().map(|member| member.user_id);
            members.extend(page.members);
            match last {
                // A page that does not move forward would never end.
                Some(last)
                    if all && !page.reached_end && last > after && members.len() < MAX_ROWS =>
                {
                    after = last;
                }
                _ => {
                    return Ok(Output::Members {
                        members,
                        reached_end: page.reached_end,
                    });
                }
            }
        }
    }

    async fn show_member(&self, id: u64) -> Result<Output, CtlError> {
        let page = self
            .fetch(v2::ListMembers {
                user_ids: vec![id],
                ..Default::default()
            })
            .await?;
        let member = page
            .members
            .into_iter()
            .find(|member| member.user_id == id)
            .ok_or(CtlError::Missing { what: "member", id })?;
        let voice = self
            .state()
            .voice_states
            .values()
            .filter(|state| state.user_id == id)
            .map(|state| v2::VoiceState::clone(state))
            .collect();
        Ok(Output::Member {
            member: Box::new(member),
            voice,
        })
    }

    async fn list_bans(&self, mut before: u64, limit: u32, all: bool) -> Result<Output, CtlError> {
        let mut bans = Vec::new();
        loop {
            let page = self
                .fetch(v2::ListBans {
                    before_id: before,
                    limit,
                })
                .await?;
            let last = page.bans.last().map(|ban| ban.id);
            bans.extend(page.bans);
            match last {
                Some(last)
                    if all
                        && !page.reached_end
                        && (before == 0 || last < before)
                        && bans.len() < MAX_ROWS =>
                {
                    before = last;
                }
                _ => {
                    return Ok(Output::Bans {
                        bans,
                        reached_end: page.reached_end,
                    });
                }
            }
        }
    }

    async fn list_join_codes(
        &self,
        mut before: u64,
        limit: u32,
        all: bool,
        include_inactive: bool,
        creator: u64,
    ) -> Result<Output, CtlError> {
        let mut join_codes = Vec::new();
        loop {
            let page = self
                .fetch(v2::ListJoinCodes {
                    before_id: before,
                    limit,
                    include_inactive,
                    creator_id: creator,
                })
                .await?;
            let last = page.join_codes.last().map(|code| code.id);
            join_codes.extend(page.join_codes);
            match last {
                Some(last)
                    if all
                        && !page.reached_end
                        && (before == 0 || last < before)
                        && join_codes.len() < MAX_ROWS =>
                {
                    before = last;
                }
                _ => {
                    return Ok(Output::JoinCodes {
                        join_codes,
                        reached_end: page.reached_end,
                    });
                }
            }
        }
    }

    async fn create_join_code(
        &self,
        label: &str,
        max_uses: u32,
        lifetime: u32,
        roles: &[u64],
    ) -> Result<Output, CtlError> {
        let result = self
            .ask(v2::CreateJoinCode {
                label: label.to_owned(),
                max_uses,
                lifetime_seconds: lifetime,
                role_ids: roles.to_vec(),
            })
            .await?;
        // The code is shown once, so an answer without a usable one is a
        // failure the user must see: the code exists and nobody has it.
        let code = connect::created_code(self.session, &result.code)
            .ok_or(CtlError::Request(RequestError::MalformedResponse))?;
        Ok(Output::JoinCodeCreated {
            join_code: Box::new(result.join_code.unwrap_or_default()),
            code: code.to_code().to_string(),
            link: code.to_uri().to_string(),
        })
    }

    fn audit_request(
        query: &AuditQuery,
        anchor: Option<v2::fetch_audit_log::Anchor>,
        now_ms: u64,
    ) -> v2::FetchAuditLog {
        v2::FetchAuditLog {
            anchor,
            limit: query.limit,
            actor_id: query.actor,
            action: query
                .action
                .map_or(v2::AuditAction::Unspecified as i32, |action| action as i32),
            target: query.target.map(|target| v2::AuditTarget {
                kind: target.kind as i32,
                id: target.id,
                name: String::new(),
            }),
            since_ms: query.since.map_or(0, |since| since.resolve(now_ms)),
            until_ms: query.until.map_or(0, |until| until.resolve(now_ms)),
        }
    }

    async fn audit(&self, query: &AuditQuery, now_ms: u64, emit: Emit<'_>) -> Result<(), CtlError> {
        use v2::fetch_audit_log::Anchor;

        let anchor = match (query.before, query.after) {
            (0, 0) => None,
            (before, 0) => Some(Anchor::BeforeId(before)),
            (_, after) => Some(Anchor::AfterId(after)),
        };
        let mut page = self
            .fetch(Self::audit_request(query, anchor, now_ms))
            .await?;
        if !query.follow {
            return emit(
                &Output::Audit {
                    entries: page.entries,
                    reached_end: page.reached_end,
                },
                &names(&self.state()),
                false,
            );
        }

        // Following: every batch the oldest first, as it is written. The
        // newest page comes newest first; a page after an id comes oldest
        // first already.
        if query.after == 0 {
            page.entries.reverse();
        }
        let mut last = query.after;
        let mut continued = false;
        loop {
            let newest = page.entries.iter().map(|entry| entry.id).max();
            if !page.entries.is_empty() || !continued {
                emit(
                    &Output::Audit {
                        entries: page.entries,
                        reached_end: page.reached_end,
                    },
                    &names(&self.state()),
                    continued,
                )?;
                continued = true;
            }
            let caught_up = match newest {
                Some(newest) if newest > last => {
                    last = newest;
                    // More may wait behind a full page.
                    page.reached_end
                }
                _ => true,
            };
            if caught_up {
                tokio::time::sleep(FOLLOW_INTERVAL).await;
            }
            page = if last == 0 {
                // The log was empty: its first entries are its newest.
                let mut page = self.fetch(Self::audit_request(query, None, now_ms)).await?;
                page.entries.reverse();
                page
            } else {
                self.fetch(Self::audit_request(
                    query,
                    Some(Anchor::AfterId(last)),
                    now_ms,
                ))
                .await?
            };
        }
    }
}

/// Carries one command out and hands every result to `emit`.
///
/// `now_ms` is the wall clock, for the filters of the audit log that are
/// given as "that long ago".
///
/// # Errors
///
/// A [`CtlError`]: what the server answered, a connection that was lost,
/// or what `emit` returned.
pub async fn execute(
    session: &SessionHandle,
    command: &Command,
    reason: &str,
    secrets: Secrets,
    now_ms: u64,
    emit: Emit<'_>,
) -> Result<(), CtlError> {
    let run = Run { session, reason };
    let output = match command {
        Command::AuditTail(query) => return run.audit(query, now_ms, emit).await,
        other => run.one(other, secrets).await?,
    };
    emit(&output, &names(&session.state()), false)
}

impl Run<'_> {
    /// Every command with exactly one result.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per command of the protocol: the table reads best in one piece"
    )]
    async fn one(&self, command: &Command, secrets: Secrets) -> Result<Output, CtlError> {
        let state = self.state();
        Ok(match command {
            Command::Status => Output::Status(Box::new(status(&state))),
            Command::Stats => Output::Stats(Box::new(self.ask(v2::FetchServerStats {}).await?)),

            Command::SettingsGet { key: None } => {
                Output::Settings(Box::new(v2::ServerSettings::clone(&state.settings)))
            }
            Command::SettingsGet { key: Some(key) } => Output::Setting {
                key: *key,
                value: key.read(&state.settings),
            },
            Command::SettingsSet { changes, revision } => {
                self.update_settings(*revision, |update, _| {
                    for (key, value) in changes {
                        key.apply(value, update);
                    }
                })
                .await?
            }
            Command::SettingsPassword { revision, .. } => {
                let password = secrets.new_password.ok_or_else(|| {
                    CtlError::Local("the new join password was not read".to_owned())
                })?;
                let verifier = join_password(password).await?;
                self.update_settings(*revision, |update, _| {
                    update.join_password = Some(verifier);
                })
                .await?
            }
            Command::SettingsNewMembers {
                period_ms,
                require_role,
                restricted,
                revision,
            } => {
                self.update_settings(*revision, |update, current| {
                    // The request replaces the whole policy.
                    let mut policy = current.new_members.unwrap_or_default();
                    if let Some(period_ms) = period_ms {
                        policy.period_ms = *period_ms;
                    }
                    if let Some(require_role) = require_role {
                        policy.require_role = *require_role;
                    }
                    if let Some(restricted) = restricted {
                        policy.restricted = restricted.bits();
                    }
                    update.new_members = Some(policy);
                })
                .await?
            }
            Command::SettingsCaps { caps, revision } => {
                self.update_settings(*revision, |update, current| {
                    update.limit_caps = Some(caps_of(current.limit_caps, caps));
                })
                .await?
            }
            Command::PictureShow { .. } => Output::Picture(self.server_picture().await?),
            Command::PictureSet { .. } => {
                let bytes = secrets
                    .picture
                    .ok_or_else(|| CtlError::Local("the picture was not read".to_owned()))?;
                self.session
                    .set_server_picture(bytes.clone())
                    .await
                    .map_err(picture_error)?;
                Output::Picture(Some(Box::new(ServerPicture {
                    sha512: hex(PictureHash::of(&bytes).as_bytes()),
                    format: picture_format(&bytes),
                    bytes,
                })))
            }
            Command::PictureRemove => {
                self.session
                    .remove_server_picture()
                    .await
                    .map_err(picture_error)?;
                Output::Done
            }

            Command::ChannelList => Output::Channels(
                state
                    .channels
                    .values()
                    .map(|channel| v2::Channel::clone(channel))
                    .collect(),
            ),
            Command::ChannelShow { id } => {
                let channel = state.channels.get(*id).ok_or(CtlError::Missing {
                    what: "channel",
                    id: *id,
                })?;
                Output::Channel(Box::new(v2::Channel::clone(channel)))
            }
            Command::ChannelCreate(new) => self.create_channel(new).await?,
            Command::ChannelUpdate { id, edit, revision } => {
                self.update_channel(*id, edit, *revision).await?
            }
            Command::ChannelOrder { parent, ids } => {
                self.ask(v2::ReorderChannels {
                    parent_id: *parent,
                    channel_ids: ids.clone(),
                })
                .await?;
                Output::Done
            }
            Command::ChannelDelete { id } => {
                self.ask(v2::DeleteChannel { channel_id: *id }).await?;
                Output::Done
            }
            Command::ChannelSync { id, revision } => Output::Channel(Box::new(
                self.ask(v2::SyncChannelPermissions {
                    channel_id: *id,
                    base_revision: self.channel_revision(*id, *revision),
                })
                .await?,
            )),
            Command::OverwriteList { channel } => {
                let found = state.channels.get(*channel).ok_or(CtlError::Missing {
                    what: "channel",
                    id: *channel,
                })?;
                Output::Overwrites {
                    channel_id: *channel,
                    overwrites: found.overwrites.clone(),
                }
            }
            Command::OverwriteSet {
                channel,
                target,
                allow,
                deny,
                revision,
            } => Output::Channel(Box::new(
                self.ask(v2::SetOverwrite {
                    channel_id: *channel,
                    base_revision: self.channel_revision(*channel, *revision),
                    overwrite: Some(v2::Overwrite {
                        target: Some(self.overwrite_target(*target)),
                        allow: allow.bits(),
                        deny: deny.bits(),
                    }),
                })
                .await?,
            )),
            Command::OverwriteDelete {
                channel,
                target,
                revision,
            } => Output::Channel(Box::new(
                self.ask(v2::DeleteOverwrite {
                    channel_id: *channel,
                    base_revision: self.channel_revision(*channel, *revision),
                    target: Some(match self.overwrite_target(*target) {
                        v2::overwrite::Target::RoleId(role) => {
                            v2::delete_overwrite::Target::RoleId(role)
                        }
                        v2::overwrite::Target::UserId(user) => {
                            v2::delete_overwrite::Target::UserId(user)
                        }
                    }),
                })
                .await?,
            )),

            Command::RoleList => Output::Roles(
                state
                    .roles
                    .values()
                    .map(|role| v2::Role::clone(role))
                    .collect(),
            ),
            Command::RoleShow { role } => {
                let id = self.role_id(*role);
                let found = state
                    .roles
                    .get(id)
                    .ok_or(CtlError::Missing { what: "role", id })?;
                Output::Role(Box::new(v2::Role::clone(found)))
            }
            Command::RoleCreate(new) => self.create_role(new).await?,
            Command::RoleUpdate {
                role,
                edit,
                revision,
            } => self.update_role(*role, edit, *revision).await?,
            Command::RoleOrder { ids } => {
                self.ask(v2::ReorderRoles {
                    role_ids: ids.clone(),
                })
                .await?;
                Output::Done
            }
            Command::RoleDelete { id } => {
                self.ask(v2::DeleteRole { role_id: *id }).await?;
                Output::Done
            }
            Command::RoleAssign { role, member } => {
                self.ask(v2::AssignRole {
                    user_id: *member,
                    role_id: *role,
                })
                .await?;
                Output::Done
            }
            Command::RoleRevoke { role, member } => {
                self.ask(v2::RevokeRole {
                    user_id: *member,
                    role_id: *role,
                })
                .await?;
                Output::Done
            }

            Command::MemberList {
                query,
                role,
                after,
                limit,
                all,
            } => {
                self.list_members(query, *role, *after, *limit, *all)
                    .await?
            }
            Command::MemberShow { id } => self.show_member(*id).await?,
            Command::MemberNickname { id, nickname } => {
                self.ask(v2::SetNickname {
                    user_id: *id,
                    nickname: nickname.clone(),
                })
                .await?;
                Output::Done
            }
            Command::MemberKick { id } => {
                self.ask(v2::KickMember { user_id: *id }).await?;
                Output::Done
            }
            Command::Ban(NewBan { member, duration }) => Output::Ban(Box::new(
                self.ask(v2::BanMember {
                    user_id: *member,
                    duration_seconds: *duration,
                })
                .await?,
            )),
            Command::Unban { ban } => {
                self.ask(v2::UnbanMember { ban_id: *ban }).await?;
                Output::Done
            }
            Command::MemberTimeout { id, duration } => {
                self.ask(v2::TimeoutMember {
                    user_id: *id,
                    duration_seconds: *duration,
                })
                .await?;
                Output::Done
            }
            Command::MemberMute { id, muted } => {
                self.ask(v2::ServerMute {
                    user_id: *id,
                    muted: *muted,
                })
                .await?;
                Output::Done
            }
            Command::MemberDeafen { id, deafened } => {
                self.ask(v2::ServerDeafen {
                    user_id: *id,
                    deafened: *deafened,
                })
                .await?;
                Output::Done
            }
            Command::MemberMove {
                id,
                channel,
                session,
            } => {
                self.ask(v2::MoveMember {
                    user_id: *id,
                    channel_id: *channel,
                    session_id: *session,
                })
                .await?;
                Output::Done
            }
            Command::MemberDisconnect { id, session } => {
                self.ask(v2::DisconnectMember {
                    user_id: *id,
                    session_id: *session,
                })
                .await?;
                Output::Done
            }
            Command::MemberRemovePicture { id } => {
                self.ask(v2::RemovePicture { user_id: *id }).await?;
                Output::Done
            }

            Command::BanList { before, limit, all } => {
                self.list_bans(*before, *limit, *all).await?
            }

            Command::JoinCodeCreate {
                label,
                max_uses,
                lifetime,
                roles,
            } => {
                self.create_join_code(label, *max_uses, *lifetime, roles)
                    .await?
            }
            Command::JoinCodeList {
                before,
                limit,
                all,
                include_inactive,
                creator,
            } => {
                self.list_join_codes(*before, *limit, *all, *include_inactive, *creator)
                    .await?
            }
            Command::JoinCodeRevoke { id } => {
                self.ask(v2::RevokeJoinCode { join_code_id: *id }).await?;
                Output::Done
            }

            Command::MessageDelete { id } => {
                self.ask(v2::DeleteMessage { message_id: *id }).await?;
                Output::Done
            }
            Command::MessagePin { id, pinned: true } => {
                self.ask(v2::PinMessage { message_id: *id }).await?;
                Output::Done
            }
            Command::MessagePin { id, pinned: false } => {
                self.ask(v2::UnpinMessage { message_id: *id }).await?;
                Output::Done
            }

            // These never reach a session.
            Command::AuditTail(_)
            | Command::Permissions
            | Command::IdentityNew { .. }
            | Command::IdentityShow => {
                return Err(CtlError::Local(
                    "this command is not carried out against a server".to_owned(),
                ));
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_and_limits_keep_what_is_not_named() {
        let base = v2::LimitCaps {
            max_video_height: Some(720),
            max_video_fps: Some(30),
            ..Default::default()
        };
        let caps = caps_of(
            Some(base),
            &[
                (LimitName::MaxVideoFps, None),
                (LimitName::MaxUploadSize, Some(50)),
            ],
        );
        assert_eq!(
            caps,
            v2::LimitCaps {
                max_video_height: Some(720),
                max_video_fps: None,
                max_upload_size: Some(50),
                ..Default::default()
            }
        );
        let limits = limits_of(
            Some(v2::RoleLimits {
                max_upload_size: 50,
                ..Default::default()
            }),
            &[(LimitName::MaxVideoHeight, 1080)],
        );
        assert_eq!(limits.max_upload_size, 50);
        assert_eq!(limits.max_video_height, 1080);
        assert_eq!(caps_of(None, &[]), v2::LimitCaps::default());
    }

    #[test]
    fn the_catalogue_is_listed_whole() {
        let rows = permission_rows();
        assert_eq!(rows.len(), CATALOGUE.len());
        let view = rows
            .iter()
            .find(|row| row.name == "ViewChannel")
            .expect("listed");
        assert_eq!((view.bit, view.scope), (0, "channel"));
        let manage = rows
            .iter()
            .find(|row| row.name == "ManageServer")
            .expect("listed");
        assert_eq!(manage.scope, "server");
        assert!(
            rows.iter()
                .all(|row| !row.grants.is_empty() && !row.group.is_empty())
        );
    }

    #[test]
    fn the_audit_request_carries_the_filters() {
        let query = AuditQuery {
            limit: 10,
            actor: 5,
            action: Some(v2::AuditAction::MemberKicked),
            target: Some(crate::command::AuditTargetFilter {
                kind: v2::AuditTargetKind::Member,
                id: 7,
            }),
            since: Some(crate::text::Moment::Ago(Duration::from_secs(60))),
            until: Some(crate::text::Moment::At(99)),
            ..Default::default()
        };
        let request = Run::audit_request(
            &query,
            Some(v2::fetch_audit_log::Anchor::AfterId(3)),
            1_000_000,
        );
        assert_eq!(
            request,
            v2::FetchAuditLog {
                anchor: Some(v2::fetch_audit_log::Anchor::AfterId(3)),
                limit: 10,
                actor_id: 5,
                action: v2::AuditAction::MemberKicked as i32,
                target: Some(v2::AuditTarget {
                    kind: v2::AuditTargetKind::Member as i32,
                    id: 7,
                    name: String::new(),
                }),
                since_ms: 940_000,
                until_ms: 99,
            }
        );
        assert_eq!(
            Run::audit_request(&AuditQuery::default(), None, 5),
            v2::FetchAuditLog::default()
        );
    }
}
