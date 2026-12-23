package app.parties.client;

import android.Manifest;
import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

import androidx.annotation.Nullable;

import java.util.ArrayList;
import java.util.List;

/**
 * What a call needs of the phone beside its streams: the mode, the audio focus, the device, the permission for the
 * microphone.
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

  /** Where a call goes on Android 10 and 11 when the speakerphone is off: the first of these the phone has. */
  private static final int[] WITHOUT_SPEAKERPHONE = {
    AudioDeviceInfo.TYPE_WIRED_HEADSET,
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_USB_HEADSET,
    AudioDeviceInfo.TYPE_USB_DEVICE,
    AudioDeviceInfo.TYPE_BUILTIN_EARPIECE,
  };

  /** The audio focus of one call. */
  private static final class Focus implements AudioManager.OnAudioFocusChangeListener {
    final AudioFocusRequest request = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(new AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .build())
        .setOnAudioFocusChangeListener(this, new Handler(Looper.getMainLooper()))
        .build();

    /** What the system last said of it. Written on the main thread. */
    volatile int state = AudioManager.AUDIOFOCUS_GAIN;

    @Override
    public void onAudioFocusChange(int change) {
      state = change;
    }
  }

  private final AudioManager manager;
  private final Permissions permissions;

  /** The one of the running call. A change that comes late, of a call that has ended, goes to an object nobody asks. */
  private volatile @Nullable Focus focus;

  private volatile boolean speakerphoneBefore;

  CallAudio(Context context, Permissions permissions) {
    manager = context.getSystemService(AudioManager.class);
    this.permissions = permissions;
  }

  /** Whether the microphone may be used. Puts the question on the screen if this run of the program has not. */
  int microphone() {
    // First, because the user can change their mind in the settings of the system at any time.
    if (permissions.isGranted(Manifest.permission.RECORD_AUDIO)) {
      return GRANTED;
    }
    if (permissions.isAnswered(Manifest.permission.RECORD_AUDIO)) {
      return REFUSED;
    }
    permissions.want(Manifest.permission.RECORD_AUDIO);
    return BEING_ASKED;
  }

  /** The last change of the audio focus the running call was told, one of {@code AudioManager.AUDIOFOCUS_*}. */
  int focus() {
    Focus current = focus;
    return current == null ? AudioManager.AUDIOFOCUS_GAIN : current.state;
  }

  /** The mode of the phone, one of {@code AudioManager.MODE_*}, whoever asked for it. */
  int mode() {
    return manager.getMode();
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
    Focus asked = new Focus();
    focus = asked;
    // Refused it changes nothing: the user entered the room, and hears it beside whatever plays.
    manager.requestAudioFocus(asked.request);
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
    Focus held = focus;
    focus = null;
    if (held != null) {
      manager.abandonAudioFocusRequest(held.request);
    }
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
