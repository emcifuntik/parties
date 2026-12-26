### What a client for a phone says outside of its window: the notification of
### the voice room the user is in, and what surrounds the other notifications.
### And what it says of files in the window. The other texts of its window are
### in the folder ui.
###
### How these files work: docs/architecture/16-translation.md.

## The notification
##
## Its title is the name of the voice room, and its text the name of the
## party.

# The text in place of the party's name while the connection is lost.
call-reconnecting = Reconnecting…
# The buttons. They have little room.
call-mute = Mute
call-unmute = Unmute
call-leave = Leave
# In place of both names on a locked screen that hides what is private.
call-hidden = In a voice room
# The name of this kind of notification in the settings of the system.
call-channel = Voice room

## The other notifications
##
## What they say of a party is in shell.ftl.

# The names of the two kinds in the settings of the system.
notice-channel-mentions = Mentions
notice-channel-room = In your voice room
# In place of all names on a locked screen that hides what is private.
notice-hidden-mention = Someone mentioned you
notice-hidden-joined = Someone joined your voice room
notice-hidden-stream = Someone went live in your voice room

## Files
##
## Short notices in the window.

# The system or the application that has the file did not give it.
# $count (Number) - how many files
files-unread = { $count ->
    [one] The file could not be read
   *[other] { $count } files could not be read
}
# The storage of the phone is away, or its folder takes no file.
files-not-saved = The file could not be saved on this phone
