package app.parties.client;

import android.Manifest;
import android.content.pm.PackageManager;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;

import androidx.appcompat.app.AppCompatActivity;
import androidx.lifecycle.Lifecycle;

import java.util.ArrayList;
import java.util.List;

/**
 * What a call needs of the phone beside its streams: the mode, the device, the permission for the microphone.
 *
 * <p>The library calls the methods by their names, from {@code src/call_audio.rs}, on the one thread that has the audio
 * devices; only {@link #end} may come from another, and never while {@link #begin} or {@link #choose} runs. The rules are
 * there; this does what it is told. Which device is meant is {@link AudioDeviceInfo#getId}.
 */
final class CallAudio {
  /** The answers of {@link #microphone}. */
  private static final int GRANTED = 0;
  private static final int BEING_ASKED = 1;
  private static final int REFUSED = 2;

  private static final int PERMISSION_REQUEST = 1;

  /** Where a call goes on Android 10 and 11 when the speakerphone is off: the first of these the phone has. */
  private static final int[] WITHOUT_SPEAKERPHONE = {
    AudioDeviceInfo.TYPE_WIRED_HEADSET,
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_USB_HEADSET,
    AudioDeviceInfo.TYPE_USB_DEVICE,
    AudioDeviceInfo.TYPE_BUILTIN_EARPIECE,
  };

  private enum Question { NOT_ASKED, ON_THE_SCREEN, ANSWERED }

  private final AppCompatActivity activity;
  private final AudioManager manager;

  /** Only the main thread writes it. */
  private volatile Question question = Question.NOT_ASKED;

  private volatile boolean speakerphoneBefore;

  CallAudio(AppCompatActivity activity) {
    this.activity = activity;
    manager = activity.getSystemService(AudioManager.class);
  }

  /** Whether the microphone may be used. Puts the question on the screen if this run of the program has not. */
  int microphone() {
    // First, because the user can change their mind in the settings of the system at any time.
    if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
      return GRANTED;
    }
    switch (question) {
      case ANSWERED:
        return REFUSED;
      case NOT_ASKED:
        activity.runOnUiThread(this::ask);
        return BEING_ASKED;
      default:
        return BEING_ASKED;
    }
  }

  /** On the main thread. A window that is not in front asks later: {@link #microphone} is called every second. */
  private void ask() {
    boolean inFront = activity.getLifecycle().getCurrentState().isAtLeast(Lifecycle.State.RESUMED);
    if (question == Question.NOT_ASKED && inFront) {
      question = Question.ON_THE_SCREEN;
      activity.requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, PERMISSION_REQUEST);
    }
  }

  /** On the main thread, from the activity. No result at all means that the question was taken away unanswered. */
  void onAnswer(int request, int[] results) {
    if (request == PERMISSION_REQUEST) {
      question = results.length == 0 ? Question.NOT_ASKED : Question.ANSWERED;
    }
  }

  /** The id of the current device, or an empty string, and then the id, the type and the name of each device. */
  String[] devices() {
    List<AudioDeviceInfo> devices = selectable();
    AudioDeviceInfo current = current(devices);
    List<String> lines = new ArrayList<>();
    lines.add(current == null ? "" : String.valueOf(current.getId()));
    for (AudioDeviceInfo device : devices) {
      lines.add(String.valueOf(device.getId()));
      lines.add(String.valueOf(device.getType()));
      lines.add(String.valueOf(device.getProductName()));
    }
    return lines.toArray(new String[0]);
  }

  @SuppressWarnings("deprecation") // What Android 10 and 11 have.
  void begin() {
    if (!choosesDevices()) {
      speakerphoneBefore = manager.isSpeakerphoneOn();
    }
    manager.setMode(AudioManager.MODE_IN_COMMUNICATION);
  }

  /** Whether the device is there and was taken. */
  @SuppressWarnings("deprecation") // What Android 10 and 11 have.
  boolean choose(int id) {
    for (AudioDeviceInfo device : selectable()) {
      if (device.getId() == id) {
        if (choosesDevices()) {
          return manager.setCommunicationDevice(device);
        }
        manager.setSpeakerphoneOn(isSpeaker(device));
        return true;
      }
    }
    return false;
  }

  @SuppressWarnings("deprecation") // What Android 10 and 11 have.
  void end() {
    try {
      if (choosesDevices()) {
        manager.clearCommunicationDevice();
      } else {
        manager.setSpeakerphoneOn(speakerphoneBefore);
      }
    } finally {
      // MODE_NORMAL takes back what this application asked for. If another one is in a call, the system goes back to its
      // mode by itself. The mode that was read before the call would be a new claim to it, held for as long as we live.
      manager.setMode(AudioManager.MODE_NORMAL);
    }
  }

  /** Android 12 chooses the device of a call. Before it there is the switch of the speakerphone. */
  private static boolean choosesDevices() {
    return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S;
  }

  private static boolean isSpeaker(AudioDeviceInfo device) {
    return device.getType() == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER;
  }

  private List<AudioDeviceInfo> selectable() {
    if (choosesDevices()) {
      return manager.getAvailableCommunicationDevices();
    }
    AudioDeviceInfo[] outputs = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
    List<AudioDeviceInfo> selectable = new ArrayList<>();
    addFirst(selectable, outputs, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER);
    addFirst(selectable, outputs, WITHOUT_SPEAKERPHONE);
    return selectable;
  }

  /** Adds the first device of the first of these types that is there. */
  private static void addFirst(List<AudioDeviceInfo> to, AudioDeviceInfo[] devices, int... types) {
    for (int type : types) {
      for (AudioDeviceInfo device : devices) {
        if (device.getType() == type) {
          to.add(device);
          return;
        }
      }
    }
  }

  @SuppressWarnings("deprecation") // What Android 10 and 11 have.
  private AudioDeviceInfo current(List<AudioDeviceInfo> devices) {
    if (choosesDevices()) {
      return manager.getCommunicationDevice();
    }
    boolean onSpeaker = manager.isSpeakerphoneOn();
    for (AudioDeviceInfo device : devices) {
      if (isSpeaker(device) == onSpeaker) {
        return device;
      }
    }
    return null;
  }
}
