### The application on a phone, where it says something else than on a
### desktop.

# The tabs at the lower edge. Tight: about 9 letters.
phone-tab-parties = Parties
# Also the title of that tab while the user is in no voice room.
phone-tab-room = Room

# Under the name of the user, in place of the room they are in. Tight: about
# 30 letters.
phone-trying-again = Connection lost, trying again
# There as well, from the tap on a voice room until the user is in it, and over
# the buttons of that room. Tight: about 30 letters.
# $room (String) - the name of the voice room
phone-going-in = Going into { $room }
# The same for a room of another party than the one that is open.
# $room (String) - the name of the voice room
# $party (String) - the name of its party
phone-going-in-party = Going into { $room } · { $party }
# The same for a room whose name is not known.
phone-going-in-room = Going into the room

# In "Add a party", over the button "Join with a code".
phone-add-party-hint = Ask somebody in the party for a join code. Each code works once.
# Under the name of a party, until it answers.
phone-connecting = Connecting

# The page of the room the user is in: under its name.
# $party (String) - the name of the party
# $people (String) - how many are in the room: 5 people
phone-room-line = { $party }, { $people }
# In the tile of the user, in place of their name. Tight: about 9 letters.
phone-you = You
phone-alone = Nobody else is here yet.
# Over the last picture of a stream, until the first live one is there. Tight:
# about 30 letters.
phone-stream-starting = The picture is on its way.

# The page of the room, while the user is in none.
phone-no-room = You are in no voice room
phone-no-room-hint = Tap a room to go in.
# At the end of the row of a room, in place of the number of people in it.
phone-room-empty = Nobody yet
phone-no-rooms = This party has no voice rooms yet.
# The page of a party that shows this member neither a room nor a channel.
phone-no-channels = There is nothing here that you may see yet.
# The pages of the room and of the chat, while the user has opened no party.
phone-no-party = No party is open
phone-no-party-hint = Open one of your parties first.

# Over the pages of a party that was lost, and what happens next.
phone-connection-lost = Connection lost
# $room (String) - the name of the voice room the user was in
phone-coming-back-to = Trying again. You come back to { $room } by yourself.
phone-coming-back = Trying again. There is nothing you have to do.

# The page of a channel. In the empty field a message is written into.
# $channel (String) - the name of the channel
phone-write-in = Message { $channel }
# Under the name of the channel while a message is written, for who talks in a
# voice room meanwhile. Tight: about 30 letters.
# $room (String) - the name of the voice room
phone-in-voice = In voice: { $room }
phone-chat-loading = The messages are on their way.
# A channel nobody wrote in yet.
phone-chat-empty = Nothing here yet
phone-chat-empty-hint = Write the first message.
# The name of the round button over the messages.
phone-to-newest = To the newest message
# A card over the field a message is written into: files the user chose are not
# here yet. The second line is under the first. Tight: about 30 letters each.
phone-files-coming = Getting your files
phone-files-coming-hint = Photos can take a while
# In place of the field a message is written into.
phone-may-not-write = You may read this channel, but not write in it.

# Under "New join code".
# $party (String) - the name of the party
phone-code-hint = One new person can join { $party } with it, once.
# Beside a warning sign, over a join code that was made.
phone-code-only-now = You see this code only now. Copy it before you close this.

# The page a party is joined on, under "Join a party".
phone-join-hint = Paste the join code or the link you were sent. It carries the address too.

# The page that asks about the key of a party, under "Check the key of ...".
phone-trust-hint = This phone has not been in this party yet. Compare the key with the one a member shows you.
# Over the key, which is six words.
phone-trust-key = Key of the party
phone-trust-remember = Parties remembers this key. If the party ever shows another one, you are warned before anything is sent.

# The page that says that a party shows another key than before. A title.
# $party (String) - the name of the party
phone-key-changed = { $party } has another key
phone-key-changed-hint = You are not connected and nothing was sent. Ask the owner whether they moved the party.
# Over each of the two keys.
phone-key-known = The key you trusted
phone-key-now = The key it shows now
phone-key-way-back = If the key is meant to be new, the owner can give you a new join code. It brings you back.
# The button that leaves the party alone.
phone-stay-out = Stay out

# The first start. A title, over a field for the user's own name.
phone-name-title = What do your friends call you?
phone-name-hint = Others see this name and picture. You can change both later.
phone-key-made-here = A key for you is made on this phone and stays on it.
# Over the field for the twelve words of a recovery phrase.
phone-restore-hint = Type the twelve words you wrote down, in their order.

# The page of the user, and the pages it leads to.
phone-name-and-picture = Name and picture
phone-notifications = Notifications
phone-about = About
# Beside "Notifications": whether there are any.
phone-on = On
phone-off = Off
# Beside "Keys".
# $count (Number) - the keys that sign the user in, this phone's own among them
phone-keys-count = { $count ->
    [one] 1 key
   *[other] { $count } keys
}
phone-keys-hint = A key is how a party knows that it is you. There is no password and no account.
# The user's key that is kept on this phone, and under it that it is the one
# in use.
phone-this-phone = This phone
phone-used-now = Used now
phone-notify-hint = Notices come while you are in a voice room.
# In place of what the kept pictures take, where there is no room for them.
phone-pictures-not-kept = Pictures are not kept on this phone.
# The button in the field that searches the members.
phone-clear-search = Clear the search
# Beside the number of the version.
phone-version = Version

# A picture of a message at its full size.
# Under the name of who sent it.
# $day (String) - the day it was sent, as the chat names it: "Today"
# $time (String) - the time of day, as the chat writes it: "18:41"
phone-picture-when = { $day }, { $time }
# In the button that saves the picture, for a moment once it is saved.
phone-picture-saved = Saved
# In the same button when saving broke off. A press tries again.
phone-picture-not-saved = Not saved
