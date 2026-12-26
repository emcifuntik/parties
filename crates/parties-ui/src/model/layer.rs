//! What lies over the view, and how each of it is left.
//!
//! One rule decides what Escape, Enter and a press beside a dialog do, and
//! it is here: [`ShellState::layers`] lists what is open, topmost first,
//! and [`ShellState::way_out`] says how a layer closes. Escape closes the
//! topmost layer that can be closed and nothing else: one layer for one
//! key. A dialog that must not be lost to a key says so by staying
//! ([`WayOut::Stays`]): the join code that is shown once. Enter goes
//! through with the topmost dialog where it has a button that does no
//! harm ([`ShellState::default_action`]).
//!
//! One layer is not listed here because no core keeps it: the emoji
//! picker, which is the view model's (a snapshot of the state names it,
//! [`ShellState::emoji_picker`]). While it is open it is the topmost
//! layer, and [`ShellModel::escape`](crate::view_model::ShellModel::escape)
//! closes it first.
//!
//! The views do not decide any of this themselves: the root of the window
//! has the one handler for the two keys
//! ([`ShellModel::escape`](crate::view_model::ShellModel::escape),
//! [`ShellModel::enter`](crate::view_model::ShellModel::enter)), and the
//! scrim under a dialog asks the same rule
//! ([`ShellModel::press_beside_dialog`](crate::view_model::ShellModel::press_beside_dialog)).

use super::{CenterView, FeatureList, KeyDialog, Prompt, ShellState, UserId, View, VoiceBlockMenu};
use crate::commands::Command;
use crate::msg;

/// A menu or a list of the toolkit: a popup that follows a signal, which
/// the toolkit writes itself when a press lands beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    /// The list under a field that shows one of several choices.
    List,
    /// The menu of a message of the chat.
    MessageMenu,
    /// The menu of a picture, of a message or in the viewer.
    PictureMenu,
    /// The menu of a member on the Members page of a party's settings.
    MemberMenu,
    /// The Stream menu above the voice block.
    StreamMenu,
    /// The presence menu above the voice block.
    PresenceMenu,
    /// The menu of the party, under its header.
    PartyMenu,
    /// The menu of a channel of the channel list.
    ChannelMenu,
    /// The menu of a party card of Home.
    HomeMenu,
}

impl Popup {
    pub const ALL: [Self; 9] = [
        Self::List,
        Self::MessageMenu,
        Self::PictureMenu,
        Self::MemberMenu,
        Self::StreamMenu,
        Self::PresenceMenu,
        Self::PartyMenu,
        Self::ChannelMenu,
        Self::HomeMenu,
    ];
}

/// A dialog of the dialog layer, in the order the layer draws them: one
/// is drawn at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Join,
    Trust,
    Key,
    Crop,
    Share,
    CameraMenu,
    MusicMenu,
    /// The features of the Updates card.
    Features,
    Prompt,
}

/// Something that lies over the view, or a state of the view that Escape
/// leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Popup(Popup),
    /// The list of names of the composer, while a mention is written.
    Mentions,
    Dialog(Dialog),
    /// A picture of a message at its full size, over the whole view.
    PictureViewer,
    /// The field that renames the user in the party in view.
    Rename,
    /// The Hotkeys page waits for the keys of a shortcut.
    HotkeyCapture,
    /// The card of a member.
    ProfileCard(UserId),
    /// The list that hangs from the header of the chat.
    ChatDrawer,
    /// The composer changes a message.
    Editing,
    /// The composer answers a message.
    Replying,
    /// The watched stream fills the screen.
    Fullscreen,
    /// A stream is watched in place of the tiles of the room.
    Stream,
}

/// How a layer is left.
#[derive(Clone, Debug, PartialEq)]
pub enum WayOut {
    /// The owner of the state closes it.
    Command(Command),
    /// The toolkit's own way: the signal the popup follows goes false, as
    /// it does on a press beside the popup.
    Popup(Popup),
    /// It is not closed by a key or by a press beside it. `why` is what
    /// the dialog itself says about that.
    Stays { why: &'static str },
}

impl Layer {
    /// Whether the layer lies over the place the window is on, so that
    /// going back closes it and stays. The others are states of the place
    /// itself: they are left with it.
    const fn covers_place(self) -> bool {
        match self {
            Self::Popup(_)
            | Self::Mentions
            | Self::Dialog(_)
            | Self::PictureViewer
            | Self::ProfileCard(_)
            | Self::ChatDrawer
            | Self::Fullscreen => true,
            Self::Rename | Self::HotkeyCapture | Self::Editing | Self::Replying | Self::Stream => {
                false
            }
        }
    }

    /// Whether the layer is a dialog of the dialog layer.
    pub const fn is_dialog(self) -> bool {
        matches!(self, Self::Dialog(_))
    }
}

/// What the dialog of a join code says under the code once it is made,
/// which is why neither Escape nor a press beside it closes it.
pub fn shown_once() -> &'static str {
    msg::prompt_code_shown_once()
}

impl ShellState {
    /// Whether the window is on a party, with its channels, its middle
    /// panel and its members: not on its settings, and not in the first
    /// run.
    fn on_party(&self) -> bool {
        self.onboarding.is_none()
            && matches!(self.switcher.view, View::Party(_))
            && self.party_settings.is_none()
    }

    /// Whether the middle panel of the party shows its chat.
    pub(crate) fn on_chat(&self) -> bool {
        self.on_party() && self.center == CenterView::Chat
    }

    /// The dialog of features, while it is open.
    pub fn features(&self) -> Option<&FeatureList> {
        self.app.updates.as_ref()?.features.as_ref()
    }

    /// The dialog the dialog layer draws, if any: one at a time, in the
    /// layer's own order.
    pub fn dialog(&self) -> Option<Dialog> {
        if self.join.is_some() {
            Some(Dialog::Join)
        } else if self.trust.is_some() {
            Some(Dialog::Trust)
        } else if self.key_dialog.is_some() {
            Some(Dialog::Key)
        } else if self.crop.is_some() {
            Some(Dialog::Crop)
        } else if self.share.is_some() {
            Some(Dialog::Share)
        } else if self.camera_menu.is_some() {
            Some(Dialog::CameraMenu)
        } else if self.music_menu.is_some() {
            Some(Dialog::MusicMenu)
        } else if self.features().is_some() {
            Some(Dialog::Features)
        } else if self.prompt.is_some() {
            Some(Dialog::Prompt)
        } else {
            None
        }
    }

    /// What lies over the place the window is on, topmost first of it.
    pub fn over_place(&self) -> Option<Layer> {
        let mut layers = self.layers().into_iter();
        layers.find(|layer| layer.covers_place())
    }

    /// Everything that is open over the view or that Escape leaves,
    /// topmost first.
    pub fn layers(&self) -> Vec<Layer> {
        let mut layers = Vec::new();
        // The popups of the toolkit lie over everything: a list may hang
        // from a field of a dialog.
        if self.open_list.is_some() {
            layers.push(Layer::Popup(Popup::List));
        }
        if self.chat.menu.is_some() {
            layers.push(Layer::Popup(Popup::MessageMenu));
        }
        if self.chat.picture_menu.is_some() {
            layers.push(Layer::Popup(Popup::PictureMenu));
        }
        if self.party_admin.members.menu.is_some() {
            layers.push(Layer::Popup(Popup::MemberMenu));
        }
        match self.open_menu {
            Some(VoiceBlockMenu::Stream) => layers.push(Layer::Popup(Popup::StreamMenu)),
            Some(VoiceBlockMenu::Presence) => layers.push(Layer::Popup(Popup::PresenceMenu)),
            None => {}
        }
        if self.party_menu_open {
            layers.push(Layer::Popup(Popup::PartyMenu));
        }
        if self.channel_menu.is_some() {
            layers.push(Layer::Popup(Popup::ChannelMenu));
        }
        if self.home_menu.is_some() {
            layers.push(Layer::Popup(Popup::HomeMenu));
        }
        if let Some(dialog) = self.dialog() {
            layers.push(Layer::Dialog(dialog));
        }
        let on_party = self.on_party();
        let on_chat = self.on_chat();
        // The list of names belongs to the composer, which a dialog
        // covers, and the viewer of a picture.
        if on_chat
            && self.chat.viewer.is_none()
            && self
                .mention
                .as_ref()
                .is_some_and(|picker| !picker.rows.is_empty())
        {
            // Above the dialogs it could not be: the keyboard is in the
            // composer while it shows. It goes before what else the
            // composer leaves.
            let at = layers
                .iter()
                .position(|layer| !matches!(layer, Layer::Popup(_)));
            layers.insert(at.unwrap_or(layers.len()), Layer::Mentions);
        }
        if on_chat && self.chat.viewer.is_some() {
            layers.push(Layer::PictureViewer);
        }
        if on_party && self.renaming.is_some() {
            layers.push(Layer::Rename);
        }
        if self.onboarding.is_none()
            && self.switcher.view == View::Settings
            && self.hotkeys.capturing.is_some()
        {
            layers.push(Layer::HotkeyCapture);
        }
        if on_party && let Some(card) = &self.profile_card {
            layers.push(Layer::ProfileCard(card.user));
        }
        if on_chat {
            if self.chat.drawer.is_some() {
                layers.push(Layer::ChatDrawer);
            }
            if self.chat.editing.is_some() {
                layers.push(Layer::Editing);
            } else if self.chat.replying.is_some() {
                layers.push(Layer::Replying);
            }
        }
        if on_party
            && self.center == CenterView::Room
            && let Some(view) = self.stream_view.as_ref().filter(|view| !view.popped_out)
        {
            if view.fullscreen {
                layers.push(Layer::Fullscreen);
            }
            layers.push(Layer::Stream);
        }
        layers
    }

    /// The topmost layer.
    pub fn topmost(&self) -> Option<Layer> {
        self.layers().into_iter().next()
    }

    /// How `layer` is left.
    pub fn way_out(&self, layer: Layer) -> WayOut {
        match layer {
            Layer::Popup(popup) => WayOut::Popup(popup),
            Layer::Mentions => WayOut::Command(Command::CloseMentions),
            Layer::Dialog(dialog) => self.dialog_way_out(dialog),
            Layer::PictureViewer => WayOut::Command(Command::ClosePicture),
            Layer::Rename => WayOut::Command(Command::CancelRename),
            Layer::HotkeyCapture => WayOut::Command(Command::CancelHotkeyCapture),
            // Not the command of its row: sent twice, that opens it again.
            Layer::ProfileCard(_) => WayOut::Command(Command::CloseMenus),
            Layer::ChatDrawer => WayOut::Command(Command::CloseChatDrawer),
            Layer::Editing => WayOut::Command(Command::CancelEdit),
            Layer::Replying => WayOut::Command(Command::CancelReply),
            Layer::Fullscreen => WayOut::Command(Command::SetStreamFullscreen(false)),
            Layer::Stream => WayOut::Command(Command::CloseStream),
        }
    }

    /// How a dialog is left without going through with it: by Escape, and
    /// by a press on the scrim beside it.
    fn dialog_way_out(&self, dialog: Dialog) -> WayOut {
        WayOut::Command(match dialog {
            Dialog::Join => Command::CancelJoin,
            Dialog::Trust => Command::CancelTrust,
            Dialog::Key => Command::KeyDialogCancel,
            Dialog::Crop => Command::CancelCrop,
            Dialog::Share => Command::CancelShare,
            Dialog::CameraMenu => Command::CloseCameraMenu,
            Dialog::MusicMenu => Command::CloseMusicMenu,
            Dialog::Features => Command::CloseFeatures,
            Dialog::Prompt => match &self.prompt {
                // The code is gone with its dialog, and nothing brings it
                // back: only the button that says so closes it.
                Some(Prompt::JoinCode(code)) if code.is_made() => {
                    return WayOut::Stays { why: shown_once() };
                }
                _ => Command::CancelPrompt,
            },
        })
    }

    /// What Enter does while `dialog` is the topmost layer: the button of
    /// the dialog that goes on. `None` where the dialog has none, where
    /// its button cannot be pressed now, and where it does what cannot be
    /// taken back or decides about trust: those take a press.
    pub fn default_action(&self, dialog: Dialog) -> Option<Command> {
        match dialog {
            Dialog::Join => Some(Command::ContinueJoin),
            // Trusting a key is a decision, never a reflex.
            Dialog::Trust => None,
            Dialog::Key => match self.key_dialog.as_ref()? {
                KeyDialog::PasskeyIntro | KeyDialog::NameHardwareKey(_) | KeyDialog::Problem(_) => {
                    Some(Command::KeyDialogAccept)
                }
                KeyDialog::Pin(pin) => pin.can_go_on().then_some(Command::KeyDialogAccept),
                KeyDialog::SetPin(pin) => pin.can_go_on().then_some(Command::KeyDialogAccept),
                // Done with what it showed.
                KeyDialog::PasskeyLinked(_) | KeyDialog::RecoveryPhrase(_) => {
                    Some(Command::KeyDialogCancel)
                }
                KeyDialog::Waiting(_) | KeyDialog::Replug(_) => None,
            },
            Dialog::Crop => Some(Command::SaveCrop),
            Dialog::Share => self
                .share
                .as_ref()
                .is_some_and(|share| share.selected.is_some())
                .then_some(Command::StartSharing),
            Dialog::CameraMenu => self
                .camera_menu
                .as_ref()
                .is_some_and(|menu| menu.selected.is_some())
                .then_some(Command::StartCamera),
            Dialog::MusicMenu => self
                .music_menu
                .as_ref()
                .is_some_and(|menu| menu.selected.is_some())
                .then_some(Command::StartMusic),
            // "Try again". A row is chosen by the control that is it.
            Dialog::Features => {
                (self.features() == Some(&FeatureList::Failed)).then_some(Command::LoadFeatures)
            }
            Dialog::Prompt => match self.prompt.as_ref()? {
                Prompt::CreateChannel(_) | Prompt::RenameChannel(_) | Prompt::Nickname(_) => {
                    Some(Command::AcceptPrompt)
                }
                Prompt::JoinCode(code) if !code.is_made() => Some(Command::AcceptPrompt),
                // A question before something that cannot be taken back,
                // a list to pick from, a code to read.
                Prompt::JoinCode(_) | Prompt::Confirm(_) | Prompt::Pick(_) | Prompt::JoinQr(_) => {
                    None
                }
            },
        }
    }
}
