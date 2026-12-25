### The texts of the client's window that more than one place uses.
###
### How these files work: docs/architecture/16-translation.md.

# The name of this language, in the language itself: how a list of languages
# shows it.
language-name = English

## What sentences and lists are made with

# Two sentences, one after the other: what happened, and why.
# $first (String) - a whole sentence
# $second (String) - a whole sentence
common-sentences = { $first } { $second }

# The items of a list before the last one: "A, B".
# $items (String) - the items so far
# $next (String) - one more
common-list-next = { $items }, { $next }

# A whole list: "A, B and C".
# $items (String) - every item but the last: "A, B"
# $last (String) - the last item
common-list-last = { $items } and { $last }

# What stands between a number and its decimals: 8.2.
common-decimal-mark = .

# Buttons of dialogs. Keep them short: one or two words.
common-cancel = Cancel

common-close = Close

# Beside the user's own name in a list. Tight.
common-you = you

# $ms (Number) - milliseconds
common-milliseconds = { $ms } ms

common-done = Done
common-continue = Continue
common-try-again = Try again
common-copy = Copy
common-save-as-file = Save as file

# On a stream that is being sent right now. Tight.
common-live = Live

# A button: to the step before.
common-back = Back

common-load-older = Load older

# A part of a whole. Tight.
# $percent (Number) - 0 to 100, a volume up to 200
common-percent = { $percent }%
common-reset = Reset
common-save-changes = Save changes
common-unsaved = Unsaved changes
common-no-unsaved = No unsaved changes
common-remove = Remove
common-change = Change
common-save = Save
common-restart-to-update = Restart to update

# $mbps (Number) - megabits a second
common-mbps = { $mbps } Mbps

# $db (Number) - decibels
common-decibels = { $db } dB

# $size (Number) - the gigabytes, a whole number
common-gigabytes = { $size } GB

# $size (Number) - the megabytes, a whole number
common-megabytes = { $size } MB

# $kbps (Number) - kilobits a second
common-kbps = { $kbps } kbps

# A percentage in a read-out of measurements; the other one is in the settings.
# $percent (Number) - a percentage
common-percent-spaced = { $percent } %

# $size (Number) - bytes
common-bytes = { $size } B

# $size (Number) - kilobytes of 1024 bytes
common-kilobytes = { $size } KB

# $size (Number) - terabytes of 1024 gigabytes
common-terabytes = { $size } TB

# $fps (Number) - pictures a second
common-fps = { $fps } fps

common-delete = Delete
