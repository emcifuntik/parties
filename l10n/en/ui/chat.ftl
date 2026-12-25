### The chat of a channel: its messages, search, pins and the field to write in.

chat-nothing-pinned = Nothing is pinned in this channel yet
chat-pinned-messages = Pinned messages

# In the empty search field.
chat-search-placeholder = Search this channel

chat-search-nothing = No messages found

# In the empty field a message is written in.
chat-write-message = Write a message

# $author (String) - who wrote the message
chat-replying-to = Replying to { $author }

chat-editing = Editing your message

# Beside a file whose upload failed. Tight.
chat-file-not-sent = not sent

emoji-search-placeholder = Search emoji
emoji-try-another = Try another name.
emoji-recent-empty = The emoji you use will be here.

# After the size of a file that was downloaded. Tight.
chat-file-here = on this device

# After the size of a file whose download failed. Tight.
chat-file-not-saved = not saved

# The rule above the first message that was not read.
chat-new-messages = New messages

chat-load-older = Load older messages

# Beside a message that was changed after it was sent. Tight.
chat-edited = edited

# Under a message that did not reach the party.
chat-not-sent = Not sent

# $reason (String) - why, a whole sentence
chat-not-sent-why = Not sent. { $reason }

chat-show-image = Show image

# The menu of a message.
message-menu-react = Add reaction

message-menu-reply = Reply
message-menu-thumbs-up = Thumbs up
message-menu-fire = Fire
message-menu-copy = Copy text
message-menu-copy-link = Copy link
message-menu-open-link = Open link
message-menu-edit = Edit
message-menu-unpin = Unpin
message-menu-pin = Pin
message-menu-delete = Delete message

# $name (String) - the person who types
chat-typing-one = { $name } is typing…

# $first (String) - one person
# $second (String) - the other person
chat-typing-two = { $first } and { $second } are typing…

chat-typing-many = Several people are typing…

# The pages of the emoji picker.
emoji-recent = Recently used

emoji-smileys = Smileys and emotion
emoji-people = People and body
emoji-nature = Animals and nature
emoji-food = Food and drink
emoji-travel = Travel and places
emoji-activities = Activities
emoji-objects = Objects
emoji-symbols = Symbols
emoji-flags = Flags

# $query (String) - what the user searched for
emoji-none-called = No emoji is called "{ $query }"

# $query (String) - what the user searched for
emoji-called = Emoji called "{ $query }"

# A sentence with the reason follows each of these.
message-not-sent = Your message was not sent.

file-not-uploaded = A file was not uploaded.
file-not-saved = A file was not saved.

# A sentence with the reason follows each of these.
the-file-not-attached = The file was not attached.
attach-not-allowed = You may not attach files in this channel.
attach-no-file = Only files can be attached, not folders.
pasted-picture-too-large = The picture has too many pixels to be pasted. Save it as a file and attach the file.
pasted-picture-unusable = Nothing could be made of the picture. Save it as a file and attach the file.

# The name of the file a pasted picture becomes. A file cannot have any of
# these in its name: \ / : * ? " < > |
# $date (String) - the day it was pasted: "2026-12-23"
# $time (String) - the time of day: "23.41.07"
pasted-picture-name = Screenshot { $date } at { $time }.png

the-file-not-saved = The file was not saved.

# More files were chosen than the message takes.
# $count (Number) - how many of them it took
files-left-out = { $count ->
    [one] A message takes ten files at most. Only the first one was taken.
   *[other] A message takes ten files at most. Only the first { $count } were taken.
}

file-saved = File saved
message-copied = Message copied
link-copied = Link copied
link-not-opened = The link could not be opened. Copy it and open it in your browser.
delete-message-title = Delete this message?
delete-message-body = It is deleted for everyone in the channel. This cannot be undone.
chat-found-nothing = Nothing found. The search looks for whole words.
message-pinned = Message pinned
message-unpinned = Message unpinned

# A message without text, where another one quotes it.
# $count (Number) - files
chat-files = { $count ->
    [one] 1 file
   *[other] { $count } files
}

# Written by the party itself between the messages. The names are in bold.
# $member (String) - who joined
chat-joined = { $member } joined

# $member (String) - who joined
# $creator (String) - who made the join code
chat-joined-with-code = { $member } joined with a join code from { $creator }

# The author of a message who is not a member any more, or not known here.
chat-former-member = Former member

chat-unknown-member = Unknown member

# What a mention is of, under its name.
mention-role = Role

mention-everyone = Everyone in this channel
chat-quoted-deleted = The message was deleted

# In place of the text of a message that is only a file.
chat-quoted-file = A file

## A picture of a message: its menu, and the viewer that shows it large

picture-menu-open = Open
picture-menu-stop = Stop saving

# The button that stops saving the picture. There is little room for it.
picture-stop = Stop

# Over a picture that is on its way, beside how far it is.
picture-loading = Loading
picture-not-loaded = The picture did not load
picture-not-loaded-why = Check your connection, then try again.
picture-not-shown = This picture cannot be shown here
picture-not-shown-why = Save it and open it in another app.

# Which picture of a message is shown: 2 of 5.
# $number (Number) - its place among them
# $count (Number) - how many the message has
picture-count = { $number } of { $count }

# Who sent a picture, and when.
# $author (String) - who sent it
# $day (String) - the day as the rule over the messages names it: "Today"
# $time (String) - the time of day
picture-sent = { $author } · { $day }, { $time }
