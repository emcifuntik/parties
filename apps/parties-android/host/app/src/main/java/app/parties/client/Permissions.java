package app.parties.client;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.os.Build;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * The questions for permissions. Each is asked once in a run of the program, and never two dialogs at once: the system
 * answers a second request by itself, with nothing, while the first is on the screen.
 */
final class Permissions {
  private static final int REQUEST = 1;

  /** What can be asked for, in the order it is asked. */
  private static final String[] QUESTIONS = {
    Manifest.permission.RECORD_AUDIO,
    Manifest.permission.POST_NOTIFICATIONS,
  };

  private enum Question { WANTED, ON_THE_SCREEN, ANSWERED }

  private final Activity activity;

  /** What was wanted in this run, and what came of it. Only the main thread writes it. */
  private final Map<String, Question> questions = new ConcurrentHashMap<>();

  private boolean inFront;

  Permissions(Activity activity) {
    this.activity = activity;
  }

  boolean isGranted(String permission) {
    return activity.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
  }

  /** Whether the user was asked in this run and has answered. */
  boolean isAnswered(String permission) {
    return questions.get(permission) == Question.ANSWERED;
  }

  /** Asks as soon as the window is in front and no other question is. On any thread, and as often as one likes. */
  void want(String... permissions) {
    activity.runOnUiThread(() -> {
      for (String permission : permissions) {
        questions.putIfAbsent(permission, Question.WANTED);
      }
      ask();
    });
  }

  /** On the main thread, from the activity. */
  void setInFront(boolean inFront) {
    this.inFront = inFront;
    ask();
  }

  /** On the main thread, from the activity. No result at all means that the question was taken away unanswered. */
  void onAnswer(int request, int[] results) {
    if (request == REQUEST) {
      Question now = results.length == 0 ? Question.WANTED : Question.ANSWERED;
      questions.replaceAll((permission, before) -> before == Question.ON_THE_SCREEN ? now : before);
    }
  }

  private void ask() {
    if (!inFront || questions.containsValue(Question.ON_THE_SCREEN)) {
      return;
    }
    List<String> open = new ArrayList<>();
    for (String permission : QUESTIONS) {
      if (questions.get(permission) == Question.WANTED && isAsked(permission) && !isGranted(permission)) {
        questions.put(permission, Question.ON_THE_SCREEN);
        open.add(permission);
      }
    }
    if (!open.isEmpty()) {
      activity.requestPermissions(open.toArray(new String[0]), REQUEST);
    }
  }

  /** Before Android 13 every application may show notifications. */
  private static boolean isAsked(String permission) {
    return !permission.equals(Manifest.permission.POST_NOTIFICATIONS)
        || Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU;
  }
}
