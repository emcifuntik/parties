//! Every bound of the live core, as a named constant.
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`EFFECT_QUEUE_CAPACITY`] | The command that would add one more effect shows the notice "Too much is going on" and its effects are dropped |
//! | [`MAX_EFFECTS_IN_FLIGHT`] | The next effect waits in the queue until one finishes |
//! | [`MAX_VOICE_EFFECTS_IN_FLIGHT`] | The same for the mute, the deafen and the voice room of the user, and for a party that is given up, which have a queue and places of their own: nothing else keeps them waiting |
//! | [`MAX_DEFERRED_COMMANDS`] | A command sent from inside another command's turn beyond this is dropped |
//! | [`TOAST_LIFETIME`] | The notice leaves |
//! | [`MICROPHONE_AWAY_AFTER`] | A microphone that alone is off is said to be; not a bound of anything that grows |
//! | [`MAX_MOVING_MEMBERS`] | One more member moved to another voice room, while so many are on the way, is not moved: a notice says that too much is going on |
//! | [`MOVE_SEEN_WITHIN`] | A move the party carried out and the window saw nothing of is over |
//! | [`MEMBER_PAGE`], [`CODE_PAGE`], [`BAN_PAGE`], [`AUDIT_PAGE`] | One bulk request asks for no more rows than this |
//! | [`MAX_PAGE_ROWS`] | A list of the party settings keeps its newest rows up to this; "load more" stops adding |
//! | [`ROOM_PREVIEW_AVATARS`] | A room on Home shows this many people and counts the rest |
//! | [`STOP_POLL`] | How often a stopping core looks again; not a bound of anything that grows |
//! | [`MAX_SHOWN_PICTURES`] | Members beyond this many different pictures are drawn with their initials |
//! | [`PICTURE_ASK_INTERVAL`] | A picture the engine does not have yet is not asked for again sooner |
//! | [`TYPING_NOTICE_INTERVAL`] | The engine is told that the user types at most this often |
//! | [`MAX_PICTURE_FILE_BYTES`], [`MAX_PICTURE_FILE_SIDE`], [`MAX_DECODE_BYTES`] | A file beyond these is refused as the user's picture before it is read or decoded |
//! | [`MAX_SHARE_TARGETS`] | The share dialog lists no more screens and windows than this, and the camera menu no more cameras; the rest are left out |
//! | [`MAX_TARGET_TEXT_CHARS`] | A title or a detail of the share dialog is cut there |
//! | [`MAX_SHOWN_STREAMS`] | The window draws the pictures of no more streams than this at once: the stream it watches with the camera of its owner in a corner, or the user's own shares |
//! | [`MAX_ROOM_MUSIC`] | The window keeps how the user hears the music of no more members of the room than this; the tile of the music of a member beyond it shows it as it was sent, whatever was set |
//! | [`MAX_SHOWN_STILLS`] | The tiles of the room, or the strip under a stream, show the preview pictures of no more streams than this at once; a stream beyond it has a tile without a picture |
//! | [`SURFACE_CHECK`], [`SLOT_POLL`] | How often the streams on show are looked at when no picture comes, and how often the engine is asked for the pictures of one that has none yet; not bounds of anything that grows |
//! | [`THUMBNAIL_REFRESH`], [`THUMBNAIL_ROUNDS_PER_LISTING`] | How often the small pictures of the sources of the share dialog are taken anew while it is open, and how often it asks again what there is to share; not bounds of anything that grows: there is one picture and one icon per listed source ([`MAX_SHARE_TARGETS`]), of at most 432 x 244 and 48 x 48 pixels, and none once the dialog closed |
//! | [`MAX_SURFACE_SIDE`] | A picture with a longer side is not drawn |
//! | [`MAX_UNDRAWN_REMEMBERED`] | The streams the window has said it cannot draw are remembered up to this many; beyond it the oldest is forgotten, and would be said again |
//! | [`UNDECODABLE_NOTICE_AFTER`], [`MAX_UNDECODABLE_REMEMBERED`] | A watched stream this device cannot decode says so in place of its picture at once, and in a notice only once it has lasted this long; the streams that were given the notice are remembered up to this many, and beyond it the oldest would be told again |
//! | [`FREEZE_WINDOW`], [`MAX_FREEZE_MARKS`] | The freezes of a watched stream are counted over this long; a stream that freezes more often than the marks hold is shown with fewer freezes than it had |
//! | [`DIAGNOSTICS_SAMPLE_INTERVAL`], [`DIAGNOSTICS_SETTLE`], [`LINK_REPORT_TIMEOUT`] | While a diagnostics card or the overlay is on show the engine is sampled this often, the first time this long after it was told that somebody looks; the server is given this long to say how it sees the connection, and its answer is a dash after that. Not bounds of anything that grows: a graph holds 60 samples ([`GRAPH_SAMPLES`](crate::model::GRAPH_SAMPLES)) |
//! | [`LOOKUP_STILL`] | The address in the join dialog is asked about only once it has been left alone for this long: a keystroke before that starts the wait again, and ends a query that was under way |
//! | [`MAX_PICKED_MENTIONS`] | A message names no more members and roles than this: one more is not put into the text, and a notice says so |
//! | [`MAX_PREVIEW_FILE_BYTES`] | A longer file of a message is not fetched by itself: it is a file card, to be saved like any file |
//! | [`MAX_SHOWN_PREVIEWS`] | The pictures of the newest so many images of the chat on show are fetched and drawn; an older image is a file card |
//! | [`MAX_PREVIEW_SIDE`], [`MAX_PREVIEW_DECODE_BYTES`] | An image that states more pixels, or would take more memory decoded, is not decoded: it is a file card |
//! | [`PREVIEW_BOX`], [`MAX_PREVIEW_PICTURE_BYTES`] | The copy of an image that is kept for its message is no larger than this in pixels and in bytes, whatever the file was |
//! | [`MAX_HELD_PREVIEWS`], [`PREVIEW_PICTURES_BYTES`] | The copies that were on show longest ago are dropped; they are made again from the file the engine holds, or fetched again |
//! | [`PREVIEW_ASK_INTERVAL`] | A file the engine could not fetch is not asked for again sooner |
//! | [`FULL_PICTURE_POLL`] | How often the viewer is told how far its picture is; not a bound of anything that grows |
//! | [`MAX_FULL_PICTURE_BYTES`] | A larger picture is shown in the viewer from a copy at half its size, or at half of that; saving gives the file as it is |
//! | [`SMALLEST_FULL_SIDE`] | The picture in the viewer is kept in halves of its size down to this; one that is drawn smaller is drawn from the last of them |
//! | [`MAX_KEPT_DRAFTS`] | What was being written is kept for this many chats that were left; one more drops the one left longest ago |
//! | [`MAX_REVEALED_IMAGES`] | With "Show images in chat" off, the images the user asked to see are remembered up to this many; one more makes the one asked for longest ago a file card again |
//! | [`MAX_UPLOAD_PICTURES`] | The images attached to the message being written have a small copy in their chip up to this many; one more keeps the sign of an image |
//! | [`MAX_ATTACHED_PATHS`] | Of the files that were chosen or pasted at once no more than this are looked at; a message takes ten |
//! | [`MAX_PASTED_PICTURE_SIDE`](crate::model::MAX_PASTED_PICTURE_SIDE), [`MAX_PASTED_PICTURE_BYTES`](crate::model::MAX_PASTED_PICTURE_BYTES) | A pasted picture beyond these is not copied from the clipboard's and not encoded: a notice says that it is too large |
//! | [`MAX_PICTURES_PASTING`] | One more pasted picture, while so many are being made files, is refused as one upload too many |
//! | [`MAX_PATH_LOOKUPS`] | One more paste of files, while the disk has not answered about so many, is refused as one upload too many |
//! | [`Chat::MAX_UPLOADS`](crate::model::Chat::MAX_UPLOADS) | What is being attached and is no upload yet takes the places of a message as well: beyond ten a paste is refused |
//! | [`MAX_FAKE_CREDENTIALS`] | The authenticator of the tests ([`FakeAuthenticator`](super::authenticator::FakeAuthenticator)) answers that it is full, as a security key with every slot taken does |
//! | [`MAX_LINK_LINES`] | "Passkey added" lists no more parties than this; the rest are linked without a line |
//! | [`KEY_STEP_LIMIT`] | A step of a security key that nobody answers ends the request: "The request ran out of time" |
//! | [`KEY_CANCEL_AGAIN`] | How often an authenticator is told again that the user ended its request, until it lets go; not a bound of anything that grows |
//! | [`KEY_LOOKING`] | A request the authenticator has said nothing about yet shows its first step, with the way to cancel it; not a bound of anything that grows |
//! | [`KEY_UNSEEN`] | "Plug in your security key" says what to do with a key that is in already; not a bound of anything that grows |
//!
//! How many queries the join dialog sends in a minute, how long one waits
//! and how often the saved parties are asked are bounds of the engine
//! (`parties_core::limits`, "Server query").

use core::time::Duration;

/// How many effects wait between the window and the driver.
pub const EFFECT_QUEUE_CAPACITY: usize = 64;

/// How many effects run at once: requests that wait for an answer, connects,
/// writes to the client database.
pub const MAX_EFFECTS_IN_FLIGHT: usize = 16;

/// How many presses of mute, deafen, "Leave" and a voice room run at once:
/// each has reached the session when it takes its place, and holds it until
/// it is answered.
pub const MAX_VOICE_EFFECTS_IN_FLIGHT: usize = 64;

/// How many commands a turn keeps for after itself when a command arrives
/// while it is still applying its state.
pub const MAX_DEFERRED_COMMANDS: usize = 32;

/// How long a short notice stays.
pub const TOAST_LIFETIME: Duration = Duration::from_secs(6);

/// How long the microphone has to be off, and the speakers not, before the
/// window says so. The engine tries both once a second, one after the other.
pub const MICROPHONE_AWAY_AFTER: Duration = Duration::from_secs(3);
/// How many members may be on the way to another voice room at once.
pub const MAX_MOVING_MEMBERS: usize = 32;

/// How long the party may take to move a member before the room says that
/// they are on the way: a word that flashes only disturbs.
pub const MOVE_SAID_AFTER: Duration = Duration::from_millis(300);

/// How long after its answer the window waits to see a member in another
/// room.
pub const MOVE_SEEN_WITHIN: Duration = Duration::from_secs(5);

/// How many members one page of the Members page asks for.
pub const MEMBER_PAGE: u32 = 100;

/// How many join codes one page asks for.
pub const CODE_PAGE: u32 = 100;

/// How many bans one page asks for.
pub const BAN_PAGE: u32 = 100;

/// How many audit entries one page asks for.
pub const AUDIT_PAGE: u32 = 50;

/// How many rows a list of the party settings keeps in memory.
pub const MAX_PAGE_ROWS: usize = 4096;

/// How many pictures of people a party row on Home previews per room.
pub const ROOM_PREVIEW_AVATARS: usize = 3;

/// How often a stopping core looks whether the effects still queued have
/// started.
pub const STOP_POLL: Duration = Duration::from_millis(5);

/// How many different profile pictures the window holds: as many as the
/// engine caches. A picture is at most 128 KiB.
pub const MAX_SHOWN_PICTURES: usize = 1024;

/// How long the driver waits before it asks the engine again for a picture
/// that was not there. The engine says when one arrives; this is for the
/// one it could not fetch.
pub const PICTURE_ASK_INTERVAL: Duration = Duration::from_secs(5);

/// How often the engine is told that the user types. The engine tells the
/// party less often still.
pub const TYPING_NOTICE_INTERVAL: Duration = Duration::from_secs(3);

/// The longest file that is read as the user's picture.
pub const MAX_PICTURE_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// The most pixels a side of that picture may have.
pub const MAX_PICTURE_FILE_SIDE: u32 = 8192;

/// The most memory decoding that picture may take: one picture of the
/// largest size, with room for the decoder's own buffers.
pub const MAX_DECODE_BYTES: u64 = 384 * 1024 * 1024;

/// How many screens and windows the share dialog lists, and how many
/// cameras the camera menu. A desktop has a few dozen windows; what is
/// beyond this is left out.
pub const MAX_SHARE_TARGETS: usize = 256;

/// How many characters of a title or a detail the share dialog keeps. A
/// window's title is text of another program, and as long as that program
/// made it.
pub const MAX_TARGET_TEXT_CHARS: usize = 120;

/// How many streams the window draws pictures of at once: the one stream
/// it watches and, on a screen, the camera of the same member in a corner
/// of it; or else the user's own screen and camera.
pub const MAX_SHOWN_STREAMS: usize = 2;

/// How many streams the tiles of a room, or the strip under the one on show,
/// have the preview picture of at once ([`wanted_stills`](super::route::wanted_stills)): as many as the
/// engine fetches previews of for one caller. The window holds a copy of
/// each still the engine holds, and of the one before it: two PNGs a
/// stream at most, of at most 384 KiB each.
pub const MAX_SHOWN_STILLS: usize = parties_core::limits::MAX_SHOWN_STREAM_PREVIEWS;

/// The most members of the user's room whose music the window keeps a
/// volume and a mute for. Each member shares at most one; a room in which
/// more than this many play music at once is not one anybody listens to.
pub const MAX_ROOM_MUSIC: usize = 64;

/// How often the driver looks at the streams on show, and at the camera
/// preview, when no picture wakes it. A new picture does; this is for what
/// says nothing:
///
/// - The engine keeps pictures of the user's own share, and of the camera
///   preview, only for a second after the last read
///   (`parties_core::video::PreviewSlot`). A source that pauses for longer
///   would find nobody who reads, keep nothing and wake nobody: this has to
///   stay well under that second.
/// - The toolkit finds out how it draws a picture after it was given one.
/// - A stream that has been without a picture for this long may have another
///   slot by now: the engine is asked.
pub const SURFACE_CHECK: Duration = Duration::from_millis(250);

/// How often the small pictures of the share dialog are taken anew while
/// it is open: a round over the sources of the tab on show starts this
/// long after the one before started, or when that one ended if it took
/// longer.
pub const THUMBNAIL_REFRESH: Duration = Duration::from_secs(1);

/// After how many rounds of small pictures the share dialog asks again
/// what can be shared, so that a window that was opened or closed while
/// it is open is listed or leaves: every third second. A source that
/// turns out to be gone is a reason to ask at once.
pub const THUMBNAIL_ROUNDS_PER_LISTING: u32 = 3;

/// How often the driver asks the engine again for the pictures of a stream
/// that is on show and has none yet: a share that is starting, a stream the
/// party has not confirmed.
pub const SLOT_POLL: Duration = Duration::from_millis(50);

/// The longest side of a picture the window draws, in pixels: what the
/// codecs of the engine take at most.
pub const MAX_SURFACE_SIDE: u32 = 8192;

/// How many streams whose pictures cannot be drawn the driver remembers
/// having said so for: a stream is said once, however often it comes on
/// show.
pub const MAX_UNDRAWN_REMEMBERED: usize = 64;

/// How long a watched stream may stay without a decoder before a notice
/// says so. The line in place of its picture is there from the first
/// sample; the engine withdraws the codec at once and the one who shares
/// switches within a second or two, so a notice is for a switch that did
/// not come.
pub const UNDECODABLE_NOTICE_AFTER: Duration = Duration::from_secs(5);

/// How many streams the driver remembers having given that notice for: a
/// stream is told once, however often it loses its decoder.
pub const MAX_UNDECODABLE_REMEMBERED: usize = 64;

/// How far back the freezes of a watched stream are counted.
pub const FREEZE_WINDOW: Duration = Duration::from_secs(5 * 60);

/// How often the engine is sampled for the diagnostics while a card or
/// the overlay is on show: once a second, so that a number stands long
/// enough to be read. Nothing is sampled while none is.
pub const DIAGNOSTICS_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// How long the first sample waits after the engine was told that the
/// diagnostics are on show: the sessions and the audio worker sample for
/// them only from then on, and the first sample is to find what they
/// sampled.
pub const DIAGNOSTICS_SETTLE: Duration = Duration::from_millis(120);

/// How long the server is given to say how it sees the connection
/// (`LinkReport`), which the overlay asks once a sample. An answer that
/// takes longer is left out of that sample.
pub const LINK_REPORT_TIMEOUT: Duration = Duration::from_millis(800);

/// How many moments at which the count of freezes of one stream moved are
/// remembered. The engine publishes the count at most twice a second.
pub const MAX_FREEZE_MARKS: usize = 128;

/// How many members and roles one message names: what the protocol lets a
/// message mention.
pub const MAX_PICKED_MENTIONS: usize = parties_proto::limits::MAX_MENTIONS_PER_MESSAGE;

/// The longest file that is fetched by itself to be shown as a picture
/// where its message is: what the engine fetches into memory at most. A
/// photograph of a phone and a screenshot of a large screen fit.
pub const MAX_PREVIEW_FILE_BYTES: u64 = parties_core::limits::MAX_INLINE_LEN;

/// How many images of the chat on show are fetched and drawn as pictures:
/// the newest ones. The panel follows the newest message, so these are the
/// ones in view.
pub const MAX_SHOWN_PREVIEWS: usize = 48;

/// The most pixels a side of an image may state for it to be decoded.
pub const MAX_PREVIEW_SIDE: u32 = 8192;

/// The most memory decoding one image may take: a photograph of 32
/// megapixels in three bytes a pixel, with room for the decoder's own
/// buffers. It bounds the pixels as the file has them, and what the
/// decoder takes besides them, each. Three tasks decode, each one image at
/// a time and next to the others: for the messages, for the viewer, and for
/// the files being attached.
pub const MAX_PREVIEW_DECODE_BYTES: u64 = 128 * 1024 * 1024;

/// The size in pixels of the copy that is kept of an image: twice the
/// frame a message draws it in (248 by 140), so that it is sharp on a
/// display that scales by two.
pub const PREVIEW_BOX: (u32, u32) = (496, 280);

/// The most bytes the copy that is kept of one image has, encoded.
pub const MAX_PREVIEW_PICTURE_BYTES: usize = 256 * 1024;

/// How many copies of images the window holds: those of the chat on show
/// and those of the chats that were on show before it.
pub const MAX_HELD_PREVIEWS: usize = 2 * MAX_SHOWN_PREVIEWS;

/// How many bytes of such copies the window holds: every one of them at
/// its largest.
pub const PREVIEW_PICTURES_BYTES: usize = MAX_HELD_PREVIEWS * MAX_PREVIEW_PICTURE_BYTES;

/// How long the driver waits before it asks the engine again for a file
/// that was not to be had. The engine says when a fetch ends; this is for
/// the one it could not make.
pub const PREVIEW_ASK_INTERVAL: Duration = Duration::from_secs(5);

/// How often the driver looks how much of the full picture of the viewer
/// has arrived.
pub const FULL_PICTURE_POLL: Duration = Duration::from_millis(100);

/// The most memory the picture in the viewer takes once it is made: four
/// bytes a pixel, whatever its file took, and its copies at half the size,
/// at half of that and so on with it. That is a photograph of 25 megapixels.
/// A larger one is kept at half its size, or at half of that, until it fits.
pub const MAX_FULL_PICTURE_BYTES: u64 = 128 * 1024 * 1024;

/// The longer side of the smallest copy that is kept of the full picture in
/// the viewer. The smallest window has more room for a picture than this,
/// so a smaller one would never be drawn.
pub const SMALLEST_FULL_SIDE: u32 = 256;

/// How many images the user asked to see are remembered while "Show images
/// in chat" is off: as many as a chat shows pictures of. They are kept
/// while the client runs.
pub const MAX_REVEALED_IMAGES: usize = MAX_SHOWN_PREVIEWS;

/// How many chats that were left keep what was being written in them.
pub const MAX_KEPT_DRAFTS: usize = 64;

/// How many small copies of images attached to the message being written
/// the window holds: more than one message takes files. A copy is at most
/// [`MAX_PREVIEW_PICTURE_BYTES`] and leaves with its upload.
pub const MAX_UPLOAD_PICTURES: usize = 16;

/// How many of the paths that were chosen or pasted at once are looked at
/// for files to attach. A message takes ten; the rest is room for folders
/// among them, which are left out.
pub const MAX_ATTACHED_PATHS: usize = 256;

/// How many pasted pictures are made files at once. Each may hold as much
/// memory as its pixels and its file take.
pub const MAX_PICTURES_PASTING: usize = 3;

/// How many times at once the disk is asked about the paths of a paste. The
/// answer takes no time, unless a disk is asleep or a share cannot be
/// reached; the question goes on then after the user gave the paste up.
pub const MAX_PATH_LOOKUPS: usize = 8;

/// How long the address field of the join dialog has to be left alone
/// before the party it names is asked how it is: longer than the pause
/// between two keystrokes of somebody who types an address.
pub const LOOKUP_STILL: Duration = Duration::from_millis(700);

/// How many credentials the authenticator of the tests keeps before it
/// says that it is full: as many as a small security key.
pub const MAX_FAKE_CREDENTIALS: usize = 25;

/// How many parties the dialog that follows a new key lists with how far
/// their link is: what fits the window at its smallest size.
pub const MAX_LINK_LINES: usize = 8;

/// How long one step of a security key waits for the user, where the
/// window asks: the thread that talks with the key is let go then. Longer
/// than it takes to look for a key in another room.
pub const KEY_STEP_LIMIT: Duration = Duration::from_secs(600);

/// How long a request may look for a key before the window says anything:
/// a key that is plugged in is found sooner, and "plug it in" would only
/// flash before the step it is at.
pub const KEY_LOOKING: Duration = Duration::from_millis(300);

/// How long no key is seen before the window says that one may be in and
/// not be seen.
pub const KEY_UNSEEN: Duration = Duration::from_secs(15);

/// How long after a cancel an authenticator that has not let go is told
/// again: a cancel that comes before its dialog is open finds nothing to
/// close there.
pub const KEY_CANCEL_AGAIN: Duration = Duration::from_millis(250);
