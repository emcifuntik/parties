### The installer of the Windows client: its dialogs, which are the system's
### own (a title, a text, and a button beside "Cancel"), and what it says
### when something went wrong.
###
### How these files work: docs/architecture/16-translation.md.

## "Install", "Repair", "Update"

# $version (String) - a version number: 2.1.0
install-title = Install Parties { $version }?
# "For you alone": for this account of Windows, not for the others.
install-text = It is installed for you alone. Parties opens when it is done.
install-go = Install
# The check box of the dialog.
install-start-with-system = Start Parties when I sign in

# $version (String) - a version number: 2.1.0
repair-title = Repair Parties { $version }?
repair-text = This version is installed already. Its files are written anew; your parties and settings stay as they are.
repair-go = Repair

# $version (String) - the version that is installed then: 2.1.0
update-title = Update Parties to { $version }?
# $version (String) - the version that is there: 2.0.0
update-text = Version { $version } is installed. Parties closes for the update and opens again; your parties and settings stay as they are.
update-go = Update

install-failed-title = Parties was not installed
installed-title = Parties is installed
# $warnings (String) - what did not work, a line each
installed-with-warnings =
    It works, but:
    { $warnings }

## "Remove"

remove-title = Remove Parties?
remove-text = Your identity, your parties and your settings stay on this computer unless you remove them too. An identity that is removed comes back only with its recovery phrase or its key.
remove-go = Remove
# The check box of the dialog.
remove-data = Remove my identity and all data as well

removed-title = Parties was removed
removed-with-data = Your data was removed from this computer too.
removed-data-stays = Your identity, your parties and your settings are still on this computer: installing Parties again brings them back.
# Under one of the two texts above, after an empty line.
# $left (String) - what is left and why, a line each
removed-but-left =
    This could not be removed:
    { $left }
remove-failed-title = Parties was not removed

## The client runs: it has to be closed first

running-title = Parties is still running
running-in-call = You are in a call. Leave it and close Parties, then try again.
running-text = Close Parties, then try again. It may be in the notification area next to the clock.

## Why it was not installed or removed
##
## The text of the dialogs "Parties was not installed" and "Parties was not
## removed".

could-not-start = The installer of Parties could not start
# $version (String) - the version that is there: 2.1.0
error-newer = version { $version } is installed, which is newer than this one
error-busy = another installer of Parties is running
error-running = Parties is still running
error-not-installed = Parties is not installed
# Windows does not say where programs of a user belong.
error-no-app-folder = the system names no folder for applications
# $reason (String) - what is wrong with it, in technical words, in English
error-package = the package is damaged: { $reason }
# $file (String) - the name of a file
error-package-file = the file { $file } of the package is damaged
# $reason (String) - one of the next two messages
error-contents = this installer does not carry the client: { $reason }
# $file (String) - the name of a file
contents-missing = { $file } is missing
# $file (String) - the name of a file
contents-foreign = { $file } does not belong
# What was not done, and what Windows says of it.
# $what (String) - one of the messages below, or the name of a file
# $error (String) - the words of Windows
error-because = { $what }: { $error }
disk-no-folder = the folder of the client could not be made
disk-not-writable = the folder of the client is not writable
# $file (String) - the name of a file
disk-not-written = { $file } could not be written
# $file (String) - the name of a file
disk-not-replaced = { $file } could not be replaced
disk-no-record = the record of the installation could not be written
disk-client-unreadable = the installed client could not be looked at
disk-folder-unreadable = the folder of the client could not be read

## What did not work although Parties is installed

warning-links = links do not open Parties
# "Installed apps" is the page of the settings of Windows.
warning-list = Parties is not in the list of installed apps
warning-shortcut = there is no shortcut in the start menu
error-no-shortcut = the shortcut could not be written
# What the start menu says of the program when the pointer rests on it.
shortcut-description = Voice, chat and screen sharing

## What is left after Parties was removed

left-identity = the key of the identity is still in the credential store
left-shortcut = the shortcut is left
left-registry = the registry
left-data = the data
left-downloads = the downloads
left-list = the list of installed apps
left-program = the program that removes Parties
left-record = the record
# The client was asked to remove the key and said no.
left-client-refused = the client reported a failure
