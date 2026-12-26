//! A page of the viewer: one picture at the place it has in the window, which
//! two fingers bring closer.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{MouseEvent, ScrollEvent, ScrollSource, SwipeDirection, SwipeEvent},
        window::{Haptic, WindowHandle},
    },
    components::{Stack, ZoomScroll, ZoomScrollProps},
    core::{ElementRef, Signal, Visibility, VisibilityObserver, VisibilityOptions},
    node::Element,
    ui::PictureFit,
};

use super::{is_not_there, strip::Pages};
use crate::{
    commands::Command,
    components::{
        control::{Role, Said},
        phone::over_picture::{CLOSEST, fitted},
        picture::{picture as pictured, pixels},
        surface::FILL,
        tokens,
    },
    model::{FullPicture, PicturePage, PictureViewer},
    msg,
    theme::{Animated, Enter, Exit, Tokens},
    view_model::{FullPixels, ShellModel},
};

/// How solid the small copy is under the words that say what is wrong.
const BEHIND_WORDS: f32 = 0.4;
/// As much of a page as is in view once it is at rest.
const AT_REST: f32 = 0.99;

/// How close each picture is, by its attachment.
#[derive(Clone, Default)]
pub(super) struct Zooms(Arc<Mutex<BTreeMap<u64, Signal<f32>>>>);

impl Zooms {
    pub(super) fn of(&self, attachment: u64) -> Signal<f32> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let zoom = all.entry(attachment).or_insert_with(|| Signal::new(1.0));
        zoom.clone()
    }

    /// Every picture as large as it fits.
    pub(super) fn reset(&self) {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let all: Vec<_> = all.values().cloned().collect();
        all.iter().for_each(whole);
    }
}

/// Brings a picture back to the size it fits at.
pub(super) fn whole(zoom: &Signal<f32>) {
    if is_closer(zoom.get_untracked()) {
        zoom.set(1.0);
    }
}

/// Whether a picture is larger than it fits. What two fingers leave of it is
/// never quite one.
pub(super) fn is_closer(zoom: f32) -> bool {
    zoom > 1.01
}

/// Whether there is something of the picture on `page` to bring closer: the
/// ground alone is not.
pub(super) fn can_come_closer(viewer: &PictureViewer, page: &PicturePage) -> bool {
    let full = (viewer.attachment == page.attachment).then_some(viewer.full);
    match full {
        Some(FullPicture::Ready) => true,
        Some(FullPicture::Failed | FullPicture::NotShown) => false,
        Some(FullPicture::Coming(_)) | None => page.preview.is_some(),
    }
}

/// The picture that was at rest last. A finger feels it when another one is.
#[derive(Clone)]
pub(super) struct AtRest(Arc<AtomicU64>);

impl AtRest {
    pub(super) fn new(attachment: u64) -> Self {
        Self(Arc::new(AtomicU64::new(attachment)))
    }

    fn is(&self, attachment: u64, window: &WindowHandle) {
        if self.0.swap(attachment, Ordering::Relaxed) != attachment {
            window.haptic(Haptic::Selection);
        }
    }
}

/// What a page is told.
#[derive(Clone)]
pub(super) struct PageProps {
    pub(super) model: ShellModel,
    pub(super) viewer: Arc<PictureViewer>,
    /// Which of its pictures.
    pub(super) place: usize,
    /// The list it is in.
    pub(super) pages: Pages,
    pub(super) window: (f32, f32),
    pub(super) zooms: Zooms,
    pub(super) at_rest: AtRest,
    /// A tap brings what lies over the picture, or sends it away.
    pub(super) tapped: Arc<dyn Fn(MouseEvent) + Send + Sync>,
}

/// A page is drawn again whenever its viewer is, as the strip is.
impl PartialEq for PageProps {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

pub(super) struct Page {
    root: ElementRef,
    /// The attachment that is drawn: another one takes its place when the
    /// pictures of the message change.
    drawn: Arc<Mutex<Option<u64>>>,
    /// The list it was drawn in.
    list: AtomicU64,
    /// The small copy was drawn in this list, over which the full picture fades
    /// in. In a list that came later the full one is there from the start: the
    /// toolkit would let it come in once more with its new element.
    had_small: AtomicBool,
    _watching: VisibilityObserver,
}

impl Component for Page {
    type Props = PageProps;

    fn create(ctx: &mut Ctx) -> Self {
        let props = ctx.props::<PageProps>().clone();
        let window = ctx.window();
        let attachment = props.page().map(|page| page.attachment);
        if let Some(attachment) = attachment {
            // One that is built anew was out of view before.
            whole(&props.zooms.of(attachment));
        }
        let drawn = Arc::new(Mutex::new(attachment));
        let root = ElementRef::new();
        let options = VisibilityOptions::new().thresholds([0.0, AT_REST]);
        let watching = root.observe_visibility(options, {
            let drawn = Arc::clone(&drawn);
            move |seen: Visibility| {
                let Some(attachment) = *drawn.lock().unwrap_or_else(PoisonError::into_inner) else {
                    return;
                };
                if seen.ratio >= AT_REST {
                    props.at_rest.is(attachment, &window);
                } else if seen.ratio <= 0.0 {
                    whole(&props.zooms.of(attachment));
                }
            }
        });
        Self {
            root,
            drawn,
            list: AtomicU64::new(props.pages.number()),
            had_small: AtomicBool::new(false),
            _watching: watching,
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let props = ctx.props::<PageProps>().clone();
        let tapped = Arc::clone(&props.tapped);
        let room = Stack::new()
            .size(FILL, FILL)
            .ref_element(self.root.clone())
            .on_click(move |event| tapped(event));
        let page = props.page();
        let attachment = page.map(|page| page.attachment);
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        let is_another = std::mem::replace(&mut *drawn, attachment) != attachment;
        let list = props.pages.number();
        let is_new = self.list.swap(list, Ordering::Relaxed) != list;
        if is_another || is_new {
            self.had_small.store(false, Ordering::Relaxed);
        }
        drop(drawn);
        let Some(page) = page else {
            return room;
        };
        let zoom = props.zooms.of(page.attachment);
        let (close, held) = (props.model.clone(), zoom.clone());
        let room = room.on_swipe(move |event: SwipeEvent| {
            // A finger moves a picture that is larger.
            let is_whole = !is_closer(held.get_untracked());
            if is_whole && event.fingers == 1 && event.direction == SwipeDirection::Down {
                close.dispatch(Command::ClosePicture);
            }
        });
        let picture = props.picture(page);
        let Some(size) = picture.place(props.window) else {
            return room;
        };
        let density = ctx.window().info().scale_factor;
        let content = self.picture(&tokens, &props, &picture, (size, zoom.get(), density));
        let scroll = ZoomScrollProps::new(size.0, size.1)
            .scrollbars(false)
            .zoom(zoom);
        let scroll = if can_come_closer(&props.viewer, page) {
            scroll.range(1.0, CLOSEST)
        } else {
            scroll.range(1.0, 1.0).double_tap(None)
        };
        room.child(ZoomScroll::mount(ctx, scroll, content))
    }
}

/// One picture as it is known now.
struct Known<'a> {
    page: &'a PicturePage,
    full: Option<FullPixels>,
    pixels: Option<(u32, u32)>,
    is_not_there: bool,
}

impl Known<'_> {
    /// How large the picture is in `window`: whole, and no pixel of it larger
    /// than one of the window's.
    fn place(&self, window: (f32, f32)) -> Option<(f32, f32)> {
        let (width, height) = self.pixels?;
        let own = (width as f32, height as f32);
        let fits = fitted(own, window);
        Some(if fits.0 > own.0 { own } else { fits })
    }
}

impl PageProps {
    fn page(&self) -> Option<&PicturePage> {
        self.viewer.pages.get(self.place)
    }

    /// The one that is looked at may be here whole. Of the ones beside it there
    /// is the small copy.
    fn picture<'a>(&self, page: &'a PicturePage) -> Known<'a> {
        let viewer = &self.viewer;
        if viewer.attachment != page.attachment {
            return Known {
                page,
                full: None,
                pixels: page.pixels,
                is_not_there: false,
            };
        }
        let full = self.model.full_picture(viewer.attachment);
        let full = full.filter(|_| viewer.full == FullPicture::Ready);
        let own = full
            .as_ref()
            .map(|full| (full.whole().width(), full.whole().height()));
        Known {
            page,
            pixels: own.or(viewer.pixels),
            full,
            is_not_there: is_not_there(viewer.full),
        }
    }

    /// What the picture is called: its file, who sent it and when, and which
    /// of how many it is.
    fn name(&self, page: &PicturePage) -> String {
        let viewer = &self.viewer;
        let sent = msg::picture_sent(&viewer.author, &viewer.day, &viewer.time);
        let mut said = vec![page.name.clone(), sent];
        if viewer.count > 1 {
            said.push(msg::picture_count(self.place + 1, viewer.count));
        }
        said.join(", ")
    }
}

impl Page {
    /// The full picture, or its small copy at the same place. The full one is
    /// drawn from as many of its pixels as the screen has there, and from more
    /// once it is closer.
    fn picture(
        &self,
        tokens: &Tokens,
        props: &PageProps,
        picture: &Known<'_>,
        ((width, height), zoom, density): ((f32, f32), f32, f32),
    ) -> Stack {
        let page = picture.page;
        let pages = props.pages.clone();
        let place = Stack::new()
            .id(format!("phone-viewer-picture-{}", page.attachment))
            .on_scroll(move |event: ScrollEvent| {
                if event.source == ScrollSource::Finger {
                    pages.scrolled();
                }
            })
            .size(width, height)
            .role(Role::Image)
            .called(&props.name(page))
            .keeps_leaving();
        let Some(full) = &picture.full else {
            self.had_small.store(true, Ordering::Relaxed);
            let Some(small) = &page.preview else {
                return place;
            };
            let small = pictured(small)
                .fit(PictureFit::Contain)
                .size_px(width, height);
            let small = Stack::new()
                .key("small")
                .size(width, height)
                .child(small)
                // It goes from under the full one, which is there by then.
                .leaving(tokens.motion, Exit::Linger);
            return place.class("small").child(if picture.is_not_there {
                small.opacity(BEHIND_WORDS)
            } else {
                small
            });
        };
        let at = |scale: f32| full.at_least(width * scale, height * scale).clone();
        let filling = |data| pixels(data).fit(PictureFit::Fill).size_px(width, height);
        let (fits, closer) = (at(density), at(density * zoom));
        let mut whole = Stack::new()
            .key("full")
            .size(width, height)
            .child(filling(fits.clone()));
        if closer.id() != fits.id() {
            // Over the one that is there already, so that nothing is empty
            // until the graphics card has it.
            whole = whole.child(filling(closer));
        }
        let place = place.class("full");
        if self.had_small.load(Ordering::Relaxed) {
            place.child(whole.entering(tokens.motion, Enter::Fade))
        } else {
            place.child(whole)
        }
    }
}
