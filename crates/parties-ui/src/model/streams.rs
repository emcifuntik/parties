//! What a user can stream, and what of it is live.

use crate::msg;

/// Which of the user's stream sources are live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Streams {
    pub screen: bool,
    pub camera: bool,
    pub music: bool,
}

impl Streams {
    pub const fn is_live(self, source: StreamSource) -> bool {
        match source {
            StreamSource::Screen => self.screen,
            StreamSource::Camera => self.camera,
            StreamSource::Music => self.music,
        }
    }

    pub fn set(&mut self, source: StreamSource, live: bool) {
        match source {
            StreamSource::Screen => self.screen = live,
            StreamSource::Camera => self.camera = live,
            StreamSource::Music => self.music = live,
        }
    }

    pub fn live_count(self) -> usize {
        StreamSource::ALL
            .into_iter()
            .filter(|source| self.is_live(*source))
            .count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamSource {
    Screen,
    Camera,
    Music,
}

impl StreamSource {
    pub const ALL: [StreamSource; 3] = [Self::Screen, Self::Camera, Self::Music];

    /// A short name for element ids.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Camera => "camera",
            Self::Music => "music",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => msg::stream_screen(),
            Self::Camera => msg::stream_camera(),
            Self::Music => msg::stream_music(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_count_what_is_live() {
        let mut streams = Streams::default();
        assert_eq!(streams.live_count(), 0);
        streams.set(StreamSource::Screen, true);
        streams.set(StreamSource::Music, true);
        assert_eq!(streams.live_count(), 2);
        assert!(streams.is_live(StreamSource::Music));
        assert!(!streams.is_live(StreamSource::Camera));
    }
}
