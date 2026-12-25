### Sharing a screen, a camera or music, and watching one.

# Under "No camera found on this computer".
camera-connect-one = Connect one, then look again.

share-resolution = Resolution
share-frame-rate = Frame rate

# The title of the dialog that turns the camera on.
camera-title = Turn on your camera

# $room (String) - the name of a voice room
camera-everyone-sees = Everyone in { $room } will see it.

# A button.
camera-start = Start camera

music-looking = Looking for what plays sound
music-nothing-found = Nothing to share was found
music-title = Share music

# $room (String) - the name of a voice room
music-everyone-hears = Everyone in { $room } will hear it.

music-without-voices = Your microphone and the voices of the room are not part of it.

# A button.
music-start = Share music

# A button that stops the music the user shares.
music-stop = Stop

music-sharing-muted = Sharing music, muted for you
music-sharing = Sharing music

# The title of the window of a stream that was popped out: the taskbar shows it.
pop-out-title = Parties stream

# On a stream. Tight: the words around the number go first where there is no room.
# $count (Number) - the people who watch the stream
room-watching = { $count } watching

# The streams of a room, as the line under its name lists them.
# $count (Number) - the screens that are shared
room-live-screens = { $count ->
    [one] 1 screen
   *[other] { $count } screens
}

# $count (Number) - the cameras that are on
room-live-cameras = { $count ->
    [one] 1 camera
   *[other] { $count } cameras
}

# $count (Number) - the people who share music
room-live-music = { $count ->
    [one] 1 music stream
   *[other] { $count } music streams
}

# $streams (String) - a list made of the three messages above: "2 screens and 1 camera"
room-live = { $streams } live

# On the user's own camera. Tight: the words around the number go first where there is no room.
# $count (Number) - the people who see the camera
room-visible-to = { $count ->
    [one] Visible to 1 person
   *[other] Visible to { $count } people
}

# The place in the middle of the bar that hides a pointer resting in it. One short line.
stream-parking-slot = Cursor parking slot

room-speaking = Speaking
room-muted = Muted

# Hears nothing and says nothing.
room-deafened = Deafened

room-rename-hint = Double-click your name to rename
room-listening = Listening

# What somebody in the room does, under their name.
room-sharing-screen = Sharing a screen

room-camera-on = Camera is on
room-sharing-music = Sharing music

# A button: open the stream.
room-watch = Watch

room-camera = Camera

# On the user's own camera in a grid of streams.
room-your-camera = Your camera

share-nothing-of-kind = Nothing of this kind to share.

# A still: one picture of the stream.
# $room (String) - the name of a voice room
share-still = Members who can join { $room } see a still of it until they open it.

share-start = Start sharing
share-title = Share your screen

# $room (String) - the name of a voice room
share-everyone-sees = Pick what everyone in { $room } will see. Only what you select is shared.

share-codec = Codec
share-audio = Share audio
stream-own-window = This stream is in its own window
stream-own-window-hint = It stays on top of your other windows.
stream-bring-back = Bring it back

# On a small picture under the stream the user watches: which of the streams
# of the room they watch now, here or in a window of its own.
strip-watching = Watching
strip-own-window = In its own window

# $count (Number) - the screens of this computer
share-screens-count = { $count ->
    [0] No screens
    [one] 1 screen
   *[other] { $count } screens
}

# $count (Number) - the windows that are open on this computer
share-windows-count = { $count ->
    [0] No windows
    [one] 1 window open
   *[other] { $count } windows open
}

camera-looking = Looking for cameras
camera-none = No camera found on this computer

# The two tabs of the dialog: what can be shared.
share-tab-screens = Screens

share-tab-windows = Windows

# Under the main screen of the computer.
# $width (Number) - pixels
# $height (Number) - pixels
share-screen-main = { $width } × { $height }, main

# Under a test picture that can be shared.
# $width (Number) - pixels
# $height (Number) - pixels
# $fps (Number) - pictures a second
share-pattern = { $width } × { $height }, { $fps } fps

# What can be shared as music.
music-everything = Everything this computer plays

music-unnamed = An application

# Whose sound goes with a share.
share-sound-everything = Everything on this computer

share-sound-window = This window only
