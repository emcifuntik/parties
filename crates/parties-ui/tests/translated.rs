//! The window in the made-up language of `parties_l10n::pseudo`: a
//! translation nobody wrote. Every text that came through a message is
//! accented and longer there, so what is still English is a text the
//! interface forgot to translate, and what is cut is a control without
//! room for a longer word.
//!
//! The language is one of the whole program, so no test in this file is
//! about English.

mod common;

use std::collections::BTreeMap;

use common::{
    audit::{audit, cut_short, nodes, owner},
    screens::{SIZES, drawn, screens},
};
use parties_l10n::{Language, pseudo};

/// `LAYOUT_ONLY` names the screens to look at (a part of a name).
fn wanted(name: &str) -> bool {
    std::env::var("LAYOUT_ONLY").map_or(true, |only| name.contains(&only))
}

/// What the fixtures say in place of people, servers and devices.
const SAMPLES: &[&str] = &[
    // People, parties, channels and roles.
    "tuxick",
    "IceTroll",
    "Sara",
    "ivan",
    "Maks",
    "Maya",
    "Liam",
    "Nadia",
    "Oleg",
    "Kai",
    "Rook",
    "vex_",
    "tuxick@night",
    "Night Shift",
    "Cinema Sunday",
    "Old Guild",
    "Basement LAN",
    "Raid Night",
    "Study Hall",
    "Synth Lab",
    "Tabletop Thursday",
    "Chess Club",
    "Film Crew",
    "Trail Runners",
    "Pixel Forge",
    "General",
    "Late night",
    "Quiet focus",
    "general",
    // Features, by the names of their branches.
    "video",
    "new-mixer",
    "vertical-tabs",
    "screen-sharing-with-many-windows",
    "try-",
    "clips-and-links",
    "off-topic",
    "Admin",
    "Moderator",
    "Moderators",
    "Member",
    "everyone",
    // What they wrote, sent and named.
    "Final scoreboard from last night. The 1v3 at the end still makes no sense.",
    "Recorded the whole thing. These are the capture settings I used for 1440p at 60 fps.",
    "Pinned both so they do not get buried. Keep them coming.",
    "Welcome, Nadia. Voice is in General whenever you want to drop in.",
    "Adding the map callouts here too, so everything lives in one place.",
    "Clips, screenshots and links worth keeping.",
    "Hang out, no agenda. Streams welcome.",
    "Spam links in #general",
    "10 failed logins in one minute",
    "For Nadia",
    "For Alex",
    "For Dana",
    "capture-1440p60-av1.json",
    "scoreboard-final.png",
    "callouts-dust.pdf",
    "clip-0412.mp4",
    // Keys, codes and the words of recovery phrases.
    "5E:7A:91:C2:4D:3F:08:B1",
    "A8:14:6D:F0:52:C7:9B:23",
    "71:08:BB:6E:20:91:4F:3A",
    "C4:1D:07:E2:9A:55:B0:6F",
    "5C:21:9F:D0:3B:77:A1:64",
    "9D:4E:02:AA:7C:15:E8:30",
    "E2:60:1B:C9:58:0D:F4:12",
    "5C:21: ...",
    "K7QMD-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "9WTRB-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "H3KXV-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "P2NFC-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "T8YLD-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "R6GZM-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "V4JQA-\u{b7}\u{b7}\u{b7}\u{b7}\u{b7}",
    "FRE0gYdOURcAw8sSU5EYeeJnvRpO",
    "4Fa7CXyM1aB2eUfPD6DyT27LMGiA",
    "FRE0gYdOURcAw8sSU5EYeeM3VXH8",
    "T2QKCXyM1aB2eUfPD6DyT27LMGiA",
    "amber",
    "copper",
    "ec",
    "echo",
    "gentle",
    "harbor",
    "island",
    "lunar",
    "marble",
    "meadow",
    "orbit",
    "velvet",
    "vessel",
    // Devices, programs and their windows, and what the system calls a key.
    "Microphone (fifine SC3)",
    "Microphone (Arctis Nova 7)",
    "Line In (Realtek Audio)",
    "Speakers (fifine SC3)",
    "Logitech C920 HD Pro",
    "OBS Virtual Camera",
    "Orbit Browser",
    "Photo board",
    "Skyline Arena",
    "Tern Editor",
    "parties, main.rs",
    "Relay Studio",
    "Preview",
    "Files",
    "Downloads",
    "Lumen Player",
    "Karaoke mix",
    "Firefox",
    "Spotify",
    "foobar2000",
    "YubiKey 5C NFC",
    "Passkey",
    "Windows Hello",
    "iCloud Keychain",
    // The links in what members wrote.
    "https://example.org/?id=1&host=https%3A%2F%2Fexample.org%2Fserver",
    "https://example.org/rules",
    "https://media.example.org/recordings/night-shift/evening/\
     capture-1440p60-av1-with-the-sound-of-the-room.mkv?token=0123456789abcdef0123456789abcdef&\
     start=01h12m44s&end=01h58m03s&title=The%20last%20round%20of%20the%20evening#comments",
    "https://example.org/a_(b)",
    "http://example.net:8080/maps?floor=2",
    "https://ru.example.org/wiki/\u{413}\u{43e}\u{43b}\u{43e}\u{441}",
    "https://example.org/sending",
    "https://example.org/failed",
    // What the design writes where the live window has words of its own,
    // which come through messages.
    "Default device",
    "Automatic (AV1)",
    "Same as source (2560 \u{d7} 1440)",
    "Match report",
    "Full-screen game, 2560 \u{d7} 1440",
    "protocol 2.0",
    "Idle, 12 min",
    "Speaking in General",
    "speaking in General",
    "Join code from tuxick",
    "claimed ownership",
    "join code from tuxick",
    "join code from IceTroll",
    "join code from Sara",
    "join code from ivan",
    "For Nadia, just now",
    "by Nadia, 2 hours ago",
    "by Oleg, 8 days ago",
    "by Sara, 3 Nov",
    "5 Nov",
    "Just now",
    "Yesterday 22:14",
    "Yesterday 03:41",
    "8 Nov 19:02",
    "6 Nov 23:30",
    "created a join code for role Member",
    "muted Maks in General",
    "joined with a join code from",
    "joined with a join code from Sara",
    "changed permissions of Moderator",
    "banned key",
    "after 10 failed logins",
    "renamed channel #links to #clips-and-links",
    "banned Rook, spam links in #general",
    "Nadia joined with your join code",
    "Could not reach night.example.org",
    "Added 11 Nov 2026",
    "Added 11 Nov 2026 on iPhone 17 Pro",
    "Added 2 Nov 2026",
    "last used today",
    "last used yesterday",
    "linked to 3 of 4 parties",
    "Needed once on this computer",
    "Signing in to Night Shift",
    "YubiKey 5C NFC is blinking",
    "Windows Hello is asking for your face, fingerprint or PIN",
    "1280 \u{d7} 720 (720p)",
    "15120 packets",
    "3 packets",
    "48211 packets",
];

/// Units, formats and names that are the same in every language: "1080p,
/// 60 fps, AV1".
const SAME_EVERYWHERE: &[&str] = &[
    "ms", "fps", "Mbps", "KB", "MB", "GB", "dB", "p", "AV1", "H.264", "H.265", "NVENC", "NVDEC",
    "IPv4", "Parties", "F3",
];

/// Whether `part` of a text needs no message: it is a sample, or has only
/// numbers with their units, single letters (of a key, or for a picture),
/// versions and the addresses of parties.
fn is_exempt(part: &str) -> bool {
    let part = part.trim_start_matches(',').trim();
    // The parties of a long list have a number after their names.
    let name = part.trim_end_matches(|letter: char| letter.is_ascii_digit() || letter == ' ');
    SAMPLES.contains(&part)
        || SAMPLES.contains(&name)
        || part.split(' ').all(|word| {
            let word = word.trim_end_matches(',');
            let unit = word.trim_start_matches(|letter: char| !letter.is_ascii_alphabetic());
            SAME_EVERYWHERE.contains(&word)
                || SAME_EVERYWHERE.contains(&unit)
                || word.chars().count() == 1
                || parties_update::parse_version(word).is_some()
                || word.ends_with(".example.org:7800")
                || !word.contains(|letter: char| letter.is_ascii_alphabetic())
        })
}

/// The facts of `text` that came through no message and need one.
fn loose(text: &str) -> Vec<String> {
    let outside = pseudo::outside(text);
    outside
        .split(" \u{b7} ")
        .filter(|fact| !is_exempt(fact))
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_text_comes_through_a_message() {
    parties_l10n::set_language(Language::PSEUDO);
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    // The screens with long names say the same between them.
    for screen in screens()
        .iter()
        .filter(|screen| !screen.long && wanted(&screen.name))
    {
        let (_, mut tree) = drawn(screen, (1920, 1080));
        let nodes = nodes(&tree);
        for (index, node) in nodes.iter().enumerate() {
            let place = || format!("{}{}", screen.name, owner(&nodes, index));
            let placeholder = node
                .id
                .as_deref()
                .filter(|_| node.tag == "TextInput")
                .and_then(|id| {
                    tree.get_element_by_id_mut(id)?
                        .as_text_input()?
                        .placeholder()
                });
            // What is typed into a field is the user's.
            let shown = node.text.clone().filter(|_| node.tag != "TextInput");
            for text in shown.into_iter().chain(placeholder) {
                for part in loose(&text) {
                    found.entry(part).or_insert_with(place);
                }
            }
        }
    }
    let report: Vec<String> = found
        .iter()
        .map(|(part, place)| format!("{part:?} at {place}"))
        .collect();
    assert!(
        report.is_empty(),
        "{} texts came through no message:\n{}",
        report.len(),
        report.join("\n")
    );
}

/// Where a longer text loses its end to an ellipsis, or its place gets too
/// narrow, and an English one does not: to give it room would change how
/// the English window looks. A place is the start of the id of the nearest
/// element that has one. A translation is checked here by eye, and the
/// comments of the messages say that they have little space.
const TIGHT: &[&str] = &[
    // The tiles of the room and the strip under a large picture, in the
    // smallest window: a name and two words beside it.
    "stage-stream-",
    "strip-person-",
    // The columns of numbers: a word and a value on a line of a fixed
    // width.
    "diagnostics-overlay-",
    "share-diagnostics-",
    "stream-diagnostics-",
    // One line of a bar or a column that has no second one.
    "ban-",
    "leave-button",
    "sound-button",
    "new-code-expires",
    "reconnecting",
    "roles-list",
    "roles-unsaved",
    "room-header",
    "settings-identity",
    "video-codec-automatic",
    // The longest version there can be, of a feature: its line ends in an
    // ellipsis, and "Build" has the whole of it.
    "app-updates",
    "update-chip",
    "update-text",
];

fn is_tight(place: &str) -> bool {
    place
        .split_once('#')
        .is_some_and(|(_, id)| TIGHT.iter().any(|tight| id.starts_with(tight)))
}

/// What has no room at `size`, with the first screen it was seen in.
fn without_room(size: (u32, u32)) -> BTreeMap<String, String> {
    let mut wrong = BTreeMap::new();
    for screen in screens().iter().filter(|screen| wanted(&screen.name)) {
        let (_, tree) = drawn(screen, size);
        let nodes = nodes(&tree);
        let cut = cut_short(&tree, &nodes).into_iter().filter_map(|index| {
            let text = nodes[index].text.as_deref()?;
            let place = owner(&nodes, index);
            // The name of somebody ends where its row ends.
            let ours = text.contains([pseudo::MARKS.0, pseudo::MARKS.1]);
            (ours && !is_tight(&place)).then(|| format!("cut to an ellipsis{place}: {text:?}"))
        });
        let squeezed = audit(&tree, screen.long)
            .into_iter()
            .filter(|finding| !(finding.starts_with("text cut") && is_tight(finding)));
        for finding in cut.chain(squeezed) {
            wrong
                .entry(finding)
                .or_insert_with(|| format!("{} at {}x{}", screen.name, size.0, size.1));
        }
    }
    wrong
}

#[test]
fn every_screen_has_room_for_longer_texts() {
    parties_l10n::set_language(Language::PSEUDO);
    // The sizes one beside the other: together they take minutes.
    let mut wrong: BTreeMap<String, String> = BTreeMap::new();
    std::thread::scope(|scope| {
        let sizes = SIZES.map(|size| scope.spawn(move || without_room(size)));
        for found in sizes {
            for (finding, place) in found.join().expect("a size was audited") {
                wrong.entry(finding).or_insert(place);
            }
        }
    });
    let report: Vec<String> = wrong
        .iter()
        .map(|(finding, place)| format!("{finding}, first in {place}"))
        .collect();
    assert!(
        report.is_empty(),
        "{} texts have no room:\n{}",
        report.len(),
        report.join("\n")
    );
}
