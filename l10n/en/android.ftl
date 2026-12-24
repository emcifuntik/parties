### What the Android client says that no other client does: the notification
### of the voice room the user is in, what surrounds the other notifications,
### and what becomes of files.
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
# The name of this kind of notification in the settings of Android.
call-channel = Voice room

## The other notifications
##
## What they say of a party is in shell.ftl.

# The names of the two kinds in the settings of Android.
notice-channel-mentions = Mentions
notice-channel-room = In your voice room
# In place of all names on a locked screen that hides what is private.
notice-hidden-mention = Someone mentioned you
notice-hidden-joined = Someone joined your voice room
notice-hidden-stream = Someone went live in your voice room

## Files
##
## Short notices in the window.

# No application on the phone lets the user choose a file.
files-no-choice = There is no app on this phone to choose a file with
# The application that has the file did not give it.
# $count (Number) - how many files
files-unread = { $count ->
    [one] The file could not be read
   *[other] { $count } files could not be read
}
files-no-room = There is not enough space on this phone for the file
# The storage of the phone is away, or its folder takes no file.
files-not-saved = The file could not be saved on this phone
# Said once, with the first file that is saved.
files-go-to-downloads = Files are saved to Downloads
# On Android 10, where the shared folder is closed to the application.
files-go-to-own-folder = Files are saved to Android/data/app.parties.client/files/Download
