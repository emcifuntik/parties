package app.parties.client;

import android.app.NotificationManager;
import android.content.Context;
import android.service.notification.StatusBarNotification;

import androidx.core.app.NotificationChannelCompat;
import androidx.core.app.NotificationCompat;
import androidx.core.app.NotificationManagerCompat;

import java.util.HashSet;
import java.util.Set;

/**
 * The notifications of what happens in a party while the user is away: one for each party and each kind.
 *
 * <p>What they say comes from the library, through {@link MainActivity}, and is never logged. Everything here is on the
 * main thread. Without the permission the system shows none, and says nothing of it.
 */
final class Notices {
  /** The channels, by the numbers of {@code Channel} in {@code src/java_numbers.rs}. */
  private static final int MENTIONS = 1;

  /** How the tag of each begins, which tells them from the one of a call. */
  private static final String PARTY = "party-";

  private record Shown(String party, int kind) {}

  /** What this process showed. The system lists one only a while after it was given to it. */
  private static final Set<Shown> shown = new HashSet<>();

  private Notices() {}

  /** Shows one, in place of the last one of this kind in this party. */
  static void show(
      Context context, String party, int kind, int channel, String channelName, String title, String text, String hidden) {
    boolean mention = channel == MENTIONS;
    String id = mention ? "mentions" : "room";
    // Made again each time: that is how its name follows the language. How loud it is stays what the user made of it.
    NotificationManagerCompat.from(context).createNotificationChannel(
        new NotificationChannelCompat.Builder(
                id, mention ? NotificationManagerCompat.IMPORTANCE_DEFAULT : NotificationManagerCompat.IMPORTANCE_LOW)
            .setName(channelName)
            .build());
    NotificationCompat.Builder locked = common(context, id, mention).setContentTitle(hidden);
    NotificationCompat.Builder notification = common(context, id, mention)
        .setContentTitle(title)
        .setContentText(text)
        .setPublicVersion(locked.build());
    shown.add(new Shown(party, kind));
    context.getSystemService(NotificationManager.class).notify(party, kind, notification.build());
  }

  /** Takes all of them away, also those of a process that is gone. The one of a call stays. */
  static void clear(Context context) {
    NotificationManager manager = context.getSystemService(NotificationManager.class);
    for (Shown one : shown) {
      manager.cancel(one.party, one.kind);
    }
    shown.clear();
    for (StatusBarNotification one : manager.getActiveNotifications()) {
      if (one.getTag() != null && one.getTag().startsWith(PARTY)) {
        manager.cancel(one.getTag(), one.getId());
      }
    }
  }

  /** What a notification and its version for a locked screen have in common. */
  private static NotificationCompat.Builder common(Context context, String channel, boolean mention) {
    return new NotificationCompat.Builder(context, channel)
        .setSmallIcon(R.drawable.ic_call)
        .setCategory(mention ? NotificationCompat.CATEGORY_MESSAGE : NotificationCompat.CATEGORY_SOCIAL)
        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
        .setAutoCancel(true)
        .setContentIntent(CallService.openWindow(context));
  }
}
