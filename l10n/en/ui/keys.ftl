### The keys an identity has: on this device, in a passkey, on a hardware key.

key-use-another = Use another key
key-passkey-title = Keep your key in a passkey
key-passkey-intro = Windows Hello or your password manager keeps a copy of your key, so you cannot lose it. Parties asks for it once on each device.
# The same on a Mac.
key-passkey-intro-mac = iCloud Keychain or your password manager keeps a copy of your key, so you cannot lose it. Parties asks for it once on each device.
key-passkey-synced = A synced passkey brings your identity to your other devices.
key-passkey-confirm = Confirm with your face, fingerprint or PIN the first time on each device.
key-passkey-deleted = Deleting the passkey deletes this copy. Keep a recovery phrase or a second key.
key-passkey-create = Create passkey
key-passkey-added = Passkey added
key-passkey-links = The app links it to each party as it connects.
key-passkey-until-linked = Until a party is linked, sign in there with one of your other keys.

# A button.
key-add = Add key

key-hardware-title = Add a hardware key
key-hardware-works-with = Works with a YubiKey or any other FIDO2 security key.

# Three steps of adding a hardware key. Tight.
key-step-insert = Insert the key

key-step-touch = Touch it
key-step-name = Name it
key-name-placeholder = A name to tell your keys apart
key-hardware-no-copy = A hardware key cannot be copied, and no phrase brings it back. Add a second key as a spare.
key-pin-title = Enter the PIN of your key
key-pin-label = PIN
key-phrase-title = Your recovery phrase
key-phrase-warning = These words bring your identity back on another device. Anyone who has them can sign in as you: show them to nobody.

# $count (Number) - how often a wrong PIN may still be entered
key-pin-attempts = { $count ->
    [one] 1 attempt left
   *[other] { $count } attempts left
}

# $code (String) - the error number of the system or of the key: "0x80070005"
key-fault-failed-line = It reported error { $code }.

# Whether a party knows the new key yet.
key-linked = Linked

key-linking = Linking
key-link-later = Offline, links next time

# The system asks the user for a passkey or a security key: a title, what
# Windows does, and a note. Windows shows its own dialog meanwhile.
key-wait-create-passkey = Creating your passkey

key-wait-passkey-twice = Windows asks twice: to make it, then to use it.
key-wait-choose-provider = Choose Windows Hello, your password manager or a phone.
key-wait-add-passkey = Adding a passkey
key-wait-one-more-key = It becomes one more key of your identity.
key-wait-restore-passkey = Restore from your passkey
key-wait-passkey-asked = Windows is asking for the passkey of your identity.
key-wait-where-kept = Choose where you kept it.
key-wait-unlock-passkey = Unlock with your passkey
key-wait-once = Needed once on this computer.
key-wait-touch = Touch your security key
key-wait-hardware-twice = Windows asks twice: to set it up, then to use it.
key-wait-plug-in = Plug it in. Windows asks for its PIN.
key-wait-identity-asked = Windows is asking for the key that holds your identity.
key-wait-hardware-asked = Windows is asking for your key and its PIN.
key-wait-each-start = Needed each time Parties starts.
key-wait-show-phrase = Show your recovery phrase
key-wait-words-show = The words show once it has answered.

# A security key on a Mac: no dialog of the system asks for it, so Parties
# says each step itself. A title, a line and a note, one line each.
key-plug-in = Plug in your security key

key-plug-in-line = Put it into a USB port of your Mac.
key-plug-in-new = It will hold your identity.
# Shown when no key was seen for a while.
key-plug-in-again = Already in? Take it out and put it in again.

key-taken-out = The key was taken out. Put it in again.
key-goes-on = Parties goes on by itself.
key-choose = Touch the key you want to use

# $count (Number) - how many security keys are plugged in, two at least
key-choose-line = { $count ->
    [one] { $count } security key is plugged in.
   *[other] { $count } security keys are plugged in.
}

key-choose-note = Parties goes on with the one you touch.
key-touch-line = Press its button or metal part with a finger.
key-touch-note = Most keys blink while they wait.
key-touch-again = Touch it once more
key-touch-again-line = The key is set up. This touch reads it.
key-finger = Put your finger on your key
key-finger-line = Its reader checks that it is you.

# $count (Number) - how often the finger may still not be recognised
key-finger-refused = { $count ->
    [one] Not recognised. { $count } attempt left.
   *[other] Not recognised. { $count } attempts left.
}

key-finger-lift = Lift the finger, then put it down flat.

# On a button.
key-use-pin = Use the PIN instead

# The PIN of the key, asked for by Parties.
key-pin-line = It is the PIN of the key, not the password of your Mac.

key-pin-finger-failed = The fingerprint did not work. The PIN of the key does.
key-pin-touch-after = You touch the key after this.

# $count (Number) - how often a wrong PIN may still be entered
key-pin-refused = { $count ->
    [one] Wrong PIN. { $count } attempt left, then the key locks for good.
   *[other] Wrong PIN. { $count } attempts left.
}

# The key typed its one-time code into the field, as it does when touched.
key-pin-was-code = That was a touch of the key, not a PIN. Type the PIN first.

key-pin-passed-on = Only the key checks the PIN. Parties passes it on and does not keep it.

# On the button of a PIN, while the key works.
key-pin-checking = Checking

# A key that has no PIN yet gets one.
key-new-pin-title = Set a PIN for your key

key-new-pin-line = Your key has none yet, and Parties needs one.
key-new-pin-label = New PIN
key-new-pin-again-label = The same PIN again

# $count (Number) - the least number of characters, four at least
key-new-pin-rule = At least { $count } characters: digits, letters or both.

# $count (Number) - the least number of characters, four at least
key-new-pin-short = Too short: at least { $count } characters.

key-new-pin-differs = The two PINs are not the same.
key-new-pin-refused = The key does not take this PIN. Choose another.
key-new-pin-for-all = Other apps and websites will ask for this PIN too. If you forget it, the key has to be reset.

# On a button.
key-new-pin-set = Set PIN

# Three wrong PINs in a row: a title, a line and three points.
key-replug = Take the key out and put it back

key-replug-line = After 3 wrong PINs in a row it asks for that.
key-replug-goes-on = Parties goes on by itself once the key is back.

# $count (Number) - how often a wrong PIN may still be entered
key-replug-left = { $count ->
    [one] { $count } attempt is left before the key locks for good.
   *[other] { $count } attempts are left before the key locks for good.
}

key-replug-look-up = Not sure of the PIN? Look it up first.

# What went wrong with a passkey or a security key: a title ("key-fault-"),
# a line that says more, and three things to try, one line each.
key-fault-no-passkeys = Passkeys are not available here

key-fault-no-hardware-keys = Hardware keys are not available here
key-fault-too-old = Windows needs an update for this
key-fault-no-prf-passkey = This passkey cannot hold your key
key-fault-no-prf-hardware = This security key cannot hold your key
key-fault-unsupported-passkey = This passkey cannot be used
key-fault-unsupported-hardware = This security key cannot be used
key-fault-silent-passkey = Nothing answered for the passkey
key-fault-silent-hardware = No security key found
key-fault-none-passkey = No passkey of Parties found
key-fault-none-hardware = No identity on this security key
key-fault-wrong-key = That is another identity
key-fault-already-added = Already one of your keys
key-fault-full = The security key is full
key-fault-timeout = The request ran out of time
key-fault-pin-wrong = Wrong PIN
key-fault-pin-locked = The security key is locked
key-fault-failed = Windows could not finish
key-fault-no-way-line = The system gave the app no way to ask for one.

# $version (Number) - the version of the interface Windows has
# $needed (Number) - the lowest version that will do
key-fault-too-old-line = It has version { $version } of the passkey interface, { $needed } is needed.

key-fault-no-prf-passkey-line = Its provider does not support the PRF extension yet.
key-fault-no-prf-hardware-line = It does not support the hmac-secret extension.
key-fault-unsupported-line = Windows says it does not support what was asked.
key-fault-silent-passkey-line = No provider, phone or security key took the request.
key-fault-silent-hardware-line = Plug it in or hold it to the reader, then try again.
key-fault-none-passkey-line = What answered has no passkey of this app.
key-fault-none-hardware-line = It has no passkey of this app on it.
key-fault-wrong-key-line = It gave a key that is not the key of this identity.
key-fault-already-added-passkey-line = This provider already has a passkey of this identity.
key-fault-already-added-hardware-line = This security key is already one of your keys.
key-fault-full-line = It has no room for another passkey.
key-fault-timeout-line = Nothing answered before Windows gave up.
key-fault-pin-wrong-line = The security key refused the PIN.
key-fault-pin-locked-line = Too many wrong PINs. It takes no more tries.
# The same where Parties asks the key itself, without a dialog of the system.
key-fault-timeout-line-own = The key was not touched in time.
key-fault-unsupported-line-own = It cannot do what Parties needs.
key-fault-failed-own = The security key did not finish

key-try-windows-app = Passkeys and security keys need the Windows app.
key-try-this-device = You can keep the key on this device instead.
key-try-phrase = A recovery phrase backs it up.
key-try-update = Install the latest updates of Windows.
key-try-then-again = Then try again.
key-try-until-then = Until then you can keep the key on this device.
key-try-delete-passkey = The passkey named Parties is of no use: delete it.
key-try-another-provider = Try Windows Hello, another manager or your phone.
key-try-device-or-hardware = Or keep the key on this device or a hardware key.
key-try-fido2 = It needs FIDO2. A U2F-only key cannot do this.
key-try-yubikey = A YubiKey 5 or another current key works.
key-try-passkey-of-no-use = The passkey named Parties on it is of no use.
key-try-must-check-you = It must keep a passkey and check that it is you.
key-try-or-this-device = Or keep the key on this device.
key-try-must-check-pin = It must keep a passkey and check a PIN or a finger.
key-try-fido2-with-pin = A FIDO2 key with a PIN does both.
key-try-not-u2f = A U2F-only key cannot do this.
key-try-windows-hello = Windows Hello: set up a PIN, a face or a fingerprint.
key-try-manager = Password manager: turn it on in Settings, Passkeys.
key-try-phone = Phone: turn Bluetooth on, here and on the phone.
key-try-usb = USB: push the key in until its light comes on.
key-try-nfc = NFC: hold the key flat against the reader.
key-try-other-apps = Close other apps that may be using the key.
key-try-provider-made-with = Choose the provider or the phone you made it with.
key-try-not-another-app = A passkey of another app does not work here.
key-try-phrase-same-identity = Your recovery phrase brings the same identity back.
key-try-key-made-with = Use the key you made the identity with.
key-try-reset-lost = A key that was reset has lost it.
key-try-spare = A spare key or a linked device still signs you in.
key-try-passkey-made-with = Choose the passkey you made this identity with.
key-try-device-unchanged = Nothing was changed on this device.
key-try-phrase-right-key = Your recovery phrase brings the right key back.
key-try-hardware-made-with = Use the security key you made this identity with.
key-try-start-over = To start over, use another identity.
key-try-in-your-list = It is in the list of your keys.
key-try-for-a-spare = For a spare, choose another provider or key.
key-try-unchanged = Nothing was changed.
key-try-remove-one = Remove a passkey you no longer need from it.
key-try-maker-app = The app of the key's maker lists them.
key-try-another-key = Or use another key.
key-try-answer-dialog = Try again and answer the dialog of Windows.
key-try-touch-blinking = Touch the key when its light blinks.
key-try-pin-again = Try again with the PIN of this key.
key-try-locks-itself = A key locks itself after too many wrong PINs.
key-try-unplug = Unplug the key, plug it in and try once more.
key-try-reset-after = After 8 wrong PINs in a row it has to be reset.
key-try-reset-erases = A reset erases every passkey on it.
key-try-no-light = No light? Take it out and put it in again.
key-try-plug-directly = An adapter or a hub? Plug it in directly.
key-try-maker-resets = Only the program of its maker can reset it.
key-try-reset-erases-key = A reset erases your key for Parties from it.
key-try-reset-erases-all = A reset erases everything that is on it.

# The first of three lines; the other two say more.
key-try-again = Try again.

key-try-log = The log of the app has the details.

# On a button.
key-around-device = Keep it on this device

key-around-phrase = Use recovery phrase instead

# $added (String) - a day: "14 Mar 2026"
# $used (String) - when it was used last: "5 min ago", or a day
key-added-used = Added { $added }, last used { $used }

# $added (String) - a day: "14 Mar 2026"
key-added = Added { $added }

# Shown for a moment after a press on a button.
copied-phrase = Recovery phrase copied

copied-fingerprint = Fingerprint copied
copied-party-key = Party key copied
key-removed = Key removed
