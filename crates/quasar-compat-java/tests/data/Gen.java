// Regenerates tests/data/java_reference.txt (JDK 21, fastutil-core 8.5.12):
//   javac -cp fastutil-core-8.5.12.jar Gen.java
//   java -cp fastutil-core-8.5.12.jar:. Gen > java_reference.txt
import java.util.*;
import it.unimi.dsi.fastutil.ints.*;
import it.unimi.dsi.fastutil.longs.*;
import it.unimi.dsi.fastutil.objects.*;

public class Gen {
  public static void main(String[] a) {
    StringBuilder o = new StringBuilder();
    long[] seeds = {0L, 42L, -1L, 123456789L, 0x5DEECE66DL};
    int[] bounds = {1, 2, 3, 7, 10, 100, 1 << 20, 1000000007, Integer.MAX_VALUE};
    for (long s : seeds) {
      Random r = new Random(s);
      o.append("random ").append(s);
      for (int i = 0; i < 4; i++) {
        o.append(" i").append(r.nextInt());
        for (int b : bounds) o.append(" b").append(r.nextInt(b));
        o.append(" l").append(r.nextLong());
        o.append(" z").append(r.nextBoolean() ? 1 : 0);
        o.append(" f").append(Float.floatToIntBits(r.nextFloat()));
        o.append(" d").append(Double.doubleToLongBits(r.nextDouble()));
        o.append(" g").append(Double.doubleToLongBits(r.nextGaussian()));
      }
      o.append("\n");
    }
    // fastutil sets: ops then iteration order.
    Random r = new Random(99);
    for (int round = 0; round < 6; round++) {
      IntOpenHashSet is = new IntOpenHashSet();
      LongOpenHashSet ls = new LongOpenHashSet();
      ObjectOpenHashSet<String> os = new ObjectOpenHashSet<>();
      StringBuilder ops = new StringBuilder();
      int n = 50 + round * 120;
      for (int i = 0; i < n; i++) {
        int k = round % 2 == 0 ? r.nextInt(200) - 20 : r.nextInt();
        boolean add = r.nextInt(4) != 0;
        ops.append(add ? " +" : " -").append(k);
        if (add) { is.add(k); ls.add((long) k * 2654435761L); os.add("k" + k); }
        else { is.remove(k); ls.remove((long) k * 2654435761L); os.remove("k" + k); }
      }
      o.append("ops").append(ops).append("\n");
      o.append("int");
      for (IntIterator it = is.iterator(); it.hasNext();) o.append(" ").append(it.nextInt());
      o.append("\nlong");
      for (LongIterator it = ls.iterator(); it.hasNext();) o.append(" ").append(it.nextLong());
      o.append("\nobj");
      for (String k : os) o.append(" ").append(k);
      o.append("\n");
    }
    // StrictMath.log (fdlibm) on awkward inputs.
    o.append("log");
    Random lr = new Random(5);
    double[] fixed = {1.0, 2.0, 0.5, 1e-300, 4.9e-324, 1.0000001, 0.9999999, 3.0, 10.0, 1e300};
    for (double x : fixed) o.append(" ").append(Double.doubleToLongBits(x)).append(":").append(Double.doubleToLongBits(StrictMath.log(x)));
    for (int i = 0; i < 2000; i++) { double x = lr.nextDouble() * Math.pow(10, lr.nextInt(40) - 20); o.append(" ").append(Double.doubleToLongBits(x)).append(":").append(Double.doubleToLongBits(StrictMath.log(x))); }
    o.append("\n");
    // Minecraft Mth sine table: 65536 floats from Math.sin; FNV-1a over the bits.
    long h = 0xcbf29ce484222325L;
    for (int i = 0; i < 65536; i++) { int b = Float.floatToIntBits((float) Math.sin(i * Math.PI * 2.0 / 65536.0)); for (int k = 0; k < 4; k++) { h ^= (b >>> (8 * k)) & 0xff; h *= 0x100000001b3L; } }
    o.append("mthsin ").append(h).append("\n");
    System.out.print(o);
  }
}
