//! What the outcome of an effect, and a change of the sessions, do to the
//! view state: the second pure function next to [`route`](super::route).

use core::time::Duration;

use parties_core::{
    CameraPreviewState, ConnectionState, DisconnectReason, KeyChange, NamedKey, RequestError,
    VideoError,
};
use parties_identity::{JoinLink, KeyHash};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind};

use super::super::effect::{
    Answer, Connected, Effect, KeyFailure, Outcome, Page, PageKind, PartyRequest, Rows, Then,
};
use super::super::lists::lifetime_label;
use super::super::project::role_color;
use super::super::source::{PartyData, SessionSource, Sources};
use super::super::text;
use super::super::view::{JoinLine, PartyPages, ViewState};
use super::{ask, chat, devices, lookup, show_party, stream_on_show, video};
use crate::model::{
    AdminChannel, ChannelId, CheckedPhrase, HardwareKeyName, JoinDialog, JoinHolds, JoinServer,
    KeyDialog, KeyFault, KeyKind, KeyProblem, NewJoinCode, Onboarding, PartyId, Prompt, Role,
    RoleId, RoleKind, RoomId, TrustDialog, TrustKind, View,
};

/// Closes the dialog that waits for the system's dialog, when it is the
/// one that is open: the request it waited for has ended.
fn close_key_wait(view: &mut ViewState) {
    if matches!(view.key_dialog, Some(KeyDialog::Waiting(_))) {
        view.key_dialog = None;
    }
}

/// The first page of a list.
const fn first_page(kind: PageKind) -> Page {
    match kind {
        PageKind::Members => Page::Members { after: 0 },
        PageKind::JoinCodes => Page::JoinCodes,
        PageKind::Bans => Page::Bans,
        PageKind::Audit => Page::Audit { before: 0 },
    }
}

/// A join code right after it was created, as the window shows it this
/// once. The party answers with the whole code: its address as its host
/// configured it, the hash of its key and the secret. A code that is
/// none, or that names another key than the party of the session has, is
/// not shown: it would lead a new person somewhere else.
fn new_code(
    data: &PartyData,
    pages: &mut PartyPages,
    result: &v2::CreateJoinCodeResult,
    now_ms: i64,
) -> Option<NewJoinCode> {
    let record = result.join_code.as_ref()?;
    let whole = JoinLink::parse_code(&result.code)
        .ok()
        .filter(|code| code.key_hash().matches(&data.server_key) && code.join_code().is_some())?;
    let expires_ms = i64::try_from(record.expires_at_ms).unwrap_or(i64::MAX);
    Some(NewJoinCode {
        id: pages.handles.of(record.id),
        code: whole.to_code().as_str().to_owned(),
        link: whole.to_uri().as_str().to_owned(),
        role: RoleId(
            record
                .role_ids
                .first()
                .copied()
                .filter(|role| data.roles.contains(*role))
                .unwrap_or(data.everyone_role_id),
        ),
        expires: if expires_ms > now_ms && record.expires_at_ms != 0 {
            lifetime_label(Duration::from_millis((expires_ms - now_ms).unsigned_abs()))
        } else {
            String::new()
        },
        note: record.label.clone(),
        validity: NewJoinCode::validity_text(
            record.max_uses,
            &if record.expires_at_ms == 0 {
                String::new()
            } else {
                format!("until {}", text::date_time(expires_ms))
            },
        ),
    })
}

/// A role of the wire as the role editor holds it.
fn edited_role(data: &PartyData, role: &v2::Role) -> Role {
    Role {
        id: RoleId(role.id),
        name: role.name.clone(),
        color: role_color(role.color),
        kind: if role.id == data.everyone_role_id {
            RoleKind::Everyone
        } else {
            RoleKind::Custom
        },
        member_count: 0,
        hoisted: role.hoisted,
        mentionable: role.mentionable,
        permissions: Permissions::from_bits_truncate(role.permissions),
        holders: Vec::new(),
    }
}

/// The request was answered: what the window does about it.
fn answered(
    view: &mut ViewState,
    sources: &Sources,
    party: u64,
    then: Then,
    answer: Answer,
    now_ms: i64,
) -> Vec<Effect> {
    let Some(session) = sources.session_of(party) else {
        return Vec::new();
    };
    let data = &session.data;
    let fetch = |kind| Effect::Fetch {
        session: session.key,
        party,
        page: first_page(kind),
    };
    match (then, answer) {
        (Then::ShowCodeInPrompt, Answer::JoinCode(result)) => {
            let pages = view.admin.pages.entry(party).or_default();
            let listed = pages.codes_loaded;
            // The code is in the list of the Join codes page from now on;
            // its full text is in the dialog and nowhere else.
            if let Some(code) = new_code(data, pages, &result, now_ms)
                && view.front == Some(party)
            {
                view.prompt = Some(Prompt::JoinCode(code));
            }
            if listed {
                vec![fetch(PageKind::JoinCodes)]
            } else {
                Vec::new()
            }
        }
        (Then::ShowCodeOnPage, Answer::JoinCode(result)) => {
            let pages = view.admin.pages.entry(party).or_default();
            if let Some(code) = new_code(data, pages, &result, now_ms)
                && view.front == Some(party)
            {
                view.admin.created = Some(code);
            }
            vec![fetch(PageKind::JoinCodes)]
        }
        (Then::EditNewRole, Answer::Role(role)) => {
            if view.front == Some(party) {
                view.admin.role_draft = Some(edited_role(data, &role));
                view.admin.role_name_typed = None;
            }
            Vec::new()
        }
        (Then::NewChannel, Answer::Channel(channel)) => {
            if view.front == Some(party) {
                let created = if channel.kind == ChannelKind::Voice as i32 {
                    AdminChannel::Voice(RoomId(channel.id))
                } else {
                    AdminChannel::Text(ChannelId(channel.id))
                };
                view.admin.channel = Some(created);
                view.admin.override_target = None;
                view.admin.extra_overrides.clear();
                view.admin.channel_name.clone_from(&channel.name);
                view.admin.channel_topic.clone_from(&channel.topic);
            }
            Vec::new()
        }
        (Then::KeepStats, Answer::Stats(stats)) => {
            view.admin.pages.entry(party).or_default().stats = Some(stats);
            Vec::new()
        }
        (Then::Refetch(kind), _) => vec![fetch(kind)],
        (Then::KeepNickname(nickname), _) => vec![Effect::SaveNickname { party, nickname }],
        _ => Vec::new(),
    }
}

/// The rows of a bulk request go into the pages of their party.
fn keep_rows(view: &mut ViewState, party: u64, rows: Rows) {
    let pages = view.admin.pages.entry(party).or_default();
    match rows {
        Rows::Members { page, .. } => {
            pages.members_after = if page.reached_end {
                None
            } else {
                page.members.iter().map(|member| member.user_id).max()
            };
            (pages.members_loaded, pages.members_refused) = (true, false);
            for member in page.members {
                pages.members.insert(member.user_id, member);
            }
        }
        Rows::JoinCodes(page) => {
            pages.codes = page.join_codes;
            pages.codes.sort_by_key(|code| core::cmp::Reverse(code.id));
            (pages.codes_loaded, pages.codes_refused) = (true, false);
        }
        Rows::Bans(page) => {
            pages.bans = page.bans;
            pages.bans.sort_by_key(|ban| core::cmp::Reverse(ban.id));
            (pages.bans_loaded, pages.bans_refused) = (true, false);
        }
        Rows::Audit { before, page } => {
            if before == 0 {
                pages.audit.clear();
            }
            for entry in page.entries {
                if !pages.audit.iter().any(|kept| kept.id == entry.id) {
                    pages.audit.push(entry);
                }
            }
            pages
                .audit
                .sort_by_key(|entry| core::cmp::Reverse(entry.id));
            pages.audit_has_older = !page.reached_end;
            (pages.audit_loaded, pages.audit_refused) = (true, false);
        }
    }
    pages.bound();
    pages.name_rows();
}

/// The dialog of a party whose key is not the one the client trusts.
fn key_changed(name: String, address: String, change: &KeyChange) -> TrustDialog {
    TrustDialog {
        party_name: name,
        address,
        kind: TrustKind::KeyChanged {
            // A pin on record is a whole key, and has its words. The key
            // of a join code is known by its hash and has none here: that
            // case is told in the join dialog, without this one.
            known: change
                .pinned_words()
                .map(|words| words.to_string())
                .unwrap_or_default(),
            trusted_since: change
                .pinned_at
                .map(|pinned| text::date(pinned.unix_millis()))
                .unwrap_or_default(),
            presented: change.presented_words().to_string(),
        },
    }
}

/// The join dialog as it is; one for nothing when it is gone.
fn join_dialog(view: &mut ViewState, sources: &Sources) -> JoinDialog {
    view.join.take().unwrap_or_else(|| JoinDialog {
        code: String::new(),
        holds: JoinHolds::Nothing,
        server: JoinServer::Unknown,
        name: sources.client.settings.account.display_name.clone(),
        error: None,
    })
}

/// The window enters a party that has just connected.
fn enter(view: &mut ViewState, party: Option<u64>) {
    view.join = None;
    view.trust = None;
    if let Some(party) = party {
        view.connecting.remove(&party);
        view.unreachable.remove(&party);
        show_party(view, party);
    }
}

/// What the join dialog says when the server at the address of a join code
/// presents another key than the code names. Nothing was sent to it.
pub const OTHER_KEY: &str =
    "The server at this address has another key than this join code names. Nothing was sent to it.";

/// What the join dialog says when a server asks the user to trust a key,
/// which a join code never leaves open.
const NO_KEY_TO_CHECK: &str = "This party could not be checked against the key of the join code.";

/// A connect of the join dialog ended.
fn joined(view: &mut ViewState, sources: &Sources, result: Connected) -> Vec<Effect> {
    if !core::mem::take(&mut view.joining) {
        // The user closed the dialog while the connect was under way: no
        // dialog opens for it, and the window does not jump into a party.
        // A key that waits for an answer is turned down.
        return match result {
            Connected::TrustNeeded { .. } => vec![Effect::AnswerTrust {
                accept: false,
                remember: false,
            }],
            _ => Vec::new(),
        };
    }
    // Why the attempt failed, when it did: the line is the dialog's again.
    let failed = |view: &mut ViewState, text: String| {
        let mut dialog = join_dialog(view, sources);
        dialog.server = JoinServer::Unknown;
        // The line was the connect's, and it is gone: the party is asked
        // about anew.
        view.join_line = None;
        view.join_asks = view.join_asks.wrapping_add(1);
        dialog.error = Some(text);
        view.trust = None;
        view.join = Some(dialog);
    };
    match result {
        Connected::Session { party } => enter(view, party),
        // A join code names the key the server must present, so nobody is
        // asked to trust one: the engine has no such question for a code.
        // Should one come all the same, the key is turned down.
        Connected::TrustNeeded { .. } => {
            failed(view, NO_KEY_TO_CHECK.to_owned());
            return vec![Effect::AnswerTrust {
                accept: false,
                remember: false,
            }];
        }
        // The key of the code is not the key of whoever answers at its
        // address: the user is told that it is the key, and that nothing
        // was sent. No dialog offers to trust the other key.
        Connected::KeyChanged(change) if change.came_with_the_code() => {
            failed(view, OTHER_KEY.to_owned());
        }
        // The party is one of the list, the code names the key the client
        // has pinned for it, and the server presents another: the key of
        // a saved party changed.
        Connected::KeyChanged(change) => {
            let dialog = join_dialog(view, sources);
            let address = match &dialog.holds {
                JoinHolds::Party { address, .. } => address.clone(),
                _ => String::new(),
            };
            view.trust = Some(key_changed(address.clone(), address, &change));
        }
        // The code names another key than the one this device trusts for
        // the party at its address. Nothing was sent. The user is shown
        // both and may trust the code's key; the join dialog stays under
        // the question, to go on with.
        Connected::CodeNamesNewKey { known, named } => {
            let dialog = join_dialog(view, sources);
            let address = match &dialog.holds {
                JoinHolds::Party { address, .. } => address.clone(),
                _ => String::new(),
            };
            let party_name = sources
                .client
                .parties
                .iter()
                .find(|party| party.address == address)
                .map_or_else(|| address.clone(), |party| party.name.clone());
            view.trust = Some(TrustDialog {
                party_name,
                address,
                kind: TrustKind::NewKeyInCode {
                    known: known.words().to_string(),
                    named: match named {
                        NamedKey::Key(key) => KeyHash::of(&key).to_string(),
                        NamedKey::Hash(hash) => hash.to_string(),
                    },
                },
            });
            view.join = Some(dialog);
        }
        Connected::JoinRequired { name, .. } => {
            let mut dialog = join_dialog(view, sources);
            let admits = matches!(dialog.holds, JoinHolds::Party { admits: true, .. });
            dialog.server = JoinServer::Found {
                name,
                // The party did not say how many are there.
                online: None,
                needs_code: !admits,
            };
            // The party said so itself, signed in the handshake: it is not
            // asked about again while the code stays.
            view.join_line = Some(JoinLine {
                address: dialog.code.trim().to_owned(),
                from_connect: true,
            });
            dialog.error = Some(if admits {
                // A wrong, a used and an expired code are one refusal.
                "This code was already used or has expired.".to_owned()
            } else {
                "This party needs a join code that admits you.".to_owned()
            });
            view.trust = None;
            view.join = Some(dialog);
        }
        Connected::Failed(text) => failed(view, text),
    }
    Vec::new()
}

/// A connect to a party of the list ended.
fn connected(view: &mut ViewState, sources: &Sources, party: u64, result: Connected, now_ms: i64) {
    view.connecting.remove(&party);
    let name = sources.party_name(party);
    let address = sources
        .party(party)
        .map(|record| record.address.clone())
        .unwrap_or_default();
    let wanted = view.open_when_connected == Some(party);
    // The party still comes to the front when the user has yet to accept
    // its key.
    if wanted && !matches!(result, Connected::TrustNeeded { .. }) {
        view.open_when_connected = None;
    }
    match result {
        Connected::Session { .. } => {
            view.unreachable.remove(&party);
            if wanted {
                show_party(view, party);
            }
        }
        Connected::TrustNeeded {
            words,
            address: reached,
            name: said,
        } => {
            view.trust = Some(TrustDialog {
                party_name: if said.is_empty() { name } else { said },
                address: reached,
                kind: TrustKind::FirstContact {
                    fingerprint: words,
                    matches_link: false,
                    remember: true,
                },
            });
        }
        Connected::KeyChanged(change) => {
            view.unreachable.insert(party);
            view.trust = Some(key_changed(name, address, &change));
        }
        // A party of the list is connected without a code: there is no
        // code to name another key. Should it come all the same, it is a
        // connect that failed.
        Connected::CodeNamesNewKey { .. } => {
            view.unreachable.insert(party);
            view.failed(
                format!("Could not connect to {name}. Its key is not the one this device trusts."),
                now_ms,
            );
        }
        Connected::JoinRequired { .. } => {
            view.unreachable.insert(party);
            view.failed(
                format!("Could not connect to {name}. This party needs a join code."),
                now_ms,
            );
        }
        Connected::Failed(text) => {
            view.unreachable.insert(party);
            view.failed(format!("Could not connect to {name}. {text}"), now_ms);
        }
    }
}

/// Applies the outcome of an effect to the view state. Returns the effects
/// that follow from it.
pub fn settle(
    view: &mut ViewState,
    sources: &Sources,
    outcome: Outcome,
    now_ms: i64,
) -> Vec<Effect> {
    match outcome {
        Outcome::Connect { party, result } => {
            connected(view, sources, party, result, now_ms);
            Vec::new()
        }
        Outcome::Join { result } => joined(view, sources, result),
        Outcome::Request {
            party,
            doing,
            then,
            result,
        } => match result {
            Ok(answer) => answered(view, sources, party, then, answer, now_ms),
            // A page that only refreshes what it shows says nothing.
            Err(_) if then == Then::KeepStats => Vec::new(),
            // A party makes join codes only once its host told it the
            // address people reach it at. The status says that the party
            // cannot, and of the things a member can run into this is the
            // one: the sentence names it, and what the host has to do.
            Err(RequestError::FailedPrecondition { .. })
                if matches!(then, Then::ShowCodeInPrompt | Then::ShowCodeOnPage) =>
            {
                view.failed(text::NO_JOIN_CODES.to_owned(), now_ms);
                Vec::new()
            }
            Err(error) => {
                view.failed(text::refused(&doing, &error), now_ms);
                Vec::new()
            }
        },
        Outcome::Fetched {
            party,
            kind,
            result,
        } => {
            match result {
                Ok(rows) => keep_rows(view, party, rows),
                // A list the user may not read is not an error: its page
                // says so.
                Err(RequestError::PermissionDenied { .. }) => {
                    let pages = view.admin.pages.entry(party).or_default();
                    let (loaded, refused) = match kind {
                        PageKind::Members => {
                            (&mut pages.members_loaded, &mut pages.members_refused)
                        }
                        PageKind::JoinCodes => (&mut pages.codes_loaded, &mut pages.codes_refused),
                        PageKind::Bans => (&mut pages.bans_loaded, &mut pages.bans_refused),
                        PageKind::Audit => (&mut pages.audit_loaded, &mut pages.audit_refused),
                    };
                    (*loaded, *refused) = (true, true);
                }
                Err(error) => {
                    let list = match kind {
                        PageKind::Members => "the members",
                        PageKind::JoinCodes => "the join codes",
                        PageKind::Bans => "the bans",
                        PageKind::Audit => "the audit log",
                    };
                    view.failed(text::refused(&format!("load {list}"), &error), now_ms);
                }
            }
            Vec::new()
        }
        Outcome::VoiceRefused { doing, error } => {
            view.failed(text::refused(&doing, &error), now_ms);
            Vec::new()
        }
        Outcome::IdentityCreated { words } => {
            view.display_name
                .clone_from(&sources.client.settings.account.display_name);
            view.onboarding = Some(Onboarding::Backup(crate::model::BackupPhrase {
                words,
                written: false,
                in_passkey: false,
            }));
            Vec::new()
        }
        // A key in a passkey has a recovery phrase as a key on this device
        // has (doc 13, 7.2): the passkey just gave it, and it is written
        // down before the identity is used.
        Outcome::KeyIdentityCreated { words: Some(words) } => {
            view.display_name
                .clone_from(&sources.client.settings.account.display_name);
            close_key_wait(view);
            view.onboarding = Some(Onboarding::Backup(crate::model::BackupPhrase {
                words,
                written: false,
                in_passkey: true,
            }));
            Vec::new()
        }
        Outcome::IdentityRestored | Outcome::KeyIdentityCreated { words: None } => {
            view.display_name
                .clone_from(&sources.client.settings.account.display_name);
            view.onboarding = None;
            view.view = View::Home;
            // The passkey or the hardware key answered: the wait is over.
            close_key_wait(view);
            Vec::new()
        }
        Outcome::KeyFailed {
            kind,
            task,
            failure,
        } => {
            close_key_wait(view);
            let cancelled = core::mem::take(&mut view.key_cancelled);
            let fault = match failure {
                KeyFailure::Asked(error) => match error.fault() {
                    Some(fault) => fault,
                    // The user closed the system's dialog. When they closed
                    // the window's own instead, they know.
                    None => {
                        if !cancelled {
                            view.failed(text::key_cancelled(task), now_ms);
                        }
                        return Vec::new();
                    }
                },
                KeyFailure::WrongKey => KeyFault::WrongKey,
                KeyFailure::NotKept(text) => {
                    view.failed(text, now_ms);
                    return Vec::new();
                }
            };
            view.key_dialog = Some(KeyDialog::Problem(KeyProblem::new(fault, kind, task)));
            Vec::new()
        }
        Outcome::KeyAdded { kind, key, links } => {
            close_key_wait(view);
            view.key_cancelled = false;
            match kind {
                KeyKind::Passkey => view.key_dialog = Some(KeyDialog::PasskeyLinked(links)),
                // The key is stored under a name of its kind; its last
                // step asks for the user's own.
                KeyKind::HardwareKey => {
                    view.key_named = Some(key);
                    view.key_dialog = Some(KeyDialog::NameHardwareKey(HardwareKeyName {
                        name: String::new(),
                    }));
                }
            }
            Vec::new()
        }
        Outcome::KeyRemoved(removed) => {
            match removed {
                Ok(()) => view.done("Key removed", now_ms),
                Err(text) => view.failed(text, now_ms),
            }
            Vec::new()
        }
        Outcome::IdentityFailed(text) => {
            match &mut view.onboarding {
                Some(Onboarding::Restore(restore)) => restore.error = Some(text),
                _ => view.failed(text, now_ms),
            }
            Vec::new()
        }
        Outcome::PhraseChecked { words, read } => {
            if let Some(Onboarding::Restore(restore)) = &mut view.onboarding {
                match read {
                    // The step shows the key and asks; a phrase edited in
                    // the meantime is not the one that was read, and
                    // `found` says nothing for it.
                    Ok(fingerprint) => {
                        restore.checked = Some(CheckedPhrase { words, fingerprint });
                    }
                    Err(text) => restore.error = Some(text),
                }
            }
            Vec::new()
        }
        Outcome::IdentityRemoved(Ok(())) => {
            // The first run again, as on a device that never had a key.
            // The parties stay in the list: another identity may join them
            // with a join code.
            view.leave_party_view();
            view.front = None;
            view.view = View::Home;
            view.prompt = None;
            view.trust = None;
            view.join = None;
            view.onboarding = Some(super::first_step());
            Vec::new()
        }
        Outcome::IdentityRemoved(Err(text)) => {
            view.failed(text, now_ms);
            Vec::new()
        }
        Outcome::NotSaved(text) => {
            view.failed(text, now_ms);
            Vec::new()
        }
        Outcome::PartyLeft { party } => {
            view.admin.pages.remove(&party);
            view.selected_channel.remove(&party);
            view.connecting.remove(&party);
            view.unreachable.remove(&party);
            if view.front == Some(party) {
                view.front = None;
            }
            if view.view == View::Party(PartyId(party)) {
                view.view = View::Home;
            }
            Vec::new()
        }
        Outcome::LeaveRefused { party, error } => {
            let doing = format!("leave {}", sources.party_name(party));
            view.failed(text::refused(&doing, &error), now_ms);
            Vec::new()
        }
        Outcome::Copied { said } => {
            view.done(said, now_ms);
            Vec::new()
        }
        Outcome::RecoveryPhrase(read) => {
            // The passkey answered, when it was asked.
            close_key_wait(view);
            match read {
                Ok(words) => view.key_dialog = Some(KeyDialog::RecoveryPhrase(words)),
                Err(text) => view.failed(text, now_ms),
            }
            Vec::new()
        }
        Outcome::Chat { chat, done } => chat::settle(view, sources, chat, done, now_ms),
        Outcome::PictureChosen(chosen) => {
            match chosen {
                Ok(Some((picture, size))) => {
                    view.crop = Some(
                        crate::model::PictureCrop::new(picture, size)
                            .for_party(view.picture_for_party),
                    );
                }
                // The user chose nothing: what was open stays as it was.
                Ok(None) => {}
                Err(text) => view.failed(text, now_ms),
            }
            Vec::new()
        }
        Outcome::PictureSaved(saved) => {
            match saved {
                Ok(0) => view.done("Picture saved", now_ms),
                Ok(1) => view.failed(
                    "Picture saved. One party did not take it; it gets it when you next \
                     connect.",
                    now_ms,
                ),
                Ok(parties) => view.failed(
                    format!(
                        "Picture saved. {parties} parties did not take it; they get it when \
                         you next connect."
                    ),
                    now_ms,
                ),
                Err(text) => view.failed(format!("The picture was not saved. {text}"), now_ms),
            }
            Vec::new()
        }
        Outcome::PictureRemoved(removed) => {
            match removed {
                Ok(()) => view.done("Picture removed", now_ms),
                Err(text) => view.failed(format!("The picture was not removed. {text}"), now_ms),
            }
            Vec::new()
        }
        Outcome::PartyPictureSaved(saved) => {
            match saved {
                Ok(()) => view.done("Party picture saved", now_ms),
                Err(text) => view.failed(
                    format!("The party's picture was not changed. {text}"),
                    now_ms,
                ),
            }
            Vec::new()
        }
        Outcome::PartyPictureRemoved(removed) => {
            match removed {
                Ok(()) => view.done("Party picture removed", now_ms),
                Err(text) => view.failed(
                    format!("The party's picture was not removed. {text}"),
                    now_ms,
                ),
            }
            Vec::new()
        }
        Outcome::ShareTargets(targets) => {
            video::listed(view, sources, targets);
            Vec::new()
        }
        Outcome::Cameras(cameras) => devices::cameras_listed(view, sources, cameras, now_ms),
        Outcome::CameraPreviewRefused(error) => {
            view.camera_preview = false;
            // A preview that failed is said where the engine says so.
            if !matches!(sources.camera_preview, CameraPreviewState::Failed(_)) {
                view.failed(text::camera_preview_failed(&error), now_ms);
            }
            Vec::new()
        }
        Outcome::VideoRefused { doing, error } => {
            match error {
                // The user took it back, or it had ended already: there is
                // nothing to tell them.
                VideoError::Stopped | VideoError::NotSharing => {}
                error => view.failed(text::video_refused(&doing, &error), now_ms),
            }
            Vec::new()
        }
        Outcome::WatchRefused { stream, error } => {
            // The stream that was asked for is the one on show: it leaves,
            // and the tiles of the room come back. Also when the user
            // looked away meanwhile: it would be refused again on the way
            // back.
            if stream_on_show(view, sources) == Some(stream) {
                view.stream = None;
                match error {
                    // The stream ended, or the room did: its tile is gone.
                    VideoError::Stopped | VideoError::NoSuchStream => {}
                    error => {
                        view.failed(text::video_refused("watch the stream", &error), now_ms);
                    }
                }
            }
            Vec::new()
        }
        Outcome::ShareEnded { kind, reason } => {
            if let Some(said) = text::share_ended_text(kind, &reason) {
                view.failed(said, now_ms);
            }
            Vec::new()
        }
        Outcome::MusicEnded { reason } => {
            if let Some(said) = text::music_ended_text(&reason) {
                view.failed(said, now_ms);
            }
            Vec::new()
        }
        Outcome::LeftRoom {
            session,
            room,
            to,
            cause,
            shares,
        } => {
            let to = to.and_then(|to| {
                let session = sources.sessions.iter().find(|s| s.key == session)?;
                Some(session.data.channel(to, ChannelKind::Voice)?.name.as_str())
            });
            if let Some(said) = text::left_room_text(cause, &room, to, &shares) {
                view.failed(said, now_ms);
            }
            Vec::new()
        }
        Outcome::Undrawable { own } => {
            view.failed(
                if own {
                    "Your share runs, but its picture is on the graphics card, which this \
                     version cannot show yet."
                } else {
                    "This stream arrives as pictures on the graphics card, which this version \
                     cannot show yet."
                },
                now_ms,
            );
            Vec::new()
        }
        Outcome::Undecodable { codec } => {
            view.failed(text::still_cannot_decode(codec), now_ms);
            Vec::new()
        }
        Outcome::Looked { address, found } => {
            lookup::looked(view, address, found);
            Vec::new()
        }
        Outcome::Busy => {
            view.failed("Too much is going on. Try again in a moment.", now_ms);
            Vec::new()
        }
        Outcome::Tick => {
            view.expire_toasts(now_ms);
            Vec::new()
        }
    }
}

/// The party in front is gone from the window: it turns to Home.
fn leave_front(view: &mut ViewState, party: u64) {
    if view.front == Some(party) {
        view.leave_party_view();
        view.front = None;
    }
    if view.view == View::Party(PartyId(party)) {
        view.view = View::Home;
    }
}

/// The sessions changed: what the window does about a session that will not
/// come back by itself, and about one that is gone.
///
/// A session the server ended for good is said so once, and taken out of
/// the engine, which would otherwise keep its last state for ever.
pub fn sessions_changed(
    view: &mut ViewState,
    before: &[SessionSource],
    after: &Sources,
    now_ms: i64,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    // "Do not disturb" is a state of the client: every party hears of it
    // each time the client is signed in to it, again after a loss too.
    if after.client.settings.app.do_not_disturb {
        for session in &after.sessions {
            let was_connected = before
                .iter()
                .any(|old| old.key == session.key && old.data.connection.is_connected());
            if let Some(party) = session.party
                && session.data.connection.is_connected()
                && !was_connected
            {
                effects.push(ask(
                    party,
                    session,
                    PartyRequest::SetPresence(v2::SetPresence {
                        presence: v2::Presence::DoNotDisturb as i32,
                    }),
                    "change your status",
                    Then::Nothing,
                ));
            }
        }
    }
    // A passkey or a hardware key the party does not hold yet is linked to
    // it each time the client is signed in to it: a party that was away
    // when the key was added, and one that was joined since. It is an
    // effect of its own, after the session is shown: entering a party
    // does not wait for it.
    if after
        .client
        .identity
        .as_ref()
        .is_some_and(|identity| !identity.keys.is_empty())
    {
        for session in &after.sessions {
            let was_connected = before
                .iter()
                .any(|old| old.key == session.key && old.data.connection.is_connected());
            if session.data.connection.is_connected() && !was_connected {
                effects.push(Effect::LinkKeys {
                    session: session.key,
                });
            }
        }
    }
    for session in &after.sessions {
        let ConnectionState::Disconnected(reason) = &session.data.connection else {
            continue;
        };
        let was_disconnected = before.iter().any(|old| {
            old.key == session.key
                && matches!(old.data.connection, ConnectionState::Disconnected(_))
        });
        if was_disconnected {
            continue;
        }
        effects.push(Effect::Disconnect {
            session: session.key,
        });
        let name = session
            .party
            .map(|party| after.party_name(party))
            .unwrap_or_else(|| session.data.settings.name.clone());
        match reason {
            // The user asked for it.
            DisconnectReason::Local => {}
            DisconnectReason::KeyChanged { presented } => {
                view.trust = Some(TrustDialog {
                    party_name: name,
                    address: session.data.address.to_string(),
                    kind: TrustKind::KeyChanged {
                        known: session.data.server_key.fingerprint().words().to_string(),
                        // The day the key on record was pinned, when the
                        // session is of a saved party.
                        trusted_since: session
                            .party
                            .and_then(|party| after.party(party))
                            .and_then(|record| record.pinned_ms)
                            .map(text::date)
                            .unwrap_or_default(),
                        presented: presented.words().to_string(),
                    },
                });
            }
            reason => view.failed(text::disconnect_text(&name, reason), now_ms),
        }
        if let Some(party) = session.party {
            view.unreachable.insert(party);
            leave_front(view, party);
        }
    }
    // A session that is gone leaves the party view without a party.
    if let Some(party) = view.front
        && after.session_of(party).is_none()
        && before.iter().any(|old| old.party == Some(party))
    {
        leave_front(view, party);
    }
    effects
}
