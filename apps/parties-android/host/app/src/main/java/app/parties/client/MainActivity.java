package app.parties.client;

import android.Manifest;
import android.os.Bundle;
import android.os.Process;
import android.view.KeyEvent;
import android.view.WindowManager;

import androidx.annotation.NonNull;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.google.androidgamesdk.GameActivity;

/** The window, and what of the system the library reaches through it. Everything else is in the library. */
public class MainActivity extends GameActivity {
  static {
    System.loadLibrary("parties_android");
  }

  /** Whether the library runs in this process, or did. */
  private static boolean libraryStarted;

  private Permissions permissions;
  private CallAudio callAudio;

  private boolean shown;
  private boolean focused;

  /** A button of the notification was pressed. */
  static native void press(int button);

  /** Whether the window is on the screen, and whether it has the focus. The library keeps the last word. */
  private static native void windowSeen(boolean shown, boolean focused);

  /** The activity ends: the library closes its window. */
  private static native void activityEnds();

  @Override
  protected void onCreate(Bundle savedInstanceState) {
    // Before the library runs, which `super.onCreate` starts.
    permissions = new Permissions(this);
    callAudio = new CallAudio(this, permissions);
    if (libraryStarted) {
      // A second activity before the first was destroyed. `super.onCreate` waits for the library to be done with the
      // first, and that one is told to end only by its `onDestroy`, which comes later.
      activityEnds();
    }
    libraryStarted = true;
    super.onCreate(savedInstanceState);
    // Before Android 15 the system keeps the window out of its bars and the keyboard, and lurq, whose safe area has
    // them too, would leave room for them a second time.
    WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
  }

  @Override
  protected void onStart() {
    super.onStart();
    shown = true;
    windowSeen(shown, focused);
  }

  @Override
  protected void onStop() {
    shown = false;
    windowSeen(shown, focused);
    super.onStop();
  }

  /**
   * The user is at this window. Not `onResume`: beside another application both are resumed, and one stays so under the
   * notifications that are pulled down over it. A question for a permission takes the focus too.
   */
  @Override
  public void onWindowFocusChanged(boolean hasFocus) {
    super.onWindowFocusChanged(hasFocus);
    focused = hasFocus;
    windowSeen(shown, focused);
  }

  @Override
  protected void onResume() {
    super.onResume();
    permissions.setInFront(true);
    CallService.retry(this);
  }

  @Override
  protected void onPause() {
    permissions.setInFront(false);
    super.onPause();
  }

  @Override
  protected void onDestroy() {
    activityEnds();
    // Waits for the library, which leaves the room and stops within a few seconds.
    super.onDestroy();
    CallService.end(this);
    // The library runs once in a process. Android would keep this one and start the next activity in it.
    Process.killProcess(Process.myPid());
  }

  /** Called by the library, by its name. */
  CallAudio callAudio() {
    return callAudio;
  }

  /** Called by the library, by its name, on a thread of its own. */
  String[] videoDecoders() {
    return VideoDecoders.list();
  }

  /** Called by the library, by its name, on a thread of its own: the user is in a room, or what is said of it changed. */
  void showCall(
      String title,
      String text,
      String hidden,
      int microphoneButton,
      String microphoneLabel,
      String leaveLabel,
      String channel) {
    CallService.Call call = new CallService.Call(
        title, text, hidden, microphoneButton, microphoneLabel, leaveLabel, channel);
    // Both in one dialog. The room is about to ask for the microphone by itself.
    permissions.want(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS);
    runOnUiThread(() -> CallService.show(this, call));
  }

  /** Called by the library, by its name, on a thread of its own: the user is in no room any more. */
  void endCall() {
    runOnUiThread(() -> CallService.end(this));
  }

  /** Called by the library, by its name, on a thread of its own: the user went back from the first page. */
  void toBackground() {
    // Not `finish`, which would end the call with the activity.
    runOnUiThread(() -> moveTaskToBack(true));
  }

  /**
   * Called by the library, by its name, on a thread of its own: a stream fills the phone or does not any more, and the
   * user looks at one or does not. A finger from the edge brings hidden bars back for a moment. How light the icons in
   * them are is not touched.
   */
  void setScreen(boolean hidesBars, boolean staysLit) {
    runOnUiThread(() -> {
      WindowInsetsControllerCompat bars = WindowCompat.getInsetsController(getWindow(), getWindow().getDecorView());
      if (hidesBars) {
        bars.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        bars.hide(WindowInsetsCompat.Type.systemBars());
      } else {
        bars.show(WindowInsetsCompat.Type.systemBars());
      }
      if (staysLit) {
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
      } else {
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
      }
    });
  }

  /** One press of Back is one step back however long it is held: the window does not tell a repeated key from a new one. */
  @Override
  public boolean onKeyDown(int key, KeyEvent event) {
    return key == KeyEvent.KEYCODE_BACK && event.getRepeatCount() > 0 || super.onKeyDown(key, event);
  }

  @Override
  public void onRequestPermissionsResult(int request, @NonNull String[] asked, @NonNull int[] results) {
    super.onRequestPermissionsResult(request, asked, results);
    permissions.onAnswer(request, results);
    CallService.retry(this);
  }
}
