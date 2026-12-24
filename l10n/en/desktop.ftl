### What the client says outside of its window: the menu of its icon in the
### tray, the notifications of the system, the titles of the system's file
### dialogs; and a few notices in the window that only a desktop has.
###
### How these files work: docs/architecture/16-translation.md.

## The menu of the icon in the tray

tray-open = Open Parties
# Mutes the microphone, or lifts that.
tray-mute = Mute or unmute
# Mutes everybody else and the microphone, or lifts that.
tray-deafen = Deafen or undeafen
tray-quit = Quit

## The notifications of the system
##
## The title of a notification is the name of the party.

# $name (String) - who joined
# $room (String) - the voice room
notify-joined-one = { $name } joined { $room }
# $first (String) - who joined
# $second (String) - who joined too
# $room (String) - the voice room
notify-joined-two = { $first } and { $second } joined { $room }
# $name (String) - who joined
# $count (Number) - how many joined besides, 2 or more
# $room (String) - the voice room
notify-joined-more = { $name } and { $count } others joined { $room }

# Somebody shares the screen or turned the camera on.
# $name (String) - who went live
# $room (String) - the voice room
notify-live-one = { $name } went live in { $room }
# $first (String) - who went live
# $second (String) - who went live too
# $room (String) - the voice room
notify-live-two = { $first } and { $second } went live in { $room }
# $name (String) - who went live
# $count (Number) - how many went live besides, 2 or more
# $room (String) - the voice room
notify-live-more = { $name } and { $count } others went live in { $room }

# $channel (String) - the text channel
notify-mentioned-one = You were mentioned in { $channel }
# $first (String) - a text channel
# $second (String) - another one
notify-mentioned-two = You were mentioned in { $first } and { $second }
# $channel (String) - a text channel
# $count (Number) - how many channels besides, 2 or more
notify-mentioned-more = You were mentioned in { $channel } and { $count } other channels

# The user's own stream lags for its viewers, because something else on
# this computer leaves too little for it. What is shared is not always a
# game.
notify-share-behind = Your computer can't keep up, so your stream lags. In a game, lower the graphics or limit the frame rate.

# In place of a name that is not known, in the messages above.
notify-someone = Someone
# In place of the name of a text channel that is not known.
notify-a-channel = a channel

## The file dialogs of the system

dialog-key-file = Choose a key file
dialog-save-phrase = Save your recovery phrase
dialog-picture = Choose a picture
dialog-attach = Attach files
dialog-save-file = Save file
# The kinds of files such a dialog shows.
files-text = Text files
files-all = All files
files-pictures = Pictures

## Notices in the window

logs-not-opened = The logs folder could not be opened.
phrase-saved = Recovery phrase saved. Keep the file somewhere safe.
phrase-not-saved = The recovery phrase could not be saved there.
key-file-unknown = That file does not hold a recovery phrase. Other key files cannot be read yet.
# "Start with the system" was turned on in a client that was started with
# --data-dir, which changes nothing of the system.
autostart-own-data = This client has its own data directory, so it does not start with the system.
autostart-refused = The system did not let Parties change whether it starts at sign-in.
shortcuts-not-saved = The shortcuts could not be saved.
# The client was started with --no-hotkeys.
shortcuts-off = Shortcuts are turned off for this run.

## "Restart to update"

# Said when the user asks for it, or asks again while it is under way.
update-installing = The update is being installed. Parties restarts in a moment.
# It did not go through.
update-nothing = There is no update to install.
update-damaged = The update on the disk is damaged. Parties fetches it again.
update-publisher = The update is not signed by the publisher of Parties. It was not installed.
# On a Mac: the client puts the new version in its own place, and the user
# has no right to change that folder. A notice shows about 130 characters.
update-folder = You may not change the folder Parties is in, so it cannot update itself. Quit it, move it to a folder of your own and open it there.
update-system = This update does not run on the version of macOS this Mac has. Parties stays as it is.
# The user joined a voice room after they asked for the restart.
update-in-call = You joined a voice room, so Parties did not restart. The update stays ready.
update-not-started = The update could not be started.
