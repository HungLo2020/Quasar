# Architecture and extension guide

## Engine layer

The optional integrated engine layer (runtime, ECS, world, render graph,
replication, tools) sits above every crate in this guide and never below it.
See [the engine layer decision record](engine-layer.md).

## Does it belong here?

Quasar is a general engine. Before anything is built, also for an issue that a
game ran into, answer two questions, and write the answers in the issue or the
commit:

1. **Does it belong in a general engine?** Building blocks that many kinds of
   games share do: bodies, light, sound, paths, saves. The rules of one kind of
   game don't: recipes, inventories, build modes, levels in one game's format.
   Those go into the game, or into an example. If a game needs only a hook or a
   setting to do it itself, the engine gets that and no more.
2. **What is the smallest clean and fast form?** One implementation, under a
   name that says what it does and not which game asked for it. What only some
   games use is a feature that is off until they turn it on. Nothing is added
   because it may be useful one day.

If the answer to the first is no, it isn't built here, however small it is.
The same questions decide whether something that is already here stays.

## Two ways to use a feature, one implementation

Quasar is modular and opinionated at the same time. The libraries (physics,
voxels, navigation, sound and so on) do the work and never need entities. The
[game components](components.md) are the recommended way to build a game:
scenes, the editor, saves and multiplayer all work through them. Two rules keep
those from becoming two engines:

1. **A feature is written once, in a library, and the component calls it.** The
   component holds settings, and its system copies values in and out, picks
   what to run and when, and reports events. The rules, the maths and the
   algorithm belong in the library, where a game without entities can call them
   too.
2. **What a library gains, its component gains in the same release.** This
   covers features added for one game's issue. If the component should not have
   it, the issue or the commit says why.

For example, `quasar_physics::dim3::Vehicle` works out suspension, grip and
steering. The `Vehicle` component in `quasar-components` holds its settings, and
the physics systems in `quasar-systems` pass them on.

Things that only make sense with entities, such as the scene tree, `Persistent`
or replicated components, live in the engine layer alone. Code that only a
library user needs, such as a raw Rapier handle, stays in the library alone.

### Libraries and their components

A new crate, or a new component in `quasar-components`, gets a place in this table; a test in
`quasar-workspace-checks` fails without one. "Still in the component" is work to move into the
library, not a pattern to follow.

| Library | Components that use it | Only in the library | Still in the component |
|---|---|---|---|
| `quasar-physics` | `Body`, `Velocity`, `Force`, `Collider`, `Touching`, `Joint`, `Character`, `CharacterState`, `Vehicle`, `VehicleState`, `Wheel`, `WheelState`, `Seat`, `Sitting` | Raw Rapier handles, snapshots, smooth ground of voxels | |
| `quasar-nav` | `Agent`, `AgentState` | Navigation meshes, flow fields | |
| `quasar-animation` | `Animation`, `AnimationState`, `Animator`, `AnimatorState` | State machines with layers that blend, clips of any values | |
| `quasar-audio` | `Sound`, `SoundState`, `SoundListener` | Limiter, headphone sound, random variation | |
| `quasar-render-3d` | `Mesh`, `Material`, `Light`, `Lighting3d`, `BouncedLight`, `ReflectionProbe`, `Look`, `ShaderPack`, `Sprite`, `Text`, `Camera` | Decals, volumetric fog, thousands of copies of a prop | |
| `quasar-render-2d` | `Lighting2d`, `Light2d`, `BlocksLight` | Canvas, palettes, masks | |
| `quasar-terrain` | `Terrain`, `Foliage`, `LoosePlant` | | |
| `quasar-tilemap` | `TileMap`, `TileWorld`, `TileViewer` | | |
| `quasar-outdoors` | `Sky`, `Weather`, `WeatherNow`, `Water` | | |
| `quasar-particles` | `Particles` | | |
| `quasar-liquid` | `InLiquid`, `Floats`; liquid tiles | Liquid in blocks | |
| `quasar-voxel`, `quasar-voxel-mesh`, `quasar-voxel-view`, `quasar-voxel-world`, `quasar-render-voxel` | `VoxelWorld`, `VoxelViewer`, `VoxelOutline` | Smooth ground, cut edges | Some rules for light |
| `quasar-ui` | `UiPlace`, `UiPanel`, `UiLabel`, `UiButton`, `UiPicture`, `UiBar`, `UiSlider`, `UiToggle`, `UiTextBox`, `UiChoice`, `UiTip`, `UiEffect`, `UiSlot`, `UiSlots`, `UiStacks` | Translated text, controls screen, docks, console | |
| `quasar-replicate`, `quasar-net` | `Shared`, `Owner`, `Mine`, `Replica`, `PlayerId`, `EachPlayer`, `Elsewhere`, `SeenByOthers` | Byte streams, lockstep, exact prediction | |
| `quasar-storage`, `quasar-world` | `Persistent`, `Resting`, `Rests`, `KeepsAwake` | | |
| `quasar-assets` | Everything with a file: `AssetRoot` is its `AssetFiles` | Typed loaders with handles and memory budgets, bundles, streaming | |

These components are the entity side itself and have no library under them: `Transform`,
`GlobalTransform`, `WorldPosition`, `Synced`, `MovingOrigin`, `Motion`, `Level`, `InLevel`, `Kind`,
`Turn`, `Dice`, `FollowCamera`, `ChaseCamera` and `DayTime`.

These crates are tools that code calls, with nothing to put on an entity: `quasar-app`, `quasar-config`,
`quasar-core`, `quasar-desktop`, `quasar-diagnostics`, `quasar-document`, `quasar-frame`,
`quasar-icons`, `quasar-input`, `quasar-jobs`, `quasar-lsp`, `quasar-math`, `quasar-memory`,
`quasar-pictures`, `quasar-process`, `quasar-profile`, `quasar-sim`,
`quasar-spatial`, `quasar-syntax`, `quasar-terminal`, `quasar-text`, `quasar-text-view`,
`quasar-window` and `vulkanic-gal`.

## Ownership

Pong's `main.rs` selects desktop or headless execution. `lib.rs` contains only
game rules and a software renderer; the desktop runner is optional. No engine
runner, asset compiler, editor, project format, or special build command is
required. Dependencies always point from examples/high-level helpers toward
independently usable low-level crates.

The desktop runner implements winit's ordinary `ApplicationHandler`.
`quasar-window` re-exports winit so callers can use its complete event model,
monitor access, raw handles, icons, and advanced window operations. `GameWindow`
adds shared lifecycle and input behavior without hiding those capabilities.

`quasar-render-2d` contains the windowed 2D renderer and the
`FramebufferPresenter` for CPU-rendered RGBA8 framebuffers. It accepts any owned
window implementing raw-window-handle traits and uses `quasar-frame` for target
caching, acquire/present, cancellation and completion polling. A custom
application can use `RenderState2D` on a caller-owned GAL instead, or skip the
presenter and record directly through VulkanicGAL for higher-level 2D/3D
rendering. Dynamic RGBA8 texture IDs retain immutable native upload generations, so they compose with 3D and direct GAL work.

## Windowing and input contract

Create windows inside `ApplicationHandler::resumed`. Feed matching window events
to `GameWindow::process`, and feed device events to `process_device`. Close,
resize, DPI, focus and redraw events remain visible to the application.

`GameWindow::create` keeps the existing `WindowConfig` contract and applies a
default `DesktopConfig` derived from `application_id`. Games that need distinct
X11 instance/class names, an explicitly transparent surface, or a different
opaque-region policy call `create_with_desktop`. X11 identity, `_NET_WM_PID`,
normal-window type, full opacity and the physical-size `_NET_WM_OPAQUE_REGION`
are applied before the call returns, so slow VulkanicGAL initialization cannot
delay them. `process` reconciles the opaque region after resize, DPI and
fullscreen events; `sync_desktop` is available after caller-owned graphics
initialization. Wayland uses winit's application id, Windows a Win32 class name,
and macOS bundle identity; unsupported X11 properties are never fabricated. The
`x11` Cargo feature is default-on Linux only and can be disabled without
affecting Wayland or non-Linux builds. See
[desktop window identity](window-identity.md) for the reference-game audit,
property contract, migration examples and validation procedure.

`quasar-config` is an optional typed settings/CLI foundation; it owns no global
configuration and writes no user files. See [configuration](configuration.md).
`quasar-profile` standardizes bounded CPU/GPU frame, upload, resource and
synchronization measurements; it owns no GAL or renderer. See
[profiling](profiling.md). The [Starfall reference game](https://github.com/HungLo2020/Quasar/blob/main/examples/starfall/README.md)
combines these layers with the existing window, input, jobs, assets, audio and
renderers.

`quasar-spatial` is a dependency-free 2D/3D geometry and spatial-index crate.
`Aabb`, `Ray`, `Plane` and `Frustum` are usable alone; `SpatialGrid<N, T>` is a
deterministic spatial hash with caller keys, bounded large-item handling and
radius/frustum/ray/closest queries. It owns no ECS, renderer or world origin.

`quasar-physics` is an optional thin adapter over `rapier2d`/`rapier3d`. It
provides caller-owned collision-only worlds, bounded fixed-step dynamics,
collision groups, sensors/events and optional `quasar-spatial` index conversion,
while `Deref` and Rapier re-exports keep every advanced engine API available. It
has no renderer, window, audio, ECS or application-runner dependency.

`quasar-animation` is a renderer-neutral timeline/state-machine layer. Clips,
tracks, markers, players, pose blending and layered transitions have no ECS,
scene graph or GPU dependency. Optional sprite conversion and skeletal pose
adapters keep engine integration thin; games own entities and update cadence.
See [animation](animation.md).

`quasar-nav` owns generic graph/grid path queries and optional tilemap,
spatial, jobs and navmesh adapters. It has no agent steering, ECS or renderer;
games own decision-making and movement. See [navigation](nav.md).

`quasar-liquid` moves liquids through any grid of cells. `quasar-tilemap` and
`quasar-voxel` lend it theirs; it knows neither. See
[big 2D worlds](tile-worlds.md#water-lava-and-honey).

`quasar-outdoors` says what a sky, the weather and water with waves look like at any
moment, and how deep something is in. `quasar-render-3d` draws them; the components hold
the same types. See [outdoor worlds](outdoor-worlds.md).

`quasar-particles` says what particles look like and how they move. The
standard renderer draws them as squares, and `ParticleSystem` of `quasar-render-3d`
moves and draws very many of them on the graphics card by the same rules. See
[particles](components.md#particles).

`quasar-terrain` holds smooth landscapes and what grows on them, and picks what to
draw how finely. It draws nothing and knows no entities. See
[outdoor worlds](outdoor-worlds.md).

The voxel stack is four layers that each depend only on the layers below.
`quasar-voxel` holds data, edits, queries and propagation. `quasar-voxel-mesh`
does renderer-neutral extraction. `quasar-voxel-view` handles visibility,
streaming, LOD and GPU residency bookkeeping without wgpu types.
`quasar-render-voxel` is the optional wgpu renderer. Rules that decide
observable output (palettes, face culling, models, shading, visit orders,
light rules) are injectable policies, so a game can reproduce a reference
implementation exactly. Physics, navigation and asset adapters are features
of the existing crates. See [voxels](voxel.md) and the
[voxel spec](voxel-spec.md).

`quasar-text` is an optional, renderer-independent text stack. Callers register
their own TTF/OTF bytes; it shapes with cosmic-text/Harfrust, lays out wrapped
and bidirectional text, exposes caret/hit/selection geometry, and rasterizes
glyphs into reusable CPU atlas pages. It owns no window, GPU object, ECS or
application runner. `quasar-render-2d` can upload changed atlas pages through
persistent dynamic textures, and `quasar-ui` can use the same shaped layouts for
widget measurement, editing and drawing. See [text](text.md) for audits,
fallback/licensing policy, measurements and limitations.

`quasar-ui` is the shared retained UI foundation for games, development tools
and the optional Quasar editor. Its controls support menus,
pause screens, options dialogs, HUD widgets, modal confirmations and overlays.
It owns widget trees, layout, focus, modal scopes, text editing and
consumed-input reporting,
but no window, GPU device, ECS or scene graph. Games advance it with their own
input snapshot and decide what each action means. The optional `render2d`
feature appends quads to the caller's `quasar-render-2d` canvas on the same GAL
frame, so UI never creates a device or submission. See [shared UI](ui.md) for
the audit, composition model, themes, editor roadmap and current limitations.

The optional editor (`quasar-editor`, see [editor](editor.md)) and its tile
map tools use this same public UI API and Quasar's window/input/rendering
infrastructure. General-purpose controls (docking, trees, property inspectors,
embedded viewports, the accessibility tree) live in `quasar-ui`;
editor-specific document/workspace coordination lives in `quasar-editor`. The
editor depends on the UI, with no reverse dependency from games or UI
libraries, and uses no Qt/KDE/GTK widget toolkit. A game builds its own editor
binary and the shipped game never compiles it. Essential editing operations
also work through public Rust APIs and CLI/headless workflows, preserving
ordinary Cargo projects and optional runner adoption.

`quasar-sim` is an optional deterministic simulation layer built on generic
game-owned state. It reuses `quasar-core::FixedStep` for scheduling, records
validated input/hash journals, verifies replay divergence, and supports
caller-owned snapshots and state hashes. It imposes no ECS, state layout,
renderer or network. See [simulation](simulation.md).

`quasar-jobs` is an optional bounded worker pool for caller-owned CPU/file work.
It has no global scheduler, async runtime, window or ECS dependency. Queued
cancellation, cooperative running cancellation, dependencies, priorities,
manual deterministic execution, metrics and optional diagnostics are described
in [jobs](jobs.md). It is not required by asset loading, rendering or games.

`quasar-app` is an optional lifecycle composition layer, not a required runner.
Its `Application` trait separates `frame_update` (variable-rate UI/camera work)
from fixed `tick` steps and `render`, with one `FrameInput` snapshot shared by
all phases. The default `desktop` feature adds one `GameWindow`, winit event
forwarding, fixed/variable scheduling, focus and suspend/resume handling, and
ordered shutdown hooks. Applications own their GAL, renderer, audio and assets,
and can bypass the runner entirely. See [app runner](app-runner.md) for the
phase/input/timing contract, [adoption analysis](app-adoption.md) for the
MissileCommand/MicroMages audit and
[the v0.2.11 migration guide](history/app-migration-v0.2.11.md).

`quasar-diagnostics` is an explicit, independently usable observability layer.
It has no global logger or runtime; callers own a `Diagnostics` handle and a
`Sink`. Records are bounded structured data with optional spans, counters,
failure chains and CPU frame timing behind a `timing` feature. Window, input,
audio, frame and asset hooks are optional Cargo features and accept an explicit
handle, so default builds do not compile the diagnostics crate or format records.
See [diagnostics](diagnostics.md).

`quasar-input` owns backend-independent physical key/mouse/gamepad identifiers,
device state, named action values, and accumulated press/release edges. It
depends only on serde by default. Controller types, `GamepadHub` player routing
and `GamepadEvent` ingestion are pure Rust; the optional `gilrs` feature adds the
native adapter without changing the core dependency graph. One `PlayerInput` per
player combines keyboard, mouse and assigned-gamepad bindings; deadzones,
calibration, reconnect preferences and multiple local players stay in the input
layer rather than a renderer or runner. `quasar-window::input` translates native
winit events; `GameWindow` automatically feeds its public `InputState` through
that adapter. See [controller input](controller-input.md) for hotplug, player
routing, calibration and platform notes.

Games install serializable `Bindings` and define their own action names. Digital
buttons, opposing-button axes, and chords can feed an action; alternatives sum
and clamp to [-1,1]. Actions update on each device change, preserving short taps
and correct release behavior when alternate bindings overlap. Empty action lists
are deliberate unbindings. Wheel units and relative mouse motion remain raw data;
controller buttons and analog axes use the gamepad types described above.
Native auto-repeat never creates a physical/action press edge; repeated printable
text still reaches `InputState::text` for chat, console and UI editing. Focus loss
releases held devices; gamepad routing adds `PlayerInput`/`GamepadHub` release
helpers that preserve assignments. See [input hardening](input-hardening.md).

Call `consume_edges` after the first consuming simulation tick, not per render
or native event. Held values survive catch-up ticks. OS repeats do not create
new physical press edges. Text remains separate from physical key state.

Focus loss releases devices and clears stale action presses, motion and text. The
window layer releases/shows the cursor; pausing simulation remains game policy.

## Asset loading and caching

A game's files are one `AssetFiles`: a folder, a packed file or a stack of packs. All systems, both renderers' parts
and the editor read through it, and keep what they made of files in an `AssetCache`. No crate above `quasar-assets`
opens an asset file by itself.

`quasar-assets` is a headless, synchronous layer between filesystems/archives and
games. `AssetPath` is validated and portable; `AssetServer` resolves the longest
matching mount prefix, gives the source a relative path, and invokes an explicitly
registered typed `AssetLoader`. Loaders never guess a decoder from a file
extension. `Handle<T>` owns an `Arc<T>`, so cache eviction cannot invalidate
values still in use. `Asset::dependencies` records graph edges used for
`load_order`, `dependents` and unload safety; loader/asset schema versions and
`LoadContext::require_schema_version` make incompatible data an explicit error.
`FileSource` canonicalizes and confines reads to its root (including symlinks),
while `MemorySource` covers embedded/generated content and tests. Budgets limit
entries and bytes and evict only unreferenced, non-dependency values. The core
has no required dependencies; optional features add serde paths/IDs and mounts
from the game's folders. Asset files need not be in Git and no editor or build tool is
involved. Optional `async`/`hot-reload` features add a bounded serial worker and
`notify` watcher; typed reloads are explicit, cache revisions expose conflicts,
and old `Handle` values remain valid. See [asset management](asset-management.md)
and [async assets](async-assets.md) for the API, cache and lifecycle rules.

Pong consumes named paddle/serve/pause/restart actions. Desktop commands such as
fullscreen/filter/scale/quit also use named bindings, consuming their own edges
through `take_pressed` immediately after event translation. This prevents a
pending fullscreen edge from toggling again before the next simulation tick
without discarding unrelated gameplay input. Its HUD receives binding labels
as plain strings, so the software renderer does not depend on an input backend.

`native()` exposes the underlying winit window for monitors, title/icon changes,
physical/logical conversions, positioning, and other advanced operations.
`shared_native()` retains ownership when constructing graphics resources.
Cursor locking falls back to confinement if the platform does not support a lock.

## Presentation and lifetime

VulkanicGAL is an unmodified upstream wgpu re-export. Native types and command
buffers pass directly between renderers and applications. Only VulkanicGAL owns
the external graphics dependency; architecture tests enforce this boundary.
`quasar-frame` supplies optional native setup, surface/readback and profiling
helpers. See [native graphics migration](history/native-wgpu-migration.md) for the current
API, feature forwarding, ownership and composition rules.

Surfaces retain an Arc window, defer zero-size acquisition and recover from
outdated/lost images. A SurfaceFrame owns an acquired image until presentation
or Drop. No global device lock or fixed prepared-frame registry exists.
Native command buffers retain their resources; explicit encoder ordering governs
writes, render passes and copies. Updated dynamic images use immutable snapshots
so preparing or submitting another frame cannot corrupt an outstanding frame.
The `Viewport` still handles fit/integer scaling, aspect correction, nearest/linear
filtering, letterboxing and physical mouse coordinates.

## Timing and automation

`FixedStep` accepts a game-selected frequency, including fractional rates. It
bounds catch-up work and exposes the next deadline and interpolation fraction.
`FixedStepConfig` adds an optional per-advance elapsed clamp, a per-advance
catch-up budget, drop/preserve backlog policy, exact-step construction and
advance accounting while `FixedStep::new` keeps its historical defaults. The
application supplies elapsed time; there is no global clock or compulsory loop.
Pong uses 120 Hz. Native rendering does not advance simulation. See
[timing](timing.md) for the MicroMages deadline comparison and issue #41
boundary.

Pong records action inputs at the simulation boundary. Focus-loss pausing is
recorded as a pause input, so it replays without needing OS focus events.
Headless execution advances directly by tick count. Autoplay is a deterministic
exercise driver, not proof that a human can complete a particular game.

## Audio

`quasar-audio` is independent of the renderers, window, input, storage, ECS and
application loop. `Mixer` is a deterministic sample-frame mixer with no device
dependency; `OfflineRenderer` writes the same mix to PCM/WAV for headless
verification. The optional native backends (PulseAudio/PipeWire, loaded at run
time, and CPAL) own a device thread and feed the same `Mixer`, which mixes voice
by voice in blocks.

A mixer has a master bus, caller-created named buses, and optional voice groups.
Buses carry gain/mute/voice limits; groups carry admission limits independent of
mixing. Voices reference immutable `Arc` clip data, a bounded streaming decoder,
or a procedural generator. `VoiceHandle` is a stable identity with status and
position, not a reusable slot.

Scheduling uses an absolute 64-bit mixer frame. Simulation time remains the
game's clock; a fixed-step game converts its tick to mixer frames and calls
`play_at`. Mixer frames stop while globally paused. Requested frames in the past
start on the next rendered frame and increment a late-start diagnostic. Device
presentation is later than mixer time by backend buffering; no API claims
sample-accurate speaker output.

The native callback drains a bounded crossbeam command queue with `try_recv` and
publishes atomics for diagnostics. Streaming decoder threads are started on the
caller and use bounded queues; they never run in the callback. CPAL streams are
created and destroyed on one device-owner thread because some backends mark them
`!Send`; the `AudioEngine` handle is `Send + Sync`. Device loss is reported, and
`reopen` reconstructs the engine without pretending active voices survived.
The silent output (`AudioEngine::silent`) runs the same mixer on that thread at a
device's pace, without a device or a sound library.

WAV and Ogg Vorbis are decoded (`hound`, `lewton`); Ogg can stream. Spatial
models support listener transforms, inverse/linear/exponential attenuation,
stereo pan with a choice of pan law, unspatialized stereo sources, per-channel
gains and a binaural render hook from a game-supplied `SpatialModel`, and
point, linear or cubic resampling. `AudioSettings` is an optional
schema-versioned adapter for the path it is given; it does not hardcode a game
directory or own game-specific sound names.

## Where files are kept

`GamePaths` of `quasar-storage` holds the folders of a portable game. A launcher
can set `GAME_DIR`, `GAME_APP_DIR`, `GAME_SAVE_DIR`, `GAME_CONFIG_DIR`,
`GAME_SHARED_CONFIG_DIR` and `GAME_CACHE_DIR`. Without them, packaged `app/bin/<executable>` resolves its install root
from the executable rather than the current working directory. Applications
can provide a development root; otherwise the executable directory is used.
Only requested writes create directories.

Desktop programs that are installed rather than portable use
`ProgramPaths::discover(name)` instead. It returns the platform's own folders:

| Folder | Linux | macOS | Windows |
|---|---|---|---|
| `config` | `$XDG_CONFIG_HOME` or `~/.config` | `~/Library/Application Support` | `%APPDATA%` |
| `data` | `$XDG_DATA_HOME` or `~/.local/share` | `~/Library/Application Support` | `%APPDATA%` |
| `state` | `$XDG_STATE_HOME` or `~/.local/state` | `~/Library/Application Support` | `%LOCALAPPDATA%` |
| `cache` | `$XDG_CACHE_HOME` or `~/.cache` | `~/Library/Caches` | `%LOCALAPPDATA%`, in `cache` |

The program's name is appended to each (before `cache` on Windows).

JSON writes use a temporary file in the destination directory and atomic
replacement. Typed callers own schema versions and migration. Reads distinguish
missing files from malformed data. Pong accepts schema version 1, initializes
missing files, and preserves unsupported/corrupt display settings, controls or records.
Controls are stored under the shared configuration directory and validate action
names and schema version. Explicit CLI presets are validated before graphics
initialization and never replace saved controls.

Shader/pipeline cache behavior belongs to upstream wgpu and drivers. Quasar does
not implement a Shaderc/SPIR-V disk cache or choose a hidden cache directory.
Explicit application caches can use `GamePaths::cache`.

## Math types across crates

Crates that already depend on `quasar-math` take and return its glam types
(`Vec3`, `Quat`, `Mat4`, `DVec3`) in public APIs. Plain arrays stay where the
layout is the point (GPU vertex and uniform structs such as
`quasar_render_3d::Vertex`, serialized formats) and in crates that keep no
math dependency on purpose (`quasar-spatial` stores `f64` arrays,
`quasar-audio`, `quasar-ui`'s logical `Vec2`/`Rect`). Where two crates each
have their own type for one idea, the crate that sees both provides the
conversion, so games never copy fields by hand:

| Types | Conversion |
|---|---|
| `quasar_render_3d::Mat4` ↔ `quasar_math::Mat4` | `From` both ways (`Mat4::from_glam`) |
| `quasar_ui::Rect` / `Color` ↔ `quasar_render_2d::Rect` / `Color` | `From` both ways (`quasar-ui` feature `render2d`) |
| `quasar_animation::Transform` ↔ glam / `quasar_components::Transform` | `to_glam`, `from_glam`, `From<Transform> for Mat4` (`quasar-animation` feature `math`) |
| `quasar_spatial::Aabb3` / `Ray3` ↔ glam | `from_vec3`, `min_vec3`, `max_vec3` (`quasar-spatial` feature `math`) |

New crates follow the same rule; a new duplicate type needs a reason (crate
independence or layout) and conversions in the same change.

## Boundaries for the next consumers

Adopt the window/input and pixel presenter APIs first for a software-rendered
port. Keep its original simulation frequency, pixel dimensions, display aspect,
input meanings, and headless entry point. No other repository was changed for
this milestone. Audio and controller backends can be added independently; named
keyboard/mouse action mapping already lives in `quasar-input`. The editor remains
optional and should call the same public APIs as code/CLI tooling.
