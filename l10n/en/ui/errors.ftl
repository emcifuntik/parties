### What went wrong, and what a party refused. Whole sentences.

# `address`, `[public]` and server.toml are names in a file: they stay.
error-no-join-codes = This party cannot make join codes yet: its host has not set the public address that a join code holds (`address` under `[public]` in server.toml).

# $party (String) - the name of the party
# $date (String) - a day: "14 Mar 2026"
disconnect-banned-until = You were banned from { $party } until { $date }.

# Follows one of the sentences above.
# $why (String) - what the moderator wrote, not translated
disconnect-reason = Reason: { $why }

# A sentence with the reason follows.
# $party (String) - the name of the party
disconnect-refused = Could not get back to { $party }.

# About a message. A sentence with the reason follows.
chat-error-upload = One of its files was not uploaded.

# In place of the picture of a stream.
# $codec (String) - a video format: "AV1"
cannot-decode = This device cannot decode { $codec } right now. The stream will switch.

# $codec (String) - a video format: "AV1"
still-cannot-decode = This device still cannot decode { $codec }, and the stream has not switched yet. It shows again when it does.

# What ended by itself. A sentence with the reason follows.
share-ended-screen = Your screen share ended.

share-ended-camera = Your camera was turned off.
music-ended = Your music stopped.

# Why a share or music ended.
ended-disconnected = The connection to the party was lost.

ended-by-party = The party ended it.
ended-source-closed = What played it was closed.

# Why the user is not in the voice room any more. What ended with it may
# follow, each in a sentence of its own.
# $room (String) - the name of the room
left-moved-to = You were moved to { $room }.

left-moved = You were moved to another room.
left-removed = You were taken out of the room.

# $room (String) - the name of a voice room
left-removed-from = You were taken out of { $room }.

left-deleted = The room was deleted.

# $room (String) - the name of a voice room
left-deleted-room = { $room } was deleted.

left-other-party = You joined a room in another party.

# Why a request did not succeed. These follow a sentence that says what was
# tried ("Could not create the channel."), so each is a sentence of its own.
# $permission (String) - the name of the permission: "Ban members"
error-permission = You need the permission "{ $permission }" for that.

error-rank = Your roles do not rank high enough for that.
error-not-allowed = You are not allowed to do that.
error-gone = It is not there any more.

# $when (String) - "in 4 s" or "now"
error-rate-limited = Too many requests. Try again { $when }.

error-value = The party did not accept that value.
error-conflict = It was changed in the meantime. Look again and retry.
error-limit = A limit of the party would be exceeded.
error-precondition = That is not possible right now.
error-unsupported = This party cannot do that yet.
error-internal = The party had a problem. Nothing was changed.
error-unreadable-answer = The party answered with something this version cannot read.
error-not-connected = You are not connected to the party.
error-connection-lost = The connection was lost before the party answered.
error-timed-out = The party did not answer in time.
error-busy = Too many requests are waiting. Try again in a moment.
error-too-long = That is too long to send.
error-too-much-asked = That asks for more than one request may.
error-aborted = The party stopped answering the request.

# Why a party did not let the user in.
refusal-key = The party did not accept your key.

refusal-needs-code = This party needs a join code.
refusal-approval = A moderator of the party has to let you in. Try again later.
refusal-banned = You are banned from this party.

# $date (String) - a day: "14 Mar 2026"
refusal-banned-until = You are banned from this party until { $date }.

refusal-full = The party is full.
refusal-sessions = You are connected to this party from too many devices.
refusal-identity = This party asks for a stronger identity than yours.
refusal-version = This party runs a version this client cannot talk to.
refusal-other = The party refused the sign-in.

# Why a party could not be reached.
connect-unknown-party = This party is not in your list any more.

connect-no-identity = You have no identity to sign in with yet.
connect-key-locked = Your hardware key has not been asked since Parties started. Restart Parties and unlock it.
connect-key-unreadable = Your key could not be read from this device's keystore.
connect-list-not-written = The list of your parties could not be written.
connect-address = The address in this join code does not lead anywhere.
connect-no-socket = This device could not open a connection.
connect-unreachable = Nothing answers at the address of this party.
connect-key-changed = The party presented another key than the one you trust.
connect-code-contradicts = This join code names another key than the one you trust for the party at this address.
connect-handshake = The party did not complete the sign-in.
connect-password-check = The party's password check could not be done.
connect-too-many = You are connected to as many parties as this client holds at once.
connect-already = You are already connected to this party.
connect-closing = The client is closing.

# How a connection to a party ended.
# $party (String) - the name of a party
disconnect-local = Disconnected from { $party }.

# $party (String) - the name of a party
disconnect-kicked = You were removed from { $party }.

# $party (String) - the name of a party
disconnect-banned = You were banned from { $party }.

# $party (String) - the name of a party
disconnect-left = You left { $party }.

# $party (String) - the name of a party
disconnect-other = { $party } ended your membership.

# $party (String) - the name of a party
disconnect-replaced = { $party } was opened on another device with this session.

# $party (String) - the name of a party
disconnect-shutdown = { $party } shut down.

# $party (String) - the name of a party
disconnect-closed = { $party } closed the connection.

# $party (String) - the name of a party
disconnect-key-changed = { $party } presented another key than the one you trust.

# $party (String) - the name of a party
disconnect-protocol = { $party } speaks a protocol this client cannot follow.

# $party (String) - the name of a party
disconnect-flapping = The connection to { $party } keeps dropping. Try again later.

# $party (String) - the name of a party
disconnect-failed = The connection to { $party } failed.

# What is wrong with a recovery phrase.
phrase-word-count = A recovery phrase has 12 words.

# $position (Number) - the place of the word in the phrase, from 1
phrase-unknown-word = Word { $position } is not a word of a recovery phrase. Check its spelling.

phrase-checksum = These words do not make a key. Check their order and spelling.

# The user closed the dialog of the system that asked for a key.
key-cancelled-create = Cancelled. No identity was made.

key-cancelled-restore = Cancelled. Nothing was restored.
key-cancelled-unlock = Cancelled. Your key is still locked.
key-cancelled-add = Cancelled. No key was added.
key-cancelled-reveal = Cancelled. The recovery phrase was not shown.

# The name a new key gets until the user gives it another.
key-label-passkey = Passkey

key-label-hardware = Hardware key
no-phrase-device = There is no recovery phrase on this device for your key.
no-phrase-hardware = A key on a hardware key has no recovery phrase. Add a second key as a spare.
remove-key-last = This is your only key: it cannot be removed. "Use another identity" removes the identity.
remove-key-primary = This is the key you sign in with on this device: it cannot be removed here.
remove-key-unknown = This key is not one of your keys any more.
store-text = That text cannot be kept: it is empty, too long or has a character that is not allowed.
store-keystore = This device's keystore refused.
store-key-exists = This key is already your identity on this device.
store-failed = It could not be saved on this device.

# What is wrong with a text the user wrote.
text-empty = There is nothing to send.

# $chars (Number) - how many characters it has
# $most (Number) - how many it may have
text-too-long = That is { $chars } characters; this party takes { $most } at most.

# $lines (Number) - how many lines it has
# $most (Number) - how many it may have
text-too-many-lines = That is { $lines } lines; this party takes { $most } at most.

text-forbidden = It has a character that is not allowed.
text-not-an-emoji = That is not an emoji.
text-not-a-media-type = The kind of the file is not one a party knows.
chat-error-attachments = A message takes ten files at most.
chat-error-mentions = A message mentions fifty members and roles at most.
chat-error-no-chat = This channel has no chat.
chat-error-not-open = The chat is not open any more.
chat-error-no-message = The message is not there any more.
chat-error-no-upload = One of its files is not there any more.

# $when (String) - "in 4 s" or "now"
chat-error-slow-mode = This channel is in slow mode. You can write again { $when }.

chat-error-unsent = Too many of your messages here were not delivered. Send them again or delete them first.
chat-error-busy = The chat is still loading. Try again in a moment.

# $when (String) - "in 4 s" or "now"
chat-error-too-fast = You are writing too fast. You can write again { $when }.

chat-error-timeout = You are in a timeout and cannot write until it ends.
chat-error-channel = You are not allowed to write in this channel.
chat-error-message = The message is too long, or holds something the party does not accept.
transfer-too-many = Too many files are on their way already.
transfer-name = The name of the file cannot be used.

# $size (String) - the size of the file: "4.2 MB"
# $most (String) - the largest size the user may upload: "2.0 MB"
transfer-too-large = The file has { $size }; you may upload { $most } at most here.

transfer-io = The file could not be read or written on this device.
transfer-changed = The file changed while it was uploaded.
transfer-path-in-use = Another file is being saved to that place right now.
transfer-bad = This file cannot be downloaded.
transfer-not-the-file = What the party sent is not the file. Nothing was kept.
transfer-cut-short = The party ended the transfer before the file was whole.
transfer-stalled = Nothing moved for too long.
transfer-disconnected = The connection to the party ended.
picture-not-made = The picture could not be made into a profile picture.
picture-too-large = The picture is too large to be kept.

# A limit of the roles stops a stream.
limit-height = The picture does not fit the size your roles allow.

limit-bitrate = Your roles allow too low a bitrate to share anything.
limit-frame-rate = Your roles allow no frame rate to share with.
limit-streams = Your roles do not allow another stream.
limit-music = Your roles allow too low a bitrate for music.
limit-other = A limit of your roles leaves nothing to share.

# Why something could not be captured.
capture-closed = What was shared is not there any more.

capture-device-lost = The capture device was lost.
capture-unavailable = It cannot be captured on this device.
capture-refused = The system did not start the capture.

# A capture that ran.
capture-broken-off = The system ended the capture.
capture-failed = It could not be captured.

# On a Mac: the path is the one of its System Settings.
capture-not-allowed-mac = Parties may not record the screen. Allow it in System Settings, under Privacy & Security, Screen & System Audio Recording, then start Parties again.

# As above, for a camera, which needs no new start.
camera-not-allowed-mac = Parties may not use the camera. Allow it in System Settings, under Privacy & Security, Camera.

# The user ended the share with a control of the system: the menu bar of a Mac.
capture-stopped = You stopped sharing in the menu bar.

camera-preview-gone = The camera is not there any more. The preview has stopped.
camera-preview-failed = The camera could not be opened. Another app may be using it.
video-error-no-room = Join a voice room first.
video-error-busy = It is still starting or stopping. Try again in a moment.
video-error-not-sharing = It is not shared any more.
video-error-one-more = Your roles in this party do not allow one more.
video-error-pipeline = The video could not be started on this device.
video-error-stopped = It ended before it had started.
video-error-stream-ended = The stream has ended.
video-error-own-stream = That is your own stream.
video-error-too-many = You watch as many streams as this client shows at once.
sound-error-no-capture = This device cannot capture what it plays.
sound-error-capture = The system did not start the capture of the sound.
sound-error-refused = The party did not take it.
sound-error-encoder = The sound could not be encoded on this device.

# $party (String) - the name of the party
failed-remove-key = Could not remove the key from { $party }.

picture-file-unknown = That file is not a picture this client can read.

# What is wrong with a join code the user typed or pasted.
code-other-start = This does not start as a join code does. It was mistyped, or made by a newer version of Parties.

code-an-address = This looks like an address. A party is added with a join code, which holds its address: ask a member for one.
code-damaged = This join code is damaged. Ask for a new one.
code-no-link = This is not a complete join link.

# $device (String) - the name of the device the user chose
microphone-fell-back = { $device } is not there. The default microphone is used instead.

# $device (String) - the name of the device the user chose
speakers-fell-back = { $device } is not there. The default speakers are used instead.

microphone-unusable = The microphone cannot be used.

# The privacy settings of the system do not let the app hear the microphone.
microphone-not-allowed = Parties may not use the microphone. Allow it in the privacy settings of your system.

# The same on a Mac: the path is the one of its System Settings.
microphone-not-allowed-mac = Parties may not use the microphone. Allow it in System Settings, under Privacy & Security, Microphone.
speakers-unusable = The speakers cannot be used.
microphone-not-listed = The microphone could not be listed.
speakers-not-listed = The speakers could not be listed.

# On a phone: neither the voices nor the microphone work for now. Often it is a telephone call or another app, but it can
# also be a phone that is locked or a headset that is just being connected, so the text must not name a cause. The app
# tries again until it works.
sound-interrupted = The sound is paused. Parties keeps trying to bring it back.

# On a phone, while the others are heard: the phone does not let the app use the microphone for now. As above, no cause.
# Shown until the microphone is back.
microphone-paused = Your microphone is off for now, and nobody hears you. Parties keeps trying to turn it on.

# A sentence with the reason follows.
# $party (String) - the name of the party
connect-failed = Could not connect to { $party }.

failed-load-members = Could not load the members.
failed-load-codes = Could not load the join codes.
failed-load-bans = Could not load the bans.
failed-load-audit = Could not load the audit log.
name-not-usable = That name cannot be used: it is too long or has a character that is not allowed.
key-not-derived = The key could not be derived.
key-already-added = This key is already one of your keys.
key-bad-credential = The credential has an id this app cannot keep.

# What could not be done. A sentence with the reason follows each of these,
# so each is a sentence of its own.
failed-load-older = Could not load older messages.

failed-go-newest = Could not go to the newest messages.
failed-send-again = Could not send the message again.
failed-delete-message = Could not delete the message.
failed-react = Could not react to the message.
failed-pin = Could not pin the message.
failed-unpin = Could not unpin the message.

# The name of the key a device made, until the user gives it another.
key-label-device = This device

no-identity-here = There is no identity on this device.
phrase-of-another-key = This phrase is of another key, not of your identity. Check the words, or use another identity.

# $party (String) - the name of a party
remove-key-connect-first = Connect to { $party } first: it takes this key, and has to be told to stop.

trust-too-late = The party is not waiting for an answer any more. Try again.
failed-join-room = Could not join the room.
failed-leave-room = Could not leave the room.
failed-mute-you = Could not mute you.
failed-unmute-you = Could not unmute you.
failed-deafen-you = Could not deafen you.
failed-undeafen-you = Could not undeafen you.
volume-member-failed = The volume of this member could not be changed.
mute-member-failed = This member could not be muted for you.
volume-stream-failed = The volume of this stream could not be changed.
mute-stream-failed = This stream could not be muted for you.
volume-music-failed = The volume of this music could not be changed.
mute-music-failed = This music could not be muted for you.
key-hardware-added = Hardware key added
failed-share-screen = Could not share your screen.
failed-share-window = Could not share the active window.
failed-turn-on-camera = Could not turn on your camera.
failed-share-music = Could not share music.
failed-stop-music = Could not stop the music.
failed-stop-screen = Could not stop sharing your screen.
failed-turn-off-camera = Could not turn off your camera.
failed-change-join-policy = Could not change who can join.
failed-change-join-channel = Could not change where the party says who joined.
failed-change-codes-per-member = Could not change how many codes a member may hold.
failed-change-room-limit = Could not change how many people fit the room.

# $width (Number) - pixels
# $height (Number) - pixels
# $most (Number) - the most pixels a side of a picture may have
picture-file-too-many-pixels = That picture is too large: { $width } by { $height } pixels. The most is { $most } a side.

picture-file-unreadable = That file could not be read.
picture-file-too-large = That file is too large for a picture.
picture-not-small-enough = The picture could not be made small enough.
code-too-long = This is longer than a join code.

# $position (Number) - which character of the code it is, from 1
code-character = Character { $position } cannot be part of a join code.

code-paste-whole = Paste a whole join code first.
member-unnamed = this member

# $role (String) - the name of the role
failed-delete-role = Could not delete the role { $role }.

# $role (String) - the name of a role
failed-save-role = Could not save the role { $role }.

failed-save-party-profile = Could not change the party's profile.
failed-save-channel = Could not save the channel.
failed-save-overrides = Could not change the overrides of the channel.

# $role (String) - the name of a role
failed-move-role = Could not move the role { $role }.

failed-create-role = Could not create a role.

# $role (String) - the name of a role
# $name (String) - the name of a member
failed-take-role = Could not take the role { $role } from { $name }.

# $name (String) - the name of a member
failed-mute-member = Could not mute { $name }.

# $name (String) - the name of a member
failed-unmute-member = Could not unmute { $name }.

# Taking a member to another voice room. One of the three after it, or a
# general reason, may follow in a sentence of its own.
# $name (String) - the name of a member
failed-move-member = Could not move { $name }.

# "They" is the member, "you" the one who moves them.
move-refused-they = They cannot enter that room.
move-refused-you = You cannot enter that room.
move-refused-left = They are no longer in a voice room.

failed-revoke-code = Could not revoke the join code.
failed-unban = Could not lift the ban.
failed-load-messages = Could not load the messages.
failed-change-message = Could not change the message.
failed-go-to-message = Could not go to the message.
failed-list-pinned = Could not list the pinned messages.
failed-search-channel = Could not search the channel.

# $party (String) - the name of a party
failed-change-own-name = Could not change your name in { $party }.

# $name (String) - the name of a member
failed-change-nickname = Could not change the nickname of { $name }.

failed-move-room = Could not move the room.
failed-move-channel = Could not move the channel.
failed-create-room = Could not create the room.
failed-create-channel = Could not create the channel.
failed-rename-room = Could not rename the room.
failed-rename-channel = Could not rename the channel.

# $name (String) - the name of a member
failed-kick = Could not kick { $name }.

# $name (String) - the name of a member
failed-ban = Could not ban { $name }.

failed-delete-room = Could not delete the room.
failed-delete-channel = Could not delete the channel.
failed-create-code = Could not create a join code.
failed-load-statistics = Could not load the statistics.
failed-change-name-here = Could not change your name here.
failed-change-status = Could not change your status.
failed-change-name = Could not change your name.

# $role (String) - the name of a role
# $name (String) - the name of a member
failed-give-role = Could not give the role { $role } to { $name }.

# $party (String) - the name of a party
connect-failed-other-key = Could not connect to { $party }. Its key is not the one this device trusts.

# $party (String) - the name of a party
connect-failed-needs-code = Could not connect to { $party }. This party needs a join code.

# $party (String) - the name of a party
failed-leave-party = Could not leave { $party }.

failed-watch = Could not watch the stream.
stream-own-not-drawn = Your share runs, but its picture cannot be shown here.
stream-not-drawn = This stream arrives, but its pictures cannot be shown.
too-busy = Too much is going on. Try again in a moment.
already-sharing-music = You are sharing music already.
already-camera-on = Your camera is on already.
# The shortcut that shares the active window was pressed in Parties itself,
# or on the desktop.
no-active-window = There is no window to share here. Go to the window you want to share and press the shortcut there.
already-sharing-screen = You are sharing your screen already.
