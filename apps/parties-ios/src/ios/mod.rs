//! The application: from the start to the end that iOS gives it.
//!
//! lurq starts UIKit from a plain `main`, and `UIApplicationMain` never
//! returns. So nothing can come after the window, and the running client is
//! kept in [`CLIENT`] for whoever ends it.
//!
//! # The end
//!
//! iOS ends an application in one of two ways.
//!
//! - It runs, because the user is in a voice room or looks at the window, and
//!   is closed from the list of the applications: UIKit says so before
//!   (`UIApplicationWillTerminateNotification`), on the main thread, and the
//!   process is gone when that returns or about five seconds later. The
//!   call of iOS ends there and the client is stopped ([`end`]), which leaves the voice room and closes
//!   the sessions and the database, within [`APPLICATION`]'s times.
//! - It is suspended, soon after it left the screen without a voice room.
//!   Nothing of it runs then, and iOS ends it without a word when it needs the
//!   memory. The server gives up the session after thirty seconds of silence,
//!   and the database is in a state SQLite reads as whole at every moment:
//!   what was not written yet is a write that did not happen.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use parties_audio::device::ios::{Activation, Front, IosBackend};
use parties_core::audio::AudioHost;
use parties_core::video::VideoHost;
use parties_phone::call::CallNotice;
use parties_phone::call_watch::CallDisplay;
use parties_phone::client::{Application, Client, Displays, Services, StartError};
use parties_phone::links::Links;
use parties_phone::zone::Zone;
use parties_store::{KEYSTORE_SERVICE, KeystoreError, OsKeystore};
use parties_ui::ShellModel;
use parties_ui::live::video::CardOpener;
use parties_ui::window::{self, Form, StartOptions};

use self::call_kit::PhoneCall;
use self::curtain::Curtain;
use self::directory::DirectoryError;
use self::first_room::FirstRoom;
use self::image_io::ImageIo;
use self::notice_center::PhoneNotices;
use self::notifications::{Notice, on_notice};
use self::pasteboard::Pasteboard;
use self::pickers::PhonePickers;
use self::screen::PhoneScreen;
use self::zone::PhoneZone;
use crate::files::{Access, Files};
use crate::hosting::{Hearing, options};
use crate::l10n::start_failed;

mod call_kit;
mod call_objects;
mod curtain;
mod directory;
mod first_room;
mod image_io;
mod logging;
mod notice_center;
mod notifications;
mod pasteboard;
mod pickers;
mod screen;
mod uikit;
mod zone;

/// This application. The main thread waits for the stop of the client while
/// iOS waits for the main thread, about five seconds.
const APPLICATION: Application = Application {
    version: env!("CARGO_PKG_VERSION"),
    stop: Duration::from_millis(2_500),
    runtime_shutdown: Duration::from_millis(500),
};

/// The client that runs, until [`end`] takes it.
static CLIENT: Mutex<Option<Client>> = Mutex::new(None);

/// Everything that hears of the voice room.
struct VoiceRoom {
    first: Arc<FirstRoom>,
    call: Arc<PhoneCall>,
}

impl CallDisplay for VoiceRoom {
    fn show(&self, notice: Option<&CallNotice>) {
        self.call.show(notice);
        self.first.show(notice);
    }

    fn expect(&self, coming: bool) {
        self.call.expect(coming);
    }
}

/// Why there is no client.
#[derive(Debug, thiserror::Error)]
enum Problem {
    /// There is no directory for the data of the application.
    #[error(transparent)]
    Directory(#[from] DirectoryError),
    /// The keychain could not be opened.
    #[error("the keychain could not be opened: {0}")]
    Keystore(#[from] KeystoreError),
    /// The client did not start.
    #[error(transparent)]
    Start(#[from] StartError),
}

/// Starts the client and opens its window. On the main thread, and it never
/// returns.
pub fn run() {
    logging::init();
    match start() {
        Ok((model, options)) => window::run_with(model, options),
        Err(error) => {
            tracing::error!(%error, "the client could not start");
            window::run_message(Form::Phone, start_failed());
        }
    }
}

fn start() -> Result<(ShellModel, StartOptions), Problem> {
    let data = directory::open()?;
    let keystore = Arc::new(OsKeystore::open(KEYSTORE_SERVICE)?);
    let front = Front::default();
    let first_room = FirstRoom::awaited();
    let activation = Activation::default();
    let call = Arc::new(PhoneCall::new(activation.clone()));
    let sound = {
        let (front, first_room) = (front.clone(), Arc::clone(&first_room));
        Arc::new(move || {
            let first_room = Arc::clone(&first_room);
            let answered = Arc::new(move || first_room.microphone_answered());
            AudioHost::devices(IosBackend::new(front.clone(), activation.clone(), answered))
        })
    };
    let displays = Displays {
        call: Arc::new(VoiceRoom {
            first: first_room,
            call: Arc::clone(&call),
        }),
        screen: Some(Arc::new(PhoneScreen)),
        notices: Some(Arc::new(PhoneNotices::default())),
        secrets: Some(Curtain::hung()),
    };
    let links = Arc::new(Links::default());
    let zone = Arc::new(Zone::new(Arc::new(PhoneZone)));
    let (temporary, choices) = (Arc::new(directory::temporary()), Arc::default());
    let files = Files::new(Access {
        pickers: Arc::new(PhonePickers {
            choices: Arc::clone(&choices),
            temporary: Arc::clone(&temporary),
        }),
        choices,
        images: Arc::new(ImageIo),
        temporary,
        documents: directory::documents(),
    });
    let services = Services {
        clipboard: Some(Arc::new(Pasteboard)),
        files: Some(Arc::new(files)),
        links: Arc::clone(&links),
        zone: Some(Arc::clone(&zone)),
        // Streams are shown from memory.
        card: CardOpener::default(),
    };
    let client = Client::start(
        APPLICATION,
        &data,
        keystore,
        sound,
        // The decoders of the phone first, and nothing to film or share yet.
        VideoHost::patterns(),
        displays,
        services,
    )?;
    call.answer(client.orders());
    on_notice(Notice::TimeZoneChanged, {
        let zone = Arc::clone(&zone);
        move |_| zone::changed(&zone)
    });
    let hearing = Hearing {
        links,
        opens_links: Arc::new(client.opens_links()),
        attention: client.attention(),
        // A suspended application hears of a journey when it wakes, or not.
        comes_back: Box::new(move || zone::changed(&zone)),
        in_front: {
            let call = Arc::clone(&call);
            Box::new(move || {
                front.came();
                call.came_to_the_front();
            })
        },
    };
    // Before `UIApplicationMain`, and so before the launch is over.
    notice_center::answer_for(client.attention());
    let model = client.model();
    *CLIENT.lock().unwrap_or_else(PoisonError::into_inner) = Some(client);
    on_notice(Notice::WillTerminate, move |_| {
        // Off the screen of the phone at once, while the client still leaves.
        call.ends();
        end();
    });
    Ok((model, options(hearing, Arc::new(Pasteboard))))
}

/// Stops the client, once. See the module documentation.
fn end() {
    let client = CLIENT.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(client) = client {
        client.stop();
    }
}
