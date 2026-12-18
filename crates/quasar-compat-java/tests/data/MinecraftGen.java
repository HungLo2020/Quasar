// Regenerates tests/data/minecraft_reference.txt from a real Minecraft
// 1.21.10 server jar (JDK 21, x86-64 HotSpot):
//
//   1. Download server.jar for 1.21.10 from Mojang's version manifest and
//      unpack the bundled jar and libraries:
//        unzip server.jar 'META-INF/versions/*' 'META-INF/libraries/*'
//   2. CP="META-INF/versions/1.21.10/server-1.21.10.jar:$(find META-INF/libraries -name '*.jar' | tr '\n' ':')"
//      javac -proc:none -d gen -cp "$CP" MinecraftGen.java
//      java -cp "$CP:gen" quasar.gen.MinecraftGen > minecraft_reference.txt
//   (The class lives in a package: the obfuscated game classes are in the
//   signed default package, which an unsigned class may not join.)
//
// 1.21.10 is obfuscated, so classes and methods are called by their
// obfuscated names, resolved by hand from Mojang's server_mappings.txt for
// 1.21.10 (listed below). Every call goes through the game's own classes.
//
//   RandomSource                    bfq   (nextInt f, nextInt(int) a,
//                                          nextLong g, nextBoolean h,
//                                          nextFloat i, nextDouble j,
//                                          nextGaussian k, setSeed b,
//                                          forkPositional e)
//   XoroshiroRandomSource           eqq   (<init>(long), <init>(long,long))
//   LegacyRandomSource              epq   (<init>(long))
//   PositionalRandomFactory         eqc   (at(int,int,int) a)
//   WorldgenRandom                  eqo   (<init>(RandomSource),
//                                          setDecorationSeed a(long,int,int),
//                                          setFeatureSeed b(long,int,int),
//                                          setLargeFeatureSeed c(long,int,int),
//                                          setLargeFeatureWithSalt
//                                            a(long,int,int,int))
//   Mth                             bfh   (getSeed(int,int,int) b)
//
// MarsagliaPolarGaussian calls Math.log, HotSpot's x86-64 intrinsic. The
// "mathlog" line records Math.log for every argument the Gaussians below
// needed (from a twin generator), so the Rust test can check everything
// around the log with the log's real values plugged in.
package quasar.gen;

import java.lang.reflect.*;
import java.util.*;

public class MinecraftGen {
  static final int[] BOUNDS = {1, 2, 3, 7, 10, 100, 1 << 20, 1000000007, Integer.MAX_VALUE};
  static final TreeMap<Long, Long> LOGS = new TreeMap<>();
  static Class<?> RS;

  static Object call(Object o, String name, Class<?>[] types, Object... args) throws Exception {
    Method m = RS.getMethod(name, types);
    return m.invoke(o, args);
  }

  static Object call0(Object o, String name) throws Exception {
    return call(o, name, new Class<?>[0]);
  }

  // The same steps as MarsagliaPolarGaussian on a twin source, recording
  // every Math.log argument.
  static double twinGaussian(Object twin) throws Exception {
    while (true) {
      double v1 = 2.0 * (double) call0(twin, "j") - 1.0;
      double v2 = 2.0 * (double) call0(twin, "j") - 1.0;
      double s = v1 * v1 + v2 * v2;
      if (s < 1.0 && s != 0.0) {
        double log = Math.log(s);
        LOGS.put(Double.doubleToLongBits(s), Double.doubleToLongBits(log));
        return v1 * Math.sqrt(-2.0 * log / s);
      }
    }
  }

  // Draws a fixed sequence of values from `r`. `twin` is a source in the
  // same state that mirrors every draw; when `r` computes a fresh Gaussian,
  // the twin recomputes it with Math.log recorded, and when `r` answers from
  // its cache the twin skips the call (it has no cache to answer from).
  static void draw(StringBuilder o, Object r, Object twin, int rounds, boolean reseed) throws Exception {
    Class<?>[] I = {int.class};
    Class<?>[] J = {long.class};
    boolean cached = false;
    for (int i = 0; i < rounds; i++) {
      o.append(" i").append((int) call0(r, "f"));
      call0(twin, "f");
      for (int b : BOUNDS) {
        o.append(" b").append((int) call(r, "a", I, b));
        call(twin, "a", I, b);
      }
      o.append(" l").append((long) call0(r, "g"));
      call0(twin, "g");
      o.append(" z").append((boolean) call0(r, "h") ? 1 : 0);
      call0(twin, "h");
      o.append(" f").append(Float.floatToIntBits((float) call0(r, "i")));
      call0(twin, "i");
      o.append(" d").append(Double.doubleToLongBits((double) call0(r, "j")));
      call0(twin, "j");
      // With reseeding, an odd number of Gaussians leaves a cached value
      // that setSeed must drop.
      int gaussians = reseed ? 3 : 2;
      for (int g = 0; g < gaussians; g++) {
        double want = (double) call0(r, "k");
        if (!cached) {
          double got = twinGaussian(twin);
          if (Double.doubleToLongBits(got) != Double.doubleToLongBits(want))
            throw new AssertionError("twin gaussian differs");
        }
        cached = !cached;
        o.append(" g").append(Double.doubleToLongBits(want));
      }
      if (reseed) {
        long seed = 1000L * i - 7;
        call(r, "b", J, seed);
        call(twin, "b", J, seed);
        cached = false;
        o.append(" s").append(seed);
      }
    }
  }

  public static void main(String[] a) throws Exception {
    RS = Class.forName("bfq");
    Class<?> xoro = Class.forName("eqq");
    Class<?> legacy = Class.forName("epq");
    Class<?> worldgen = Class.forName("eqo");
    Class<?> factory = Class.forName("eqc");
    Class<?> mth = Class.forName("bfh");
    Constructor<?> xoroSeed = xoro.getConstructor(long.class);
    Constructor<?> xoroRaw = xoro.getConstructor(long.class, long.class);
    Constructor<?> legacySeed = legacy.getConstructor(long.class);
    Constructor<?> worldgenNew = worldgen.getConstructor(RS);
    Method at = factory.getMethod("a", int.class, int.class, int.class);
    Method getSeed = mth.getMethod("b", int.class, int.class, int.class);

    StringBuilder o = new StringBuilder();
    long[] seeds = {0L, 42L, -1L, 123456789L, 0x5DEECE66DL, Long.MIN_VALUE};

    for (long s : seeds) {
      o.append("xoro ").append(s);
      drawPair(o, xoroSeed.newInstance(s), xoroSeed.newInstance(s), true);
      o.append("\n");
    }
    long[][] raws = {{0L, 0L}, {1L, 0L}, {0L, 1L}, {-1L, -1L}, {0x123456789ABCDEFL, -0x0FEDCBA987654321L}};
    for (long[] p : raws) {
      o.append("xororaw ").append(p[0]).append(' ').append(p[1]);
      drawPair(o, xoroRaw.newInstance(p[0], p[1]), xoroRaw.newInstance(p[0], p[1]), false);
      o.append("\n");
    }
    for (long s : seeds) {
      o.append("legacy ").append(s);
      drawPair(o, legacySeed.newInstance(s), legacySeed.newInstance(s), true);
      o.append("\n");
    }
    int[][] positions = {{0, 0, 0}, {1, 64, -1}, {-30000000, -64, 30000000}, {123, 320, -456}, {7, -7, 7}};
    for (long s : new long[] {0L, 42L, -4172144997902289642L}) {
      for (int[] p : positions) {
        Object fx = call0(xoroSeed.newInstance(s), "e");
        o.append("xoropos ").append(s).append(' ').append(p[0]).append(' ').append(p[1]).append(' ').append(p[2]);
        drawPair(o, at.invoke(fx, p[0], p[1], p[2]), at.invoke(fx, p[0], p[1], p[2]), false);
        o.append("\n");
        Object fl = call0(legacySeed.newInstance(s), "e");
        o.append("legacypos ").append(s).append(' ').append(p[0]).append(' ').append(p[1]).append(' ').append(p[2]);
        drawPair(o, at.invoke(fl, p[0], p[1], p[2]), at.invoke(fl, p[0], p[1], p[2]), false);
        o.append("\n");
      }
    }
    o.append("getseed");
    Random pick = new Random(7);
    for (int i = 0; i < 200; i++) {
      int x = i < 5 ? positions[i][0] : pick.nextInt();
      int y = i < 5 ? positions[i][1] : pick.nextInt();
      int z = i < 5 ? positions[i][2] : pick.nextInt();
      o.append(' ').append(x).append(':').append(y).append(':').append(z).append(':').append((long) getSeed.invoke(null, x, y, z));
    }
    o.append("\n");
    // WorldgenRandom over each algorithm: every seeding method, then draws.
    String[] kinds = {"legacy", "xoro"};
    int[][] chunks = {{0, 0}, {-1, 1}, {1875000, -1875000}, {12, -34}};
    for (String kind : kinds) {
      for (long s : new long[] {0L, 42L, -4172144997902289642L}) {
        for (int[] c : chunks) {
          for (String how : new String[] {"decoration", "feature", "large", "salt"}) {
            Object[] pair = new Object[2];
            long ret = 0;
            for (int k = 0; k < 2; k++) {
              Object inner = kind.equals("legacy") ? legacySeed.newInstance(0L) : xoroSeed.newInstance(0L);
              Object w = worldgenNew.newInstance(inner);
              switch (how) {
                case "decoration" -> ret = (long) worldgen.getMethod("a", long.class, int.class, int.class).invoke(w, s, c[0], c[1]);
                case "feature" -> worldgen.getMethod("b", long.class, int.class, int.class).invoke(w, s, c[0], c[1]);
                case "large" -> worldgen.getMethod("c", long.class, int.class, int.class).invoke(w, s, c[0], c[1]);
                default -> worldgen.getMethod("a", long.class, int.class, int.class, int.class).invoke(w, s, c[0], c[1], 10387313);
              }
              pair[k] = w;
            }
            o.append("worldgen ").append(kind).append(' ').append(how).append(' ').append(s).append(' ')
                .append(c[0]).append(' ').append(c[1]).append(' ').append(ret);
            drawPair(o, pair[0], pair[1], false);
            o.append(" n").append((int) worldgen.getMethod("l").invoke(pair[0]));
            o.append("\n");
          }
        }
      }
    }
    o.append("mathlog");
    for (Map.Entry<Long, Long> e : LOGS.entrySet()) o.append(' ').append(e.getKey()).append(':').append(e.getValue());
    o.append("\n");
    System.out.print(o);
  }

  static void drawPair(StringBuilder o, Object r, Object twin, boolean reseed) throws Exception {
    draw(o, r, twin, 3, reseed);
  }
}
