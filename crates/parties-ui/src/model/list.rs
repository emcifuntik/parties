//! Fields that show one of a list of choices, and the list while it is
//! open under its field.

/// A field of the window that shows one of a list of choices. A press on
/// it opens the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListField {
    /// The microphone, on the Voice and audio page.
    InputDevice,
    /// The speakers or headphones, on the same page.
    OutputDevice,
    /// The camera and its format, on the Video and sharing page.
    Camera,
    CameraResolution,
    CameraFrameRate,
    /// The format a screen share starts with.
    ShareResolution,
    ShareFrameRate,
    /// The sound played with notifications, on the App page.
    NotificationSound,
    /// The language of the interface.
    Language,
    /// How much room the pictures kept on this computer may take, on the
    /// Storage page.
    PictureCacheLimit,
    /// Who can join, and the text channel where the party says who joined, on the Overview
    /// page of a party's settings.
    JoinPolicy,
    DefaultChannel,
    /// The bitrate and the user limit of the voice room on the Channels
    /// page.
    ChannelBitrate,
    ChannelUserLimit,
    /// What a new join code gets when its creator does not choose.
    CodeDefaultExpiry,
    CodesPerMember,
    /// The role and the lifetime of the code that was just created, on
    /// the Join codes page.
    NewCodeRole,
    NewCodeExpires,
    /// The user limit in "Create a voice room".
    NewRoomUserLimit,
    /// The role and the lifetime of the code the party menu created.
    PromptCodeRole,
    PromptCodeExpires,
    /// How a share goes out, in "Share your screen".
    PickerResolution,
    PickerFrameRate,
    PickerCodec,
    PickerAudioScope,
    /// The format the camera is turned on with, in the camera menu: the
    /// same two settings the Video and sharing page shows.
    MenuCameraResolution,
    MenuCameraFrameRate,
}

impl ListField {
    pub const ALL: [Self; 27] = [
        Self::InputDevice,
        Self::OutputDevice,
        Self::Camera,
        Self::CameraResolution,
        Self::CameraFrameRate,
        Self::ShareResolution,
        Self::ShareFrameRate,
        Self::NotificationSound,
        Self::Language,
        Self::PictureCacheLimit,
        Self::JoinPolicy,
        Self::DefaultChannel,
        Self::ChannelBitrate,
        Self::ChannelUserLimit,
        Self::CodeDefaultExpiry,
        Self::CodesPerMember,
        Self::NewCodeRole,
        Self::NewCodeExpires,
        Self::NewRoomUserLimit,
        Self::PromptCodeRole,
        Self::PromptCodeExpires,
        Self::PickerResolution,
        Self::PickerFrameRate,
        Self::PickerCodec,
        Self::PickerAudioScope,
        Self::MenuCameraResolution,
        Self::MenuCameraFrameRate,
    ];

    /// The place of the field in [`Self::ALL`].
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// One choice of an open list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListOption {
    pub label: String,
    /// The choice in use.
    pub selected: bool,
}

/// The list of a field, while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenList {
    pub field: ListField,
    /// What can be chosen, in the order it is listed. The list scrolls
    /// when there are more than fit.
    pub options: Vec<ListOption>,
}

impl OpenList {
    /// The list of `field` over `labels`, with `current` marked as the
    /// choice in use.
    pub fn new<Label: Into<String>>(
        field: ListField,
        labels: impl IntoIterator<Item = Label>,
        current: &str,
    ) -> Self {
        let options = labels
            .into_iter()
            .map(|label| {
                let label = label.into();
                ListOption {
                    selected: label == current,
                    label,
                }
            })
            .collect();
        Self { field, options }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_has_its_place_in_the_list_of_all() {
        for (index, field) in ListField::ALL.into_iter().enumerate() {
            assert_eq!(field.index(), index);
        }
    }

    #[test]
    fn the_choice_in_use_is_marked() {
        let list = OpenList::new(ListField::CameraFrameRate, ["15 fps", "30 fps"], "30 fps");
        let marked: Vec<_> = list.options.iter().map(|option| option.selected).collect();
        assert_eq!(marked, [false, true]);
        // A value that is not on the list marks nothing.
        let list = OpenList::new(ListField::CameraFrameRate, ["15 fps", "30 fps"], "24 fps");
        assert!(list.options.iter().all(|option| !option.selected));
    }
}
