package app.parties.client;

import android.Manifest;
import android.app.Notification;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;

import androidx.annotation.Nullable;
import androidx.core.app.NotificationChannelCompat;
import androidx.core.app.NotificationCompat;
import androidx.core.app.NotificationManagerCompat;

/**
 * Keeps the client running while the user is in a voice room, and shows the notification that goes with it.
 *
 * <p>What it shows comes from the library, through {@link MainActivity}. Everything here is on the main thread. The names
 * in it are never logged, and stay in this process until they are in the notification: an {@link Intent} would carry them
 * into the reports of the system.
 *
 * <p>Whatever the system refuses is logged, and the call goes on without it.
 *
 * <p>The system makes and destroys services a while after it was asked to, and a new one may be asked for before the last
 * is gone. So there may be several objects of this class, and at most one of them is the service of the call: {@link
 * #running}, which has taken a start of the {@link #turn} that is on. {@link #end} begins the next turn, so nothing that
 * was asked for before it, and comes after it, becomes the service of a later call; and an object that was told to stop
 * is never {@link #running} again. An object without a call stops with the number of its own start, which the system
 * ignores when a newer start is on its way to it.
 */
public final class CallService extends Service {
  /** The numbers of {@code Order} in {@code src/java_numbers.rs}; 0 is no button. */
  private static final int LEAVE = 3;

  private static final String LOG = "Parties";
  private static final String CHANNEL = "call";
  private static final String BUTTON = "button";
  private static final String TURN = "turn";
  private static final int NOTIFICATION = 1;
  private static final int NOT_IN_FOREGROUND = 0;

  /** What the notification says of the room. */
  static final class Call {
    final String title;
    final String text;
    final String hidden;
    final int microphoneButton;
    final String microphoneLabel;
    final String leaveLabel;
    final String channel;

    Call(
        String title,
        String text,
        String hidden,
        int microphoneButton,
        String microphoneLabel,
        String leaveLabel,
        String channel) {
      this.title = title;
      this.text = text;
      this.hidden = hidden;
      this.microphoneButton = microphoneButton;
      this.microphoneLabel = microphoneLabel;
      this.leaveLabel = leaveLabel;
      this.channel = channel;
    }
  }

  /** The room the user is in, or null. */
  private static @Nullable Call call;

  /** Counts the calls that ended. */
  private static int turn;

  /** The service of the call; null until it has started, and from the end of the call on. */
  private static @Nullable CallService running;

  private PowerManager.WakeLock awake;

  /** The type the service is in the foreground with. */
  private int type = NOT_IN_FOREGROUND;

  static void show(Context context, Call shown) {
    call = shown;
    if (running == null) {
      start(context);
    } else {
      running.update();
    }
  }

  static void end(Context context) {
    call = null;
    turn++;
    if (running != null) {
      // Now, and not when the system gets to destroying it: a notification of the next call has the same number.
      running.stopForeground(STOP_FOREGROUND_REMOVE);
      running = null;
    }
    // One that was changed by `notify` alone, or that a service which the system took away has left.
    NotificationManagerCompat.from(context).cancel(NOTIFICATION);
    context.stopService(new Intent(context, CallService.class));
  }

  /** The user answered a question for a permission, or came back to the window: what was refused may be allowed now. */
  static void retry(Context context) {
    if (call == null) {
      return;
    }
    if (running == null) {
      start(context);
    } else {
      running.enterForeground();
    }
  }

  private static void start(Context context) {
    try {
      // Not `startForegroundService`: that ends the program if the user leaves the room before the service has started.
      // It is for a start from the background, and nobody enters a room there.
      context.startService(new Intent(context, CallService.class).putExtra(TURN, turn));
    } catch (IllegalStateException | SecurityException refused) {
      Log.w(LOG, "the call runs without its service: " + refused.getClass().getSimpleName());
    }
  }

  @Override
  public void onCreate() {
    super.onCreate();
    awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Parties:call");
    awake.acquire();
  }

  @Override
  public int onStartCommand(@Nullable Intent intent, int flags, int startId) {
    // A button has no turn: it is of the call whose service it reaches.
    if (call != null && intent != null && intent.getIntExtra(TURN, turn - 1) == turn) {
      running = this;
    }
    if (running != this) {
      // The user left before the service started, or a button outlived its call.
      stopSelf(startId);
      return START_NOT_STICKY;
    }
    int button = intent == null ? 0 : intent.getIntExtra(BUTTON, 0);
    if (button != 0) {
      MainActivity.press(button);
    }
    if (type == NOT_IN_FOREGROUND) {
      enterForeground();
    }
    return START_NOT_STICKY;
  }

  @Override
  public void onDestroy() {
    if (running == this) {
      // The system took it away. The next change of the call, or the window, starts another.
      running = null;
    }
    awake.release();
    super.onDestroy();
  }

  @Override
  public @Nullable IBinder onBind(Intent intent) {
    return null;
  }

  private void update() {
    if (type == NOT_IN_FOREGROUND) {
      enterForeground();
    } else if (call != null) {
      // Changes the notification of the service. Asking for the foreground again could be refused from the background.
      getSystemService(android.app.NotificationManager.class).notify(NOTIFICATION, notification(call));
    }
  }

  /** Enters the foreground, or enters it anew with the type that is allowed now. */
  private void enterForeground() {
    if (call == null) {
      return;
    }
    Notification notification = notification(call);
    if (!mayRecord() || !enterForeground(notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)) {
      enterForeground(notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
    }
  }

  private boolean enterForeground(Notification notification, int wanted) {
    try {
      startForeground(NOTIFICATION, notification, wanted);
      type = wanted;
      return true;
    } catch (IllegalStateException | SecurityException refused) {
      Log.w(LOG, "no service of the type " + wanted + ": " + refused.getClass().getSimpleName());
      return false;
    }
  }

  /** Android 10 has no type for the microphone, and needs none. */
  private boolean mayRecord() {
    return Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
        && checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
  }

  private Notification notification(Call call) {
    // Made again each time: that is how it follows the language.
    NotificationManagerCompat.from(this).createNotificationChannel(
        new NotificationChannelCompat.Builder(CHANNEL, NotificationManagerCompat.IMPORTANCE_LOW)
            .setName(call.channel)
            .setShowBadge(false)
            .build());
    NotificationCompat.Builder notification = common()
        .setContentTitle(call.title)
        .setContentText(call.text)
        .setPublicVersion(common().setContentTitle(call.hidden).build());
    if (call.microphoneButton != 0) {
      notification.addAction(0, call.microphoneLabel, press(call.microphoneButton));
    }
    return notification.addAction(0, call.leaveLabel, press(LEAVE)).build();
  }

  /** What the notification and its version for a locked screen have in common. */
  private NotificationCompat.Builder common() {
    return new NotificationCompat.Builder(this, CHANNEL)
        .setSmallIcon(R.drawable.ic_call)
        .setCategory(NotificationCompat.CATEGORY_CALL)
        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setShowWhen(false)
        .setContentIntent(openWindow(this));
  }

  /** What a tap on a notification does. */
  static PendingIntent openWindow(Context context) {
    // As the launcher does it, which brings the one window there is to the front.
    Intent intent = new Intent(context, MainActivity.class)
        .setAction(Intent.ACTION_MAIN)
        .addCategory(Intent.CATEGORY_LAUNCHER)
        .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
    return PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE);
  }

  private PendingIntent press(int button) {
    Intent intent = new Intent(this, CallService.class).putExtra(BUTTON, button);
    return PendingIntent.getService(this, button, intent, PendingIntent.FLAG_IMMUTABLE);
  }
}
