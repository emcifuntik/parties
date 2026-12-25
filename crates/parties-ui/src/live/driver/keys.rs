//! The requests to a passkey or a security key: one at a time, each with a
//! talk of its own, which the user may end at any moment. What is made of
//! an answer is in [`key_tasks`](super::key_tasks).

use std::sync::{Arc, Mutex};

use parties_identity::passkey;

use super::super::authenticator::{
    Answer as KeyAnswer, AskCredential, Attachment, Authenticator, AuthenticatorError, KeyReply,
    KeyTalk, NewCredential,
};
use super::super::effect::{Effect, KeyAsk, KeyOutcome, KeyRequestId, Outcome};
use super::super::limits::KEY_CANCEL_AGAIN;
use super::{Input, Shared, lock};
use crate::model::KeyKind;
use crate::view_model::ShellModel;

/// The request to a key that is under way, and what is left of the one
/// before.
#[derive(Default)]
pub(super) struct KeyRequests {
    /// A credential that was made for a key of this kind and not read
    /// afterwards, or read and not kept: the next try reads it instead of
    /// making one more. One at most; gone once it was read, or found
    /// useless.
    made: Mutex<Option<(KeyKind, Vec<u8>)>>,
    current: Mutex<Current>,
    /// Held while an authenticator is called: a request that follows a
    /// cancelled one waits until that has let go of the key.
    calling: tokio::sync::Mutex<()>,
    /// Held while a party is asked to take a key, and while a key is
    /// removed: a removal has to know who took it.
    pub(super) linking: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Current {
    /// What is being asked.
    request: Option<Request>,
    /// The latest request the user ended. It may not have begun yet: the
    /// effect that begins it waits in a queue, a cancel does not.
    ended: KeyRequestId,
}

/// One request: its id, and what it says to the user and hears of them.
#[derive(Clone)]
pub(super) struct Request {
    pub id: KeyRequestId,
    talk: Arc<KeyTalk>,
}

impl KeyRequests {
    /// Takes the user's words to a key out of what a turn asks for, and
    /// passes them on at once. They must not wait in the queue of effects:
    /// it may be full, and a cancel that is dropped leaves a key asked for
    /// ten minutes that nobody sees.
    pub(super) fn hear(&self, effects: Vec<Effect>) -> Vec<Effect> {
        let mut others = Vec::with_capacity(effects.len());
        for effect in effects {
            match effect {
                Effect::AnswerKey { request, reply } => self.reply(request, reply),
                Effect::CancelKey { request } => self.end(request),
                other => others.push(other),
            }
        }
        others
    }

    /// `request` begins. The one it replaces is over, whether or not
    /// anybody ended it: nothing would ever reach that one again.
    fn begin(&self, request: Request) {
        let mut current = lock(&self.current);
        if request.id <= current.ended {
            request.talk.end();
        }
        if let Some(replaced) = current.request.replace(request) {
            replaced.talk.end();
        }
    }

    /// `request` is over by itself.
    fn finish(&self, request: KeyRequestId) {
        let mut current = lock(&self.current);
        if current
            .request
            .as_ref()
            .is_some_and(|open| open.id == request)
        {
            current.request = None;
        }
    }

    /// The user's answer to what `request` asks.
    fn reply(&self, request: KeyRequestId, reply: KeyReply) {
        if let Some(open) = &lock(&self.current).request
            && open.id == request
        {
            open.talk.reply(reply);
        }
    }

    /// Ends `request`, whatever step it is at, and every one before it.
    pub(super) fn end(&self, request: KeyRequestId) {
        let mut current = lock(&self.current);
        current.ended = current.ended.max(request);
        if let Some(open) = current.request.take_if(|open| open.id <= request) {
            open.talk.end();
        }
    }

    /// Remembers a credential for the next try.
    fn remember(&self, kind: KeyKind, credential_id: Vec<u8>) {
        *lock(&self.made) = Some((kind, credential_id));
    }
}

impl Shared {
    /// Opens the talk of a new request. The steps the authenticator tells
    /// become turns of the core.
    fn begin_key_request(self: &Arc<Self>, model: &ShellModel, id: KeyRequestId) -> Request {
        let shared = Arc::downgrade(self);
        let model = model.clone();
        let talk = KeyTalk::new(move |step| {
            if let Some(shared) = shared.upgrade() {
                let came = KeyOutcome::Step(step);
                shared.background(&model, Input::Outcome(Outcome::Key { request: id, came }));
            }
        });
        let request = Request {
            id,
            talk: Arc::new(talk),
        };
        self.keys.begin(request.clone());
        request
    }

    /// Carries out a request to a key.
    pub(super) async fn ask_a_key(
        self: &Arc<Self>,
        model: &ShellModel,
        id: KeyRequestId,
        ask: KeyAsk,
    ) {
        let request = self.begin_key_request(model, id);
        let mut added = None;
        let came = match ask {
            KeyAsk::Create { name, kind } => {
                self.create_key_identity(model, name, kind, &request).await
            }
            KeyAsk::Restore { kind } => self.restore_key_identity(model, kind, &request).await,
            KeyAsk::Unlock { kind } => self.unlock_key(model, kind, &request).await,
            KeyAsk::Reveal => self.reveal_from_passkey(&request).await,
            KeyAsk::Add { kind } => {
                let stored = self.add_key(model, kind, &request).await;
                stored.map(|stored| {
                    let came = stored.came();
                    added = Some(stored);
                    came
                })
            }
        };
        self.keys.finish(id);
        let came = came.unwrap_or_else(KeyOutcome::Failed);
        self.background(model, Input::Outcome(Outcome::Key { request: id, came }));
        // The key is stored and its request is over: a party that takes its
        // time to answer keeps no "Cancel" open that would undo nothing.
        if let Some(added) = added {
            self.link_everywhere(model, added).await;
        }
    }

    /// Whether what a key answered may be kept. The core says so in the
    /// lock of its turns: either the user ended the request before, and
    /// nothing is stored, or it is too late to end it.
    pub(super) fn may_keep(&self, request: &Request) -> Result<(), AuthenticatorError> {
        // Also a client that is being closed ends its talks.
        if !request.talk.ended() && lock(&self.core).view.keys.keep_answer(request.id) {
            Ok(())
        } else {
            Err(AuthenticatorError::Cancelled)
        }
    }

    /// Runs `call` on a thread that may block, once the authenticator is
    /// free, unless the user ended the request before that. When they end
    /// it meanwhile, the authenticator is told, again and again until it
    /// lets go.
    async fn with_authenticator<R, F>(
        self: &Arc<Self>,
        request: &Request,
        call: F,
    ) -> Result<R, AuthenticatorError>
    where
        R: Send + 'static,
        F: FnOnce(&Self, &dyn Authenticator, &KeyTalk) -> Result<R, AuthenticatorError>
            + Send
            + 'static,
    {
        let cancelled = AuthenticatorError::Cancelled;
        let talk = &request.talk;
        let authenticator = self
            .options
            .authenticator
            .clone()
            .ok_or(AuthenticatorError::Unavailable)?;
        // Held to the end of this function, which waits for the call: what
        // is told to the authenticator below reaches no other request.
        let _calling = tokio::select! {
            calling = self.keys.calling.lock() => calling,
            () = talk.until_ended() => return Err(cancelled),
        };
        if talk.ended() {
            return Err(cancelled);
        }
        let mut running = {
            let (shared, talk) = (Arc::clone(self), Arc::clone(talk));
            let authenticator = Arc::clone(&authenticator);
            tokio::task::spawn_blocking(move || call(&shared, authenticator.as_ref(), &talk))
        };
        tokio::select! {
            done = &mut running => return done.unwrap_or(Err(cancelled)),
            () = talk.until_ended() => {}
        }
        loop {
            authenticator.cancel();
            if let Ok(done) = tokio::time::timeout(KEY_CANCEL_AGAIN, &mut running).await {
                return done.unwrap_or(Err(cancelled));
            }
        }
    }

    /// Asks for a new credential and reads its secret: two requests, one
    /// after the other. No authenticator hands the secret out with the
    /// credential it has just made, so the second request is what tells
    /// whether the credential can give one at all.
    ///
    /// What comes back may be kept ([`may_keep`](Self::may_keep)). A
    /// credential that was made and then not read, or not kept, because the
    /// user ended the request, is remembered: the next try reads it instead
    /// of making one more. All of that is settled before the authenticator
    /// is free, so a request that waits for it finds the credential.
    pub(super) async fn make_credential(
        self: &Arc<Self>,
        kind: KeyKind,
        user_name: String,
        exclude: Vec<Vec<u8>>,
        request: &Request,
    ) -> Result<KeyAnswer, AuthenticatorError> {
        let asked_by = request.clone();
        self.with_authenticator(request, move |shared, authenticator, talk| {
            let attachment = Attachment::of(kind);
            let remembered = lock(&shared.keys.made)
                .take()
                .filter(|(made_for, _)| *made_for == kind)
                .map(|(_, id)| id);
            let credential_id = match remembered {
                Some(id) => id,
                None => {
                    let made = authenticator.make(
                        &NewCredential {
                            attachment,
                            user_name,
                            user_handle: passkey::new_user_handle(),
                            exclude,
                        },
                        talk,
                    )?;
                    talk.credential_made();
                    made.credential_id
                }
            };
            // "Cancel" in the window between the two requests ended nothing
            // of the authenticator's: the second is not begun. The
            // credential is there for the next try.
            if talk.ended() {
                shared.keys.remember(kind, credential_id);
                return Err(AuthenticatorError::Cancelled);
            }
            let asked = AskCredential {
                attachment,
                credential: Some(credential_id.clone()),
            };
            match authenticator.ask(&asked, talk) {
                // Another credential than the one that was asked is not
                // the one that was made.
                Ok(answer) if answer.credential_id != credential_id => {
                    Err(AuthenticatorError::NoCredential)
                }
                Ok(answer) => {
                    shared.may_keep(&asked_by).inspect_err(|_| {
                        shared.keys.remember(kind, credential_id);
                    })?;
                    Ok(answer)
                }
                Err(error) => {
                    // The credential is still there to be read, unless it
                    // is gone or of no use.
                    if !matches!(
                        error,
                        AuthenticatorError::NoPrf | AuthenticatorError::NoCredential
                    ) {
                        shared.keys.remember(kind, credential_id);
                    }
                    Err(error)
                }
            }
        })
        .await
    }

    /// Asks a credential that exists for its secret: the one on record, or
    /// with `None` whichever the user chooses.
    pub(super) async fn ask_credential(
        self: &Arc<Self>,
        kind: KeyKind,
        credential: Option<Vec<u8>>,
        request: &Request,
    ) -> Result<KeyAnswer, AuthenticatorError> {
        self.with_authenticator(request, move |_, authenticator, talk| {
            authenticator.ask(
                &AskCredential {
                    attachment: Attachment::of(kind),
                    credential,
                },
                talk,
            )
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_core::{Engine, HeadlessPlatform, PlatformServices};
    use parties_identity::pin::Pin;
    use parties_store::{MemoryKeystore, Store};
    use parties_transport::handshake::client::ClientInfo;

    use super::super::super::authenticator::{FakeAuthenticator, Made};
    use super::super::super::{LiveCore, LiveOptions};
    use super::*;
    use crate::model::{KeyStep, PinAsked};

    const PIN: KeyStep = KeyStep::Pin {
        why: PinAsked::First,
        attempts_left: 8,
    };
    const FIRST: KeyRequestId = KeyRequestId::NONE.next();
    const SECOND: KeyRequestId = FIRST.next();

    fn request(id: KeyRequestId) -> Request {
        let talk = Arc::new(KeyTalk::silent());
        Request { id, talk }
    }

    fn cancel(request: KeyRequestId) -> Vec<Effect> {
        vec![Effect::CancelKey { request }]
    }

    /// The effect that begins a request waits in a queue, a cancel does
    /// not: one that comes first still counts, and only for its request.
    #[test]
    fn a_cancel_that_overtakes_its_request_ends_it_all_the_same() {
        let keys = KeyRequests::default();
        assert!(keys.hear(cancel(FIRST)).is_empty());
        let first = request(FIRST);
        keys.begin(first.clone());
        assert!(first.talk.ended());
        let second = request(SECOND);
        keys.begin(second.clone());
        assert!(!second.talk.ended());
        keys.hear(cancel(FIRST));
        assert!(!second.talk.ended(), "a late word about the first");
        keys.hear(cancel(SECOND));
        assert!(second.talk.ended());
    }

    /// Nothing would ever end a talk that was replaced while it was under
    /// way: its thread would wait for the user until the step runs out.
    #[test]
    fn a_request_ends_the_one_it_replaces() {
        let keys = KeyRequests::default();
        let (first, second) = (request(FIRST), request(SECOND));
        keys.begin(first.clone());
        keys.begin(second.clone());
        assert!(first.talk.ended());
        assert!(!second.talk.ended());
        // The end of the first is not the end of the second.
        keys.finish(FIRST);
        keys.end(KeyRequestId::LAST);
        assert!(second.talk.ended());
    }

    #[test]
    fn an_answer_goes_to_its_request_and_everything_else_to_the_queue() {
        let keys = KeyRequests::default();
        let open = request(SECOND);
        keys.begin(open.clone());
        open.talk.tell(PIN).expect("nobody ended it");
        let answer = |request| {
            let reply = KeyReply::Pin(Pin::new("482913".to_owned()));
            Effect::AnswerKey { request, reply }
        };
        let left = keys.hear(vec![answer(FIRST), Effect::RefreshDevices]);
        assert_eq!(left, [Effect::RefreshDevices]);
        assert_eq!(open.talk.hear(Duration::ZERO), Ok(None));
        assert!(keys.hear(vec![answer(SECOND)]).is_empty());
        let heard = open.talk.hear(Duration::ZERO).expect("nobody ended it");
        assert!(matches!(heard, Some(KeyReply::Pin(_))));
    }

    /// Its good answer crosses the cancel of the user.
    struct CrossedKey(FakeAuthenticator);

    impl Authenticator for CrossedKey {
        fn make(&self, new: &NewCredential, talk: &KeyTalk) -> Result<Made, AuthenticatorError> {
            self.0.make(new, talk)
        }

        fn ask(
            &self,
            asked: &AskCredential,
            talk: &KeyTalk,
        ) -> Result<KeyAnswer, AuthenticatorError> {
            let answer = self.0.ask(asked, talk);
            talk.end();
            answer
        }

        fn cancel(&self) {}
    }

    /// The credential is remembered by the call that made it: a request
    /// that waits for the authenticator begins as soon as that is over.
    #[tokio::test]
    async fn an_answer_that_crosses_the_cancel_leaves_its_credential_to_the_next_request() {
        let about = ClientInfo {
            name: "parties-ui tests".to_owned(),
            version: "0".to_owned(),
            platform: "test".to_owned(),
        };
        let headless = HeadlessPlatform::new(Arc::new(MemoryKeystore::new()), about);
        let platform: Arc<dyn PlatformServices> = Arc::new(headless);
        let store = Store::open_in_memory().expect("a database in memory");
        let engine = Engine::new(Arc::clone(&platform), store).expect("inside a runtime");
        let options = LiveOptions {
            authenticator: Some(Arc::new(CrossedKey(FakeAuthenticator::new()))),
            ..LiveOptions::default()
        };
        let core = LiveCore::start(engine, platform, options)
            .await
            .expect("the database is readable");
        let shared = &core.shared;
        let first = shared.begin_key_request(&core.model(), FIRST);
        let kind = KeyKind::HardwareKey;
        let came = shared
            .make_credential(kind, "Mila".to_owned(), Vec::new(), &first)
            .await;
        assert_eq!(came.err(), Some(AuthenticatorError::Cancelled));
        let made = lock(&shared.keys.made).take();
        assert_eq!(made.map(|(kind, _)| kind), Some(kind));
        core.stop().await;
    }
}
