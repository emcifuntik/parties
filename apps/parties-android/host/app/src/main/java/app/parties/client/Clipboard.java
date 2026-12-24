package app.parties.client;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;

import androidx.annotation.Nullable;

/**
 * The clipboard of the phone, for texts.
 *
 * <p>The library calls the methods by their names, from {@code src/phone_clipboard.rs}, on any thread. Android tells the
 * user of each time an application reads what another one put there, and gives it only to the one that has the focus.
 */
final class Clipboard {
  private final ClipboardManager manager;

  Clipboard(Context context) {
    manager = context.getSystemService(ClipboardManager.class);
  }

  /** Whether the text is there now. */
  boolean put(String text) {
    // The label is for other applications, and says nothing the user would see.
    manager.setPrimaryClip(ClipData.newPlainText("", text));
    return true;
  }

  /**
   * The text on the clipboard, at least the first {@code most} characters of it; null if there is none. What is no text is
   * left alone: to make one of an address, the system would read whatever it leads to.
   */
  @Nullable String take(int most) {
    ClipData clip = manager.getPrimaryClip();
    CharSequence text = clip == null || clip.getItemCount() == 0 ? null : clip.getItemAt(0).getText();
    if (text == null) {
      return null;
    }
    // A character is one or two of what Java counts.
    return text.subSequence(0, (int) Math.min(text.length(), 2L * most)).toString();
  }
}
