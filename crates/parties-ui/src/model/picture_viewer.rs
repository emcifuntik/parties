//! The viewer: one picture of a message, at its full size, over the window.
//!
//! It is part of its [`Chat`]: it shows a picture a message there has, is
//! left with the chat, and steps through the pictures of that one message.
//! The pixels of the full picture are not here, only how far they are
//! ([`FullPicture`]): the view model has them
//! ([`ShellModel::full_picture`](crate::view_model::ShellModel::full_picture)).

use super::{Attachment, Avatar, Chat, ChatItem, Message, MessageId, Picture, Transfer};

/// What the viewer shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureViewer {
    /// The attachment that is looked at.
    pub attachment: u64,
    /// The name of its file.
    pub name: String,
    /// "1.4 MB".
    pub size: String,
    /// Who sent it.
    pub author: String,
    pub avatar: Avatar,
    /// The day it was sent, as the rule of the chat over its messages
    /// writes it, and the time of day.
    pub day: String,
    pub time: String,
    /// Which picture of its message it is, from 0, and how many the
    /// message has.
    pub place: usize,
    pub count: usize,
    /// The small copy the message shows. It stands in the place of the
    /// full picture until that is there.
    pub preview: Option<Picture>,
    /// How many pixels wide and high the full picture is: what the message
    /// says about it until it is there, and where that says nothing the
    /// size of the small copy. `None` when there is neither.
    pub pixels: Option<(u32, u32)>,
    pub full: FullPicture,
    /// How far saving the file to this device got.
    pub download: Transfer,
    /// Every picture of the message in its order, the one that is looked at
    /// among them: a window that turns pages draws the ones beside it too.
    pub pages: Vec<PicturePage>,
}

/// One picture of the message in the viewer, as it stands before it is
/// looked at.
#[derive(Clone, Debug, PartialEq)]
pub struct PicturePage {
    pub attachment: u64,
    pub name: String,
    /// The small copy the message shows.
    pub preview: Option<Picture>,
    /// As [`PictureViewer::pixels`], as far as the message says.
    pub pixels: Option<(u32, u32)>,
}

/// How far the full picture is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullPicture {
    /// On its way, this far in percent.
    Coming(u8),
    /// The view model has it.
    Ready,
    /// It did not come. It can be asked for again.
    Failed,
    /// The file came, and is no picture the window shows: by its bytes, or
    /// because it is larger than the window decodes. Asking again would
    /// not help.
    NotShown,
}

/// Which way through the pictures of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureStep {
    Previous,
    Next,
}

impl PictureStep {
    /// Where the step leads from the picture `from` of these `pictures`,
    /// those of one message in its order. `None` at either end.
    pub fn from(self, from: u64, pictures: &[u64]) -> Option<u64> {
        let place = pictures.iter().position(|id| *id == from)?;
        let beside = match self {
            Self::Previous => place.checked_sub(1)?,
            Self::Next => place + 1,
        };
        pictures.get(beside).copied()
    }
}

impl PictureViewer {
    /// The viewer on the picture with this id, when a message of the chat
    /// has it as a picture. Nothing of the full picture is there yet.
    pub fn on(chat: &Chat, attachment: u64) -> Option<Self> {
        let message = chat.message_of_picture(attachment)?;
        let pictures: Vec<Attachment> = message.pictures().cloned().collect();
        Self::among(chat, message, &pictures, attachment)
    }

    /// The viewer on one of these `pictures` of a message of the chat. They
    /// may be more than the message draws as pictures.
    pub fn among(
        chat: &Chat,
        message: &Message,
        pictures: &[Attachment],
        attachment: u64,
    ) -> Option<Self> {
        let place = pictures.iter().position(|file| file.id() == attachment)?;
        let Attachment::Image {
            id,
            name,
            size,
            picture,
            download,
        } = &pictures[place]
        else {
            return None;
        };
        Some(Self {
            attachment: *id,
            name: name.clone(),
            size: size.clone(),
            author: message.author.clone(),
            avatar: message.avatar.clone(),
            day: chat.day_of(message.id).unwrap_or_default().to_owned(),
            time: message.time.clone(),
            place,
            count: pictures.len(),
            preview: picture.clone(),
            pixels: None,
            full: FullPicture::Coming(0),
            download: *download,
            pages: pictures.iter().filter_map(PicturePage::of).collect(),
        })
    }

    /// Whether there is a picture that way.
    pub const fn can_step(&self, step: PictureStep) -> bool {
        match step {
            PictureStep::Previous => self.place > 0,
            PictureStep::Next => self.place + 1 < self.count,
        }
    }
}

impl PicturePage {
    /// `None` for a file that is not drawn as a picture.
    fn of(file: &Attachment) -> Option<Self> {
        let Attachment::Image {
            id, name, picture, ..
        } = file
        else {
            return None;
        };
        Some(Self {
            attachment: *id,
            name: name.clone(),
            preview: picture.clone(),
            pixels: None,
        })
    }
}

impl Attachment {
    /// What a download of the file is asked for by.
    pub const fn id(&self) -> u64 {
        match self {
            Self::Image { id, .. } | Self::File { id, .. } => *id,
        }
    }

    /// What became of saving it to this device.
    pub const fn download(&self) -> Transfer {
        match self {
            Self::Image { download, .. } | Self::File { download, .. } => *download,
        }
    }
}

impl Message {
    /// The files of the message that are drawn as pictures, in its order.
    fn pictures(&self) -> impl Iterator<Item = &Attachment> {
        let is_picture = |file: &&Attachment| matches!(file, Attachment::Image { .. });
        self.attachments.iter().filter(is_picture)
    }
}

impl Chat {
    /// The message that shows the attachment with this id as a picture.
    pub fn message_of_picture(&self, attachment: u64) -> Option<&Message> {
        self.items.iter().find_map(|item| match item {
            ChatItem::Message(entry) if entry.pictures().any(|file| file.id() == attachment) => {
                Some(&**entry)
            }
            _ => None,
        })
    }

    /// The attachment with this id, when a message shows it as a picture.
    pub fn picture(&self, attachment: u64) -> Option<&Attachment> {
        self.message_of_picture(attachment)?
            .pictures()
            .find(|file| file.id() == attachment)
    }

    /// The day the rule above this message names.
    fn day_of(&self, message: MessageId) -> Option<&str> {
        let mut day = None;
        for item in &self.items {
            match item {
                ChatItem::DayDivider(name) => day = Some(name.as_str()),
                ChatItem::Message(entry) if entry.id == message => return day,
                _ => {}
            }
        }
        None
    }

    /// The picture before or after this one in the same message. `None` at
    /// either end: no step leads round, or to another message.
    pub fn picture_beside(&self, attachment: u64, step: PictureStep) -> Option<u64> {
        let pictures: Vec<u64> = self
            .message_of_picture(attachment)?
            .pictures()
            .map(Attachment::id)
            .collect();
        step.from(attachment, &pictures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{ATTACHMENT_SCOREBOARD, Pictures, glass_shell};
    use crate::model::FileKind;

    fn image(id: u64) -> Attachment {
        Attachment::Image {
            id,
            name: format!("shot-{id}.png"),
            size: "1.4 MB".to_owned(),
            picture: None,
            download: Transfer::Running(40),
        }
    }

    fn file(id: u64) -> Attachment {
        Attachment::File {
            id,
            name: "notes.txt".to_owned(),
            size: "2 KB".to_owned(),
            download: Transfer::Idle,
            kind: FileKind::Text,
            can_show: false,
        }
    }

    /// Two messages with pictures: 10, a text file, 12 and 13; and 20.
    fn chat() -> Chat {
        let mut chat = glass_shell(&Pictures::none()).chat;
        let with = |files: Vec<Attachment>| {
            let mut message = chat
                .message_of_picture(ATTACHMENT_SCOREBOARD)
                .expect("a message with a picture")
                .clone();
            message.id = MessageId(files[0].id());
            message.author = "Nadia".to_owned();
            message.time = "18:41".to_owned();
            message.attachments = files;
            ChatItem::from(message)
        };
        let first = with(vec![image(10), file(11), image(12), image(13)]);
        let second = with(vec![image(20)]);
        chat.items = vec![
            ChatItem::DayDivider("Yesterday".to_owned()),
            first,
            ChatItem::DayDivider("Today".to_owned()),
            second,
        ];
        chat
    }

    #[test]
    fn a_step_leads_through_the_pictures_of_one_message() {
        let chat = chat();
        let beside = |id, step| chat.picture_beside(id, step);
        // The file between two pictures is passed over.
        assert_eq!(beside(10, PictureStep::Next), Some(12));
        assert_eq!(beside(12, PictureStep::Previous), Some(10));
        assert_eq!(beside(12, PictureStep::Next), Some(13));
        // It ends with the message, at either end.
        assert_eq!(beside(13, PictureStep::Next), None);
        assert_eq!(beside(10, PictureStep::Previous), None);
        assert_eq!(beside(20, PictureStep::Previous), None);
        assert_eq!(beside(20, PictureStep::Next), None);
        // What is no picture has nothing beside it.
        assert_eq!(beside(11, PictureStep::Next), None);
        assert_eq!(beside(99, PictureStep::Next), None);
    }

    #[test]
    fn the_viewer_says_what_the_picture_is_and_where_it_stands() {
        let chat = chat();
        let viewer = PictureViewer::on(&chat, 12).expect("a viewer");
        assert_eq!(viewer.attachment, 12);
        assert_eq!(
            (viewer.name.as_str(), viewer.size.as_str()),
            ("shot-12.png", "1.4 MB")
        );
        assert_eq!(viewer.author, "Nadia");
        assert_eq!(
            (viewer.day.as_str(), viewer.time.as_str()),
            ("Yesterday", "18:41")
        );
        assert_eq!((viewer.place, viewer.count), (1, 3));
        assert_eq!(viewer.download, Transfer::Running(40));
        let pages = viewer.pages.iter().map(|page| page.attachment);
        assert_eq!(pages.collect::<Vec<_>>(), [10, 12, 13]);
        assert_eq!(viewer.full, FullPicture::Coming(0));
        assert!(viewer.can_step(PictureStep::Previous) && viewer.can_step(PictureStep::Next));

        let first = PictureViewer::on(&chat, 10).expect("a viewer");
        assert!(!first.can_step(PictureStep::Previous) && first.can_step(PictureStep::Next));
        let last = PictureViewer::on(&chat, 13).expect("a viewer");
        assert!(last.can_step(PictureStep::Previous) && !last.can_step(PictureStep::Next));
        let only = PictureViewer::on(&chat, 20).expect("a viewer");
        assert!(!only.can_step(PictureStep::Previous) && !only.can_step(PictureStep::Next));
        assert_eq!(only.day, "Today");
        // Not on a file, and not on what no message has.
        assert_eq!(PictureViewer::on(&chat, 11), None);
        assert_eq!(PictureViewer::on(&chat, 99), None);
    }
}
