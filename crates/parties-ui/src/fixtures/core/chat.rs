//! The chat in the fixture core: answering, editing, reacting, pinning and
//! deleting messages, and the older ones a chat can load.

use std::collections::HashMap;

use super::toast;
use crate::model::{
    Attachment, Avatar, ChannelId, Chat, ChatDrawer, ChatItem, ChatSearch, Confirm, ConfirmAction,
    Delivery, FileKind, FilesComing, MentionPicker, MentionQuery, MentionRow, MentionTarget,
    Message, MessageId, MessageSummary, Pasted, Picture, Prompt, Reaction, ReplyDraft,
    ReplyReference, ShellState, ToastKind, Transfer, Unseen, Upload, UserId, mention_order,
    name_matches,
};
use crate::msg;

/// Shows `next`, and gives back the chat that was on show. Files the user chose
/// stay on their way to the one they were chosen for.
pub(super) fn turn_to(state: &mut ShellState, mut next: Chat) -> Chat {
    next.files_coming = match (next.files_coming, state.chat.files_coming) {
        (_, FilesComing::No) => FilesComing::No,
        (FilesComing::Here, _) => FilesComing::Here,
        _ => FilesComing::Elsewhere,
    };
    std::mem::replace(&mut state.chat, next)
}

/// Opens the menu of a message that is in the chat.
pub(super) fn open_menu(state: &mut ShellState, message: MessageId) {
    if state.chat.message(message).is_some() {
        state.chat.menu = Some(message);
    }
}

/// The next message answers `message`. Answering ends an edit: the
/// composer does one thing at a time.
pub(super) fn reply_to(state: &mut ShellState, message: MessageId) {
    let Some(draft) = state.chat.message(message).map(ReplyDraft::of) else {
        return;
    };
    if state.chat.editing.take().is_some() {
        state.draft.clear();
    }
    state.chat.replying = Some(draft);
}

/// Puts a message of the user into the composer to be changed.
pub(super) fn edit(state: &mut ShellState, message: MessageId) {
    let Some(entry) = state.chat.message(message).filter(|entry| entry.mine) else {
        return;
    };
    state.draft = entry.text.clone();
    state.chat.editing = Some(message);
    state.chat.replying = None;
}

pub(super) fn cancel_edit(state: &mut ShellState) {
    if state.chat.editing.take().is_some() {
        state.draft.clear();
    }
}

/// What the composer holds goes out: as the new text of the message being
/// edited, or as a new message, which answers another when the composer
/// says so. `id` is the id a new message gets.
pub(super) fn send(state: &mut ShellState, id: MessageId) -> bool {
    let text = state.draft.trim().to_owned();
    let editing = state.chat.editing.is_some();
    // Files alone are a message; a file still on its way holds it back.
    let with_files = !editing && !state.chat.uploads.is_empty();
    if (text.is_empty() && !with_files) || (with_files && !state.chat.uploads_ready()) {
        return false;
    }
    state.draft.clear();
    state.mention = None;
    if let Some(edited) = state.chat.editing.take() {
        if let Some(entry) = state.chat.message_mut(edited)
            && entry.text != text
        {
            entry.text = text;
            entry.edited = true;
        }
        return false;
    }
    let attachments = std::mem::take(&mut state.chat.uploads)
        .into_iter()
        .map(|upload| Attachment::File {
            id: upload.id,
            name: upload.name,
            size: upload.size,
            // The user has the file: it came from this device.
            download: Transfer::Done,
            kind: upload.kind,
            can_show: false,
        })
        .collect();
    let reply_to = state.chat.replying.take().map(|reply| ReplyReference {
        message: Some(reply.message),
        avatar: state.chat.message(reply.message).map_or_else(
            || Avatar::monogram(&reply.author),
            |entry| entry.avatar.clone(),
        ),
        author: reply.author,
        excerpt: reply.excerpt,
    });
    state.chat.items.push(ChatItem::from(Message {
        id,
        author_id: state.me.user,
        author: state.me.name.clone(),
        avatar: state.me.avatar.clone(),
        time: "now".to_owned(),
        text,
        reply_to,
        attachments,
        reactions: Vec::new(),
        mine: true,
        edited: false,
        pinned: false,
        delivery: Delivery::Sent,
        failure: String::new(),
        mentions_me: false,
    }));
    show_newest(&mut state.chat);
    true
}

/// The user's reaction with `emoji` on a message: added, or taken away
/// when it is there. A reaction nobody holds any more is gone. What is
/// no emoji is no reaction.
pub(super) fn react(state: &mut ShellState, message: MessageId, emoji: &str) {
    if !crate::model::emoji::is_emoji(emoji) {
        return;
    }
    let Some(entry) = state.chat.message_mut(message) else {
        return;
    };
    match entry
        .reactions
        .iter_mut()
        .find(|reaction| reaction.emoji == emoji)
    {
        Some(reaction) if reaction.mine => {
            reaction.mine = false;
            reaction.count = reaction.count.saturating_sub(1);
        }
        Some(reaction) => {
            reaction.mine = true;
            reaction.count += 1;
        }
        None => entry.reactions.push(Reaction {
            emoji: emoji.to_owned(),
            count: 1,
            mine: true,
        }),
    }
    entry.reactions.retain(|reaction| reaction.count > 0);
}

/// Pins a message, or unpins it, where the user may.
pub(super) fn toggle_pin(state: &mut ShellState, message: MessageId) {
    if !state.chat.can_moderate {
        return;
    }
    let Some(entry) = state.chat.message_mut(message) else {
        return;
    };
    entry.pinned = !entry.pinned;
    let notice = if entry.pinned {
        msg::message_pinned()
    } else {
        msg::message_unpinned()
    };
    toast(state, ToastKind::Done, notice);
}

/// The clipboard belongs to the shell; the notice is what a person sees
/// of it.
pub(super) fn copy(state: &mut ShellState, message: MessageId) {
    if state.chat.message(message).is_some() {
        toast(state, ToastKind::Done, msg::message_copied());
    }
}

/// The same for the address of a link.
pub(super) fn copy_link(state: &mut ShellState) {
    state.chat.menu = None;
    toast(state, ToastKind::Done, msg::link_copied());
}

/// Asks before a message is deleted: the user's own, or any where they
/// moderate.
pub(super) fn ask_delete(state: &mut ShellState, message: MessageId) {
    if !state.chat.can_delete(message) {
        return;
    }
    state.prompt = Some(Prompt::Confirm(Confirm {
        action: ConfirmAction::DeleteMessage(message),
        title: msg::delete_message_title().to_owned(),
        body: msg::delete_message_body().to_owned(),
        accept: msg::common_delete().to_owned(),
    }));
}

/// Deletes a message for good. What the composer was doing with it ends.
pub(in crate::fixtures::core) fn delete(state: &mut ShellState, message: MessageId) {
    let chat = &mut state.chat;
    chat.items
        .retain(|item| !matches!(item, ChatItem::Message(entry) if entry.id == message));
    if chat
        .replying
        .as_ref()
        .is_some_and(|reply| reply.message == message)
    {
        chat.replying = None;
    }
    if chat.editing == Some(message) {
        chat.editing = None;
        state.draft.clear();
    }
}

/// A message the party did not take goes out again; a fixture's party
/// takes everything.
pub(super) fn retry(state: &mut ShellState, message: MessageId) {
    if let Some(entry) = state.chat.message_mut(message)
        && entry.delivery == Delivery::Failed
    {
        entry.delivery = Delivery::Sent;
        entry.failure.clear();
    }
}

/// Goes to the end of the chat. The fixture has every message there is.
pub(super) fn show_newest(chat: &mut Chat) {
    chat.has_newer = false;
    chat.unseen = Unseen::Nothing;
    chat.end.go_there();
}

/// The panel says that the end of the chat came into view, or left it.
pub(super) fn end_in_view(chat: &mut Chat, channel: ChannelId, in_view: bool) {
    if chat.channel != channel {
        return;
    }
    chat.end.in_view = in_view;
    if in_view && !chat.has_newer {
        chat.unseen = Unseen::Nothing;
    }
}

/// The messages before the first one: a fixture has two of them, from the
/// day before, and then the start of the channel.
pub(super) fn load_older(state: &mut ShellState) {
    let chat = &mut state.chat;
    if !chat.has_older {
        return;
    }
    chat.has_older = false;
    let older = |id: u64, (user, author): (u64, &str), time: &str, text: &str| {
        ChatItem::from(Message {
            id: MessageId(id),
            author_id: UserId(user),
            author: author.to_owned(),
            avatar: Avatar::monogram(author),
            time: time.to_owned(),
            text: text.to_owned(),
            reply_to: None,
            attachments: Vec::new(),
            reactions: Vec::new(),
            mine: false,
            edited: false,
            pinned: false,
            delivery: Delivery::Sent,
            failure: String::new(),
            mentions_me: false,
        })
    };
    chat.items.splice(
        0..0,
        [
            ChatItem::DayDivider(msg::day_yesterday().to_owned()),
            older(
                OLDER_MESSAGES[0],
                (5, "Maks"),
                "23:12",
                "Anyone up for a late round tomorrow?",
            ),
            older(OLDER_MESSAGES[1], (3, "Sara"), "23:15", "After nine, yes."),
        ],
    );
}

/// The ids of the two messages a fixture chat loads from before its first.
pub const OLDER_MESSAGES: [u64; 2] = [9_001, 9_002];

/// The files a fixture attaches, one after the other: it has no file
/// dialog. The second one is still on its way to the party.
const SAMPLE_FILES: [(&str, &str, Transfer); 3] = [
    ("callouts-dust.pdf", "1.2 MB", Transfer::Done),
    ("clip-0412.mp4", "48 MB", Transfer::Running(40)),
    ("notes.txt", "2.1 KB", Transfer::Done),
];

/// What a pasted picture is called in a fixture, which has no clock.
const PASTED_NAME: &str = "Screenshot 2026-12-23 at 23.41.07.png";

/// The pictures of the images that are not shown, by the id of their
/// attachment: a fixture has no party to fetch them from again.
pub(super) type HiddenPictures = HashMap<u64, Option<Picture>>;

/// The files of every message of a chat.
fn files_mut(chat: &mut Chat) -> impl Iterator<Item = &mut Attachment> {
    chat.items
        .iter_mut()
        .filter_map(|item| match item {
            ChatItem::Message(entry) => Some(entry),
            _ => None,
        })
        .flat_map(|entry| entry.attachments.iter_mut())
}

/// "Show images in chat" was switched. Off, every picture of the chat
/// becomes a file card that offers to show it; on, every such card is a
/// picture again.
pub(super) fn show_images(hidden: &mut HiddenPictures, chat: &mut Chat, on: bool) {
    for file in files_mut(chat) {
        let changed = match file {
            Attachment::Image {
                id,
                name,
                size,
                picture,
                download,
            } if !on => {
                hidden.insert(*id, picture.take());
                Attachment::File {
                    id: *id,
                    name: std::mem::take(name),
                    size: std::mem::take(size),
                    download: *download,
                    kind: FileKind::Image,
                    can_show: true,
                }
            }
            Attachment::File { can_show: true, .. } if on => shown(hidden, file),
            _ => continue,
        };
        *file = changed;
    }
}

/// The picture a file card that offers to show its image becomes.
fn shown(hidden: &mut HiddenPictures, file: &mut Attachment) -> Attachment {
    match file {
        Attachment::File {
            id,
            name,
            size,
            download,
            ..
        }
        | Attachment::Image {
            id,
            name,
            size,
            download,
            ..
        } => Attachment::Image {
            id: *id,
            name: std::mem::take(name),
            size: std::mem::take(size),
            picture: hidden.remove(id).flatten(),
            download: *download,
        },
    }
}

/// Shows the one image the user asked for, in the place of its card.
pub(super) fn show_image(hidden: &mut HiddenPictures, chat: &mut Chat, attachment: u64) {
    let asked = files_mut(chat).find(
        |file| matches!(file, Attachment::File { id, can_show: true, .. } if *id == attachment),
    );
    if let Some(file) = asked {
        *file = shown(hidden, file);
    }
}

/// Attaches the next sample file to the message being written.
/// `last_id` is the id of the upload before it.
pub(super) fn attach(state: &mut ShellState, last_id: &mut u64) {
    let (name, size, transfer) = SAMPLE_FILES[state.chat.uploads.len() % SAMPLE_FILES.len()];
    attach_file(state, last_id, name, size, transfer);
}

/// Attaches what was pasted, as if the party had it at once: the files by
/// their names, and a picture by the name of a sample.
pub(super) fn attach_pasted(state: &mut ShellState, last_id: &mut u64, pasted: &Pasted) {
    match pasted {
        Pasted::Files(files) => {
            for name in files.iter().filter_map(|file| file.file_name()) {
                let name = name.to_string_lossy();
                attach_file(state, last_id, &name, "4.0 KB", Transfer::Done);
            }
        }
        Pasted::Picture(_) => {
            attach_file(state, last_id, PASTED_NAME, "4.0 KB", Transfer::Done);
        }
        Pasted::PictureTooLarge => toast(state, ToastKind::Failed, "The picture is too large"),
    }
}

/// A message takes no more than its limit of files.
fn attach_file(state: &mut ShellState, last_id: &mut u64, name: &str, size: &str, sent: Transfer) {
    if state.chat.uploads.len() >= Chat::MAX_UPLOADS {
        toast(
            state,
            ToastKind::Failed,
            "A message takes ten files at most",
        );
        return;
    }
    *last_id += 1;
    let upload = Upload::named(*last_id, name, size, sent);
    state.chat.uploads.push(upload);
}

fn file_mut(state: &mut ShellState, attachment: u64) -> Option<&mut Transfer> {
    files_mut(&mut state.chat).find_map(|entry| match entry {
        Attachment::File { id, download, .. } | Attachment::Image { id, download, .. }
            if *id == attachment =>
        {
            Some(download)
        }
        _ => None,
    })
}

/// Who the mention picker of a fixture offers for what was typed: the
/// members the panel lists, the user aside, and everyone. Best first, as
/// many as the list shows.
fn mention_rows(state: &ShellState, typed: &str) -> Vec<MentionRow> {
    let typed = typed.to_lowercase();
    let mut rows: Vec<MentionRow> = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .filter(|member| member.user != state.me.user && name_matches(&member.name, &typed))
        .map(|member| MentionRow {
            target: MentionTarget::Member(member.user),
            name: member.name.clone(),
            detail: String::new(),
            avatar: Some(member.avatar.clone()),
        })
        .collect();
    rows.sort_by_key(|row| mention_order(&row.name, &typed));
    // A member is listed once, whichever groups hold them.
    rows.dedup_by_key(|row| row.target);
    if state.chat.can_moderate && name_matches("everyone", &typed) {
        rows.push(MentionRow {
            target: MentionTarget::Everyone,
            name: "everyone".to_owned(),
            detail: msg::mention_everyone().to_owned(),
            avatar: None,
        });
    }
    rows.truncate(MentionPicker::MAX_ROWS);
    rows
}

/// The composer writes a mention, or stopped writing one.
pub(super) fn set_mention(state: &mut ShellState, query: Option<MentionQuery>) {
    state.mention = query.map(|query| MentionPicker {
        rows: mention_rows(state, &query.text),
        query,
        selected: 0,
    });
}

/// Moves the choice of the mention list.
pub(super) fn move_mention(state: &mut ShellState, by: i32) {
    if let Some(picker) = &mut state.mention {
        picker.selected = picker.stepped(by);
    }
}

/// Takes a row of the mention list: its name takes the place of what was
/// typed, and the list closes. What the state holds afterwards is the
/// mention as it is written, which finds nobody.
pub(super) fn pick_mention(state: &mut ShellState, place: Option<usize>) {
    let Some(picker) = state.mention.take() else {
        return;
    };
    if let Some(row) = picker.rows.get(place.unwrap_or(picker.selected)) {
        let (draft, caret) = picker.query.complete(&state.draft, &row.name);
        state.draft = draft;
        state.mention = Some(MentionPicker {
            query: MentionQuery::written(&row.name, caret),
            rows: Vec::new(),
            selected: 0,
        });
    }
}

/// Closes the mention list for the mention it is open for: the text
/// stays, and the list finds nobody until another mention is written.
pub(super) fn close_mentions(state: &mut ShellState) {
    if let Some(picker) = &mut state.mention {
        picker.rows.clear();
        picker.selected = 0;
    }
}

/// Saves a file of a message to this device. A fixture's party answers at
/// once: the file is there.
pub(super) fn download(state: &mut ShellState, attachment: u64) {
    let Some(transfer) = file_mut(state, attachment) else {
        return;
    };
    if !matches!(transfer, Transfer::Running(_)) {
        *transfer = Transfer::Done;
        toast(state, ToastKind::Done, "Saved to Downloads");
    }
}

/// Stops saving a file: what arrived of it is dropped.
pub(super) fn cancel_download(state: &mut ShellState, attachment: u64) {
    if let Some(transfer) = file_mut(state, attachment)
        && matches!(transfer, Transfer::Running(_))
    {
        *transfer = Transfer::Idle;
    }
}

/// The messages of the chat `admits` lets through, newest first, as a
/// list of the header shows them.
fn summaries(chat: &Chat, admits: impl Fn(&Message) -> bool) -> Vec<MessageSummary> {
    chat.items
        .iter()
        .rev()
        .filter_map(|item| match item {
            ChatItem::Message(entry) if admits(entry) => Some(MessageSummary::of(entry)),
            _ => None,
        })
        .collect()
}

/// Opens the list of pinned messages, or closes it when it is open.
pub(super) fn toggle_pinned(state: &mut ShellState) {
    let chat = &mut state.chat;
    chat.drawer = match chat.drawer {
        Some(ChatDrawer::Pinned(_)) => None,
        _ => Some(ChatDrawer::Pinned(summaries(chat, |entry| entry.pinned))),
    };
}

/// Opens the search with an empty field, or closes it when it is open.
pub(super) fn toggle_search(state: &mut ShellState) {
    let chat = &mut state.chat;
    chat.drawer = match chat.drawer {
        Some(ChatDrawer::Search(_)) => None,
        _ => Some(ChatDrawer::Search(ChatSearch::default())),
    };
}

/// Finds the messages that hold the text of the search field, in any
/// case. An empty field finds nothing and forgets what was found.
pub(super) fn run_search(state: &mut ShellState) {
    let chat = &mut state.chat;
    let Some(ChatDrawer::Search(search)) = &chat.drawer else {
        return;
    };
    let query = search.query.trim().to_owned();
    let wanted = query.to_lowercase();
    let results = (!wanted.is_empty())
        .then(|| summaries(chat, |entry| entry.text.to_lowercase().contains(&wanted)));
    chat.drawer = Some(ChatDrawer::Search(ChatSearch { query, results }));
}

/// Leaves the list for a message it shows: the message is lit in the
/// chat.
pub(super) fn jump_to(state: &mut ShellState, message: MessageId) {
    let chat = &mut state.chat;
    if chat.message(message).is_some() {
        chat.drawer = None;
        chat.highlighted = Some(message);
    }
}
