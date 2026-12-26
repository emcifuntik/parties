//! The pickers of iOS over the window: a menu of the two sources, and then the
//! photo library or the files.
//!
//! How each of them ends, by Apple's headers and reference:
//!
//! | What the user does | What iOS calls |
//! |---|---|
//! | Chooses in the menu, or "Cancel" there | The block of that button |
//! | Chooses photos, or "Cancel" | `picker:didFinishPicking:`, without photos for "Cancel". The picker stays until it is dismissed |
//! | Chooses files | `documentPicker:didPickDocumentsAtURLs:` |
//! | "Cancel" among the files | `documentPickerWasCancelled:` |
//! | Swipes a sheet down | `presentationControllerDidDismiss:`, which is not called for a sheet the program dismisses |
//!
//! They do not say whether a swipe also counts as "Cancel", nor what happens
//! when iOS takes a sheet away with its window. The first is no matter, for only
//! the first word counts. For the second whoever hears a sheet ([`Listener`]) belongs
//! to its controller alone and goes with it, and its [`Sheet`] answers then.
//!
//! That needs iOS to free the controller, and we assume that it does. A
//! controller on the screen and the object that presents it (`UIPresentationController`)
//! hold each other, and no header says who ends that. Whoever asks a controller
//! for that object before it is shown gets one made at once, which nobody would
//! ever end if the controller is not shown. So [`show`] asks for it only once
//! the controller is.

#![allow(unsafe_code)]

use core::ffi::{CStr, c_void};
use core::ptr::{NonNull, from_ref};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use block2::{DynBlock, RcBlock};
use objc2::ffi::{OBJC_ASSOCIATION_RETAIN_NONATOMIC, class_addProtocol, objc_setAssociatedObject};
use objc2::rc::{Allocated, Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, NSObject};
use objc2::{
    AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, Message, class, define_class,
    msg_send,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};
use parties_phone::choices::Choices;
use parties_phone::files::Wanted;

use super::uikit::{CONTROLLER, on_main, windows};
use crate::files::{Chosen, ChosenFile, Pickers};
use crate::l10n;
use crate::photos::Kind;
use crate::question::{Photo, Sheet, Source};
use crate::temporary::Temporary;

/// How many sheets may lie over one another in the window.
const MAX_SHEETS: usize = 16;

/// Apple's names for what is chosen: everything that is one file, which leaves
/// out folders, and pictures and videos of every type.
const DATA: &str = "public.data";
const IMAGE: &str = "public.image";
const MOVIE: &str = "public.movie";

/// `UIAlertControllerStyleActionSheet`, and the styles of its buttons.
const ACTION_SHEET: isize = 0;
const DEFAULT: isize = 0;
const CANCEL: isize = 1;

/// `PHPickerConfigurationSelectionOrdered`: the photos come in the order the user
/// chose them, which only this one says.
const IN_THE_ORDER_OF_THE_USER: isize = 1;

/// `PHPickerConfigurationAssetRepresentationModeCurrent`: the files as they are.
const AS_THEY_ARE: isize = 1;

#[link(name = "PhotosUI", kind = "framework")]
unsafe extern "C" {}

#[link(name = "UniformTypeIdentifiers", kind = "framework")]
unsafe extern "C" {}

/// The pickers of this phone.
pub(super) struct PhonePickers {
    pub(super) choices: Arc<Choices<Chosen>>,
    /// Where the photos are kept that the library hands over.
    pub(super) temporary: Arc<Temporary>,
}

impl Pickers for PhonePickers {
    fn open(&self, number: i32, wanted: Wanted) {
        let sheet = Sheet::new(number, Arc::clone(&self.choices));
        let temporary = Arc::clone(&self.temporary);
        on_main(move |main| show_menu(sheet, wanted, &temporary, main));
    }
}

fn show_menu(sheet: Sheet, wanted: Wanted, temporary: &Arc<Temporary>, main: MainThreadMarker) {
    let sheet = Arc::new(sheet);
    // SAFETY: the main thread, as the marker says. The title and the message may
    // be nil.
    let menu: Retained<AnyObject> = unsafe {
        msg_send![
            class!(UIAlertController),
            alertControllerWithTitle: None::<&NSString>,
            message: None::<&NSString>,
            preferredStyle: ACTION_SHEET,
        ]
    };
    for source in [Source::Library, Source::Files] {
        let (sheet, temporary) = (Arc::clone(&sheet), Arc::clone(temporary));
        add_button(&menu, l10n::source(source), DEFAULT, main, move |main| {
            if let Some(next) = sheet.next() {
                show_picker(next, source, wanted, &temporary, main);
            }
        });
    }
    let left = Arc::clone(&sheet);
    add_button(&menu, l10n::no_source(), CANCEL, main, move |_| {
        left.is_left();
    });
    let listener = Listener::new(sheet, Arc::clone(temporary));
    show(&menu, &listener, main);
}

fn add_button(
    menu: &AnyObject,
    title: &str,
    style: isize,
    _main: MainThreadMarker,
    pressed: impl Fn(MainThreadMarker) + 'static,
) {
    let handler = RcBlock::new(move |_: NonNull<AnyObject>| {
        if let Some(main) = MainThreadMarker::new() {
            pressed(main);
        }
    });
    // SAFETY: the main thread, as the marker says, on which UIKit calls the
    // handler too. `menu` is a `UIAlertController`, and the types are those of
    // `UIAlertController.h`.
    unsafe {
        let button: Retained<AnyObject> = msg_send![
            class!(UIAlertAction),
            actionWithTitle: &*NSString::from_str(title),
            style: style,
            handler: &*handler,
        ];
        let () = msg_send![menu, addAction: &*button];
    }
}

fn show_picker(
    sheet: Sheet,
    source: Source,
    wanted: Wanted,
    temporary: &Arc<Temporary>,
    main: MainThreadMarker,
) {
    let picker = match source {
        Source::Library => photo_picker(wanted, main),
        Source::Files => file_picker(wanted, main),
    };
    let Some(picker) = picker else {
        return;
    };
    let listener = Listener::new(Arc::new(sheet), Arc::clone(temporary));
    // SAFETY: the main thread, as the marker says. Both pickers have a delegate,
    // and the listener has the methods both ask for.
    let () = unsafe { msg_send![&picker, setDelegate: &*listener] };
    show(&picker, &listener, main);
}

/// The picker of photos. It runs outside of the application, which so needs no
/// permission.
fn photo_picker(wanted: Wanted, _main: MainThreadMarker) -> Option<Retained<AnyObject>> {
    // No limit is written as 0.
    let most = isize::try_from(wanted.most().max(1)).ok()?;
    // SAFETY: the main thread, as the marker says, and the types are those of
    // `PHPicker.h`.
    unsafe {
        let configuration: Retained<AnyObject> = msg_send![class!(PHPickerConfiguration), new];
        let () = msg_send![&configuration, setSelection: IN_THE_ORDER_OF_THE_USER];
        let () = msg_send![&configuration, setSelectionLimit: most];
        let () = msg_send![&configuration, setPreferredAssetRepresentationMode: AS_THEY_ARE];
        let filter = class!(PHPickerFilter);
        let images: Retained<AnyObject> = msg_send![filter, imagesFilter];
        let shows: Retained<AnyObject> = match wanted {
            Wanted::Picture => images,
            Wanted::Files { .. } => {
                let videos: Retained<AnyObject> = msg_send![filter, videosFilter];
                let both = NSArray::from_retained_slice(&[images, videos]);
                msg_send![filter, anyFilterMatchingSubfilters: &*both]
            }
        };
        let () = msg_send![&configuration, setFilter: &*shows];
        let picker: Allocated<AnyObject> = msg_send![class!(PHPickerViewController), alloc];
        msg_send![picker, initWithConfiguration: &*configuration]
    }
}

/// The picker of files, which hands over copies.
fn file_picker(wanted: Wanted, _main: MainThreadMarker) -> Option<Retained<AnyObject>> {
    let kind = match wanted {
        Wanted::Files { .. } => DATA,
        Wanted::Picture => IMAGE,
    };
    // SAFETY: the main thread, as the marker says, and the types are those of
    // `UIDocumentPickerViewController.h` and `UTType.h`.
    unsafe {
        let kind: Option<Retained<AnyObject>> =
            msg_send![class!(UTType), typeWithIdentifier: &*NSString::from_str(kind)];
        let kinds = NSArray::from_retained_slice(&[kind?]);
        let picker: Allocated<AnyObject> = msg_send![class!(UIDocumentPickerViewController), alloc];
        let picker: Option<Retained<AnyObject>> =
            msg_send![picker, initForOpeningContentTypes: &*kinds, asCopy: true];
        let picker = picker?;
        let () = msg_send![&picker, setAllowsMultipleSelection: wanted.most() > 1];
        Some(picker)
    }
}

/// Shows `controller` over the window. From here on nothing but the controller
/// holds the listener, and nothing of ours holds the controller. If it cannot be
/// shown, both go, and the question is answered.
///
/// A picker that a button of the menu opens does not name who shows it yet when
/// the call that shows it is back (seen on iOS 27). So the listener is tied to
/// it then or once UIKit says that it is shown, whichever is first.
fn show(controller: &AnyObject, listener: &Listener, main: MainThreadMarker) {
    /// Its address is what the listener is kept under.
    static LISTENER: u8 = 0;
    let Some(over) = top(main) else {
        return;
    };
    let is_shown = {
        let (controller, listener) = (Weak::new(controller), Weak::new(listener));
        RcBlock::new(move || {
            if let (Some(controller), Some(listener)) = (controller.load(), listener.load()) {
                hear_a_swipe(&controller, &listener);
            }
        })
    };
    // SAFETY: the main thread, as the marker says. `controller` and `over` are
    // view controllers, and what they are asked is in `UIViewController.h`. The
    // runtime retains the listener for as long as the controller is there. UIKit
    // calls the block on this thread.
    unsafe {
        objc_setAssociatedObject(
            from_ref(controller).cast_mut(),
            from_ref(&LISTENER).cast::<c_void>(),
            from_ref::<AnyObject>(listener).cast_mut(),
            OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
        // A sheet takes the keyboard from the field, which then has the focus no
        // more. UIKit would bring the keyboard back after the sheet, and no field
        // would hear it. So it goes before.
        let view: Retained<AnyObject> = msg_send![&over, view];
        let _: bool = msg_send![&view, endEditing: true];
        let () = msg_send![
            &over,
            presentViewController: controller,
            animated: true,
            completion: &*is_shown,
        ];
        if !hear_a_swipe(controller, listener) {
            return;
        }
        // The menu, before which nothing goes, is shown by now. As a popover it
        // ends the application unless it is told where it hangs, which by its
        // reference may be right after the call that shows it. Above the bottom,
        // where the button is that was pressed.
        let popover: Option<Retained<AnyObject>> =
            msg_send![controller, popoverPresentationController];
        if let Some(popover) = popover {
            let bounds: CGRect = msg_send![&view, bounds];
            let bottom = CGPoint::new(bounds.size.width / 2.0, bounds.size.height);
            let () = msg_send![&popover, setSourceView: &*view];
            let () = msg_send![&popover, setSourceRect: CGRect::new(bottom, CGSize::ZERO)];
            let () = msg_send![&popover, setPermittedArrowDirections: 0_usize];
        }
    }
}

/// Has `listener` told when the user swipes `controller` away. Whether it is
/// shown: before that nobody may ask for its presentation, see the top of this
/// file.
fn hear_a_swipe(controller: &AnyObject, listener: &Listener) -> bool {
    // SAFETY: only called on the main thread, by `show` and by the block UIKit
    // calls there. `controller` is a view controller. A delegate of a
    // presentation has no method that it must have.
    unsafe {
        let shown_by: Option<Retained<AnyObject>> = msg_send![controller, presentingViewController];
        if shown_by.is_none() {
            return false;
        }
        let presentation: Option<Retained<AnyObject>> =
            msg_send![controller, presentationController];
        if let Some(presentation) = presentation {
            let () = msg_send![&presentation, setDelegate: listener];
        }
    }
    true
}

/// The controller of the window, or the topmost sheet over it. None if there is
/// no window, or something is on its way: UIKit shows nothing over that.
fn top(main: MainThreadMarker) -> Option<Retained<AnyObject>> {
    let of_the_window = AnyClass::get(CONTROLLER)?;
    let mut top = windows(main).iter().find_map(|window| {
        // SAFETY: the main thread, as the marker says. Every window answers this
        // with a controller or nil, and every object says of which class it is.
        unsafe {
            let root: Option<Retained<AnyObject>> = msg_send![window, rootViewController];
            root.filter(|root| msg_send![root, isKindOfClass: of_the_window])
        }
    })?;
    for _ in 0..MAX_SHEETS {
        // SAFETY: the main thread, as above; every view controller answers these.
        let (comes, goes, over): (bool, bool, Option<Retained<AnyObject>>) = unsafe {
            (
                msg_send![&top, isBeingPresented],
                msg_send![&top, isBeingDismissed],
                msg_send![&top, presentedViewController],
            )
        };
        if comes || goes {
            return None;
        }
        match over {
            Some(over) => top = over,
            None => return Some(top),
        }
    }
    None
}

/// Takes the picker of photos off the screen, unless the user did.
fn dismiss(picker: &AnyObject) {
    // SAFETY: only called by the picker's delegate, on the main thread, by
    // `PHPicker.h`. `picker` is a view controller.
    unsafe {
        let over: Option<Retained<AnyObject>> = msg_send![picker, presentingViewController];
        if over.is_some() {
            let () = msg_send![
                picker,
                dismissViewControllerAnimated: true,
                completion: None::<&DynBlock<dyn Fn()>>,
            ];
        }
    }
}

/// Has the library hand over what `result` stands for, which may have to come
/// from iCloud first.
fn load(photo: Photo, result: &AnyObject, temporary: Arc<Temporary>) {
    // SAFETY: `result` is a `PHPickerResult`, whose provider is an object, and
    // the name it suggests a string or nil.
    let (provider, suggested): (Retained<AnyObject>, Option<Retained<NSString>>) = unsafe {
        let provider: Retained<AnyObject> = msg_send![result, itemProvider];
        let suggested = msg_send![&provider, suggestedName];
        (provider, suggested)
    };
    let suggested = suggested.map(|name| name.to_string());
    // A live photo is a picture with a short film: the picture is sent.
    let offered = [(IMAGE, Kind::Photo), (MOVIE, Kind::Video)]
        .map(|(name, kind)| (NSString::from_str(name), kind))
        .into_iter()
        .find(|(name, _)| {
            // SAFETY: a provider answers this for the name of a type.
            unsafe { msg_send![&provider, hasItemConformingToTypeIdentifier: &**name] }
        });
    let Some((name, kind)) = offered else {
        return;
    };
    let photo = Mutex::new(Some(photo));
    let came = RcBlock::new(move |url: *mut NSURL, _: *mut NSError| {
        autoreleasepool(|_| {
            // SAFETY: an address, or null where there was an error.
            let file = unsafe { url.as_ref() }.and_then(NSURL::to_file_path);
            let photo = photo.lock().unwrap_or_else(PoisonError::into_inner).take();
            let kept = file.map(|file| temporary.keep(&file, suggested.as_deref()));
            match (photo, kept) {
                (Some(photo), Some(Ok(path))) => photo.came(ChosenFile { path, kind }),
                (_, Some(Err(error))) => {
                    tracing::warn!(kind = ?error.kind(), "a photo could not be kept");
                }
                _ => tracing::warn!("the library did not hand over a photo"),
            }
        });
    });
    // SAFETY: the types are those of `NSItemProvider.h`. The block is called on
    // a thread of the system's, and the file is there until it returns: what it
    // holds is `Send`. If it is freed without a call, the photo counts as one
    // that did not come. The progress it answers with is not looked at.
    let _progress: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            &provider,
            loadFileRepresentationForTypeIdentifier: &*name,
            completionHandler: &*came,
        ]
    };
}

/// What a [`Listener`] holds.
struct Heard {
    sheet: Arc<Sheet>,
    temporary: Arc<Temporary>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a class made of it, and this one has no
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PartiesPickerListener"]
    #[ivars = Heard]
    /// Hears how one sheet ends. Its controller holds it, and nobody else.
    struct Listener;

    impl Listener {
        // SAFETY: the types are those `PHPicker.h` gives the method.
        #[unsafe(method(picker:didFinishPicking:))]
        fn has_photos(&self, picker: &AnyObject, results: &NSArray<AnyObject>) {
            // The picker may go, and this with it.
            let this = self.retain();
            let Heard { sheet, temporary } = this.ivars();
            let photos = sheet.has_photos(results.count());
            for (photo, result) in photos.into_iter().zip(results) {
                load(photo, &result, Arc::clone(temporary));
            }
            dismiss(picker);
        }

        // SAFETY: the types are those of `UIDocumentPickerViewController.h`.
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn has_files(&self, _picker: &AnyObject, files: &NSArray<NSURL>) {
            let Heard { sheet, temporary } = self.ivars();
            // Nobody says what iOS does with a second file of the same name, and
            // an upload may still wait for the first: each gets its own folder.
            let kept = |file: Retained<NSURL>| -> Option<PathBuf> {
                let kept = temporary.keep(&file.to_file_path()?, None);
                kept.inspect_err(|error| {
                    tracing::warn!(kind = ?error.kind(), "a chosen file could not be kept");
                })
                .ok()
            };
            sheet.has_files(files.iter().map(kept).collect());
        }

        // SAFETY: as above.
        #[unsafe(method(documentPickerWasCancelled:))]
        fn is_cancelled(&self, _picker: &AnyObject) {
            self.ivars().sheet.is_left();
        }

        // SAFETY: the types are those of `UIPresentationController.h`.
        #[unsafe(method(presentationControllerDidDismiss:))]
        fn is_dismissed(&self, _presentation: &AnyObject) {
            self.ivars().sheet.is_left();
        }
    }
);

impl Listener {
    fn new(sheet: Arc<Sheet>, temporary: Arc<Temporary>) -> Retained<Self> {
        Self::is_a_delegate();
        let this = Self::alloc().set_ivars(Heard { sheet, temporary });
        // SAFETY: `init` of `NSObject` may always be called.
        unsafe { msg_send![super(this), init] }
    }

    /// Says to the runtime that the class has the protocols of the delegates, in
    /// case somebody asks.
    fn is_a_delegate() {
        const PROTOCOLS: [&CStr; 3] = [
            c"PHPickerViewControllerDelegate",
            c"UIDocumentPickerDelegate",
            c"UIAdaptivePresentationControllerDelegate",
        ];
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
