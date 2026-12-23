//! The small pictures of the share dialog: what each screen and each
//! window it lists shows right now, and the icons of the windows'
//! applications.
//!
//! Like the live pictures of the streams they are **not state**: nothing
//! of them is in [`ViewState`](super::ViewState) or in the
//! [`ShellState`](crate::model::ShellState), no turn is taken for one,
//! and the window is given them through a signal of their own
//! ([`ShellModel::set_share_thumbnails`]).
//!
//! One task ([`keep_thumbnails`]) does all of it, and only while the
//! dialog is open:
//!
//! - A turn says which sources the dialog lists on the tab on show
//!   ([`Shared::want_thumbnails`]); `None` when the dialog is closed. The
//!   latest wish wins.
//! - While there is a wish the task holds the engine's
//!   [`Thumbnails`](parties_core::Thumbnails) and goes round the sources,
//!   one picture at a time, each taken on the engine's blocking pool: the
//!   window's thread never waits for one. A round starts
//!   [`THUMBNAIL_REFRESH`] after the one before. The icon of a window is
//!   asked for once.
//! - A picture that is the same as the one before is not given to the
//!   window again: a desktop where nothing moves draws nothing.
//! - A window that is minimised, or does not answer, keeps the picture it
//!   had; one that never had one shows its icon. A window whose content
//!   is kept out of captures loses its picture and shows its icon. A
//!   source that is gone makes the dialog list again at once; otherwise
//!   it lists again every [`THUMBNAIL_ROUNDS_PER_LISTING`] rounds, and
//!   tells the window only when the list changed.
//! - When the wish ends (the dialog closed, a share started, the core
//!   stopped) every picture is let go: the window is given an empty
//!   list, and the engine's `Thumbnails` is dropped.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use lurq::images::ImageData;
use parties_core::{ShareSource, ShareTargets, Thumbnail, ThumbnailError, Thumbnails};

use super::super::limits::{THUMBNAIL_REFRESH, THUMBNAIL_ROUNDS_PER_LISTING};
use super::super::view::ViewState;
use super::{Input, Outcome, Shared, lock};
use crate::view_model::{ShareThumbnail, ShellModel};

/// One source the share dialog wants a small picture of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::live) struct WantedThumbnail {
    /// The number the dialog knows the source by.
    pub id: u32,
    /// What the engine is asked for a picture of.
    pub source: ShareSource,
}

/// The sources the share dialog shows right now: those of its tab.
/// `None` while it is closed.
pub(super) fn thumbnail_wish(view: &ViewState) -> Option<Vec<WantedThumbnail>> {
    let pick = view.share.as_ref()?;
    Some(
        pick.listed()
            .map(|target| WantedThumbnail {
                id: target.id,
                source: target.source.clone(),
            })
            .collect(),
    )
}

/// How many small pictures and icons the window was given, and how many
/// rounds were made: what a test reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThumbnailCounters {
    /// Pictures that were taken and were another picture than before.
    pub pictures: u64,
    /// Rounds over the sources of the dialog that ended.
    pub rounds: u64,
    /// Times the dialog asked again what there is to share.
    pub listings: u64,
}

impl Shared {
    /// What the share dialog wants small pictures of, as this turn left
    /// it.
    pub(super) fn want_thumbnails(&self, view: &ViewState) {
        let wish = thumbnail_wish(view);
        self.thumbnails_wanted.send_if_modified(|wanted| {
            let changed = *wanted != wish;
            if changed {
                *wanted = wish;
            }
            changed
        });
    }

    /// Gives the window the small pictures there are now. It takes no
    /// turn; a host that applies on its own thread is given them there.
    fn show_thumbnails(&self, model: &ShellModel, thumbnails: Vec<ShareThumbnail>) {
        if self.options.apply == super::ApplyOn::Driver {
            model.set_share_thumbnails(thumbnails);
        } else {
            *lock(&self.thumbnails) = Some(thumbnails);
            self.unapplied.store(true, Ordering::Release);
            if let Some(wake) = &self.options.wake {
                wake();
            }
        }
    }

    /// The small pictures a turn off the window's thread left for it.
    pub(super) fn pump_thumbnails(&self, model: &ShellModel) {
        if let Some(thumbnails) = lock(&self.thumbnails).take() {
            model.set_share_thumbnails(thumbnails);
        }
    }

    /// How many small pictures the share dialog was given.
    pub(in crate::live) fn thumbnail_counters(&self) -> ThumbnailCounters {
        ThumbnailCounters {
            pictures: self.thumbnail_pictures.load(Ordering::Relaxed),
            rounds: self.thumbnail_rounds.load(Ordering::Relaxed),
            listings: self.thumbnail_listings.load(Ordering::Relaxed),
        }
    }
}

/// One source and what the window has of it.
struct Held {
    wanted: WantedThumbnail,
    picture: Option<ImageData>,
    icon: Option<ImageData>,
    /// The icon was asked for: it is asked for once.
    icon_asked: bool,
}

impl Held {
    fn shown(&self) -> ShareThumbnail {
        ShareThumbnail {
            id: self.wanted.id,
            picture: self.picture.clone(),
            icon: self.icon.clone(),
        }
    }
}

fn image(picture: Thumbnail) -> ImageData {
    let (width, height) = (picture.width(), picture.height());
    ImageData::from_rgba(picture.into_rgba(), width, height)
}

/// Whether a picture that was just taken is the one the window has.
fn same_picture(held: Option<&ImageData>, taken: &Thumbnail) -> bool {
    held.is_some_and(|held| {
        held.width() == taken.width()
            && held.height() == taken.height()
            && held.data() == taken.rgba()
    })
}

/// What a round found out.
#[derive(Default)]
struct Round {
    /// The window has something new to draw.
    changed: bool,
    /// A source is gone: the list is out of date.
    gone: bool,
    /// The wish changed, or the core stopped, before the round ended.
    cut_short: bool,
}

/// Keeps the small pictures of the share dialog while it is open. See the
/// [module documentation](self).
pub(in crate::live) async fn keep_thumbnails(shared: Arc<Shared>, model: ShellModel) {
    let mut wanted = shared.thumbnails_wanted.subscribe();
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            break;
        }
        if wanted.borrow_and_update().is_none() {
            tokio::select! {
                _ = stopped.changed() => break,
                changed = wanted.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
            }
            continue;
        }
        // The dialog is open. The engine is looked up for this opening
        // and not held: what is held takes pictures and nothing else.
        let Some(thumbnails) = shared.engine().map(|engine| engine.video().thumbnails()) else {
            break;
        };
        let ended = while_open(&shared, &model, &thumbnails, &mut wanted, &mut stopped).await;
        // Closed: nothing of what it showed is kept.
        shared.show_thumbnails(&model, Vec::new());
        drop(thumbnails);
        if ended {
            break;
        }
    }
}

/// The rounds of one opening of the dialog. Returns whether the core
/// stopped.
async fn while_open(
    shared: &Arc<Shared>,
    model: &ShellModel,
    thumbnails: &Thumbnails,
    wanted: &mut tokio::sync::watch::Receiver<Option<Vec<WantedThumbnail>>>,
    stopped: &mut tokio::sync::watch::Receiver<bool>,
) -> bool {
    // At most `MAX_SHARE_TARGETS`: the dialog lists no more.
    let mut held: Vec<Held> = Vec::new();
    // What the engine listed when this task last asked.
    let mut listed: Option<ShareTargets> = None;
    let mut rounds = 0_u32;
    loop {
        if *stopped.borrow() {
            return true;
        }
        let Some(wish) = wanted.borrow_and_update().clone() else {
            return false;
        };
        let started = Instant::now();
        // A source that left the tab gives its picture up; one that is
        // new has none yet. The order is the dialog's.
        let mut before = core::mem::take(&mut held);
        for target in wish {
            let at = before.iter().position(|entry| entry.wanted == target);
            held.push(at.map_or_else(
                || Held {
                    wanted: target,
                    picture: None,
                    icon: None,
                    icon_asked: false,
                },
                |at| before.swap_remove(at),
            ));
        }
        let left = !before.is_empty();
        drop(before);
        if left {
            shared.show_thumbnails(model, held.iter().map(Held::shown).collect());
        }

        let round = one_round(shared, model, thumbnails, &mut held, wanted, stopped).await;
        if round.changed {
            shared.show_thumbnails(model, held.iter().map(Held::shown).collect());
        }
        if !round.cut_short {
            rounds = rounds.wrapping_add(1);
            shared.thumbnail_rounds.fetch_add(1, Ordering::Relaxed);
            if round.gone || rounds.is_multiple_of(THUMBNAIL_ROUNDS_PER_LISTING) {
                list_again(shared, model, &mut listed).await;
            }
        }
        // The next round starts a second after this one did; at once
        // when the dialog shows other sources meanwhile.
        let rest = THUMBNAIL_REFRESH.saturating_sub(started.elapsed());
        tokio::select! {
            _ = stopped.changed() => return true,
            changed = wanted.changed() => {
                if changed.is_err() {
                    return true;
                }
            }
            () = tokio::time::sleep(rest), if !round.cut_short => {}
        }
    }
}

/// Takes the picture of every source once, and the icons that were not
/// asked for yet.
async fn one_round(
    shared: &Arc<Shared>,
    model: &ShellModel,
    thumbnails: &Thumbnails,
    held: &mut [Held],
    wanted: &tokio::sync::watch::Receiver<Option<Vec<WantedThumbnail>>>,
    stopped: &tokio::sync::watch::Receiver<bool>,
) -> Round {
    let mut round = Round::default();
    for at in 0..held.len() {
        // The dialog shows other sources now, or none: this round is of
        // a list nobody looks at.
        if *stopped.borrow() || wanted.has_changed().unwrap_or(true) {
            round.cut_short = true;
            break;
        }
        let source = held[at].wanted.source.clone();
        let first = held[at].picture.is_none() && !held[at].icon_asked;
        let mut new = false;
        if !held[at].icon_asked {
            held[at].icon_asked = true;
            held[at].icon = thumbnails.icon(&source).await.map(image);
            new |= held[at].icon.is_some();
        }
        match thumbnails.picture(&source).await {
            Ok(picture) => {
                if !same_picture(held[at].picture.as_ref(), &picture) {
                    held[at].picture = Some(image(picture));
                    shared.thumbnail_pictures.fetch_add(1, Ordering::Relaxed);
                    new = true;
                }
            }
            // It shows what it showed last: a minimised window has
            // nothing newer, and one that does not answer may again.
            Err(ThumbnailError::Minimised | ThumbnailError::Unresponsive) => {}
            Err(error) => {
                round.gone |= error == ThumbnailError::Gone;
                // Blank, gone, or not to be had: no picture is better
                // than one that is no longer true.
                new |= held[at].picture.take().is_some();
            }
        }
        if new && first {
            // The first pictures appear one by one, as they are taken:
            // a desktop with many windows does not stay empty until the
            // last of them was asked.
            shared.show_thumbnails(model, held.iter().map(Held::shown).collect());
        } else {
            round.changed |= new;
        }
    }
    round
}

/// Asks the engine again what can be shared, and tells the dialog when
/// that is another list than the last time this was asked.
async fn list_again(shared: &Arc<Shared>, model: &ShellModel, listed: &mut Option<ShareTargets>) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let targets = engine.video().targets().await;
    drop(engine);
    shared.thumbnail_listings.fetch_add(1, Ordering::Relaxed);
    if listed.as_ref() != Some(&targets) {
        *listed = Some(targets.clone());
        shared.background(model, Input::Outcome(Outcome::ShareTargets(targets)));
    }
}
