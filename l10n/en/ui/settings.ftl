### The settings of the client.

# $limit (Number) - the bitrate the roles of the user allow
# $height (Number) - the height of the picture they allow, in lines
# $asked (Number) - the bitrate that is set
video-bitrate-over-height = Your roles allow { $limit } Mbps and { $height }p; you asked for { $asked } Mbps.

# $limit (Number) - the bitrate the roles of the user allow
# $asked (Number) - the bitrate that is set
video-bitrate-over = Your roles allow { $limit } Mbps; you asked for { $asked } Mbps.

# The line under the title of each page.
settings-voice-summary = Choose your devices and how your voice is picked up.

settings-appearance-summary = Pick the light behind the glass. It sets the backdrop and the accent everywhere in the app.
settings-app-summary = How Parties behaves on this computer.
settings-video-summary = Camera and screen share defaults. You can still change them each time you start sharing.
settings-hotkeys-summary = Shortcuts for the things you do mid-conversation. Click a shortcut to change it.
settings-profile-summary = Your picture and name. They follow you to every party you join.
settings-keys-summary = Your identity is a key, not a password. Manage the keys that sign you in.
settings-storage-summary = What Parties keeps on this computer, and how much room it may take.
settings-title = Settings

# The colour of the light behind the window. A heading.
settings-light = Light

settings-light-hint = Eight to choose from. Night is the one you start with.
settings-reduce-transparency = Reduce transparency
settings-reduce-transparency-hint = Solid panels instead of blurred glass. Easier to read and lighter on the graphics card.

# The look of the panels. A heading.
settings-glass = Glass

settings-reduce-motion = Reduce motion
settings-reduce-motion-hint = Things fade instead of sliding and growing. On whenever your system asks for it.
settings-motion = Motion
settings-chat-images = Show images in chat
settings-chat-images-hint = Pictures load and show by themselves. Off, an image stays a file until you ask to see it.
settings-chat = Chat
profile-picture = Picture
profile-change-picture = Change picture
profile-picture-hint = Stored on this device. A party asks for it only when it has changed.
profile-no-picture = No picture. Parties show your initials.

# The user has another name in this party.
profile-nickname = Nickname

profile-display-name = Display name
profile-name-placeholder = Your name
profile-rename-tip = Tip: double-click your own name anywhere in the app to rename yourself.
profile-party-names = Names in your parties
profile-name = Name
keys-fingerprint = Fingerprint

# Where the key is kept.
keys-storage = Storage

keys-show-phrase = Show recovery phrase
keys-identity = Your identity
keys-identity-hint = Each party knows you by your key. This is its fingerprint: compare it with a friend to check it is really you.
keys-use-another = Use another identity
keys-add-passkey = Add a passkey
keys-add-hardware = Add a hardware key
keys-keep-two = Keep at least two keys or a recovery phrase. Losing your only key locks you out.
keys-title = Your keys
keys-hint = Any of these keys signs you in. A new key is linked to each party the next time you connect.
app-sounds = Sounds
app-sounds-hint = What you hear when others do something.
# The sound is "Off", chosen in a list of the same card.
app-sounds-off = The sound is off, so nothing plays. Choose one below.
app-sounds-do-not-disturb = Do not disturb is on: you hear only what you do yourself.
app-notifications = Notifications
app-notifications-hint = Your system shows these while Parties is in the background.
app-notifications-do-not-disturb = Do not disturb is on: no notifications are shown.
app-sound = Sound
app-sound-hint = Also plays when you mute or join a room.
app-sound-volume = Sound volume
app-sound-volume-hint = How loud the sounds play.
app-check-now = Check now
app-updates = Updates

# Which releases the user gets: stable or beta.
app-update-channel = Channel

app-update-channel-hint = Beta gets features earlier.

# In the place of the hint of "Channel" while the user tries a feature.
# "Stable" and "Beta" are the names of the two channels.
# $feature (String) - its name, as it is on the feed: new-mixer
app-update-channel-feature = You get the feature { $feature } instead of Stable or Beta. Choose either of them to go back.

# In the place of the hint of "Channel", once, after the feature the user
# had was taken off the feed.
# $feature (String) - its name, as it was on the feed: new-mixer
# $channel (String) - the channel the user gets now: Stable
app-update-channel-removed = The feature { $feature } was removed. You get { $channel } again.

# A button, and the title of the dialog it opens: the test builds the user
# can try.
features-open = Features
features-title = Features

# "Stable" and "Beta" are the names of the two channels.
features-hint = Each one is a test build of something new. To go back later, choose Stable or Beta.
features-looking = Looking for features
features-none = There are no features to try right now.
features-none-hint = When there is one, you find it here.
features-failed = The features could not be loaded.
features-failed-hint = Check your connection and try again.

# Follows the version of a feature on the same line.
# $when (String) - how long ago it was published: 3 hours ago
features-row-when = { " " }· { $when }

# A feature of the dialog, for a screen reader.
# $feature (String) - its name, as it is on the feed: new-mixer
# $version (String) - a version number: 2.1.0
# $when (String) - how long ago it was published: 3 hours ago
features-row-name = { $feature }, version { $version }, published { $when }

# $version (String) - a version number: 2.1.0
app-version = Version { $version }

app-start-up = Start-up and window
app-diagnostics = Diagnostics
app-logs = Logs
app-logs-hint = Attach them to a bug report.
app-open-logs = Open logs folder

# The card of the language: drawn once there is a translation.
app-language = Language
app-language-name = Interface language
app-language-hint = What the buttons and texts are written in.
# The first choice of the list: the language of Windows, if there is one.
app-language-system = Same as the system

# The version and the protocol, a value beside it.
app-build = Build

app-build-hint = Include it when you report a problem.
hotkeys-title = Shortcuts
hotkeys-reset = Reset to defaults

# In the field of a shortcut that waits for the keys.
hotkeys-press-keys = Press keys

hotkeys-add = Add shortcut

# Esc is a key.
hotkeys-cancel-hint = Esc to cancel

hotkeys-not-set = Not set

# $keys (String) - a shortcut: "Ctrl + Shift + M"
# $action (String) - what it does, as its title says it: "Toggle mute"
hotkeys-taken = { $keys } is already taken by another app, so { $action } may not work in the background.

# Above the shortcuts, with the button after it. "Input Monitoring" is a
# page of the settings of macOS, under its name there.
hotkeys-held-back-mac = Shortcuts work only while Parties is in front. To use them in other apps, allow Parties under Input Monitoring in System Settings.
hotkeys-allow = Allow

# Two buttons follow, with the titles of the two actions.
# $keys (String) - a shortcut: "Ctrl + Shift + M"
# $action (String) - what it does so far, as its title says it: "Toggle mute"
hotkeys-clash = { $keys } is the shortcut of { $action }. Which keeps it?

storage-clear = Clear
storage-encrypted = Encrypted with a key each party gives when you enter. Without the party they cannot be read.
storage-pictures = Picture cache
storage-pictures-hint = Profile pictures and chat images you have seen, kept so they show at once next time.
storage-keep = Keep up to
storage-keep-hint = When full, the pictures you have not seen for the longest go first.
storage-in-use = In use

# What the bitrate is: the average of the stream.
# $limit (Number) - the bitrate the roles of the user allow
# $height (Number) - the height of the picture they allow, in lines
video-bitrate-limit-height = Average. Your roles allow up to { $limit } Mbps and { $height }p.

# $limit (Number) - the bitrate the roles of the user allow
video-bitrate-limit = Average. Your roles allow up to { $limit } Mbps.

# $height (Number) - the height of the picture the roles of the user allow, in lines
video-height-limit = Average. Your roles allow pictures up to { $height }p.

video-bitrate-average = Average. Lowered automatically on a weak connection.

# $mbps (Number) - the bitrate that is set
# $limit (Number) - the bitrate the roles of the user allow
video-bitrate-set = { $mbps } Mbps set, { $limit } Mbps sent

video-preview-starting = Starting the camera
video-stop-preview = Stop preview
video-preview-off = Preview is off
video-start-preview = Start preview
video-camera = Camera
video-camera-hint = Your camera is sent to the room only while it is on. Changes apply right away, even mid-call.
video-codec = Preferred codec
video-encoder = Encoder
video-encoder-hint = Detected on this computer. Falls back to software when busy.
video-bitrate = Bitrate
video-share-audio = Share audio by default
video-share-audio-hint = Send the sound of the shared window or screen.
video-sharing-title = Screen sharing defaults

# Beside "Input level" while the user is heard.
voice-detected = Voice detected

voice-input-level = Input level
voice-sensitivity = Sensitivity
voice-sensitivity-hint = Anything quieter than this is not sent.
voice-input-device = Input device
voice-input-mode = Input mode
voice-noise-suppression = Noise suppression
voice-noise-suppression-hint = Removes keyboard and background noise. May cut whispers and music.
voice-echo-cancellation = Echo cancellation
voice-echo-cancellation-hint = Keeps your speakers from leaking back into the microphone.
voice-automatic-gain = Automatic gain
voice-automatic-gain-hint = Evens out the volume of quiet and loud speech.
voice-test-microphone = Test microphone
voice-stop-test = Stop test
voice-test-headphones = You hear your microphone. Use headphones.

# What the user says to others. A heading.
voice-input = Input

voice-output = Output
voice-test-output = Test output

# On the button while the test sound plays.
voice-test-playing = Playing

voice-output-device = Output device
voice-output-volume = Output volume

# In the field of the input device.
voice-no-microphone = No microphone

# In the same field, when the system does not let the app hear a microphone.
voice-microphone-not-allowed = Microphone not allowed

# In the field of the camera.
video-no-camera = No camera

# In the field of the video encoder.
video-looking-for-encoder = Checking this computer

video-no-encoder = No encoder was found
storage-nothing-kept = Nothing kept right now
storage-not-kept = Pictures are not kept on this computer

# The colours of the light behind the window.
light-night = Night

light-ember = Ember
light-smoke = Smoke
light-ocean = Ocean
light-dusk = Dusk
light-rose = Rose
light-honey = Honey
light-moss = Moss

# What a shortcut does.
hotkey-push-to-talk = Push to talk

hotkey-toggle-mute = Toggle mute
hotkey-toggle-deafen = Toggle deafen
hotkey-toggle-share = Start or stop screen share
hotkey-share-window = Share the active window
hotkey-toggle-camera = Toggle camera
hotkey-diagnostics = Show diagnostics overlay
hotkey-push-to-mute = Push to mute
hotkey-push-to-talk-hint = Hold to talk when the input mode is push to talk.
hotkey-toggle-mute-hint = Mute or restore your microphone.
hotkey-toggle-deafen-hint = Silence everything you hear, and your microphone.
hotkey-toggle-share-hint = Opens the share picker, or ends your share.
hotkey-share-window-hint = Shares the window you are in at once, with the settings you used last. Press again to stop.
hotkey-toggle-camera-hint = Turn your camera on or off.
hotkey-diagnostics-hint = Traffic, packet loss and freezes on top of Parties.
hotkey-push-to-mute-hint = Hold to mute when the input mode is voice activity.

# The two groups of pages in the settings, as headings.
settings-group-you = You

settings-group-app = App

# The pages of the settings, in the list on the left.
settings-page-profile = Profile

settings-page-keys = Keys
settings-page-voice = Voice and audio
settings-page-video = Video and sharing
settings-page-hotkeys = Hotkeys
settings-page-app = App and notifications
settings-page-appearance = Appearance
settings-page-storage = Storage
voice-activity = Voice activity
voice-push-to-talk = Push to talk
voice-activity-hint = Transmits when you speak.
voice-push-to-talk-hint = Transmits while you hold a key.

# One of four choices side by side. Tight.
video-codec-automatic = Automatic
video-codec-automatic-hint = Automatic picks the best one everyone can decode.
video-codec-chosen-hint = Used when everyone in the room can decode it; H.264 otherwise.
app-channel-stable = Stable
app-channel-beta = Beta
update-checking = Looking for updates.
update-none = This is the newest version.

# $version (String) - a version number: 2.1.0
update-held-back = Version { $version } is being released in steps and has not reached this computer yet.

# $version (String) - a version number: 2.1.0
update-downloading = Downloading version { $version }.

# $version (String) - a version number: 2.1.0
update-installs = Version { $version } is ready. Parties restarts to install it.

# The version of the channel is older than the one that wrote the data of
# this installation.
# $version (String) - a version number: 2.1.0
update-data-too-new = Version { $version } cannot open your data, because a newer version has changed it. It is not installed, and Parties stays as it is.

update-failed = Updates could not be checked. Parties tries again later.
# The events that have a sound and a notification of the system, each with a
# switch of its own.
app-event-mentions = Mentions
app-event-streams = A stream started
app-event-streams-hint = Someone in your room shares a screen or a camera.
app-sound-mentions-hint = When someone @mentions you in a chat you are not looking at.
app-sound-room = Someone joins or leaves your room
app-sound-room-hint = One sound for joining, another for leaving.
app-notice-mentions-hint = When someone @mentions you.
app-notice-room = Someone joins your room
app-notice-room-hint = Says who it is and which room.
app-notice-own-stream = Your own stream lags
app-notice-own-stream-hint = When your computer can't keep up, for example in a game.

# What a screen reader calls the two switches of an event.
# $event (String) - the title of the switch: Mentions
app-switch-of-sound = { $event }, sound

# $event (String) - the title of the switch: Mentions
app-switch-of-notification = { $event }, notification

app-start-with-system = Start with the system
app-start-minimised = Start minimised
app-close-to-tray = Close to tray
# On a Mac the icon is in the menu bar.
app-close-to-tray-mac = Close to menu bar
app-overlay = Show overlay
app-start-with-system-hint = Open Parties when you sign in.
app-start-minimised-hint = Open straight to the tray.
# On a Mac the icon is in the menu bar.
app-start-minimised-hint-mac = Open straight to the menu bar.
app-close-to-tray-hint = Closing the window keeps you in voice.
app-overlay-hint = Traffic, packet loss and freezes, live.
app-crash-reports = Send crash reports
app-crash-reports-hint = When Parties crashes or a part of it fails, it sends what it was doing in the program: the version, the system, the graphics card and the place in the code. Never messages, names or addresses.

# The sounds to choose from.
app-sound-chime = Soft chime

app-sound-off = Off

# How many unused join codes a member may have.
# $count (Number) - the codes
codes-count = { $count ->
    [one] 1 code
   *[other] { $count } codes
}

# In place of a device: the one the system uses.
voice-system-default = System default

# A sentence with the reason follows each of these.
picture-not-saved = The picture was not saved.

picture-not-removed = The picture was not removed.
party-picture-not-saved = The party's picture was not changed.
party-picture-not-removed = The party's picture was not removed.

# $width (Number) - in pixels
# $height (Number) - in pixels
video-camera-size = { $width } × { $height } ({ $height }p)

# In a list of frame rates.
# $fps (Number) - pictures a second
# $allowed (Number) - the most the roles of the user allow
video-fps-limited = { $fps } fps (your roles allow { $allowed })

# How large a screen is shared, next to what it is.
share-scale-source = Source

share-scale-three-quarters = Three quarters
share-scale-half = Half
share-scale-quarter = Quarter
codes-no-limit = No limit
camera-in-use-in-room = Your camera is on in a room. Turn it off there to preview it here.
camera-not-found = No camera was found.
picture-saved = Picture saved
picture-saved-but-one = Picture saved. One party did not take it; it gets it when you next connect.

# $count (Number) - the parties that did not take it, at least two
picture-saved-but = Picture saved. { $count } parties did not take it; they get it when you next connect.

picture-removed = Picture removed
party-picture-saved = Party picture saved
party-picture-removed = Party picture removed

# $count (Number) - pictures
# $size (String) - the room they take: "38.2 MB"
storage-pictures-kept = { $count ->
    [one] { $size } in 1 picture
   *[other] { $size } in { $count } pictures
}
