# quasar-compat-hotspot

Bit-exact ports of HotSpot's x86-64 math intrinsics, for games that must
reproduce a Java program's floating-point results exactly.

* `hotspot_log`: `java.lang.Math.log` as OpenJDK's HotSpot computes it on
  x86-64 Intel processors (the `libmLog` stub). Minecraft's Gaussian random
  numbers go through it. `StrictMath.log` (`quasar_compat_java::strict_log`)
  gives a different last bit for a few percent of arguments.

Checked bit for bit against 5,643 recorded values (`tests/data/LogGen.java`,
OpenJDK 21) and, locally, 5.6 million more. AMD processors implement the
`rcpps` instruction the stub relies on differently, so Java on AMD can differ
in rare last-bit cases.

**License: GPL-2.0-only** (see `LICENSE`), because it ports HotSpot's code
(Intel LIBM, Copyright (c) 2016, 2021 Intel Corporation; (C) 2021 Tencent).
The rest of Quasar is MIT. `quasar-compat-java` uses this crate only behind
its opt-in `hotspot` feature.
