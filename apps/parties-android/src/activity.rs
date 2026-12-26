//! The part that only Android runs: from the activity to the window and
//! back, and what Java tells meanwhile.
//!
//! The engine belongs to one run of the activity. When the system ends the
//! activity, `MainActivity.onDestroy` first calls `activityEnds`, which
//! closes the window; the loop of the window ends, [`run`] stops the client,
//! and `android_main` returns, which the main thread of Java waits for. Java
//! ends the process then.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use jni::errors::Error as JniError;
use jni::objects::{JClass, JObjectArray, JString};
use jni::{EnvUnowned, Outcome, jni_sig, jni_str};
use parties_audio::device::aaudio_backend::AaudioBackend;
use parties_core::audio::AudioHost;
use parties_encdec::{Registry, RegistryError};
use parties_phone::choices::{Answer, Choices};
use parties_phone::client::{Application, Client, Displays, Services, StartError};
use parties_phone::links::Links;
use parties_phone::orders::{Attention, Line};
use parties_phone::zone::Zone;
use parties_store::{KEYSTORE_SERVICE, KeystoreError, OsKeystore};
use parties_ui::window::{self, AndroidApp, Form, StartOptions};

use crate::call_audio::PhoneCallAudio;
use crate::call_notification::CallNotification;
use crate::files::{Access, Files};
use crate::java::{Activity, JavaError, with_java};
use crate::keys::Keys;
use crate::phone_clipboard::PhoneClipboard;
use crate::phone_files::PhoneFiles;
use crate::phone_notices::PhoneNotices;
use crate::phone_screen::PhoneScreen;
use crate::phone_zone::PhoneZone;
use crate::{drawn_buffers, java_numbers, logging, phone_video, video_codecs};

/// Whether this process had its window. winit makes one event loop in a
/// process, and lurq panics on its refusal of a second. The process ends
/// with its activity, but the system may put a new one into it before it
/// destroys one that finished by itself.
static WINDOW_OPENED: AtomicBool = AtomicBool::new(false);

/// What Java tells the client of this process.
static LINE: Line = Line::new();

/// The links the system opened the application with, from before there is a
/// client on.
static LINKS: LazyLock<Arc<Links>> = LazyLock::new(Arc::default);

/// The files the user is asked for.
static CHOICES: LazyLock<Arc<Choices>> = LazyLock::new(Arc::default);

/// The keys that are pressed with Ctrl.
static KEYS: LazyLock<Keys> = LazyLock::new(Keys::default);

/// The time zone, once there is a client that shows times.
static ZONE: OnceLock<Arc<Zone>> = OnceLock::new();

/// The directory of the copies of chosen files, in the cache.
const COPIES: &str = "chosen";

/// This application. The thread of the activity waits for the stop of the
/// client, and Android ends an application whose thread answers nothing for
/// 5 s.
const APPLICATION: Application = Application {
    version: env!("CARGO_PKG_VERSION"),
    stop: Duration::from_millis(2_500),
    runtime_shutdown: Duration::from_millis(500),
};

/// Why there is no window.
#[derive(Debug, thiserror::Error)]
enum ActivityError {
    /// See [`WINDOW_OPENED`].
    #[error("this process had its window, and there is no second one in it")]
    SecondWindow,
    /// The system named no directory for the data of the application.
    #[error("the system names no directory for the application's data")]
    NoDataDirectory,
    /// The keystore of the system could not be opened.
    #[error("the keystore could not be opened: {0}")]
    Keystore(#[from] KeystoreError),
    /// Java did not hand over the activity or the sound of the phone.
    #[error("the phone could not be reached: {0}")]
    Java(#[from] JavaError),
    /// The decoders of the phone have no place among those of this build.
    #[error("the video of the phone could not be set up: {0}")]
    Video(#[from] RegistryError),
    /// The client did not start.
    #[error(transparent)]
    Start(#[from] StartError),
}

/// What the activity runs, on a thread of its own. When it returns, the
/// activity is finished.
#[expect(
    unsafe_code,
    reason = "the activity finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
fn android_main(activity: AndroidApp) {
    logging::init();
    if let Err(error) = run(activity) {
        tracing::error!(%error, "the client could not start");
    }
}

/// `MainActivity.press`: a button of the notification. On the main thread of
/// Java, which does not wait for what comes of it.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_MainActivity_press(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    button: i32,
) {
    if let Some(order) = java_numbers::order(button) {
        LINE.press(order);
    }
}

/// `MainActivity.windowSeen`: whether the window is on the screen, and whether
/// it has the focus. On the main thread of Java, which does not wait for what
/// comes of it.
///
/// A `boolean` of Java is one byte, and the rest of its register is undefined on
/// ARM64. A `bool` here would take it to be clear.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_MainActivity_windowSeen(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    shown: u8,
    focused: u8,
) {
    LINE.attend(Attention::of(shown != 0, focused != 0));
}

/// `MainActivity.linkOpened`: the system opened the application with a link. On
/// the main thread of Java, which does not wait for what comes of it.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_MainActivity_linkOpened<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    link: JString<'local>,
) {
    let link = env.with_env(|env| link.try_to_string(env)).into_outcome();
    if let Outcome::Ok(link) = link {
        LINKS.arrived(&link);
    }
}

/// `MainActivity.keyWithControl`: a key that types something was pressed with
/// Ctrl. On the main thread of Java, which does not wait for what comes of it.
/// `shift` is a `boolean` of Java, as in `windowSeen`.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_MainActivity_keyWithControl(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    types: i32,
    key: i32,
    shift: u8,
) {
    KEYS.pressed(types, key, shift != 0);
}

/// `Zone.changed`: the phone has another time zone. On the main thread of
/// Java.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_Zone_changed(_env: EnvUnowned<'_>, _class: JClass<'_>) {
    if let Some(zone) = ZONE.get() {
        zone.changed();
    }
}

/// `Files.chosen`: what the user chose under this number, or null where the
/// system could not ask them. On the main thread of Java.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_Files_chosen<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    number: i32,
    addresses: JObjectArray<'local, JString<'local>>,
) {
    let read = env.with_env(|env| -> Result<Answer, JniError> {
        if addresses.is_null() {
            return Ok(None);
        }
        (0..addresses.len(env)?)
            .map(|index| addresses.get_element(env, index)?.try_to_string(env))
            .collect::<Result<_, _>>()
            .map(Some)
    });
    // Whoever waits gets an answer whatever Java handed over.
    let answer = match read.into_outcome() {
        Outcome::Ok(answer) => answer,
        _ => None,
    };
    CHOICES.answer(number, answer);
}

/// `MainActivity.activityEnds`: the system destroys the activity, and waits
/// for `android_main` next. On the main thread of Java.
#[expect(
    unsafe_code,
    reason = "Java finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
extern "system" fn Java_app_parties_client_MainActivity_activityEnds(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    CHOICES.end();
    LINE.end();
}

/// Leaves the screen as the Home button does it. Nothing ends: a voice room
/// goes on, and the window is found again as it was left.
fn to_background(activity: &Activity) {
    let told = with_java(|env| {
        env.call_method(
            activity.object(),
            jni_str!("toBackground"),
            jni_sig!("()V"),
            &[],
        )?
        .v()
    });
    if let Err(error) = told {
        tracing::warn!(%error, "the application was not taken to the background");
    }
}

/// Starts the client, shows its window until the loop of it ends, and stops
/// the client.
fn run(app: AndroidApp) -> Result<(), ActivityError> {
    if WINDOW_OPENED.load(Ordering::Acquire) {
        return Err(ActivityError::SecondWindow);
    }
    let data = app
        .internal_data_path()
        .ok_or(ActivityError::NoDataDirectory)?;
    let keystore = Arc::new(OsKeystore::open(KEYSTORE_SERVICE)?);
    let activity = Activity::of(&app)?;
    let call = PhoneCallAudio::of(&activity)?;
    let sound = Arc::new(move || AudioHost::devices(AaudioBackend::new(call.clone())));
    let screen = Arc::new(PhoneScreen(activity.clone()));
    let displays = Displays {
        call: Arc::new(CallNotification(activity.clone())),
        screen: Some(screen.clone()),
        notices: Some(Arc::new(PhoneNotices(activity.clone()))),
        secrets: Some(screen),
    };
    let clipboard = Arc::new(PhoneClipboard::of(&activity)?);
    let files = PhoneFiles::of(&activity)?;
    let zone = Arc::new(Zone::new(Arc::new(PhoneZone::of(&activity)?)));
    let services = Services {
        clipboard: Some(clipboard.clone()),
        files: Some(Arc::new(Files::new(Access {
            copies: files.cache()?.join(COPIES),
            phone: Arc::new(files),
            choices: Arc::clone(&CHOICES),
        }))),
        links: Arc::clone(&LINKS),
        zone: Some(Arc::clone(ZONE.get_or_init(|| zone))),
        card: drawn_buffers::opener(),
    };
    let decoders = {
        let activity = activity.clone();
        move || video_codecs::of_phone(&activity)
    };
    let video = phone_video::host(
        Registry::with_builtin(),
        decoders,
        drawn_buffers::drawing_card,
    )?;
    let client = Client::start(
        APPLICATION,
        &data,
        keystore,
        sound,
        video,
        displays,
        services,
    )?;
    LINE.answer(client.orders(), client.attention());
    if !LINE.has_ended() {
        WINDOW_OPENED.store(true, Ordering::Release);
        let options = StartOptions {
            form: Form::Phone,
            on_back: Some(Arc::new(move || to_background(&activity))),
            on_start: Some(Box::new(|host| {
                let (wakes, edits) = (host.clone(), host.clone());
                KEYS.window_opens(move |command| edits.edit(command));
                LINKS.window_opens(move || wakes.wake());
                LINE.window_opens(move || host.close());
            })),
            on_wake: Some(Arc::new(client.opens_links())),
            clipboard: Some(clipboard),
            ..StartOptions::default()
        };
        window::run_in(app, client.model(), options);
    }
    client.stop();
    Ok(())
}
