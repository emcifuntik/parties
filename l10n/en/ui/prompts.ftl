### The small dialogs that ask for one thing, and the ones that ask "are you
### sure?".

# In the empty field of the name. A channel is named in small letters with hyphens.
prompt-channel-placeholder = the-name-of-the-channel

prompt-create-room = Create a voice room
prompt-room-placeholder = The name of the room
prompt-create-channel = Create a text channel
prompt-name = Name
prompt-user-limit = User limit
prompt-private = Private channel
prompt-private-hint = Only chosen roles can read it.

# A button: make the room or the channel.
prompt-create = Create

prompt-rename = Rename channel
prompt-rename-placeholder = The name of the channel
prompt-rename-hint = Members see the new name right away.
prompt-code-role = Role
prompt-code-expires = Expires in
prompt-code-new = New join code
prompt-code-hint = Choose who it is for. It is made when you press Create code.
prompt-code-note = Note
prompt-code-note-placeholder = Who this code is for
prompt-code-make = Create code
prompt-code = Join code
prompt-code-copy = Copy code
prompt-no-such-name = No one by that name
prompt-search-members = Search members
prompt-nickname = Name in this party
prompt-nickname-placeholder = A name
prompt-qr-title = Scan to join

# $party (String) - the name of a party
prompt-qr-point = Point the camera of a phone at it to join { $party }.

# $validity (String) - a whole sentence that says how long the code works and how often
prompt-qr-warning = { $validity } Anyone who scans it can use it.

prompt-qr-copy-link = Copy link
qr-too-long = Too long for a QR code
prompt-code-shown-once = Shown once. It names the party's address and key.
confirm-remove-passkey-body = Your parties stop taking this key, and this device forgets it. The passkey itself stays with its provider: delete it there too.
confirm-remove-hardware-key-body = Your parties stop taking this key, and this device forgets it. The hardware key itself keeps what is on it.

# $role (String) - the name of a role
picker-role-title = Add a member to { $role }

# $member (String) - the member
picker-member-title = Roles of { $member }

picker-override-title = Add a role
picker-effective-title = Check a member
picker-role-hint = They get what the role allows as soon as you pick them.
picker-member-hint = A member can do what any of their roles allows.

# $channel (String) - the name of a text channel
picker-override-hint = The role gets its own permissions in { $channel }.

picker-effective-hint = See what they may do in this channel, and which rule decides it.

# A voice room anyone may enter.
room-no-limit = No limit

# $name (String) - the name the member has
nickname-title = Nickname of { $name }

# $party (String) - the name of a party
nickname-title-own = Your name in { $party }

nickname-hint = Only this party sees it. Empty keeps the name they have.
nickname-hint-own = Only this party sees it. Empty uses your display name.

# $party (String) - the name of a party
confirm-leave-title = Leave { $party }?

# $party (String) - the name of a party
confirm-leave-body = { $party } ends your membership: your roles go, and you need a join code to return. Your messages and name stay.

confirm-leave = Leave

# $party (String) - the name of a party
confirm-leave-unreachable-body = { $party } cannot be reached, so you stay a member there. The party is only removed from this device.

# On a button.
confirm-leave-unreachable = Remove from this device

# $party (String) - the name of a party
confirm-forget-title = Remove { $party } from this device?

# $party (String) - the name of a party
confirm-forget-body = You stay a member of { $party }: only this device forgets it. A join code brings it back.

# $name (String) - the name of the key
confirm-remove-key-title = Remove { $name }?

confirm-identity-title = Use another identity?
confirm-identity-body = Your key is removed from this device. Unless you keep its recovery phrase, it is lost, and with it your membership of every party.
confirm-identity = Remove my key
confirm-update-title = Leave the call and update?

# $version (String) - a version number: 2.1.0
confirm-update-body = Parties closes to install version { $version } and opens again. You leave the voice room you are in.

confirm-update = Leave and restart

# $count (Number) - the members who have the role
picker-role-members = { $count ->
    [one] 1 member
   *[other] { $count } members
}

# $channel (String) - the name of the channel
delete-room-title = Delete { $channel }?

delete-room-body = Everyone in the room is disconnected from it. Its settings and its overrides are gone for good.

# $channel (String) - the name of the channel
delete-channel-title = Delete #{ $channel }?

delete-channel-body = Its messages and files are deleted for everyone. This cannot be undone.
