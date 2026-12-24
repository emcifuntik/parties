package app.parties.client;

import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecList;

import java.util.ArrayList;
import java.util.List;

/** The video decoders the phone has in hardware, which the library knows no other way to. */
final class VideoDecoders {
  private VideoDecoders() {}

  /**
   * Four lines for each decoder and each type it decodes, best first as the system lists them: the type, the name,
   * whether it has the feature "low-latency", and the numbers of its colour formats with commas between them.
   */
  static String[] list() {
    List<String> lines = new ArrayList<>();
    for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
      // An alias is a second name of a codec that is listed as well.
      if (info.isEncoder() || info.isAlias() || !info.isHardwareAccelerated()) {
        continue;
      }
      for (String type : info.getSupportedTypes()) {
        if (type.startsWith("video/")) {
          CodecCapabilities can = info.getCapabilitiesForType(type);
          lines.add(type);
          lines.add(info.getName());
          // The value of `FEATURE_LowLatency`, a constant since Android 11. An older system knows no such feature.
          lines.add(String.valueOf(can.isFeatureSupported("low-latency")));
          lines.add(joined(can.colorFormats));
        }
      }
    }
    return lines.toArray(new String[0]);
  }

  private static String joined(int[] numbers) {
    StringBuilder text = new StringBuilder();
    for (int number : numbers) {
      text.append(text.length() == 0 ? "" : ",").append(number);
    }
    return text.toString();
  }
}
