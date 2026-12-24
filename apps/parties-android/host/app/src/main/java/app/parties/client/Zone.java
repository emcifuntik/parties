package app.parties.client;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;

import java.util.TimeZone;

/** The time zone of the phone, for the times in the window. The library calls it from {@code src/phone_zone.rs}. */
final class Zone extends BroadcastReceiver {
  /** {@link Intent#EXTRA_TIMEZONE}, which has a name in the SDK since Android 11 and was sent before. */
  private static final String ZONE = "time-zone";

  private volatile TimeZone zone = TimeZone.getDefault();

  /** The zone is another one from now on. */
  private static native void changed();

  void follow(Activity activity) {
    activity.registerReceiver(this, new IntentFilter(Intent.ACTION_TIMEZONE_CHANGED));
  }

  void end(Activity activity) {
    activity.unregisterReceiver(this);
  }

  /** From the system alone, on the main thread. */
  @Override
  public void onReceive(Context context, Intent intent) {
    // Nothing says whether the default of this process is the new one already.
    String id = intent.getStringExtra(ZONE);
    zone = id == null ? TimeZone.getDefault() : TimeZone.getTimeZone(id);
    changed();
  }

  /** How far the clock of the phone is ahead of UTC at this moment, in milliseconds: with the summer time of then. */
  int offset(long unixMillis) {
    return zone.getOffset(unixMillis);
  }
}
