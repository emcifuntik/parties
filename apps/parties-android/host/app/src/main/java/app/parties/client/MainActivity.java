package app.parties.client;

import android.os.Bundle;

import androidx.annotation.NonNull;
import androidx.core.view.WindowCompat;

import com.google.androidgamesdk.GameActivity;

/** The window, and what of the system the library reaches through it. Everything else is in the library. */
public class MainActivity extends GameActivity {
  static {
    System.loadLibrary("parties_android");
  }

  private CallAudio callAudio;

  @Override
  protected void onCreate(Bundle savedInstanceState) {
    // Before the library runs, which `super.onCreate` starts.
    callAudio = new CallAudio(this);
    super.onCreate(savedInstanceState);
    // Before Android 15 the system keeps the window out of its bars and the keyboard, and lurq, whose safe area has
    // them too, would leave room for them a second time.
    WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
  }

  /** Called by the library, by its name. */
  CallAudio callAudio() {
    return callAudio;
  }

  @Override
  public void onRequestPermissionsResult(int request, @NonNull String[] permissions, @NonNull int[] results) {
    super.onRequestPermissionsResult(request, permissions, results);
    callAudio.onAnswer(request, results);
  }
}
