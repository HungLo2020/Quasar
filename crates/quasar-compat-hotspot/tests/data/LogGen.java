// Regenerates tests/data/hotspot_log.txt on x86-64 HotSpot (OpenJDK 21):
//   javac -d gen LogGen.java && java -cp gen LogGen > hotspot_log.txt
// A larger run (java -cp gen LogGen 500000 > big.txt) can be checked with
// HOTSPOT_LOG_DATA=big.txt cargo test -p quasar-compat-hotspot.
// Lines are "bits:bits" of x and Math.log(x) (doubleToRawLongBits), for
// Gaussian-shaped arguments in (0, 1), random doubles across the whole
// exponent range, subnormals and special values.
import java.util.Random;

public class LogGen {
  public static void main(String[] a) {
    StringBuilder o = new StringBuilder();
    // Size from the first argument (default 1000; the committed file).
    int n = a.length > 0 ? Integer.parseInt(a[0]) : 1000;
    Random r = new Random(2026);
    for (int i = 0; i < n * 4; i++) {
      double v1 = 2 * r.nextDouble() - 1, v2 = 2 * r.nextDouble() - 1;
      double s = v1 * v1 + v2 * v2;
      if (s >= 1 || s == 0) continue;
      line(o, s);
    }
    for (int i = 0; i < n * 2; i++) {
      double x = Double.longBitsToDouble(r.nextLong() & 0x7fffffffffffffffL);
      if (Double.isNaN(x)) continue;
      line(o, x);
    }
    for (int i = 0; i < n / 4; i++) line(o, Double.longBitsToDouble(r.nextLong() & 0x000fffffffffffffL));
    for (int i = 0; i < n / 4; i++) line(o, 1.0 + (r.nextDouble() - 0.5) / 64);
    double[] special = {0.0, -0.0, 1.0, -1.0, Double.MIN_VALUE, Double.MIN_NORMAL, Double.MAX_VALUE,
        Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY, Math.E, 2.0, 0.5};
    for (double x : special) line(o, x);
    System.out.print(o);
  }

  static void line(StringBuilder o, double x) {
    o.append(Double.doubleToRawLongBits(x)).append(':').append(Double.doubleToRawLongBits(Math.log(x))).append('\n');
  }
}
