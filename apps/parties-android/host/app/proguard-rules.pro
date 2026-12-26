# What R8 takes out of the release build, and what it leaves under its name.

# --- Nothing that is typed goes to the log of the phone.
#
# `InputConnection` of GameActivity 4.4.0 writes the text of an input with Log.d: `setState`, `setComposingText`,
# `commitText`, `getSelectedText` and `processKeyEvent` the text itself, `onKey` and `sendKeyEvent` each key. So recovery
# phrases, join codes and messages would stand there. The debug build still does it.
# The two levels below hold all of that. What stays above them has no text in it: Log.i of GameActivity names its
# library, and of `InputConnection` a length that is wrong; Log.w says that there is no input.
# This holds for every library of the package and for our own Java.
-assumenosideeffects class android.util.Log {
  public static int v(...);
  public static int d(...);
}

# --- What our library calls by its name (`jni_str!` in ../../src).
#
# A method that is new there comes here too: ../../check_apk.py finds one that is missing. It looks for the rest as well,
# which others keep. The native methods have their names from the rules of the Android plugin. What the C++ of
# GameActivity looks up is marked with @Keep in GameActivity, and the rules of AndroidX keep that.
-keep class app.parties.client.MainActivity {
  *** callAudio();
  *** clipboard();
  *** files();
  *** zone();
  *** videoDecoders();
  *** showCall(...);
  *** endCall();
  *** showNotice(...);
  *** clearNotices();
  *** toBackground();
  *** setScreen(...);
  *** setSecrecy(...);
}
-keep class app.parties.client.CallAudio {
  *** microphone();
  *** devices();
  *** focus();
  *** mode();
  *** begin();
  *** choose(...);
  *** end();
}
-keep class app.parties.client.Clipboard {
  *** put(...);
  *** take(...);
}
-keep class app.parties.client.Files {
  *** cache();
  *** nameOf(...);
  *** freeBytes();
  *** copy(...);
  *** choose(...);
  *** downloads();
}
-keep class app.parties.client.Zone {
  *** offset(...);
}
