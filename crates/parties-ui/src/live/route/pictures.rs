//! The pictures and the files of the messages on show: saving them,
//! showing an image, the menu of a picture, and the viewer.
//!
//! The viewer is about one attachment. Which session and which record it
//! belongs to is looked up every turn ([`wanted_full`]), so it closes by
//! itself when the chat goes, when the message is deleted or no longer
//! shows the file as a picture, and when the window turns elsewhere
//! ([`upkeep`]). A connection that is lost is none of these: the chat stays
//! on show, and the engine goes on with the file on the next connection.
//! What the viewer wants is a wish, as the small pictures are
//! ([`wanted_previews`]): the driver fetches the file, decodes it, and says
//! how far it is ([`full_news`]).

use parties_core::TransferStatus;
use parties_proto::v2;

use super::super::effect::{ChatCall, ChatKey, Effect};
use super::super::limits::MAX_REVEALED_IMAGES;
use super::super::pictures::{FullNews, WantedFull, WantedPreview};
use super::super::project::{
    ImagePolicy, delivered_file, download_of, is_picture, picture_beside, preview_candidate,
    preview_files,
};
use super::super::source::{ChatData, PartyData, Sources};
use super::super::view::ViewState;
use super::chat::{call, shown};
use super::reading::drawn;
use crate::commands::Command;

/// The images whose pictures the window wants: the newest images of the
/// chat on show that a delivered message names, newest first, each file
/// once; with "Show images in chat" off, only those the user asked to see.
/// None while the chat is not what the window draws, or the window is not
/// on the screen (behind another one it is): nothing is fetched for what
/// nobody can see.
pub fn wanted_previews(view: &ViewState, sources: &Sources) -> Vec<WantedPreview> {
    let Some((chat, session, Some(window))) = shown(view, sources) else {
        return Vec::new();
    };
    if !view.shown || !drawn(view, &session.data) {
        return Vec::new();
    }
    preview_files(window, &ImagePolicy::of(sources, view, chat.party))
        .into_iter()
        .map(|(hash, file)| WantedPreview {
            session: session.key,
            hash,
            attachment: file.clone(),
        })
        .collect()
}

/// The picture the viewer wants whole. `None` while it is closed, and
/// while the party has no message with its file yet: a file is handed out
/// only once a message names it.
pub fn wanted_full(view: &ViewState, sources: &Sources) -> Option<WantedFull> {
    let looked_at = view.pictures.viewer?;
    let (_, session, window) = shown(view, sources)?;
    let file = delivered_file(window?, looked_at.attachment)?;
    Some(WantedFull {
        session: session.key,
        picture: looked_at.attachment,
        file: file.clone(),
        turn: looked_at.turn,
        again: looked_at.again,
    })
}

/// What the driver found out about the picture in the viewer. News of a
/// turn before the last comes too late.
pub fn full_news(view: &mut ViewState, news: FullNews) {
    if let Some(viewer) = &mut view.pictures.viewer
        && viewer.turn == news.turn
    {
        viewer.full = news.full;
        viewer.pixels = news.pixels.or(viewer.pixels);
    }
}

/// Closes the viewer and the menu of a picture when the chat the window
/// draws no longer has it as a picture: its message is gone, or was not
/// sent after all.
pub(super) fn upkeep(view: &mut ViewState, sources: &Sources) {
    let there = |attachment: u64| {
        shown(view, sources).is_some_and(|(chat, session, window)| {
            let policy = ImagePolicy::of(sources, view, chat.party);
            drawn(view, &session.data)
                && window
                    .is_some_and(|window| is_picture(&session.data, window, &policy, attachment))
        })
    };
    let viewer = view.pictures.viewer.filter(|at| there(at.attachment));
    let menu = view.pictures.menu.filter(|id| there(*id));
    view.pictures.viewer = viewer;
    view.pictures.menu = menu;
}

/// The record of a file of a message on show.
fn record(window: &ChatData, attachment: u64) -> Option<&v2::Attachment> {
    window
        .messages
        .values()
        .flat_map(|row| &row.attachments)
        .find(|file| file.id == attachment)
}

/// Applies a command about a picture or a file of the chat on show.
pub(super) fn route(
    view: &mut ViewState,
    sources: &Sources,
    (chat, data, window): (ChatKey, &PartyData, &ChatData),
    command: &Command,
) -> Vec<Effect> {
    match command {
        Command::DownloadAttachment(attachment) => download(chat, data, window, *attachment),
        Command::CancelDownload(attachment) => saved(window, *attachment)
            .and_then(|file| download_of(data, file.id))
            .filter(|transfer| transfer.status != TransferStatus::Done)
            .map(|transfer| vec![call(chat, ChatCall::CancelTransfer(transfer.id))])
            .unwrap_or_default(),
        Command::ShowImage(attachment) => {
            show_image(view, chat, window, *attachment);
            Vec::new()
        }
        Command::OpenPictureMenu(attachment) => {
            view.close_menus();
            let policy = ImagePolicy::of(sources, view, chat.party);
            let there = is_picture(data, window, &policy, *attachment);
            view.pictures.menu = there.then_some(*attachment);
            Vec::new()
        }
        Command::OpenPicture(attachment) => {
            view.close_menus();
            view.mention = None;
            let policy = ImagePolicy::of(sources, view, chat.party);
            if is_picture(data, window, &policy, *attachment) {
                view.pictures.look_at(*attachment);
            }
            Vec::new()
        }
        Command::ClosePicture => {
            view.pictures.close();
            Vec::new()
        }
        Command::StepPicture(step) => {
            let next = view.pictures.viewer.and_then(|viewer| {
                let policy = ImagePolicy::of(sources, view, chat.party);
                picture_beside(data, window, &policy, viewer.attachment, *step)
            });
            if let Some(next) = next {
                view.pictures.look_at(next);
            }
            Vec::new()
        }
        Command::RetryPicture => {
            view.pictures.look_again();
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// The record a file of a message on show is saved by: the one the party
/// hands it out for. Where there is none it is its own, and the party says
/// no.
fn saved(window: &ChatData, attachment: u64) -> Option<&v2::Attachment> {
    delivered_file(window, attachment).or_else(|| record(window, attachment))
}

fn download(chat: ChatKey, data: &PartyData, window: &ChatData, attachment: u64) -> Vec<Effect> {
    let Some(file) = saved(window, attachment) else {
        return Vec::new();
    };
    let earlier = download_of(data, file.id);
    // One that is under way is not asked for twice.
    if earlier.is_some_and(|transfer| {
        !matches!(
            transfer.status,
            TransferStatus::Done | TransferStatus::Failed(_)
        )
    }) {
        return Vec::new();
    }
    vec![call(
        chat,
        ChatCall::Download {
            attachment: Box::new(file.clone()),
            again: earlier.map(|transfer| transfer.id),
        },
    )]
}

/// An image of the chat on show that the window could show: from now on it
/// is one of the pictures the window wants, and the driver has it fetched.
/// Nothing is asked of the engine here.
fn show_image(view: &mut ViewState, chat: ChatKey, window: &ChatData, attachment: u64) {
    let Some(hash) = record(window, attachment).and_then(preview_candidate) else {
        return;
    };
    let asked = (chat.party, hash);
    if !view.revealed.contains(&asked) {
        // The one asked for longest ago gives way.
        if view.revealed.len() >= MAX_REVEALED_IMAGES {
            view.revealed.remove(0);
        }
        view.revealed.push(asked);
    }
}
