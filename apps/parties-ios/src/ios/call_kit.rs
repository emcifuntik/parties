//! The voice room as a call of iOS, through CallKit.
//!
//! What is asked, told and answered is decided in [`crate::voice_call`]. Here it
//! is carried out, and what CallKit says is handed there.
//!
//! # Threads
//!
//! Everything happens on one serial queue: CallKit calls the delegate there,
//! by `CXProvider.h`, and the answers to what was asked come there too, by
//! `CXCallController.h`. The client only leaves its word on the queue and goes
//! on, so nothing of it waits for CallKit, the main thread least of all.
//!
//! The lock around the state is never held while CallKit is asked for
//! something, which may say something before it returns.
//!
//! # How long it lives
//!
//! As long as the process. CallKit holds its delegate weakly, so [`CallKit`]
//! holds it.
//!
//! # The end
//!
//! After [`PhoneCall::ends`] every action fails, and the call is over for iOS
//! while the client still leaves its room.

#![allow(unsafe_code)]

use core::ffi::CStr;
use core::ptr::from_ref;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::ffi::class_addProtocol;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, NSObject};
use objc2::{AllocAnyThread, ClassType, DefinedClass, class, define_class, msg_send};
use objc2_foundation::{NSArray, NSDate, NSError, NSLocale, NSString, NSUUID};
use parties_audio::device::ios::Activation;
use parties_phone::call::CallNotice;
use parties_phone::call_watch::CallDisplay;
use parties_phone::orders::Order;
use tokio::sync::mpsc;

use super::call_objects::{self as objects, allocated, identifier, text};
use crate::call_rule::tells_ios;
use crate::voice_call::{Action, CallId, Performed, Room, Step, VoiceCall, Word};

/// `CXCallEndedReasonRemoteEnded`. Nothing failed that the user could try
/// again.
const REMOTE_ENDED: isize = 2;

/// How many actions this client asked for are remembered. iOS performs them at
/// once, one after the other; one that is forgotten is taken for the user's.
const MAX_ASKED: usize = 32;

/// The voice room as iOS shows it. Tells iOS nothing where it is not to be told
/// ([`tells_ios`]).
pub(super) struct PhoneCall(Arc<Shared>);

struct Shared {
    queue: DispatchRetained<DispatchQueue>,
    activation: Activation,
    /// Where the orders go, once there is a client.
    orders: OnceLock<mpsc::Sender<Order>>,
    state: Mutex<State>,
    /// Made with the first task of the queue, and absent where iOS is told
    /// nothing.
    call_kit: OnceLock<CallKit>,
}

struct State {
    call: VoiceCall,
    /// The call iOS knows, by its identifier there.
    known: Option<(CallId, String)>,
    /// The actions this client asked for and iOS did not perform yet, by their
    /// identifiers. At most [`MAX_ASKED`].
    asked: Vec<String>,
}

/// The objects of CallKit.
struct CallKit {
    /// A `CXProvider`.
    provider: Retained<AnyObject>,
    /// A `CXCallController`, with the observer of all calls of the phone.
    controller: Retained<AnyObject>,
    /// Held here, because both of them hold it weakly.
    _delegate: Retained<Delegate>,
}

// SAFETY: the objects are made and used on the one queue of `Shared` alone,
// which runs one task at a time. They are never released.
unsafe impl Send for CallKit {}
// SAFETY: as above.
unsafe impl Sync for CallKit {}

impl PhoneCall {
    /// Says at `activation` when iOS activates the audio session.
    pub(super) fn new(activation: Activation) -> Self {
        let region = autoreleasepool(|_| {
            let region = NSLocale::currentLocale().regionCode();
            region.map(|region| region.to_string())
        });
        let tells = tells_ios(region.as_deref(), cfg!(target_abi = "sim"));
        tracing::info!(tells, "whether iOS is told of the voice room");
        let shared = Arc::new(Shared {
            queue: DispatchQueue::new("app.parties.calls", DispatchQueueAttr::SERIAL),
            activation,
            orders: OnceLock::new(),
            state: Mutex::new(State {
                call: VoiceCall::new(tells),
                known: None,
                asked: Vec::new(),
            }),
            call_kit: OnceLock::new(),
        });
        let this = Self(shared);
        if tells {
            this.later(|shared| {
                shared.call_kit.get_or_init(|| CallKit::new(shared));
            });
        }
        this
    }

    /// Mute and end go to `orders` from now on.
    pub(super) fn answer(&self, orders: mpsc::Sender<Order>) {
        // Said once, by whoever starts the client.
        let _ = self.0.orders.set(orders);
    }

    /// The user came to the window.
    pub(super) fn came_to_the_front(&self) {
        self.later(|shared| shared.step(VoiceCall::came_to_the_front));
    }

    /// The client stops: the call is over, and nothing is heeded any more.
    /// Does not wait for it.
    pub(super) fn ends(&self) {
        self.later(|shared| {
            shared.step(VoiceCall::stop);
            if let Some(call_kit) = shared.call_kit.get() {
                // SAFETY: `invalidate` of `CXProvider.h` takes nothing. On the
                // queue, as everything.
                let () = unsafe { msg_send![&call_kit.provider, invalidate] };
            }
        });
    }

    /// Has `work` done on the queue.
    fn later(&self, work: impl FnOnce(&Arc<Shared>) + Send + 'static) {
        let shared = Arc::clone(&self.0);
        self.0
            .queue
            .exec_async(move || autoreleasepool(|_| work(&shared)));
    }
}

impl CallDisplay for PhoneCall {
    fn show(&self, notice: Option<&CallNotice>) {
        let room = notice.map(Room::of);
        self.later(move |shared| shared.step(|call| call.show(room)));
    }

    fn expect(&self, coming: bool) {
        self.later(move |shared| shared.step(|call| call.expect(coming)));
    }
}

/// All of this is on the queue.
impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands a word to the call, and does what follows from it.
    fn step(self: &Arc<Self>, word: impl FnOnce(&mut VoiceCall) -> Vec<Step>) {
        let steps = word(&mut self.state().call);
        self.carry_out(steps);
    }

    /// Passes an order on, as the notification of Android does. Never waits.
    fn heeds(&self, order: Order) -> bool {
        let sent = self.orders.get().map(|orders| orders.try_send(order));
        let heard = matches!(sent, Some(Ok(())));
        if !heard {
            tracing::warn!(?order, "what iOS said of the call was not heeded");
        }
        heard
    }

    fn carry_out(self: &Arc<Self>, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Say(word) => self.say(word),
                Step::Start { call, name } => self.start(call, &name),
                Step::End(call) => self.ask(call, Action::End, objects::end),
                Step::Mute(call, muted) => {
                    self.ask(call, Action::Mute(muted), |uuid| objects::mute(uuid, muted));
                }
                Step::TakeBack(call) => {
                    self.ask(call, Action::Hold(false), objects::take_back);
                }
                Step::Connected(call) => self.report(call, |provider, uuid| {
                    // SAFETY: the types are those of `CXProvider.h`, by which
                    // no date is now.
                    let () = unsafe {
                        msg_send![
                            provider,
                            reportOutgoingCallWithUUID: uuid,
                            connectedAtDate: None::<&NSDate>,
                        ]
                    };
                }),
                Step::Describe { call, name } => self.report(call, |provider, uuid| {
                    let update = objects::description(&name);
                    // SAFETY: the types are those of `CXProvider.h`.
                    let () =
                        unsafe { msg_send![provider, reportCallWithUUID: uuid, updated: &*update] };
                }),
                Step::Over(call) => self.report(call, |provider, uuid| {
                    // SAFETY: as above.
                    let () = unsafe {
                        msg_send![
                            provider,
                            reportCallWithUUID: uuid,
                            endedAtDate: None::<&NSDate>,
                            reason: REMOTE_ENDED,
                        ]
                    };
                }),
            }
        }
    }

    fn say(&self, word: Word) {
        tracing::debug!(?word, "the audio session");
        match word {
            Word::OfTheSystem => self.activation.is_of_the_system(),
            Word::Active => self.activation.is_active(),
            Word::NotActive => self.activation.is_not_active(),
            Word::Over => self.activation.is_over(),
            Word::OfTheClient => self.activation.is_of_the_client(),
        }
    }

    fn start(self: &Arc<Self>, call: CallId, name: &str) {
        {
            // The last call is over, and so is what was asked of it.
            let mut state = self.state();
            state.known = Some((call, text(&NSUUID::new())));
            state.asked.clear();
        }
        self.ask(call, Action::Start, |uuid| objects::start(uuid, name));
    }

    /// The identifier iOS has for `call`.
    fn uuid(&self, call: CallId) -> Option<Retained<NSUUID>> {
        let state = self.state();
        let (_, uuid) = state.known.as_ref().filter(|(known, _)| *known == call)?;
        NSUUID::from_string(&NSString::from_str(uuid))
    }

    /// Tells the provider something of `call`.
    fn report(&self, call: CallId, tell: impl FnOnce(&AnyObject, &NSUUID)) {
        if let (Some(call_kit), Some(uuid)) = (self.call_kit.get(), self.uuid(call)) {
            tell(&call_kit.provider, &uuid);
        }
    }

    /// Asks iOS for the action `made` for `call`. If iOS agrees, it has us
    /// perform it.
    fn ask(
        self: &Arc<Self>,
        call: CallId,
        what: Action,
        made: impl FnOnce(&NSUUID) -> Retained<AnyObject>,
    ) {
        let (Some(call_kit), Some(uuid)) = (self.call_kit.get(), self.uuid(call)) else {
            return;
        };
        let action = made(&uuid);
        let own = identifier(&action);
        {
            let mut state = self.state();
            if state.asked.len() >= MAX_ASKED {
                state.asked.remove(0);
            }
            state.asked.push(own.clone());
        }
        let shared = Arc::clone(self);
        let answered = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: by `CXCallController.h` an error, or null when iOS agrees.
            let Some(error) = (unsafe { error.as_ref() }) else {
                return;
            };
            tracing::warn!(?what, code = error.code(), "iOS refused");
            shared.state().asked.retain(|asked| *asked != own);
            shared.step(|voice| voice.refused(call, what));
        });
        // SAFETY: the types are those of `CXCallController.h`, which copies the
        // block and calls it on the queue the controller was made with. What
        // the block holds is `Send` and `Sync`.
        let () = unsafe {
            msg_send![
                &call_kit.controller,
                requestTransactionWithAction: &*action,
                completion: &*answered,
            ]
        };
    }

    /// iOS has us perform `action`: it is answered once, here.
    fn performs(self: &Arc<Self>, action: &AnyObject, what: Action) {
        let performed = self.performed(action, what);
        let (fulfils, steps) = {
            let call = &mut self.state().call;
            call.perform(performed, |order| self.heeds(order))
        };
        tracing::debug!(?performed, fulfils, "iOS performs");
        // SAFETY: both of `CXAction.h`, and take nothing.
        let () = unsafe {
            if fulfils {
                msg_send![action, fulfill]
            } else {
                msg_send![action, fail]
            }
        };
        self.carry_out(steps);
    }

    fn performed(&self, action: &AnyObject, what: Action) -> Performed {
        // SAFETY: a property of `CXCallAction.h`, which every action is that
        // this is asked about.
        let call: Retained<NSUUID> = unsafe { msg_send![action, callUUID] };
        let (call, own) = (text(&call), identifier(action));
        let mut state = self.state();
        let before = state.asked.len();
        state.asked.retain(|asked| *asked != own);
        let known = state.known.as_ref().filter(|(_, uuid)| *uuid == call);
        Performed {
            call: known.map(|(call, _)| *call),
            action: what,
            ours: state.asked.len() < before,
        }
    }

    /// Whether other applications have a call that is not over, after one of
    /// theirs changed. Nothing when it was ours that did.
    fn others_go_on(&self, observer: &AnyObject, changed: &AnyObject) -> Option<bool> {
        // SAFETY: a property of `CXCallObserver.h`, by which these are calls.
        let calls: Retained<NSArray<AnyObject>> = unsafe { msg_send![observer, calls] };
        let ours = self.state().known.as_ref().map(|(_, uuid)| uuid.clone());
        let is_other = |call: &AnyObject| {
            // SAFETY: a property of `CXCall.h`.
            let uuid: Retained<NSUUID> = unsafe { msg_send![call, UUID] };
            Some(text(&uuid)) != ours
        };
        // SAFETY: as above.
        let has_ended = |call: &AnyObject| -> bool { unsafe { msg_send![call, hasEnded] } };
        let goes_on = |call: &AnyObject| is_other(call) && !has_ended(call);
        is_other(changed).then(|| !has_ended(changed) || calls.iter().any(|call| goes_on(&call)))
    }
}

impl CallKit {
    fn new(shared: &Arc<Shared>) -> Self {
        let delegate = Delegate::new(Arc::clone(shared));
        let queue: &DispatchQueue = &shared.queue;
        // SAFETY: the types are those of `CXProvider.h`, `CXCallController.h`
        // and `CXCallObserver.h`. Both delegates are held weakly, and live as
        // long as this.
        unsafe {
            let provider: Retained<AnyObject> = msg_send![
                allocated(class!(CXProvider)),
                initWithConfiguration: &*objects::configuration(),
            ];
            let () = msg_send![&provider, setDelegate: &*delegate, queue: queue];
            let controller: Retained<AnyObject> =
                msg_send![allocated(class!(CXCallController)), initWithQueue: queue];
            let observer: Retained<AnyObject> = msg_send![&controller, callObserver];
            let () = msg_send![&observer, setDelegate: &*delegate, queue: queue];
            Self {
                provider,
                controller,
                _delegate: delegate,
            }
        }
    }
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a class made of it, and this one has no
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PartiesCallDelegate"]
    #[ivars = Arc<Shared>]
    /// Hears what CallKit says, always on the queue. Actions this client never
    /// offers have no method here.
    struct Delegate;

    impl Delegate {
        // SAFETY: the types of this and all that follow are those
        // `CXProvider.h` gives the methods.
        #[unsafe(method(providerDidReset:))]
        fn is_reset(&self, _provider: &AnyObject) {
            let shared = self.ivars();
            tracing::warn!("iOS forgot the calls");
            shared.step(|call| call.reset(|order| shared.heeds(order)));
        }

        // SAFETY: as above.
        #[unsafe(method(provider:performStartCallAction:))]
        fn starts(&self, _provider: &AnyObject, action: &AnyObject) {
            self.ivars().performs(action, Action::Start);
        }

        // SAFETY: as above.
        #[unsafe(method(provider:performEndCallAction:))]
        fn ends(&self, _provider: &AnyObject, action: &AnyObject) {
            self.ivars().performs(action, Action::End);
        }

        // SAFETY: as above.
        #[unsafe(method(provider:performSetHeldCallAction:))]
        fn holds(&self, _provider: &AnyObject, action: &AnyObject) {
            // SAFETY: a property of `CXSetHeldCallAction.h`.
            let held: bool = unsafe { msg_send![action, isOnHold] };
            self.ivars().performs(action, Action::Hold(held));
        }

        // SAFETY: as above.
        #[unsafe(method(provider:performSetMutedCallAction:))]
        fn mutes(&self, _provider: &AnyObject, action: &AnyObject) {
            // SAFETY: a property of `CXSetMutedCallAction.h`.
            let muted: bool = unsafe { msg_send![action, isMuted] };
            self.ivars().performs(action, Action::Mute(muted));
        }

        /// By the header such an action is not to be answered any more.
        // SAFETY: as above.
        #[unsafe(method(provider:timedOutPerformingAction:))]
        fn is_late(&self, _provider: &AnyObject, action: &AnyObject) {
            let Some(what) = lost(action) else {
                return;
            };
            tracing::warn!(?what, "iOS did not wait for an answer");
            let shared = self.ivars();
            let performed = shared.performed(action, what);
            shared.step(|call| call.timed_out(performed));
        }

        // SAFETY: as above. The session is the one of the program.
        #[unsafe(method(provider:didActivateAudioSession:))]
        fn is_active(&self, _provider: &AnyObject, _session: &AnyObject) {
            self.ivars().step(VoiceCall::activated);
        }

        // SAFETY: as above.
        #[unsafe(method(provider:didDeactivateAudioSession:))]
        fn is_not_active(&self, _provider: &AnyObject, _session: &AnyObject) {
            self.ivars().step(VoiceCall::deactivated);
        }

        // SAFETY: the types are those of `CXCallObserver.h`.
        #[unsafe(method(callObserver:callChanged:))]
        fn has_changed(&self, observer: &AnyObject, call: &AnyObject) {
            let shared = self.ivars();
            match shared.others_go_on(observer, call) {
                Some(true) => shared.state().call.others_go_on(),
                Some(false) => shared.step(|call| call.others_ended()),
                None => {}
            }
        }
    }
);

impl Delegate {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        Self::is_a_delegate();
        let this = Self::alloc().set_ivars(shared);
        // SAFETY: `init` of `NSObject` may always be called.
        unsafe { msg_send![super(this), init] }
    }

    /// Says of the class that it has these protocols. The wrapper of a protocol
    /// would do that by itself, and there is none for these.
    fn is_a_delegate() {
        const PROTOCOLS: [&CStr; 2] = [c"CXProviderDelegate", c"CXCallObserverDelegate"];
        let class = from_ref(Self::class()).cast_mut();
        for protocol in PROTOCOLS.into_iter().filter_map(AnyProtocol::get) {
            // SAFETY: the class and the protocol are there for as long as the
            // process, and the runtime takes this at any time and from any
            // thread, a second time too. The class has the methods these
            // protocols ask for; the others may be missing.
            unsafe { class_addProtocol(class, protocol) };
        }
    }
}

/// Which action without an answer takes the call with it.
fn lost(action: &AnyObject) -> Option<Action> {
    let is_a = |class: &AnyClass| -> bool {
        // SAFETY: every object answers this.
        unsafe { msg_send![action, isKindOfClass: class] }
    };
    if is_a(class!(CXStartCallAction)) {
        Some(Action::Start)
    } else if is_a(class!(CXEndCallAction)) {
        Some(Action::End)
    } else {
        None
    }
}
