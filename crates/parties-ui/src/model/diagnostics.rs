//! The diagnostics, ready to show: the card of a watched stream, the card
//! of a share of the user, and the overlay that shows the session as a
//! whole.
//!
//! All three are made of the same parts: groups of readings (a name and
//! what it reads), graphs over the last minute, a line about the health
//! of what is shown, and the last freezes with what each was. A reading
//! that is not known shows [`UNKNOWN`], never a zero.

use super::{StreamSource, UserId};
use crate::msg;

/// What a reading shows when its value is not known: a dash.
pub const UNKNOWN: &str = "\u{2014}";

/// How many samples a graph holds: one a second, for a minute.
pub const GRAPH_SAMPLES: usize = 60;

/// The full height of a graph, as its samples count it.
pub const GRAPH_FULL: u16 = 1000;

/// One reading: a name and what it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// What the reading is, for whoever looks it up; part of its id in the
    /// window.
    pub key: &'static str,
    /// Its name as the window writes it.
    pub label: &'static str,
    /// What it reads, with its unit: "8.2 Mbps". [`UNKNOWN`] when it is
    /// not known.
    pub value: String,
}

impl Reading {
    /// A reading that is known.
    pub fn new(key: &'static str, label: &'static str, value: impl Into<String>) -> Self {
        Self {
            key,
            label,
            value: value.into(),
        }
    }

    /// A reading that is not known.
    pub fn unknown(key: &'static str, label: &'static str) -> Self {
        Self::new(key, label, UNKNOWN)
    }

    /// A reading that is known when `value` is.
    pub fn maybe(key: &'static str, label: &'static str, value: Option<String>) -> Self {
        value.map_or_else(
            || Self::unknown(key, label),
            |value| Self::new(key, label, value),
        )
    }

    /// Whether the reading is not known.
    #[cfg(test)]
    pub fn is_unknown(&self) -> bool {
        self.value == UNKNOWN
    }
}

/// Readings that belong together, under one title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadingGroup {
    /// What the group is; part of its id in the window.
    pub key: &'static str,
    /// Its title: "Picture".
    pub title: &'static str,
    pub rows: Vec<Reading>,
}

impl ReadingGroup {
    /// A group without a reading.
    pub const fn new(key: &'static str, title: &'static str) -> Self {
        Self {
            key,
            title,
            rows: Vec::new(),
        }
    }

    /// The group with one more reading.
    #[must_use]
    pub fn with(mut self, reading: Reading) -> Self {
        self.rows.push(reading);
        self
    }

    /// One reading of the group.
    pub fn reading(&self, key: &str) -> Option<&Reading> {
        self.rows.iter().find(|reading| reading.key == key)
    }

    /// What one reading of the group shows; empty when the group has no
    /// such reading.
    pub fn value(&self, key: &str) -> &str {
        self.reading(key)
            .map_or("", |reading| reading.value.as_str())
    }
}

/// A value over the last minute, one sample a second.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    /// What the graph is; part of its id in the window.
    pub key: &'static str,
    /// Its name: "fps".
    pub label: &'static str,
    /// What it reads now, with its unit: "60". [`UNKNOWN`] before the
    /// first sample.
    pub now: String,
    /// What the full height of the graph stands for: "60 fps".
    pub top: String,
    /// The samples, oldest first, each a share of the full height in
    /// thousandths ([`GRAPH_FULL`]): at most [`GRAPH_SAMPLES`].
    pub samples: Vec<u16>,
    /// The seconds that are marked, as many as there are samples: a
    /// second in which the stream froze. Empty for a graph without marks.
    pub marks: Vec<bool>,
}

/// What a freeze of a watched stream was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FreezeKind {
    /// The one who shares produced no frames.
    Sender,
    /// The frames waited on the way.
    Network,
    /// Frames were missing; playback went on at a keyframe.
    Lost,
    /// The frames were there and no picture came out.
    Decode,
}

impl FreezeKind {
    /// The word the window writes for it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Sender => msg::diagnostics_freeze_sender(),
            Self::Network => msg::diagnostics_freeze_network(),
            Self::Lost => msg::diagnostics_freeze_lost(),
            Self::Decode => msg::diagnostics_freeze_decode(),
        }
    }
}

/// One freeze of the last minute, as a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreezeLine {
    /// "12 s ago · 840 ms · network", in the overlay with whose stream it
    /// was: "12 s ago · ivan · 840 ms · lost frames (12)".
    pub text: String,
    pub kind: FreezeKind,
}

/// How what a card shows is doing, for the dot in front of its summary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Health {
    /// Nothing to remark.
    #[default]
    Good,
    /// Something happened lately, or holds a share back.
    Fair,
    /// It is frozen now.
    Bad,
}

/// The diagnostics card of a stream: of one the user watches, or of a
/// share of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamCard {
    /// The stream is a share of the user: the card shows what is sent.
    pub own: bool,
    /// The few values that move, each over the last minute.
    pub graphs: Vec<Graph>,
    /// Everything else, in groups.
    pub groups: Vec<ReadingGroup>,
    pub health: Health,
    /// One line under the readings: "No freezes in the last minute", or
    /// for a share what holds it back.
    pub summary: String,
    /// The freezes of the last minute, newest first: at most
    /// [`StreamCard::MAX_FREEZES`]. Empty for a share of the user.
    pub freezes: Vec<FreezeLine>,
}

impl StreamCard {
    /// The most freezes a card lists.
    pub const MAX_FREEZES: usize = 3;

    /// One group of the card.
    pub fn group(&self, key: &str) -> Option<&ReadingGroup> {
        self.groups.iter().find(|group| group.key == key)
    }

    /// What one reading of the card shows, by the keys of its group and of
    /// itself; empty when the card has no such reading.
    pub fn value(&self, group: &str, key: &str) -> &str {
        self.group(group).map_or("", |group| group.value(key))
    }

    /// One graph of the card.
    pub fn graph(&self, key: &str) -> Option<&Graph> {
        self.graphs.iter().find(|graph| graph.key == key)
    }
}

/// The card of a share of the user that is open over the room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareCard {
    /// Which share: the screen or the camera.
    pub source: StreamSource,
    pub card: StreamCard,
}

/// Somebody the user hears, as a row of the overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeakerRow {
    pub user: UserId,
    pub name: String,
    /// "1520": the packets of the voice that arrived.
    pub packets: String,
    /// "3": the packets that did not arrive.
    pub lost: String,
    /// "5": the frames the jitter buffer had to make up.
    pub concealed: String,
    /// "1": the packets that came too late to be played.
    pub late: String,
    /// "60 ms": how much sound waits in the jitter buffer.
    pub buffer: String,
}

/// A stream the session sends or receives, in two lines of the overlay:
/// whose it is and in what format, and under them how it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamLine {
    /// Whose stream, and what it is: "ivan · screen", "You · camera".
    pub name: String,
    /// Whether it is a share of the user.
    pub own: bool,
    /// The format in a few words: "1440p AV1, NVDEC".
    pub format: String,
    /// "60 fps · 8.2 Mbps · delay 34 ms · 2 lost · 1 freeze", or for a
    /// share of the user "60 fps · 7.9 Mbps · queue 12 ms · 3 dropped".
    pub text: String,
    /// The stream shows nothing new right now.
    pub frozen: bool,
}

/// The overlay: the session as a whole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overlay {
    /// The connection of the session, and the server's view of it.
    pub connection: ReadingGroup,
    pub server: ReadingGroup,
    /// Traffic, round trip and loss over the last minute.
    pub graphs: Vec<Graph>,
    /// The microphone: its level, its gate, what was sent, and what works
    /// on it.
    pub microphone: ReadingGroup,
    /// What became of the voice that arrived, for the room as a whole.
    pub voice: ReadingGroup,
    /// Who is heard, with what became of each voice.
    pub speakers: Vec<SpeakerRow>,
    /// Every stream sent and received.
    pub streams: Vec<StreamLine>,
    /// The freezes of the last minute over all watched streams, newest
    /// first: at most [`Overlay::MAX_FREEZES`].
    pub freezes: Vec<FreezeLine>,
    /// The process: its memory.
    pub process: ReadingGroup,
}

impl Overlay {
    /// The most freezes the overlay lists.
    pub const MAX_FREEZES: usize = 6;

    /// The groups of the overlay, in the order it shows them.
    pub fn groups(&self) -> [&ReadingGroup; 5] {
        [
            &self.connection,
            &self.server,
            &self.microphone,
            &self.voice,
            &self.process,
        ]
    }

    /// One graph of the overlay.
    pub fn graph(&self, key: &str) -> Option<&Graph> {
        self.graphs.iter().find(|graph| graph.key == key)
    }
}

/// Everything of the diagnostics that is on show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    /// The card of the stream in the stream view, while it is open.
    pub stream: Option<StreamCard>,
    /// The card of a share of the user, while it is open over the room.
    pub share: Option<ShareCard>,
    /// The overlay, while it is shown.
    pub overlay: Option<Overlay>,
}

impl Diagnostics {
    /// Whether anything of the diagnostics is on show.
    pub const fn any(&self) -> bool {
        self.stream.is_some() || self.share.is_some() || self.overlay.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_that_is_not_known_is_a_dash() {
        assert_eq!(Reading::unknown("rtt", "RTT").value, "\u{2014}");
        assert!(Reading::maybe("rtt", "RTT", None).is_unknown());
        let known = Reading::maybe("rtt", "RTT", Some("24 ms".to_owned()));
        assert!(!known.is_unknown());
        assert_eq!(known.value, "24 ms");
    }

    #[test]
    fn a_card_finds_its_readings() {
        let card = StreamCard {
            groups: vec![
                ReadingGroup::new("picture", "Picture").with(Reading::new("codec", "codec", "AV1")),
            ],
            ..StreamCard::default()
        };
        assert_eq!(card.value("picture", "codec"), "AV1");
        assert_eq!(card.value("picture", "size"), "");
        assert_eq!(card.value("sound", "packets"), "");
    }
}
