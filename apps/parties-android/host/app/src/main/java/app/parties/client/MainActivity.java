package app.parties.client;

import android.os.Bundle;

import androidx.core.view.WindowCompat;

import com.google.androidgamesdk.GameActivity;

/** The window. Everything else is in the library, from its {@code android_main} on. */
public class MainActivity extends GameActivity {
  static {
    System.loadLibrary("parties_android");
  }

  @Override
  protected void onCreate(Bundle savedInstanceState) {
    super.onCreate(savedInstanceState);
    // Before Android 15 the system keeps the window out of its bars and the keyboard, and lurq, whose safe area has
    // them too, would leave room for them a second time.
    WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
  }
}
