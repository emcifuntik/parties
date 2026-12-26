package app.parties.client;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentProviderClient;
import android.content.Intent;
import android.content.res.AssetFileDescriptor;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.RemoteException;
import android.os.ext.SdkExtensions;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.util.Log;

import androidx.annotation.Nullable;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;

/**
 * The files of the phone: the choice of the system, the application that has a chosen file, and where downloads go.
 *
 * <p>The library calls the methods by their names, from {@code src/phone_files.rs}, on threads that may block. The rules
 * are there; this does what it is told. No name and no address is logged.
 */
final class Files {
  /** The number of the request for {@link Activity#onActivityResult}. */
  static final int REQUEST = 1;

  /** The answers of {@link #copy}. */
  private static final int COPIED = 0;
  private static final int NO_ROOM = 1;
  private static final int UNREADABLE = 2;

  private static final String LOG = "Parties";
  private static final String ANY = "*/*";
  private static final String PICTURES = "image/*";
  private static final int NO_CHOICE = 0;
  private static final int BUFFER = 64 * 1024;

  private final Activity activity;

  /**
   * The number the library knows the open choice by. On the main thread. An activity the system made anew has none: a
   * choice that was open in the process before it answers to nobody.
   */
  private int open = NO_CHOICE;

  Files(Activity activity) {
    this.activity = activity;
  }

  /** The addresses the user chose under this number, none if none; null if the phone has nothing to choose with. */
  private static native void chosen(int number, @Nullable String[] addresses);

  /** Asks for one picture, or for as many files as {@code most}. The answer goes to {@link #chosen}. */
  void choose(int number, boolean picture, int most) {
    activity.runOnUiThread(() -> {
      open = number;
      for (Intent choice : picture ? picture() : files(most)) {
        try {
          activity.startActivityForResult(choice, REQUEST);
          return;
        } catch (ActivityNotFoundException | SecurityException missing) {
          Log.w(LOG, "a choice of files is missing: " + missing.getClass().getSimpleName());
        }
      }
      open = NO_CHOICE;
      chosen(number, null);
    });
  }

  /** On the main thread, from the activity. The user went back without a choice when there is no result. */
  void onAnswer(int result, @Nullable Intent data) {
    int number = open;
    open = NO_CHOICE;
    if (number != NO_CHOICE) {
      chosen(number, result == Activity.RESULT_OK && data != null ? addresses(data) : new String[0]);
    }
  }

  private static String[] addresses(Intent data) {
    List<String> addresses = new ArrayList<>();
    ClipData clip = data.getClipData();
    if (clip != null) {
      for (int index = 0; index < clip.getItemCount(); index++) {
        addresses.add(String.valueOf(clip.getItemAt(index).getUri()));
      }
    } else if (data.getData() != null) {
      addresses.add(data.getData().toString());
    }
    return addresses.toArray(new String[0]);
  }

  /** The ways to choose files, best first: the documents with the photos and videos beside them, and those alone. */
  private static List<Intent> files(int most) {
    Intent documents = documents(ANY).putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
    if (!hasPhotoPicker()) {
      return List.of(documents);
    }
    Intent photos = new Intent(MediaStore.ACTION_PICK_IMAGES);
    // It answers with an error for more than it can, and for one, which it gives without being told.
    int photosAtOnce = Math.min(most, MediaStore.getPickImagesMaxLimit());
    if (photosAtOnce > 1) {
      photos.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, photosAtOnce);
    }
    Intent both = Intent.createChooser(documents, null).putExtra(Intent.EXTRA_INITIAL_INTENTS, new Intent[] {photos});
    return List.of(both, documents);
  }

  private static List<Intent> picture() {
    Intent documents = documents(PICTURES);
    return hasPhotoPicker()
        ? List.of(new Intent(MediaStore.ACTION_PICK_IMAGES).setType(PICTURES), documents)
        : List.of(documents);
  }

  private static Intent documents(String type) {
    return new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType(type);
  }

  /** Android 13 has it, and an older one that was given it with an update of its modules. */
  private static boolean hasPhotoPicker() {
    return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
        || Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
            && SdkExtensions.getExtensionVersion(Build.VERSION_CODES.R) >= 2;
  }

  /**
   * The application that has the file; null if there is none. By an unstable reference: with the one the resolver takes
   * by itself, the system ends our process, and the call with it, when that application dies while its file is open.
   */
  @Nullable private ContentProviderClient owner(Uri file) {
    return activity.getContentResolver().acquireUnstableContentProviderClient(file);
  }

  /** The name the application that has the file tells, or null. */
  @Nullable String nameOf(String address) {
    Uri file = Uri.parse(address);
    String[] name = {OpenableColumns.DISPLAY_NAME};
    try (ContentProviderClient owner = owner(file);
        Cursor found = owner == null ? null : owner.query(file, name, null, null, null)) {
      return found != null && found.moveToFirst() ? found.getString(0) : null;
    } catch (RemoteException | RuntimeException refused) {
      // Another application's: it may throw what it likes, and die.
      Log.w(LOG, "a chosen file tells no name: " + refused.getClass().getSimpleName());
      return null;
    }
  }

  /** The directory the system may empty when it needs room. */
  String cache() {
    return activity.getCacheDir().getPath();
  }

  /** How much there is free for {@link #cache}. */
  long freeBytes() {
    return activity.getCacheDir().getUsableSpace();
  }

  /** Copies the file to this path, no more than {@code most} bytes of it. Gives up when the copy is deleted. */
  int copy(String address, String to, long most) {
    Uri file = Uri.parse(address);
    try (ContentProviderClient owner = owner(file)) {
      if (owner == null) {
        return UNREADABLE;
      }
      int copied = copy(owner, file, new File(to), most);
      return copied == COPIED && !isAlive(owner, file) ? UNREADABLE : copied;
    } catch (IOException | RemoteException | RuntimeException refused) {
      Log.w(LOG, "a chosen file could not be read: " + refused.getClass().getSimpleName());
      return UNREADABLE;
    }
  }

  private static int copy(ContentProviderClient owner, Uri file, File copy, long most)
      throws IOException, RemoteException {
    byte[] buffer = new byte[BUFFER];
    // What `ContentResolver.openInputStream` asks for: it opens a file that its owner makes on demand too.
    try (AssetFileDescriptor opened = owner.openTypedAssetFileDescriptor(file, ANY, null);
        InputStream from = opened == null ? null : opened.createInputStream();
        FileOutputStream into = new FileOutputStream(copy)) {
      if (from == null) {
        return UNREADABLE;
      }
      long left = most;
      for (int read = from.read(buffer); read >= 0; read = from.read(buffer)) {
        if (read > left) {
          return NO_ROOM;
        }
        if (!copy.exists()) {
          return UNREADABLE;
        }
        if (!written(into, buffer, read)) {
          return NO_ROOM;
        }
        left -= read;
      }
      return COPIED;
    }
  }

  /** A pipe ends the same way when all of the file came and when the application at its other end died half way. */
  private static boolean isAlive(ContentProviderClient owner, Uri file) {
    try {
      owner.getType(file);
      return true;
    } catch (RemoteException died) {
      return false;
    } catch (RuntimeException refused) {
      return true;
    }
  }

  /** What our own storage refuses is told from what the other application does. */
  private static boolean written(FileOutputStream into, byte[] buffer, int count) {
    try {
      into.write(buffer, 0, count);
      return true;
    } catch (IOException full) {
      return false;
    }
  }

  /** Whether all applications share the folder of the downloads, and its path; nothing while the storage is away. */
  @SuppressWarnings("deprecation") // The library writes by path, and this is the one way to the path.
  String[] downloads() {
    // Android 10 has the folder too and lets nobody write there by a path.
    boolean shared = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R;
    File folder = shared
        ? Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        : activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
    if (folder == null || !Environment.MEDIA_MOUNTED.equals(Environment.getExternalStorageState())) {
      return new String[0];
    }
    return new String[] {String.valueOf(shared), folder.getPath()};
  }
}
