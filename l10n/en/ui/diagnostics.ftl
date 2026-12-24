### The numbers about voice and streams. Words of a trade: use the ones a
### programmer of your language uses. Most stand in narrow columns.

diagnostics-title = Diagnostics

# The voices of other people that arrive.
diagnostics-voices = Voices

# The columns of the table of voices: numbers under them. Very tight, about 9 letters.
diagnostics-column-packets = packets

diagnostics-column-lost = lost

# Gaps in a voice that were filled in by the decoder.
diagnostics-column-concealed = concealed

diagnostics-column-late = late

# How much sound waits to be played.
diagnostics-column-buffer = buffer

diagnostics-streams = Streams
diagnostics-recent-freezes = Recent freezes

# Under a list that has no room for all.
# $more (Number) - the voices that are not listed
diagnostics-more-voices =
    { $more ->
        [one] and { $more } more voice
       *[other] and { $more } more voices
    }

# $more (Number) - the streams that are not listed
diagnostics-more-streams =
    { $more ->
        [one] and { $more } more stream
       *[other] and { $more } more streams
    }

# Why a stream froze: the last word of the line of a freeze.
diagnostics-freeze-sender = sender

diagnostics-freeze-network = network
diagnostics-freeze-lost = lost frames
diagnostics-freeze-decode = decode

## The readings of a stream and of the overlay

# The titles of the groups.
readings-sound = Sound
readings-picture = Picture
readings-timing = Timing
readings-network = Network
readings-encoder = Encoder
readings-frames = Frames
readings-connection = Connection
readings-server-s-view = Server's view
readings-microphone = Microphone
readings-voice-received = Voice received
readings-process = Process

# The names of the readings, each with a value beside it. Tight.
reading-packets = packets
reading-lost = lost
reading-concealed = concealed
reading-late = late
reading-buffer = buffer
reading-size = size
reading-codec = codec
reading-decoder = decoder
reading-shown-from = shown from
reading-received = received
reading-decoded = decoded
reading-shown = shown
reading-dropped = dropped
reading-keyframes = keyframes
reading-keyframe-requests = keyframe requests
reading-jitter = jitter
reading-playout-delay = playout delay
reading-decode = decode
reading-sync = sync
reading-bitrate = bitrate
reading-loss = loss
reading-rtt = RTT
reading-fps = fps
reading-frames-lost = frames lost
reading-captured = captured
reading-encoder = encoder
reading-asked = asked
reading-role-limit = role limit
reading-ceiling = ceiling
reading-encoder-set-to = encoder set to
reading-scaling = scaling
reading-from-the-source = from the source
reading-paced-out = paced out
reading-moving = moving
reading-between-pictures = between pictures
reading-within-4-ms = within 4 ms
reading-picked-up-after = picked up after
reading-small-changes = small changes
reading-sent-at-the-deadline = sent at the deadline
reading-to-the-encoder = to the encoder
reading-encoded = encoded
reading-sent = sent
reading-encode = encode
reading-acknowledged = acknowledged
reading-queue = queue
reading-in-flight = in flight
reading-decreases = decreases
reading-watching = watching
reading-state = state
reading-packets-sent = packets sent
reading-not-sent = not sent
reading-party = party
reading-address = address
reading-down = down
reading-up = up
reading-loss-up = loss up
reading-loss-down = loss down
reading-window = window
reading-bandwidth = bandwidth
reading-queued = queued
reading-datagram-size = datagram size
reading-video-queued = video queued
reading-frames-dropped = frames dropped
reading-streams-reset = streams reset
reading-level = level
reading-gate = gate
reading-overruns = overruns
reading-echo-cancellation = echo cancellation
reading-noise-suppression = noise suppression
reading-too-slow = too slow for this computer
reading-not-loaded = not loaded
reading-not-played = not played
reading-speaker-dropouts = speaker dropouts
reading-memory = memory

# Why frames were dropped, under "dropped". The dot in front sets them in.
drop-event-queue-full = · arrived faster than taken
drop-awaiting-keyframe = · waiting for a keyframe
drop-discontinuity = · after a gap
drop-backlog-trimmed = · skipped to a keyframe
drop-backlog-flushed = · too far behind
drop-decode-queue-full = · decoder too slow
drop-decode-failed = · not decoded
drop-no-decoder = · no decoder
drop-unknown-codec = · unknown codec
drop-picture-superseded = · not drawn in time
drop-picture-queue-full = · pushed out of the queue
drop-late-for-sound = · late for its sound
drop-pacing = · over the frame rate
drop-too-small = · too small to encode
drop-superseded = · replaced by a newer one
drop-admission = · held back by the connection
drop-no-encoder = · no encoder
drop-convert = · not converted
drop-encode-failed = · not encoded
drop-encoder-skipped = · skipped by the encoder
drop-too-large = · too large to send
drop-send-failed = · not sent
drop-refused = · refused by the server
drop-limit-hold = · on hold after a refusal

# What a reading says.
reading-on = on

reading-off = off

# The encoder or the decoder that has no other name.
reading-software = software

# How long ago a stream froze.
# $count (Number) - seconds
freeze-ago = { $count } s ago

# Why a stream froze.
# $count (Number) - the frames that were missing
freeze-lost-frames = lost frames ({ $count })

# $count (Number) - how often the stream froze
# $longest (String) - the longest time it was frozen: "840 ms"
freezes-last-minute = { $count ->
    [0] No freezes in the last minute
    [one] 1 freeze in the last minute, longest { $longest }
   *[other] { $count } freezes in the last minute, longest { $longest }
}

# The stream is frozen right now.
# $count (Number) - seconds
freeze-now = frozen for { $count } s

# Where the window draws a stream from.
reading-graphics-card = graphics card

reading-from-memory = memory

# How long something takes.
# $mean (String) - the usual time: "2.1 ms"
# $longest (String) - the longest: "8.4 ms"
reading-mean-longest = { $mean }, longest { $longest }

scaling-none = none

# $fps (Number) - pictures a second
# $asked (Number) - how many were asked for
reading-fps-of = { $fps } of { $asked } fps

# How much of the last second what is shared moved.
# $percent (Number) - a percentage
# $fps (Number) - pictures a second meanwhile
reading-moving-part = { $percent } % of the time, { $fps } fps

# $median (String) - the usual time: "16.7 ms"
# $most (String) - the time 95 of 100 stay within: "18.2 ms"
reading-most-within = { $median }, 95 % within { $most }

# $now (String) - an amount: "148 KB"
# $peak (String) - the most there was: "412 KB"
reading-peak = { $now }, peak { $peak }

reading-starting = starting
reading-unavailable = unavailable

# What that stream is, after the name.
diagnostics-screen = screen

diagnostics-camera = camera

# The state of the connection to a party.
reading-connected = connected

reading-reconnecting = reconnecting

# $now (String) - a time: "24 ms"
# $least (String) - the shortest there was: "18 ms"
reading-least = { $now }, least { $least }

# $count (Number) - datagrams
reading-datagrams = { $count ->
    [one] 1 datagram
   *[other] { $count } datagrams
}

# $now (String) - an amount: "148 KB"
# $most (String) - the most there may be: "512 KB"
reading-amount-of = { $now } of { $most }

# $count (Number) - packets
reading-packet-count = { $count ->
    [one] 1 packet
   *[other] { $count } packets
}

# Whether the microphone lets sound through.
reading-gate-open = open

reading-gate-closed = closed

# Parts of a line about a stream, with a dot between each two. Tight.
# $ms (Number) - milliseconds
stream-line-queue = queue { $ms } ms

# $count (Number) - frames
stream-line-dropped = { $count } dropped

# $time (String) - "120 ms"
stream-line-delay = delay { $time }

# $count (Number) - frames
stream-line-lost = { $count } lost

# $count (Number) - how often the stream froze in the last minute
stream-line-freezes = { $count ->
    [one] 1 freeze
   *[other] { $count } freezes
}

# $percent (Number) - a percentage
# $fps (Number) - pictures a second
share-limit-part-still = What you share stood still for { $percent } % of the last second: { $fps } fps while it moves

# A stream goes through its source, the pacer, the encoder and the
# connection. The word before the colon names the one that is slow.
# $count (Number) - how often it changes in a second
# $asked (Number) - pictures a second
share-limit-source-screen = The source: what you share changes only { $count } times a second; you asked for { $asked } fps

# $count (Number) - pictures a second
# $asked (Number) - pictures a second
share-limit-source-camera = The source: your camera gives only { $count } pictures a second; you asked for { $asked } fps

# The pacer spaces the pictures evenly.
# $count (Number) - pictures a second
# $passed (Number) - how many of them go on
# $asked (Number) - how many were asked for
share-limit-pacer = The pacer: the source gives { $count } pictures a second in bursts, and { $passed } of { $asked } fps can go on

# $ms (Number) - milliseconds
# $fps (Number) - pictures a second
share-limit-encoder-slow = The encoder: { $ms } ms a picture is too slow for { $fps } fps

# $count (Number) - pictures a second that come out
# $fps (Number) - pictures a second that go in
share-limit-encoder-drops = The encoder: { $count } of the { $fps } fps it is given come out

# $count (Number) - how often the stream froze
freezes-last-minutes = { $count ->
    [one] 1 freeze in the last 5 min
   *[other] { $count } freezes in the last 5 min
}

reading-no-decoder = none on this device

# Requests for a whole picture.
# $sent (Number) - requests
requests-sent = { $sent } sent

# $sent (Number) - requests
# $held (Number) - requests that were not sent, because one had just been
requests-sent-held = { $sent } sent, { $held } held back

reading-none-yet = No numbers yet

# $encoder (String) - its name: "NVENC"
encoder-fell-back = { $encoder }, software after a hardware fault

# How the picture of a share is made smaller.
scaling-given-up = given up: sent as captured

scaling-graphics-card = on the graphics card
scaling-memory = in memory

# $fps (Number) - pictures a second
# $bitrate (String) - "8.0 Mbps"
reading-rate = { $fps } fps, { $bitrate }

# Requests for a whole picture.
# $requests (Number) - requests
# $held (Number) - requests that were not answered, because one had just been
requests-held = { $requests }, { $held } held back

# Whose stream a line of the overlay is about.
diagnostics-you = You

diagnostics-somebody = Somebody
reading-not-connected = not connected

# $size (Number) - bytes
reading-bytes = { $size } bytes

# How often a device lost sound.
# $times (Number) - how often
# $ms (Number) - milliseconds, all of them together
reading-dropouts = { $times }, { $ms } ms

# What holds back what the user shares.
# $allowed (String) - what the roles allow: "8 Mbps", "30 fps"
# $asked (String) - what the user set: "20 Mbps", "60 fps"
share-limit-roles = Your roles allow { $allowed }; you asked for { $asked }

# $bitrate (String) - what the roles allow: "8 Mbps"
# $fps (String) - what they allow: "30 fps"
# $asked-bitrate (String) - what the user set: "20 Mbps"
# $asked-fps (String) - what they set: "60 fps"
share-limit-roles-both = Your roles allow { $bitrate } and { $fps }; you asked for { $asked-bitrate } and { $asked-fps }

# $allowed (Number) - the height the roles allow, in lines
# $captured (Number) - the height of what is shared
share-limit-roles-height = Your roles allow { $allowed }p; what you share is { $captured }p

share-no-limit = no limit
share-limit-on-hold = On hold: the server refused its frames
share-limit-behind = This computer: it is too busy, and pictures wait too long before they are sent
share-limit-still = What you share stands still: there is nothing new to send
share-limit-no-encoder = The encoder: none could be made on this device

# $bitrate (String) - "8 Mbps"
# $fps (Number) - pictures a second
share-limit-server-both = The server refused more: sent at up to { $bitrate } and { $fps } fps

# $bitrate (String) - "8 Mbps"
share-limit-server-bitrate = The server refused a higher bitrate: sent at up to { $bitrate }

# $fps (Number) - pictures a second
share-limit-server-fps = The server refused a higher frame rate: sent at up to { $fps } fps

# $now (String) - "4 Mbps"
# $asked (String) - "8 Mbps"
share-limit-connection = The connection: the encoder is held at { $now } of { $asked }

# A viewer who lost data asks for a whole picture.
# $count (Number) - how often
# $seconds (Number) - over how many seconds, 10
share-limit-viewer = A viewer keeps asking for whole pictures: { $count } times in the last { $seconds } s

share-limit-none = Nothing holds this share back

# In place of the quality of a stream that has not begun.
stream-starting = Starting

# Under the user's own stream, while it is sent with less than was asked.
# Something else on this computer, often a game, leaves too little of its
# graphics card or processor for the stream.
share-note-behind = Your computer can't keep up: viewers see this lag

# The same as a short notice, when it begins: three lines of 44 characters
# at most. What is shared is not always a game.
share-behind = Your computer can't keep up, so your stream lags. In a game, lower the graphics or limit the frame rate.

# $bitrate (String) - "8.0 Mbps"
# $fps (Number) - pictures a second
share-note-both = Sent at up to { $bitrate } and { $fps } fps: the server refused more

# $bitrate (String) - "8.0 Mbps"
share-note-bitrate = Sent at up to { $bitrate }: the server refused a higher bitrate

# $fps (Number) - pictures a second
share-note-fps = Sent at up to { $fps } fps: the server refused a higher frame rate

# $height (Number) - the height of the picture, in lines
share-note-height = Sent at { $height }p: the limit of your roles

share-note-no-capture = Shared without sound: it cannot be captured here
share-note-capture-failed = Shared without sound: its capture did not start
share-note-refused = Shared without sound: the party did not take it
