# Fixed-step timing

`quasar-core::FixedStep` is a small, device-independent accumulator. No application
runner, renderer, ECS or global clock is required.

## API

`FixedStep::new(hz, max_steps)`:

- step derived from `hz`;
- `advance` clamps accumulation to `step * max_steps`;
- excess elapsed time is dropped.

`with_config` changes this policy:

```rust
let mut clock = FixedStep::with_config(FixedStepConfig {
    hz: 60.0,
    max_catch_up_ticks: 4,
    max_elapsed: Some(Duration::from_millis(250)),
    backlog: BacklogPolicy::Preserve,
})?;
let report = clock.advance_with_report(elapsed);
while clock.take_tick() {
    // at most four ticks after this advance
}
```

- `max_elapsed` clamps one input interval before accumulation and reports the
  clamped duration. This is useful after suspend/debugger pauses.
- `max_catch_up_ticks` bounds ticks returned after one `advance` call.
- `BacklogPolicy::Drop` discards excess time beyond the catch-up budget.
- `BacklogPolicy::Preserve` retains excess time beyond the catch-up budget for
  later advances; time remains exact in the `Duration` accumulator.
- `AdvanceReport` exposes accepted/clamped/dropped time and retained backlog.
- `dropped_total` and `clamped_total` provide cumulative accounting.
- `from_step(Duration, max)` allows an exact integer-nanosecond step, avoiding
  float-rate rounding.

`advance` returns nothing. Use `advance_with_report` when accounting is needed.

## Acceptance criteria

- Fractional rates retain sub-step remainder without drift over long runs.
- `max_elapsed` bounds a single suspended interval and is reported separately
  from catch-up drops.
- `max_catch_up_ticks` bounds work per `advance` under sustained overload.
- `Drop` discards and reports excess; `Preserve` retains it without exceeding
  the per-advance tick budget.
- `reset` clears backlog and restores the catch-up budget after pause/resume.
- `from_step` keeps an exact step, such as a 60 Hz frame cut to whole
  nanoseconds.
- No window, renderer, ECS, global clock or background thread is required.

## Tests and limitations

```sh
cargo test -p quasar-core
cargo clippy -p quasar-core --all-targets -- -D warnings
```

Tests cover fractional rates, exact steps, catch-up bounds,
elapsed clamping, preserved backlog, per-advance budget, reports, interpolation,
and reset. A deterministic xorshift driver feeds
20,000 randomized stalls (including 250 ms clamps) and sustained overload while
asserting no more than eight ticks per advance and bounded backlog. A 59.94 Hz,
one-hour, 120-frames-per-second run stays within two ticks of the expected
fractional total. A second randomized run interleaves 10,000 stalls with
pause/reset events and verifies that reset discards only paused time and that
every advance remains within the catch-up budget. Pause/resume resets accumulated
time and the catch-up budget.

Limitations:
- `Preserve` can retain an unbounded `Duration` backlog if the caller repeatedly
  adds time without consuming ticks; use `max_elapsed`/a drain policy in that
  case.
- `interpolation` can exceed `1.0` when a preserved backlog exists and no ticks
  have been consumed.
- `Duration` has nanosecond resolution; exact rational rates below one
  nanosecond per step are rejected or rounded by the existing constructor.
- No GPU/presentation timing or wall-clock sampling is performed by `FixedStep`.

## Game feel: hit-stop and camera shake

`quasar_core::feel::HitStop` freezes the simulation for a beat on big hits
(with an optional slow-motion tail and a cooldown so rapid hits never stall
the game): skip ticks while `frozen()`, or scale `dt` with `scale_dt`.
`Trauma` is trauma camera shake: events add trauma, it decays linearly, and
the shake is smooth seeded noise scaled by `trauma^exponent`, as a camera
offset and rotation. Starfall uses both (interactive play only, so headless
recordings are unchanged).

## Noise and hashes

`quasar_core::noise` adds stateless coordinate hashes (`hash2`, `hash3`,
`unit_f32`) and seeded value and Perlin noise in 2D and 3D with fractal
sums (`Noise`, `Fractal`), all golden-tested like `Rng`.
`Rng::weighted_index_u32` picks by integer weights with one
`range_u32`-compatible draw, matching the common hand-written loop so games
can switch without changing seeded runs.
