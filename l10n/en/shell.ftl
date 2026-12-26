### What every client says outside of its window, whichever system it is on:
### the notifications of what happens in a party.
###
### How these files work: docs/architecture/16-translation.md.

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
