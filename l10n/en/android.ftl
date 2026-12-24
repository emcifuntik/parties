### What the Android client says that no other client does: what becomes of
### files. The notifications of every phone are in phone.ftl.
###
### How these files work: docs/architecture/16-translation.md.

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
