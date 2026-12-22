//! The client core behind the window: it feeds a [`ShellModel`] from a
//! `parties_core::Engine` and turns the user's [`Command`]s into requests.
//!
//! [`crate::fixtures::FixtureCore`] answers every command by editing the
//! state in memory. This module answers them with the engine: the data is
//! the engine's, and so is whether a request succeeds. What only the window
//! decides (what opens, what closes, which dialog asks) is the same as with
//! the fixture.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`view`] | [`ViewState`]: what only the window knows. Plain data |
//! | [`source`] | [`Sources`]: the rows of the client database, the state of each session and the audio of the engine, as plain values |
//! | [`mod@project`] | [`project()`]: from the sources and the view state to a [`ShellState`]. Pure |
//! | [`mod@route`] | [`route()`]: from a command to a changed view state and [`Effect`]s; [`settle`]: from the [`Outcome`] of an effect to a changed view state. Pure |
//! | [`effect`] | [`Effect`] and [`Outcome`] |
//! | [`text`] | The sentences: [`text::request_error_text`], [`text::connect_error_text`], dates and spans |
//! | [`target`] | From the join dialog's text to a server to connect to, and to the server it asks how it is before that |
//! | [`lists`] | The lists behind the fields: what each offers, and where a choice goes. Pure |
//! | [`picture`] | From the picture file the user chose to the 256 by 256 picture that is kept: the arithmetic of the square, and the pixels |
//! | [`preview`] | From the file of an image in a message to the small copy the chat draws: what the bytes are, the bounds of decoding, the cut and the scale |
//! | [`video`] | The pictures of a stream on their way to the screen ([`video::Surface`]), and how often a stream froze lately. Nothing in it waits |
//! | [`diagnostics`] | What the diagnostics are projected from: a sample of everything the engine says, taken once a second while they are on show, and the values of the last minute ([`diagnostics::DiagnosticsBook`]). Pure |
//! | `driver` | [`LiveCore`]: the part that waits. It runs effects and follows the engine |
//! | [`limits`] | Every bound |
//!
//! ```no_run
//! # async fn example(
//! #     engine: parties_core::Engine,
//! #     platform: std::sync::Arc<dyn parties_core::PlatformServices>,
//! # ) -> Result<(), Box<dyn std::error::Error>> {
//! use parties_ui::live::{LiveCore, LiveOptions};
//!
//! // On the runtime the engine runs on.
//! let core = LiveCore::start(engine, platform, LiveOptions::default()).await?;
//! let model = core.model();
//! # #[cfg(feature = "window")]
//! parties_ui::window::run(model);
//! core.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # Threads
//!
//! A lurq `Signal` may be set from any thread: its value is behind a lock,
//! its observers are `Send + Sync`, and a write that makes a component
//! dirty off the event loop's thread wakes the loop through the window's
//! own waker (lurq 0.61: `core/signal.rs`, `app/ctx.rs` `BatchState` and
//! `mark_dirty_targets`, `app/window.rs` `off_loop_waker`,
//! `app/winit_shell.rs` the event-loop proxy). So the driver gives the view
//! model its state itself, on a runtime thread, and the window draws again
//! without being asked ([`ApplyOn::Driver`], the default).
//! [`LiveOptions::wake`] is called after every turn for a host that wants
//! to know, such as a test.
//!
//! One thing needs care: the toolkit writes some signals itself, on the
//! window's thread and without a command (the text of an input, a slider,
//! a popup that a press outside closes). Two rules keep those the user's:
//!
//! - A turn first takes what the toolkit changed since the last turn
//!   ([`ViewState::absorb`]), so the projection carries what the user
//!   typed.
//! - A turn that runs off the window's thread applies with
//!   [`ShellModel::apply_over`]: a signal of the toolkit is written only
//!   where the turn changed it on purpose (a draft that is cleared, a
//!   dialog that opens). Where the turn left it alone it is not written at
//!   all, so a keystroke that lands while the turn works stays. A turn of a
//!   command runs on the window's thread and applies with
//!   [`ShellModel::apply`].
//!
//! A slider has no command: what it holds is kept by the next turn,
//! whatever starts it, and by [`LiveCore::stop`]. The sensitivity, the
//! output volume, the volume of a member and the volume of the stream on
//! show go to the engine; the bitrate of a share goes to the client
//! database, for the next share.
//!
//! A host that wants every write of a signal on the window's thread starts
//! the core with [`ApplyOn::Pump`] and calls [`LiveCore::pump`] there
//! whenever `wake` fired.
//!
//! # Audio
//!
//! The Voice and audio page shows the engine's audio, not the rows of the
//! client database: the input mode, the sensitivity, noise suppression,
//! echo cancellation, automatic gain and the output volume are set of the
//! engine ([`Effect::SetAudio`]), which keeps them between runs itself.
//! The window does not write that row at all. The same holds for the two
//! devices: the lists offer what the engine lists, a choice is the
//! engine's device at once, in a call too, and a device that is gone
//! makes a notice once the engine has fallen back. How loud a member is, and whether they are muted for the user
//! alone, is set of the engine too, which holds it while the session
//! lasts: the client database has no row for it.
//!
//! What the window sets is shown as set at once. The engine is told by an
//! effect, a moment later; until the last such effect ran, a turn that
//! reads the engine's audio keeps what the window set
//! ([`AudioData::keeping_what_was_set`]) and takes from the engine only
//! what the engine alone knows: the devices there are, the ones that run,
//! what went wrong. The turn after the last effect takes the engine's word
//! for everything again, so a value the engine refused goes back.
//!
//! The input meter follows its page: the engine listens to the microphone
//! for it while the page is in view ([`Effect::SetMonitoring`]) and stops
//! when the page is left.
//!
//! The two tests of the page are the engine's as well
//! ([`route::devices_upkeep`]). "Test microphone" turns the engine's
//! microphone test on ([`Effect::SetMicrophoneTest`]): the user hears
//! their own microphone on the output device, through the chain a room
//! hears (noise suppression, the gate, the gains), until the button is
//! pressed again or the page leaves the view. A room the user is in hears
//! them as before meanwhile, so the test and a call do not fight over the
//! devices, and nothing has to end the test for a call. "Test output"
//! plays the engine's test sound once ([`Effect::PlayTestSound`]), on the
//! output device, at the output volume; the button says so while the
//! engine says that it plays
//! ([`VoiceSettings::output_test`](crate::model::VoiceSettings::output_test)).
//! Echo cancellation and automatic gain were tested on computed signals
//! only, never on a microphone and loudspeakers (decisions D-16 and D-32
//! of `docs/rust-rewrite/12-decisions.md`).
//!
//! The level of the microphone comes up to twenty times a second, and it
//! does not take a turn: nothing is read, nothing is projected, nothing is
//! compared. The task that follows the engine's levels writes the one
//! number into the one slice of the view model that holds it
//! ([`ShellModel::set_input_level`]), and only while the page with the
//! meter is in view; the components that read that slice are the only ones
//! drawn again. A whole projection carries the level that path brought
//! last, so the two never disagree. With [`ApplyOn::Pump`] nothing is
//! written off the window's thread: the number is kept, and the next
//! [`LiveCore::pump`] applies it with the rest of the state.
//!
//! # Chat, files and pictures
//!
//! - **One chat is open**: the text channel selected in the party in
//!   front. The driver opens it in the engine when it comes on show and
//!   closes the one that was ([`route::wanted_chat`]). The engine would
//!   keep eight; the window shows one, a closed chat costs nothing, and its
//!   unread marker stays current. A draft belongs to its channel: the
//!   text, the answer and the mentions of a chat that was left are kept
//!   for it while the client runs (`ViewState::kept_drafts`), and a chat
//!   whose draft has files is left open in the engine, which keeps the
//!   files with it, up to the eight chats the engine keeps open.
//! - **The rows of the panel** are projected whole from the window the
//!   engine keeps (at most a few hundred messages): day rules, the "new
//!   messages" rule, system lines, answers, reactions, files. A message
//!   that was not delivered is a row; its reason is a notice once, when it
//!   fails ([`route::chat_changed`]), not with every projection.
//! - **Read** means on show: the window is not told how far the list is
//!   scrolled, and the panel follows the newest message, so a chat is read
//!   up to its newest message while the window is on it, somebody looks at
//!   the window ([`LiveCore::set_attended`]) and its window reaches the
//!   newest message ([`route::in_view`]).
//! - **Back to the newest messages**, after paging far back or after a
//!   jump to an old message: when the user sends, and when they press the
//!   channel in the list again.
//! - **Typing** is told without a turn: a lurq effect reads the composer's
//!   text, which the toolkit owns, and wakes the task that keeps the chat
//!   open, at most every [`limits::TYPING_NOTICE_INTERVAL`]. Nothing is
//!   polled.
//! - **Files** are the user's choice: the paths come from the shell
//!   ([`LiveOptions::files`]), which may show a dialog and is called on a
//!   thread that may block. No path is made from the name a file has in a
//!   party.
//! - **Pictures** are asked of the engine by the driver, never by the
//!   projection: what the engine has handed out travels with the sources
//!   ([`source::Pictures`]), and a picture that arrives later starts a
//!   turn. The user's own picture is cut and encoded here
//!   ([`picture`]).
//! - **The first join code** of a new server is a join code like any
//!   other: whoever joins with it becomes the owner (decision D-34). It is
//!   typed into the field of the join dialog, goes with one connect
//!   ([`effect::JoinTarget`]), and is in no `Debug` output.
//! - **Who the user is.** A phrase is read as a key before anything is
//!   stored: "Restore" shows the fingerprint of the key the words make,
//!   and a second press stores it ([`effect::Effect::CheckPhrase`]); a
//!   phrase with a word out of place that is still a phrase makes another
//!   key, and the user sees so. An identity whose key the keystore no
//!   longer has opens "Enter your recovery phrase" at the start, which
//!   takes the phrase of that key only (`Store::restore_secret`). "Use
//!   another identity" (Settings, and beside that step) asks first, ends
//!   the sessions and removes the key from this device
//!   (`Store::remove_identity`); the parties stay in the list.
//! - **A key in a passkey or on a hardware key.** The key of the identity
//!   is derived from the secret a credential gives for one fixed input
//!   (the PRF of WebAuthn; `parties_identity::passkey`, document 13,
//!   sections 6.7 and 7.2). The driver asks the shell's
//!   [`authenticator::Authenticator`] for it: a new credential costs two
//!   dialogs of the system, to make it and to read its secret, and one
//!   that was made and not read is read at the next try instead of made
//!   again. A passkey's key is then stored in the keystore with its
//!   recovery phrase, and the passkey is asked once per device. A
//!   hardware key's key is only held in memory for the run
//!   (`Keystore::hold`): each start opens "Unlock with your hardware
//!   key", the user presses "Unlock", the key is asked once, and every
//!   party signs in with what is held. The system is never asked without
//!   a press. A second key ("Add a passkey", "Add a hardware key") is
//!   linked to each connected party with `LinkKey` and the proof the new
//!   key makes over that connection (`SessionHandle::channel_binding`);
//!   a party that was away gets it when it connects
//!   ([`effect::Effect::LinkKeys`]). "Remove" tells every party that
//!   holds the key first (`UnlinkKey`), and refuses while one of them is
//!   away. Every failure of the system has its own words
//!   ([`crate::model::KeyFault`]); a dialog the user closed is a notice.
//! - **A mention is written with the list of the composer.** A mention is
//!   what the lists of a message say; in the text the protocol writes its
//!   place `<@id>` for a member and `<@&id>` for a role
//!   (`03-protocol-v2.md` section 5.6), and "everyone" is a flag with no
//!   place. The composer shows names: typing `@` opens a list of who can
//!   be named in the channel, what is typed behind the sign narrows it,
//!   and a row that is taken stands in the text as `@name`
//!   ([`Command::SetMentionQuery`], [`Command::PickMention`]). The window
//!   remembers who each such name is ([`ViewState::picked`]), and when
//!   the message goes out each name that still stands in the text becomes
//!   its place and is listed ([`route::written`]). A name typed by hand
//!   is text and notifies nobody. The list offers the members who can
//!   read the channel (resolved here from the roles and overrides the
//!   session mirrors, the user aside), found by the name they go by in the
//!   party and by the one they gave themselves, whatever the case, as the
//!   member search finds them ([`crate::model::name_matches`]: a letter
//!   with a mark is not the letter without it); then the roles anybody may
//!   mention; and, for who holds `MentionEveryone` in the channel, every
//!   role and "everyone". At most eight rows
//!   ([`MentionPicker::MAX_ROWS`](crate::model::MentionPicker::MAX_ROWS)),
//!   fifty names a message ([`limits::MAX_PICKED_MENTIONS`]). No key is
//!   held up for the list: the text is the toolkit's, and a turn runs only
//!   when the mention being written changed, not for other typing. A
//!   message of the user that is being changed shows names too, and what
//!   goes back names the same members.
//! - **A mention of the user is marked and counted.** A message whose
//!   lists name the user (by name, through a role, or as everyone) is
//!   marked in the chat (`Message::mentions_me`), and a channel shows how
//!   many unread messages mention the user in place of its dot
//!   (`TextChannel::mentions`). Both are the engine's: it keeps the count
//!   of every channel current from the events of the party, open or not.
//! - **An image of a message is drawn as a picture, by itself.** A file
//!   that the party says is a PNG, a JPEG, a GIF or a WebP, of at most
//!   [`limits::MAX_PREVIEW_FILE_BYTES`], among the newest
//!   [`limits::MAX_SHOWN_PREVIEWS`] images of the chat on show, is fetched
//!   without being asked for ([`route::wanted_previews`]). The engine
//!   fetches the file into memory, once, and checks it against its hash;
//!   the driver then reads from its bytes what it is (never from its name
//!   or from what the party called it), decodes it within bounds on the
//!   blocking pool, one file at a time, and keeps a small copy
//!   ([`preview`]), which is what the window is given
//!   ([`source::Previews`]). Until the copy is there the frame of the
//!   picture is empty; a file that is no picture after all, one beyond the
//!   bounds, one that is too long and an image that is not among the
//!   newest is a file card, as every file was. A press on the picture
//!   saves the file, like the button of a file card. An animation is its
//!   first picture, and a photograph that says how it is to be turned is
//!   turned.
//! - **Fetching by itself tells the party something, and costs
//!   something.** The party sees a download of each image a member's
//!   window showed. It knows already that the member receives the
//!   messages of the channel; what it learns besides is that the chat was
//!   on show, and when. So nothing is fetched for a chat that is not what
//!   the window draws, or while the window is in the tray or minimised; a
//!   file is fetched once, whichever messages and parties carry it; two
//!   fetches run at once, and never on a file stream an upload or a
//!   download of the user waits for.
//! - **"Show images in chat" turns it off.** The switch is a row of the
//!   client database (`appearance.show_chat_images`, on unless the user
//!   turned it off) and stands on the Appearance page. Off, the wish of
//!   the window holds no image by itself: an image is a file card with
//!   "Show image" beside its size (`Attachment::File::can_show`), and a
//!   press ([`Command::ShowImage`](crate::Command)) makes that one file
//!   wanted, so that it is fetched and drawn like any picture. What was
//!   asked for is remembered while the client runs
//!   ([`limits::MAX_REVEALED_IMAGES`]) and in no database. The engine
//!   knows nothing of the switch: it fetches a file when it is asked for.
//!   The switch works at once, both ways, on the chat on show.
//! - **What was fetched is kept on disk, and the Storage page bounds and
//!   empties it.** The engine keeps the files of the images, and the
//!   profile pictures of members, in a folder its host names
//!   (`parties_core::cache`), so the next run of the client fetches
//!   neither again; the small copies the window makes are not kept and
//!   are made anew, off the window's thread. The page shows the limit,
//!   which is a row of the client database
//!   (`storage.picture_cache_mib`, chosen from the list
//!   `PictureCacheLimit`) that the engine follows by itself, and what is
//!   kept right now, which every turn reads from the engine
//!   ([`source::Sources::kept`]): two numbers the engine holds in memory.
//!   A change of them starts a turn only while the page is in view
//!   ([`route::kept_in_view`]). "Clear"
//!   ([`Command::ClearPictureCache`](crate::Command)) removes every file
//!   and makes the engine forget what it holds of them; the copies the
//!   window draws at that moment are its own and stay until they are no
//!   longer on show.
//! - **An attached image shows itself in its chip.** The driver makes a
//!   small copy of an image the user attaches, from the file on this
//!   device, with the bounds of the picture of a message
//!   (`Upload::picture`); until it is there, and for every other file,
//!   the chip has the sign of what the file is (`Upload::kind`), the one
//!   the file card of a message has: one rule says what a file is
//!   (`FileKind::of`), from its name and from what the party found in it.
//!
//! # Video
//!
//! - **The streams of a room** come from the session's mirror. The room
//!   the user is in lists the streams the session mirrors: who shares what,
//!   what its publisher announced ("720p, H.264", or "Starting" until it
//!   has), and for the user's own streams how many watch. Every other room
//!   lists who shares what, from the tracks of the party.
//! - **One stream is watched**: the one the user opened, which fills the
//!   room in place of its tiles ([`route::stream_wish`]). Like the chat
//!   that is open it is a wish the driver follows, not an effect in the
//!   queue: the latest wish wins, and a stream that left the show is given
//!   back. The engine would watch sixteen; the window shows one, and with
//!   it one pair (the next point). The user's own stream is never
//!   watched: its pictures are what was captured. A stream is named by
//!   who shares it and what it is ([`Command::WatchStream`]): the screen
//!   and the camera of one member are two streams, each with its tile.
//! - **A stream is watched as it is sent.** There is no transcoding and
//!   no choice of quality for a viewer: the stream view has no such
//!   control, the model no such field, and no command asks for one. What
//!   a stream is sent as is the choice of the one who shares it.
//! - **The camera of who shares the screen on show is a small picture in
//!   a corner of it** ([`StreamView::camera`](crate::model::StreamView::camera)),
//!   for a member who shares a screen and has a camera on. It is the one
//!   pair of streams the window watches at once
//!   ([`route::camera_wish`]): the screen as the stream on show, the
//!   camera as a second wish with a task of its own. The camera is
//!   watched only while its picture is drawn: not while the user put it
//!   away ([`Command::SetStreamCameraShown`]), the room is out of view,
//!   the window is in the tray, or the stream is in a window of its own.
//!   A camera has no sound, so nothing of it is kept in between. The
//!   picture is dragged in the window (the toolkit's drag, the model's
//!   arithmetic: [`InsetFrame`](crate::model::InsetFrame)) and goes to
//!   the nearest corner when it is let go
//!   ([`Command::MoveStreamCamera`]); the corner is the window's, for
//!   every stream, while the client runs ([`ViewState::camera_corner`]),
//!   and in no database. The user's own screen shows their own camera
//!   the same way, from what was captured: nothing is watched for it.
//! - **A stream can be popped out** ([`Command::PopOutStream`]): the
//!   state says that the stream on show is in a window of its own
//!   ([`StreamView::popped_out`](crate::model::StreamView::popped_out)),
//!   the window layer opens a second window that draws it alone
//!   ([`PopOut`](crate::PopOut)), and the main window says where the
//!   stream is and brings it back ([`Command::ReturnStream`]). It is
//!   still the one stream on show: watched once. Its own window is on
//!   the screen for as long as it is open, so its pictures are taken
//!   whatever the main window shows, the tray included; the camera of
//!   its owner is not drawn there and so not watched. The window closes
//!   when the state no longer says so: the user closed it
//!   ([`Command::CloseStream`], which stops the watching), put the stream
//!   back, the stream ended, the room was left. It stays when another
//!   party comes in front or the row of its room is pressed again: it is
//!   a stream of the room the user's voice is in (`route::voice`).
//!   Where the window was is remembered while the client runs
//!   ([`ShellModel::pop_out_place`]).
//! - **Watching is the user's choice; the view decides only about the
//!   pictures.** The stream on show is watched until the user closes it,
//!   leaves the room, or the stream ends, and its sound is played all
//!   that time. Its pictures are taken while its room is what the middle
//!   of the window draws, in a window that is on the screen
//!   ([`LiveCore::set_shown`], [`route::wanted_stream`]), and not
//!   otherwise: in a text channel, in the settings of the party, on Home,
//!   in Settings, during the first run, in the tray, minimised. A window
//!   behind another one is on the screen. Without its pictures a stream
//!   is not decoded and the party sends no frame of it, only its sound;
//!   one that has no sound, or that the user muted, costs the party
//!   nothing either. A stream in a window of its own is the exception:
//!   that window is always on the screen. The stream stays the one on show
//!   ([`ViewState::stream`]), so its pictures are asked for again when
//!   the user comes back, and start with a keyframe. Until its first
//!   picture the stream has none: the pictures of a watched stream are
//!   read only from the slot that is asked for now, never from the one
//!   from before they went.
//! - **The sound of the stream on show** is set of the engine, for the
//!   member who shares it and apart from that member's voice: the slider
//!   of the bar (0 to 200 %) and its speaker, which mutes the stream for
//!   the user ([`Command::SetStreamMuted`]). Both are heard at once and
//!   last as long as the session. A stream without sound the user hears
//!   has them dimmed ([`StreamView::has_sound`](crate::model::StreamView::has_sound)),
//!   a tile says whether its stream has sound
//!   ([`RoomStream::sound`](crate::model::RoomStream::sound)), and a share
//!   of the user that was to have sound and has none says so on its tile.
//! - **A frame is not state.** A task of the driver copies the pictures of
//!   the streams on show (the stream that is watched, or else the user's
//!   own shares on their tiles) from the picture slots of the engine into
//!   pictures of the toolkit: one copy for a picture in memory, none for
//!   one a hardware decoder left on the graphics card ([`video`]). The view
//!   model hears of a surface when a stream comes on show, leaves, or
//!   changes its size ([`ShellModel::set_stream_surfaces`]), and never of
//!   a frame: no turn runs for one, nothing is projected, nothing is
//!   compared. Nothing is copied while the room is not in view
//!   ([`route::shown_streams`]). The slots say nothing when a picture
//!   arrives, so the task looks at them every [`limits::PICTURE_POLL`]
//!   while a stream is on show, and not at all otherwise. With
//!   [`ApplyOn::Pump`] the surfaces are given to the view model in
//!   [`LiveCore::pump`]; the pixels of a surface the window has are still
//!   replaced from the driver's thread, which writes no signal.
//! - **A stream this device cannot decode says so**, in place of its
//!   picture ([`StreamView::problem`](crate::model::StreamView::problem)):
//!   "This device cannot decode H.265 right now. The stream will switch."
//!   The engine says so with the statistics
//!   (`WatchedStream::cannot_be_shown`); a sample that changes it starts
//!   a turn whether or not the statistics are on show. The engine has
//!   told the room by then and the one who shares switches within a
//!   second or two, so nothing else is said, unless it lasts
//!   [`limits::UNDECODABLE_NOTICE_AFTER`]: then one notice, once for a
//!   stream.
//! - **The whole screen** is a wish of the window the shell carries out
//!   ([`Command::SetStreamFullscreen`], [`route::full_screen`],
//!   [`LiveOptions::full_screen`]): the view model draws the stream alone
//!   ([`ShellModel::stream_fullscreen`]), and the shell makes the window
//!   as large as its screen and brings it back. It ends with the stream:
//!   when it ends, when the user is moved, when the room is left, and
//!   when something else takes the middle of the window.
//! - **Sharing** asks first: the "Screen" row of the Stream menu opens
//!   the share dialog, and the engine lists what there is
//!   ([`Effect::ListShareTargets`]). The dialog has two tabs, the screens
//!   and the windows, and opens on the screens; the lists arrive after
//!   it has opened and do not move the tab while the tab has something
//!   to show. What the engine listed is kept in the view state, as the
//!   pages of the party settings are, bounded
//!   ([`limits::MAX_SHARE_TARGETS`]); a title is the text of another
//!   program, cut and shown and nothing else. A screen is listed by its
//!   number, as the engine names and orders them ("Screen 1" is the main
//!   one, the others follow from left to right), with its size under it:
//!   "3840 × 2160, main". The dialog starts from the formats of the Video
//!   and sharing page; what a share is started with becomes the page's,
//!   so the next one starts from it. A second press of the row stops the
//!   share. The shortcut "Share the active window" shares the window the
//!   user works in at once, with the formats of the page
//!   ([`Effect::ShareActiveWindow`]), and stops the share that runs. A window is shared with the sound
//!   of its application, always: the dialog says "This window only" and
//!   offers no choice. While the dialog is open every source of the tab
//!   on show has a small picture of what it shows now, taken anew about
//!   once a second off the window's thread, and a window the icon of its
//!   application; they are not state, reach the window through a signal
//!   of their own ([`ShellModel::share_thumbnail`]) and are let go when
//!   the dialog closes (`driver::thumbnails`).
//! - **Music** asks first too: the "Music" row opens the music menu,
//!   which lists everything the computer plays and then the applications
//!   that have a window, out of the same listing of the engine
//!   (`parties_core::video::music_targets`). "Share music" sends what is
//!   chosen into the room as sound of its own ([`Effect::ShareMusic`]); a
//!   second press of the row, or "Stop" on its tile, stops it. Music has a
//!   tile without a picture, and the music of somebody else a volume and
//!   a mute there, for this user alone and apart from that member's
//!   voice ([`Effect::SetMusicVolume`], [`Effect::SetMusicMuted`]; the
//!   window keeps them for at most [`limits::MAX_ROOM_MUSIC`] members).
//!   Music that ended by itself says why in a notice
//!   ([`Outcome::MusicEnded`]); it does not come back after a reconnect.
//! - **A stream nobody opened shows a still.** The tile of a stream of
//!   another member shows the preview picture its owner's client sends,
//!   from soon after the stream starts and anew once a minute
//!   ([`RoomStream::preview`](crate::model::RoomStream::preview)). The
//!   engine fetches a preview only when it is told that it is shown, so
//!   each turn names the streams whose tiles are drawn
//!   ([`route::wanted_stills`], at most [`limits::MAX_SHOWN_STILLS`]) and
//!   a task of the driver tells the engine when that list changed: none
//!   while the chat is in the middle, while a stream is on show in place
//!   of the tiles or while the window is not on the screen, none for a
//!   stream that is watched, and none for the user's own, whose tile
//!   shows what is captured. What the engine holds is copied once into a
//!   picture of the window ([`source::Stills`]) and never written to
//!   disk; the toolkit decodes it on a thread of its own, and until it
//!   has, the tile shows the still from before, which the window keeps
//!   for that
//!   ([`RoomStream::preview_before`](crate::model::RoomStream::preview_before)).
//!   The still fills its tile and is cut to its shape, never squeezed
//!   ([`cover`](crate::model::cover)).
//! - **A camera is a stream of its own**, never part of sharing a screen:
//!   it is not in the share dialog. The "Camera" row of the Stream menu
//!   opens the camera menu ([`CameraMenu`](crate::model::CameraMenu)),
//!   which lists the cameras the engine lists (the same call: it lists
//!   everything at once), with the one that was used last chosen
//!   (`video.camera_device` of the client database, the row the Video
//!   and sharing page shows), and the two formats of that page, which a
//!   choice in the menu writes. It says that it is looking until the
//!   engine has answered, and that the machine has no camera when that
//!   is the answer; then it has no start. "Start camera" shares the
//!   camera and writes its name to that row. While the camera is on, the
//!   row of the Stream menu stops it. A screen and a camera run at once:
//!   the engine has a share of each kind for a session. The menu has no
//!   preview: the Video and sharing page has one.
//! - **A share that goes out lower than it was set says so**, to the one
//!   who shares, in one line ([`RoomStream::note`](crate::model::RoomStream::note)):
//!   on the tile of the share in place of "Sharing a screen", and whole
//!   in its diagnostics card. Two things can hold a share. The server
//!   refused its frames for a limit of the member's roles, and the share
//!   lowered the ceiling of its bitrate or of its frame rate
//!   (`ShareCeiling`): "Sent at up to 1.4 Mbps: the server refused a
//!   higher bitrate", gone when the ceiling is back where it was set. Or
//!   the picture is higher than the roles allow and is scaled down before
//!   it is sent (`Share::height_held_by_roles`): "Sent at 1080p: the limit
//!   of your roles". The numbers come with the statistics; a sample that
//!   changes what the note is made from starts a turn whether or not the
//!   statistics are on show.
//! - **The Video and sharing page is for the next share only**: a change of
//!   it is saved and never reaches a share that runs.
//! - **The camera of that page** needs no room ([`route::devices_upkeep`],
//!   [`cameras`]). The engine lists the cameras, each with the modes it
//!   offers, when the page comes into view and when its list of cameras
//!   opens ([`Effect::ListCameras`]): no screen and no window is listed
//!   for it, and no camera is opened. The page is about the camera the
//!   client database names, while it is there, else the first; its two
//!   lists offer the sizes and the frame rates that camera reaches, and
//!   the page shows what the camera gives for the size and rate that were
//!   wished for. The wish stays in the database as it was made. "Start
//!   preview" opens the camera in the engine, outside a room
//!   ([`Effect::StartCameraPreview`]), in what the page shows; the
//!   picture has its own way to the page, like the pictures of a stream
//!   ([`ShellModel::camera_preview_surface`]). The preview follows a
//!   choice in any of the three lists, ends with "Stop preview" and when
//!   the page leaves the view, and is refused while the user's camera is
//!   on in a room. What the engine says of it is the truth: a camera
//!   that does not open, or is pulled out, is said once, and a preview
//!   the engine ended because the camera went to a room is shown as off.
//! - **The encoder that page names** is the one a share of a screen with
//!   the chosen codec gets on this machine: the engine is asked once,
//!   when the window starts, and looks off every thread of the window
//!   ([`parties_core::VideoControl::encoders`]). "Automatic" names the
//!   codec it picks; a codec this machine has no encoder for names the
//!   one a share runs on instead ([`text::probed_encoder`]). While a
//!   share runs, the page names its encoder.
//! - **A share that ended without the user** (the room was left, the
//!   connection lost, the window that was shared closed, a role changed)
//!   is said once, with its reason. The state only says that the share is
//!   gone; the reason is in the session's changes, which the driver reads.
//!   Stopping one's own share says nothing.
//! - **The statistics** of a session's video take a turn only while the
//!   Video and sharing page names the encoder of a share
//!   ([`route::stats_in_view`]): the engine publishes them twice a second.
//!   The diagnostics have a clock of their own (below). The freezes "of
//!   the last 5 min" of `StreamStats` are counted by the driver from every
//!   sample, shown or not ([`video::FreezeWindow`]): the engine counts
//!   them from the start of a stream.
//! - **Nothing outlives its room.** The stream on show, the share dialog,
//!   the surfaces and the last picture in them leave with the room, the
//!   connection, the party in front and the core
//!   ([`route::stream_upkeep`]). After a reconnect nothing is watched
//!   until the user opens a stream again, as the engine has it.
//!
//! # Diagnostics
//!
//! Three views show numbers: the card of the stream in the stream view,
//! the card of a share of the user over the tiles of the room, and the
//! overlay that shows the session as a whole
//! (`08-client-design.md` sections 6.4 and 9).
//!
//! - **Nothing is sampled while none of them is on show**
//!   ([`route::diagnostics_in_view`]). A card is on show while it is open
//!   and its room is what the middle of the window draws; the overlay
//!   while its switch is on, on every view; nothing during the first run
//!   or in a window that is in the tray or minimised. While nothing is,
//!   the task that samples waits for that to change, the engine is told
//!   that nobody looks (`parties_core::DiagnosticsControl::set_on_show`),
//!   and what was sampled is forgotten.
//! - **A sample a second** ([`limits::DIAGNOSTICS_SAMPLE_INTERVAL`]), each
//!   of them one turn. A sample is everything the engine says at that
//!   moment ([`diagnostics::Sample`]): per session its connection and the
//!   counts of its audio tracks, its voice and its video; the jitter
//!   buffers of the audio worker; the input meter; the memory of the
//!   process. The numbers of a card are read from the sample and not from
//!   the engine, so they stand still between two samples whatever else
//!   starts a turn.
//! - **Rates and graphs are made here** ([`diagnostics::DiagnosticsBook`]):
//!   traffic and loss from the counts of two samples, the pictures the
//!   window drew a second, and for the few values that move the last
//!   minute, sixty values each and no more.
//! - **The overlay asks the server**, once a sample and only for the
//!   session it is about, how it sees the connection (`LinkReport`): the
//!   loss on the way down, and the video it holds for this client. An
//!   answer that takes longer than [`limits::LINK_REPORT_TIMEOUT`] is a
//!   dash in that sample.
//! - **The switch and the hotkey are one thing.** "Show overlay" of the
//!   App page is a row of the client database (`app.diagnostics_overlay`),
//!   the hotkey "Show diagnostics overlay" turns it
//!   ([`Command::SetAppSwitch`]), and so does the close button of the
//!   overlay: it is shown again in the next run if it was left on.
//! - **A value that is not known is a dash**, never a zero
//!   ([`UNKNOWN`](crate::model::UNKNOWN)): before the first sample, for a
//!   stream without sound, for the server's view from a server that did
//!   not answer.
//!
//! # The server query
//!
//! A party answers one signed datagram about itself without a connection;
//! the engine asks, and says what an answer is worth
//! (`parties_core::query`). The window uses it in two places.
//!
//! - **Home.** While Home is on show in a window that is on the screen
//!   ([`route::parties_watched`], [`LiveCore::set_shown`]), the engine
//!   asks the saved parties it is not connected to how they are
//!   ([`Effect::WatchParties`]), and what they answered travels with the
//!   sources ([`Sources::reach`]). A card says "online" only for an answer
//!   the key pinned for the party signed: then with the count the party
//!   tells, or without one when it keeps its numbers to its members, and
//!   with "Private" when it says that it needs a join code. A party that
//!   does not answer and one that was not asked (it has no pin, or the
//!   list is longer than the engine asks) are the same card: offline, with
//!   when the client was last connected. A party at whose address somebody
//!   answers with another key than the pinned one has a card of its own
//!   (`Reach::WrongKey`, [`PartyLink::OtherServer`](crate::model::PartyLink::OtherServer)):
//!   "Different server", not online, without a count, and nothing of what
//!   was answered there is shown as the party's. Its button, "Check",
//!   connects, and the connect shows the two keys and refuses. On any
//!   other view, and in a window in the tray or minimised, nothing is
//!   asked, and what was known runs out.
//! - **The join dialog** has one field, for a join code or its link. The
//!   line under it says what the party the code names answered: looking,
//!   found with its name (and its count and "needs a join code" when it
//!   tells), or that no party answers there. The field is asked about
//!   only once it holds a whole join code or its link and has been left
//!   alone for
//!   [`limits::LOOKUP_STILL`]: no keystroke sends anything, and the engine
//!   holds the dialog to a number of queries a minute. Like the chat on
//!   show, the party asked about is a wish the driver follows
//!   ([`route::wanted_lookup`]); a query for a text that is gone, or for a
//!   dialog that closed, is dropped where it stands.
//! - **What the line may say, and what it is worth.** A join code names
//!   the party's key by a hash, and the answer to a query carries the key
//!   that signed it: the engine takes the answer only when that key has
//!   the hash of the code and the signature holds under it (at the
//!   address of a saved party, when its pin signed it). Then the party's
//!   name is shown (only what is a server's name by the rules of the
//!   protocol; anything else is "A party"), with its count and its join
//!   requirement when it tells them. An answer of another key, or one
//!   whose signature does not hold, is shown only as "A server answers at
//!   this address. Its key is checked when you join.", with an amber dot
//!   in place of the green one (`JoinServer::Answers`), and nothing
//!   answering is "No party with this key answers at this address".
//!   Nothing is stored or pinned for an answer, no command is refused or
//!   allowed because of it, and "Join" checks the key in the handshake as
//!   if no answer had come. What a connect found out (the party asked for
//!   a join code, said in the handshake) is not asked about again; it was
//!   said by a party whose key was checked.
//! - **A link opened from outside the window** fills the field, and
//!   nothing is sent to the host it names before the user acts
//!   ([`route::join_upkeep`], `JoinServer::NotAsked`).
//! - **A party whose key changed.** A reconnect to a party that presents
//!   another key than its pin is refused, and its dialog says that a new
//!   join code from the party's owner is the way back; it has no "trust it
//!   anyway". A join code pasted on purpose that names another key than
//!   the pin of the party at its address is refused by the engine too
//!   (`ConnectError::LinkContradictsPin`); the window shows the trusted
//!   key and the one the code names and offers "Trust the new key". On yes
//!   the code is joined with again, letting the pin give way
//!   (`ServerRef::replacing_pin`): the server must still present the
//!   code's key in the handshake, and the pin is replaced once it has.
//! - **Failures are lines, not dialogs.** A name that does not resolve, a
//!   party that is silent, a network that is down: the card is offline,
//!   the line says that no party answers. No notice, no error.
//!
//! # Hotkeys
//!
//! The shortcuts are kept in the client database like the other settings
//! (`parties_store::settings::HotkeySettings`, the group of the Hotkeys
//! page), but by the shell, not by this core: a chord is made of the key
//! codes of the system that captured it, and only the shell reads keys and
//! knows their names. The window holds the text of each chord (`hotkeys`).
//! The shell sees `CaptureHotkey`, `CancelHotkeyCapture`, `SetHotkey`,
//! `ResetHotkeys` and `KeepHotkeyFor` ([`LiveOptions::observe`]), writes
//! the group at each change, and at its start sends `SetHotkey` with the
//! text of every chord the database holds; `HotkeyClash` when another
//! action has a captured chord, and `SetHotkeysHeldBack` when the system
//! lets the shortcuts work only while the window is in front.
//! `AllowHotkeysEverywhere` is the shell's too. A capture ends in the window when the page
//! or the view changes ([`route::capture_upkeep`]); the shell ends it on a
//! loss of focus and after ten seconds. A core without such a shell shows
//! the default keys and keeps a change for the run.
//!
//! # No source yet
//!
//! What the window shows or asks for that nothing can give or do yet. The
//! projection shows the neutral value named here; the command changes
//! nothing, or only what is the window's own.
//!
//! | Field of [`ShellState`], or command | Shown, or done | Waits for |
//! |---|---|---|
//! | `PartyCard::link` of a saved party without a pin (its key was accepted for one session only), and of a party beyond the 64 the engine asks | `Offline`: it is not asked, since nothing it answered could be verified | Nothing, for the first; a list that asks what is scrolled into view, for the second |
//! | `PartyCard::name` of a party that is not connected, when it answered with another name | The name on record: a connect brings the new one | The engine writing the name of a verified answer to the record |
//! | A captured texture: the user's own preview of a captured screen or window when the engine's small copy of it failed (it normally arrives in memory), a Direct3D 11 texture | Not drawn: the stream is shown without a picture, and a notice says so once for the stream. Pictures in memory are drawn, and so are the textures a decoder shares | Nothing: the texture belongs to the capture, and the small copy is what the tile shows (`08-client-design.md` section 6.1) |
//! | The small picture of a source of the share dialog that is a minimised window, a window that keeps its content out of captures, or one that does not answer | The picture it had while the dialog was open, else the icon of its application; `ShareSource::preview` itself is a fixture's field and stays `None`: the pictures come through `ShellModel::share_thumbnail` | Nothing: such a window draws nothing to take a picture of |
//! | `RoomStream::preview` of a stream in another room than the user's | `None`: its tile is in no room the window draws, and the party hands the preview of a stream only to who may watch it | Nothing |
//! | The live pictures of several streams of others at once | One: the stream that was opened, and with a screen the camera of the same member in its corner. The tiles of the others show a still: the preview picture their owner sends once a minute | A stage that asks for the streams it shows (the engine watches up to sixteen) |
//! | `RoomStream::watching` of somebody else's stream | `None`: no number is shown | Nothing in the window: the party tells only the one who shares how many watch |
//! | `SharePicker::audio_scope`; the list `PickerAudioScope` | Says whose sound a share carries, "Everything on this computer" for a screen and "This window only" for a window, and is no list (`SharePicker::audio_scope_fixed`): it does not open | A choice of the scope in the engine: the sound follows from what is shared |
//! | `StreamView::volume`, `muted` in the next run | Set of the engine and heard at once; a new session starts from the default | A row in the client database |
//! | `StreamStats::loss` | The session's, not the stream's: of the frames the party began to send since the session connected, the share that did not arrive whole. The diagnostics card has the stream's own (`ReceiveStats::frames_lost`) and no longer draws `StreamStats` | Nothing; the summary can go once nothing reads it |
//! | The memory of the process, in the overlay | What the platform of the shell says: the private working set in the desktop client on Windows. A dash where it says nothing | `PlatformServices::process_memory` on the other systems: the default says nothing |
//! | The last lines of the log, which the overlay of 1.x listed | Not shown. "Open logs folder" of the App page leads to them | A ring of the last log lines the window can read: the client logs through `tracing`, to whatever the shell subscribed |
//! | A stall of the window's own drawing, "render" among the freezes of 1.x | Not told: a freeze is the sender's, the network's, lost frames' or the decoder's (`parties_video::freeze`) | A sign of the toolkit's render loop that a frame took long |
//! | The server's view of the connection (`Overlay::server`, "loss down") on a server that does not answer `LinkReport` in time | Dashes | Nothing |
//! | The diagnostics of several sessions at once | The overlay is about one: the session whose room is played, else the party in front | A choice of the session in the overlay |
//! | What echo cancellation and automatic gain do while they run (the delay found, the gain applied) | The overlay says whether each is on | Numbers of the audio worker the engine does not publish |
//! | The proportions of the window of a popped-out stream while an edge is dragged | Without the host's `window::HoldShape` the window takes any shape, and the picture gets bars. The desktop shell on Windows keeps them | An aspect ratio for a window in the toolkit |
//! | The place of the window of a popped-out stream, the corner of the camera's small picture and whether it was put away, in the next run | Remembered while the client runs; a new run starts from the bottom right corner | Rows in the client database |
//! | A preview in the camera menu | None: the menu lists names. The Video and sharing page previews a camera | A place for the picture in the menu; the engine has the preview |
//! | `SetStreamFullscreen` without [`LiveOptions::full_screen`] | The window draws the stream alone, at the size the window has | Nothing in the window: the window on the screen is the shell's |
//! | Music after a reconnect, and on a client whose host captures no sound (every system but Windows today) | Not started again: a notice says that it stopped. Without a capture the music menu opens and "Share music" says "This device cannot capture what it plays." | Nothing for the first (decided so: `08-client-design.md` section 5.7); a capture of what the system plays on the other systems |
//! | The volume and the mute of somebody's music in the next run | Set of the engine and heard at once; a new session starts from the default | A row in the client database |
//! | The picture of an image that is longer than [`limits::MAX_PREVIEW_FILE_BYTES`], that states more than [`limits::MAX_PREVIEW_SIDE`] pixels a side, that is older than the newest [`limits::MAX_SHOWN_PREVIEWS`] images of the chat, or of another kind than PNG, JPEG, GIF and WebP | A file card (`Attachment::File`): the picture of an image is made from the whole file, which is fetched for it | A small picture the party makes of an image and sends on request (the protocol has none: `03-protocol-v2.md` section 7); for the older ones, the scroll position between the panel and the core |
//! | Looking at an image at its full size | A press saves the file, like any file | A viewer in the window |
//! | The frames of an animation after the first | The first picture | A picture of the toolkit that plays, and a rule for when it may |
//! | A mention that is typed by hand, `@name` without the list | Text: it notifies nobody. Only a row taken from the list is a mention | Nothing in the window: the protocol never reads a mention out of the text |
//! | A mention of a member the session does not mirror (a party that sends only a part of its directory) | Not offered by the list; in a message it reads as the party wrote its place, `<@id>` | A request that finds members by name (`ListMembers` with a query) behind the list |
//! | Who mentioned the user, in the notification of the shell | The shell names the channel: the unread marker says how many, not who | The author of the newest mention beside the count, in the engine |
//! | `AttachFile`, `DownloadAttachment`, `ChangePicture`, `ChooseAnotherPicture` without [`LiveOptions::files`] | Nothing (`ChangePicture` closes the menu) | File dialogs in `PlatformServices`; until then the host gives the hook |
//! | Slow mode, before the party says so | The composer shows nothing; a message sent too soon comes back to the composer, with a notice that says how long to wait | The slow mode of the channel in the model |
//! | `chat.highlighted` and where the list is scrolled | The message is lit; the window is not told where the list is scrolled and cannot scroll it there | The scroll position between the panel and the core |
//! | The list of the pins while it is open | As the party listed it when it opened, and again after the user's own pin; a pin somebody else sets meanwhile is not in it | The pins as state in the engine |
//! | The search of a chat beyond its first page; a search across channels | The newest 25 messages that match, in the channel on show | A "more" in the list of the header |
//! | `PartyCard::picture`, `PartyTab::picture` of a party the client is not signed in to | `None`: the built-in icon of the record. The picture a party chose is known through a session and fetched by it, like the pictures of its members | Nothing: nothing of a party is read from disk without the key its server hands out at sign-in (`parties_core::cache`) |
//! | The pictures of members the session does not mirror (rows of the Members page a bulk request brought), and beyond [`limits::MAX_SHOWN_PICTURES`] different ones | Initials | Nothing: the engine fetches pictures for the directory it mirrors |
//! | A file chosen as the user's own picture that says how it is to be turned (EXIF) | Stored as its pixels lie. The picture of an image in a message is turned ([`preview`]) | Reading the orientation where the dialog draws the picture |
//! | `MemberRow::key`, `MemberRow::fingerprint`, `ProfileCard::key`, `ProfileCard::fingerprint`, `ProfileCard::joined_with`, "how" of `MemberRow::joined`, `Ban::fingerprint`; `CopyMemberFingerprint` | `Software`, empty; nothing. The window draws none of them while they are empty: the card of a member has no "Key", "Fingerprint" (with its copy button) and "Joined with" rows, the Members page has no "Key" column and its search says "Search by name" | A member's key on the wire, and a decision on which key of an account with several the others see (document 13) |
//! | `JoinCodeRow::prefix` | Empty | The server keeps a code hashed and sends no part of it |
//! | `ProfileCard::volume`, `ProfileCard::muted_for_me` in the next run | Set of the engine and heard at once; a new session starts from the default | A row in the client database |
//! | The list `NotificationSound` | "Soft chime", the one set of cues there is, and "Off" | More sets of cues |
//! | `StorageSettings` with an engine that was given no folder for pictures (`EngineConfig::picture_cache`) | "Pictures are not kept on this computer"; the list `PictureCacheLimit` does not open, and `ClearPictureCache` does nothing | Nothing in the window: the host names the folder, and the desktop client does |
//! | The modes of a camera the system would not say (`Camera::modes` empty) | The two lists of the Video and sharing page offer every size and rate, and the camera runs at the closest it has | Nothing: the system is the one that knows |
//! | Push to talk: the key itself | No command of the window carries a key going down or up. The input mode is the engine's; the shell calls [`LiveCore::set_talking`] for the key | Nothing: the key is the shell's |
//! | A passkey or a hardware key (`CreateIdentity`, `RestoreIdentity`, `AddPasskey`, `AddHardwareKey`) in a core that was given no [`LiveOptions::authenticator`] | The dialog "Passkeys are not available here" (or "Hardware keys are not available here"), with the way around it | An [`authenticator::Authenticator`] from the shell: Windows has one, another system not yet |
//! | `KeyDialog::Pin` | Never opened: the system asks for the PIN of a security key in its own dialog | Nothing: it is the system's |
//! | A key that goes missing from the keystore while the client runs | Every connect fails with "Your key could not be read from this device's keystore."; the next start asks for the recovery phrase | A check of the keystore when a connect fails for it |
//! | Updates in a client without an updater: `AppSettings::updates`, `CheckForUpdates`, `RestartToUpdate` | `None`: no Updates card and no chip in the title bar; the two commands do nothing. A shell with an updater says what it does ([`LiveCore::set_updates`]), sees `CheckForUpdates` and `SetUpdateChannel` ([`LiveOptions::observe`]) and carries out the restart ([`LiveOptions::restart_to_update`]) | Nothing: the updater is the shell's, and a build without a feed has none |
//! | `OpenLogsFolder`, `ChooseKeyFile`, `SaveRecoveryPhrase` | Nothing in the window. A shell sees them ([`LiveOptions::observe`]), carries them out and says what came of it ([`LiveCore::notice`]) | Nothing: they are the shell's |
//! | `CopyFingerprint`, `CopyPartyKey`, `CopyRecoveryPhrase`, `CopyMessage`, `AdminCommand::CopyPartyAddress`, `CopyNewJoinCode`, `CopyJoinLink` | Nothing, unless the host gave [`LiveOptions::clipboard`]: then the text is copied and the notice says so | A clipboard in `PlatformServices` |
//! | `PartyStats::storage_*` without `ManageServer` | Empty | Nothing: only who may ask sees them |
//! | Dates and times | UTC, unless the shell gave the time zone ([`text::set_local_offset`]) | Nothing |

pub mod authenticator;
pub mod cameras;
pub mod diagnostics;
mod driver;
pub mod effect;
pub mod limits;
pub mod lists;
pub mod picture;
pub mod preview;
pub mod project;
pub mod route;
pub mod source;
pub mod target;
#[cfg(test)]
mod testing;
pub mod text;
pub mod video;
pub mod view;

use std::path::PathBuf;
use std::sync::Arc;

use lurq::core::effect::Effect as Watch;
use parties_core::{Engine, PlatformServices};
use parties_store::{Store, StoreError};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

use self::driver::Shared;
pub use self::driver::ThumbnailCounters;
pub use self::effect::{Effect, Outcome};
use self::limits::{EFFECT_QUEUE_CAPACITY, MAX_EFFECTS_IN_FLIGHT, STOP_POLL};
pub use self::project::project;
pub use self::route::{route, settle};
pub use self::source::{
    AudioData, ClientData, PartyData, SessionKey, SessionSource, Sources, VideoData,
};
use self::view::Owned;
pub use self::view::ViewState;
use crate::Command;
#[cfg(doc)]
use crate::ShellState;
use crate::l10n;
use crate::model::UpdateState;
use crate::view_model::ShellModel;

/// Which thread gives the view model its state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ApplyOn {
    /// The driver, on a thread of the runtime, as soon as something
    /// changed. lurq wakes the window by itself.
    #[default]
    Driver,
    /// The window's thread, in [`LiveCore::pump`]. The driver only calls
    /// [`LiveOptions::wake`].
    Pump,
}

/// What a host is told after every turn.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Puts a text on the clipboard.
pub type Clipboard = Arc<dyn Fn(&str) + Send + Sync>;

/// Closes the client and starts the update that is ready.
pub type RestartToUpdate = Arc<dyn Fn() + Send + Sync>;

/// Makes the window fill the screen it is on (`true`), or brings it back
/// to the place, the size and the state it had (`false`).
pub type FullScreen = Arc<dyn Fn(bool) + Send + Sync>;

/// Is shown every command of the user before it is routed, on the thread
/// it was sent from (the window's). It changes nothing of the command.
pub type Observer = Arc<dyn Fn(&Command) + Send + Sync>;

/// What the core asks the shell's file dialogs for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRequest {
    /// Files to attach to the message being written: any number.
    Attach,
    /// One picture, to become the user's profile picture.
    Picture,
    /// Where to save a file of a message. `name` is the name the file has
    /// in the party: text of another member, a suggestion for the dialog
    /// to show and nothing to build a path from.
    Save { name: String },
}

/// Asks the user for files, as a file dialog does, and returns the paths
/// they chose: none when they chose nothing. It is called on a thread that
/// may block for as long as the dialog is open.
pub type ChooseFiles = Arc<dyn Fn(&FileRequest) -> Vec<PathBuf> + Send + Sync>;

/// How a live core is set up.
#[derive(Clone, Default)]
pub struct LiveOptions {
    /// Which thread gives the view model its state.
    pub apply: ApplyOn,
    /// Called after every turn, from the thread the turn ran on. With
    /// [`ApplyOn::Pump`] it must make the window's thread call
    /// [`LiveCore::pump`].
    pub wake: Option<Wake>,
    /// Puts a text on the clipboard. The engine's platform has no clipboard
    /// yet; without this the "copy" commands do nothing.
    pub clipboard: Option<Clipboard>,
    /// Sees every command of the user before it is routed. It is how the
    /// shell answers the commands that are its own to carry out: the file
    /// dialogs, the logs folder, the capture of a shortcut, the switch
    /// that starts the client with the system. What it has to say
    /// afterwards it says with [`LiveCore::notice`].
    pub observe: Option<Observer>,
    /// Asks the user for files. The engine's platform has no file dialogs
    /// yet; without this nothing can be attached, saved or chosen as a
    /// picture.
    pub files: Option<ChooseFiles>,
    /// Told when the stream on show is to fill the screen, and when it is
    /// to go back into the window: by the user (the button of the stream,
    /// Escape), or because the stream ended, the user was moved, the room
    /// was left. Only when that changed, never twice the same. The window
    /// on the screen is the shell's; the view model already draws the
    /// stream alone ([`ShellModel::stream_fullscreen`]). Called inside a
    /// turn, from whichever thread ran it: it must not wait, and must not
    /// send a command. Without it the stream fills the window, at the
    /// size the window has.
    pub full_screen: Option<FullScreen>,
    /// Closes the client and starts the update that is ready
    /// ([`LiveCore::set_updates`]): the user pressed "Restart to update",
    /// and in a voice room they said a second time that they mean it. The
    /// window calls it for no other reason. Without it the button does
    /// nothing, and without an updater there is no button.
    pub restart_to_update: Option<RestartToUpdate>,
    /// The languages the system asks for, as tags ("de-AT"), best first:
    /// what the window is shown in until the user chooses another. With
    /// none it is English.
    pub languages: Vec<String>,
    /// The passkeys and the security keys of the system
    /// ([`authenticator`]). Without it a key cannot be kept in a passkey
    /// or on a hardware key, and the dialog that is asked for one says
    /// that this build has no way to.
    pub authenticator: Option<Arc<dyn authenticator::Authenticator>>,
    /// Hands the toolkit the textures of a hardware decoder that leaves
    /// its pictures on the graphics card ([`video`]). It takes raw
    /// handles, so it belongs to a host that may be `unsafe`. The default
    /// has watched streams come in memory.
    pub card: video::CardOpener,
}

impl core::fmt::Debug for LiveOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveOptions")
            .field("apply", &self.apply)
            .field("wake", &self.wake.is_some())
            .field("clipboard", &self.clipboard.is_some())
            .field("observe", &self.observe.is_some())
            .field("files", &self.files.is_some())
            .field("full_screen", &self.full_screen.is_some())
            .field("restart_to_update", &self.restart_to_update.is_some())
            .field("authenticator", &self.authenticator.is_some())
            .field("card", &self.card)
            .finish()
    }
}

/// Why a live core could not be started.
#[derive(Debug)]
pub enum LiveError {
    /// The client database could not be read.
    Store(StoreError),
    /// The runtime of the engine is shutting down.
    ShuttingDown,
}

impl core::fmt::Display for LiveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the client database could not be read: {error}"),
            Self::ShuttingDown => f.write_str("the runtime is shutting down"),
        }
    }
}

impl std::error::Error for LiveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::ShuttingDown => None,
        }
    }
}

/// A running live core: the view model it feeds, and the way to stop it.
///
/// The engine lives as long as the core runs. [`LiveCore::stop`] ends the
/// driver and gives the engine up, which closes its sessions.
pub struct LiveCore {
    shared: Arc<Shared>,
    model: ShellModel,
    permits: Arc<Semaphore>,
    tasks: Vec<JoinHandle<()>>,
    /// Watches the text of the composer for as long as the core lives.
    _typing: Watch,
    /// Watches the address field of the join dialog for as long as the
    /// core lives.
    _address: Watch,
}

impl core::fmt::Debug for LiveCore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveCore").finish_non_exhaustive()
    }
}

impl LiveCore {
    /// Starts a live core on the runtime this is called in: reads the
    /// client database, builds the view model with the first projection
    /// and starts the driver.
    ///
    /// `platform` is the one the engine was made with: the engine does not
    /// hand out its keystore, which a new identity needs.
    ///
    /// # Errors
    ///
    /// [`LiveError::Store`] when the client database cannot be read.
    pub async fn start(
        engine: Engine,
        platform: Arc<dyn PlatformServices>,
        options: LiveOptions,
    ) -> Result<Self, LiveError> {
        let keystore = Arc::clone(&platform);
        let client = engine
            .with_store(move |store| ClientData::load(store, keystore.keystore()))
            .await
            .ok_or(LiveError::ShuttingDown)?
            .map_err(LiveError::Store)?;
        // Before the first text is made.
        parties_l10n::set_language(l10n::choose(
            client.settings.app.language.as_deref(),
            &options.languages,
        ));
        let mut view = ViewState::new(
            client.identity.is_some(),
            &client.settings.account.display_name,
        );
        // The identity is on record and its key is not in the keystore:
        // the data was copied from another computer, or the system's
        // credential is gone. Its recovery phrase brings it back.
        // A key that is not at hand is brought back before anything else:
        // by its phrase, its passkey or its hardware key.
        if let Some(step) = client
            .identity
            .as_ref()
            .and_then(source::IdentityData::locked_step)
        {
            view.onboarding = Some(step);
        }
        // The first use of the engine's audio lists the devices; none is
        // opened for it.
        let audio = AudioData::of(&engine.audio().state(), 0.0);
        let sources = Sources {
            client,
            sessions: Vec::new(),
            microphone: None,
            audio,
            // Nothing was asked yet: the first turn tells the engine
            // whether Home is on show.
            reach: std::collections::BTreeMap::new(),
            kept: engine.picture_cache().usage(),
            diagnostics: Arc::default(),
            camera_preview: engine.video().camera_preview().borrow().clone(),
            // The engine is asked for its encoders when the driver
            // starts; what it finds comes as a turn of its own.
            encoders: None,
        };
        let first = project(&sources, &view, platform.now().unix_millis());
        let (effects, queue) = mpsc::channel(EFFECT_QUEUE_CAPACITY);
        let shared = Arc::new(Shared::new(
            engine,
            platform,
            options,
            view,
            sources,
            Owned::of(&first),
            effects,
        ));
        let model = ShellModel::with_handler(first, {
            let shared = Arc::clone(&shared);
            Arc::new(move |model: &ShellModel, command| shared.command(model, command))
        });
        let permits = Arc::new(Semaphore::new(MAX_EFFECTS_IN_FLIGHT));
        let tasks = vec![
            tokio::spawn(driver::run_effects(
                Arc::clone(&shared),
                model.clone(),
                queue,
                Arc::clone(&permits),
            )),
            tokio::spawn(driver::follow(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::follow_audio(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_chat(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_stream(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_camera(Arc::clone(&shared))),
            tokio::spawn(driver::keep_stills(Arc::clone(&shared))),
            tokio::spawn(driver::keep_pictures(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_thumbnails(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_camera_preview(
                Arc::clone(&shared),
                model.clone(),
            )),
            tokio::spawn(driver::follow_encoders(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_diagnostics(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_previews(Arc::clone(&shared))),
            tokio::spawn(driver::follow_queries(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::follow_kept(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::keep_lookup(Arc::clone(&shared), model.clone())),
        ];
        // The composer's text is the toolkit's: it changes without a
        // command. lurq runs this whenever it was written, on the thread
        // that wrote it; all it does is look at the clock.
        let typing = {
            let draft = model.draft_signal();
            let shared = Arc::clone(&shared);
            Watch::new(move || shared.typed(draft.with(String::is_empty)))
        };
        // So is the field of the join dialog, which the user types or
        // pastes a join code into and the shell puts a link from outside
        // into. lurq runs this
        // whenever the field was written, on the thread that wrote it; it
        // compares two texts and wakes the task that asks about the
        // address.
        let address = {
            let address = model.join_code_dialog_signal();
            let shared = Arc::clone(&shared);
            Watch::new(move || address.with(|text: &String| shared.address_typed(text)))
        };
        Ok(Self {
            shared,
            model,
            permits,
            tasks,
            _typing: typing,
            _address: address,
        })
    }

    /// The view model the core feeds. Its `dispatch` reaches the core.
    #[must_use]
    pub fn model(&self) -> ShellModel {
        self.model.clone()
    }

    /// Applies, on the calling thread, what changed since the last call.
    /// For a core started with [`ApplyOn::Pump`]: the window's thread calls
    /// this when [`LiveOptions::wake`] fired. It does nothing otherwise.
    pub fn pump(&self) {
        self.shared.pump(&self.model);
    }

    /// Push-to-talk: the key went down or up. The key is the shell's; this
    /// is what it calls. With voice activity as the input mode it changes
    /// nothing.
    pub fn set_talking(&self, talking: bool) {
        self.shared.set_talking(talking);
    }

    /// Shows a short notice: what the shell did outside the window (a file
    /// it saved), or with `failed` what it could not do (a folder it could
    /// not open). From any thread.
    pub fn notice(&self, failed: bool, text: &str) {
        self.shared.notice(&self.model, failed, text);
    }

    /// Whether somebody looks at the window: it is shown and has the
    /// focus. The shell says so when that changes. While nobody looks,
    /// what arrives in the chat on show is not marked as read. A core that
    /// is never told assumes that somebody always looks.
    pub fn set_attended(&self, attended: bool) {
        self.shared.set_attended(&self.model, attended);
    }

    /// Whether the window is on the screen: not hidden in the tray and
    /// not minimised, whether or not it has the focus. The shell says so
    /// when that changes. The saved parties are asked how they are only
    /// while Home is on show in a window that is on the screen: a window
    /// nobody can see asks nobody anything. A core that is never told
    /// assumes that the window is always on the screen.
    pub fn set_shown(&self, shown: bool) {
        self.shared.set_shown(&self.model, shown);
    }

    /// What the updater of the shell does or found, for the title bar and
    /// the App page. The shell says so whenever that changes, from any
    /// thread. A core that is never told has no updater, and the window
    /// says nothing about updates.
    pub fn set_updates(&self, state: UpdateState) {
        self.shared.set_updates(&self.model, state);
    }

    /// Says that the text the shell is putting into the address field of
    /// the join dialog is a link that was opened outside the window: in a
    /// browser, in a chat of another program, on the command line. The
    /// shell calls it with the join dialog open, right after it wrote the
    /// field.
    ///
    /// Such a link names a host its author chose. The window does not ask
    /// that host how it is, as it does for an address the user typed: no
    /// name is resolved and nothing is sent until the user presses
    /// "Continue" or writes something else into the field. Opening a link
    /// therefore tells nobody that this client exists or where it is.
    pub fn link_from_outside(&self, link: &str) {
        self.shared.outside_link(&self.model, link);
    }

    /// Runs `work` on the client database the engine owns, as
    /// `parties_core::Engine::with_store` does: for what the host keeps
    /// there itself, such as the place of its window. `None` once the core
    /// was stopped.
    pub async fn with_store<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> Option<R> {
        self.shared.engine()?.with_store(work).await
    }

    /// What became of the pictures of the streams on show, counted from
    /// the start of the core: how many were copied into a surface of the
    /// window, which is one copy each, how many were handed over as a
    /// texture of the graphics card, and how many could not be drawn.
    /// For a test and for a diagnostics view: a picture that is not on
    /// show is neither.
    #[must_use]
    pub fn picture_counters(&self) -> video::PictureCounters {
        self.shared.picture_counters()
    }

    /// What became of the small pictures of the share dialog, counted
    /// from the start of the core: how many the window was given, how
    /// many rounds over the listed sources ended, and how often the
    /// dialog asked again what there is to share. Nothing of it moves
    /// while the dialog is closed. For a test.
    #[must_use]
    pub fn thumbnail_counters(&self) -> ThumbnailCounters {
        self.shared.thumbnail_counters()
    }

    /// How many samples of the diagnostics the core has taken since it
    /// started. A sample is taken once a second while a diagnostics card
    /// or the overlay is on show, and none otherwise: the count then
    /// stands still, and so do the counts of what the engine samples for
    /// a diagnostics view (`parties_core::DiagnosticsControl`).
    #[must_use]
    pub fn diagnostics_samples(&self) -> u64 {
        self.shared.diagnostics_samples()
    }

    /// Whether every effect a command asked for has been run to its end.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.shared.nothing_owed()
    }

    /// Stops the core: what the sliders hold is saved, the effects that
    /// are under way are waited for, the driver ends, and the engine is
    /// given up, which closes its sessions. Commands sent to the view
    /// model afterwards do nothing.
    pub async fn stop(mut self) {
        // A slider writes its value without a command: the last value is
        // taken now.
        self.shared.flush(&self.model);
        let all = u32::try_from(MAX_EFFECTS_IN_FLIGHT).unwrap_or(u32::MAX);
        loop {
            // Nothing new starts while all permits are held; the queue is
            // empty when nothing waits to start either.
            let held = self.permits.acquire_many(all).await;
            if self.shared.nothing_owed() {
                let engine = self.shared.stop();
                drop(held);
                // The sessions end and the database is whole in its file
                // before the host goes on, which may be to end.
                if let Some(engine) = engine {
                    engine.close().await;
                }
                break;
            }
            drop(held);
            tokio::time::sleep(STOP_POLL).await;
        }
        for task in core::mem::take(&mut self.tasks) {
            let _ = task.await;
        }
    }
}

/// A core that is dropped without [`LiveCore::stop`] stops at once: what is
/// under way is given up, and the engine with it. The last picture of a
/// stream leaves the window with it.
impl Drop for LiveCore {
    fn drop(&mut self) {
        drop(self.shared.stop());
        for task in &self.tasks {
            task.abort();
        }
        self.model.set_stream_surfaces(Vec::new());
    }
}
