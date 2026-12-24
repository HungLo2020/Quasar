# What Quasar is, and what belongs in it

Quasar is a general-purpose game engine for 2D and 3D games. It is meant to be
something like Godot, but in Rust, faster and more modular. This page sets its
goals and decides what is built into it. [Architecture](architecture.md) says how
it is built.

- **An engine, not a game kit.** Quasar supplies the means, such as physics,
  light, sound, drag and drop, and saving. The game supplies the rules.
- **One engine made of separate parts.** Components, scenes, the renderer and the
  editor work together. Each library underneath can also be used alone.
- **Never dependent on the editor.** Everything the editor does can be done in
  code, from the command line or by an AI agent. Projects are saved as readable
  text, and build and run with plain Cargo.
- **Rust only.** There is no second scripting language. Quasar has no mod system,
  but nothing in it may stop a game from having one.
- **Portable.** It uses Rust and wgpu, and targets Linux, Windows and macOS on
  x86-64, arm64 and riscv64. Web and phones come later.
- **Able to carry big games.** MattMC (a port of Minecraft) and a port of Call of
  Duty: Black Ops should one day be full Quasar games, with only their rules and
  content of their own. Small games, such as Jackal, MicroMages and
  MissileCommand, should stay simple to make.
- **Strong at voxels.** Most voxel games have to build their own engine. Quasar
  supports block worlds out of the box, and also ships and vehicles made of
  blocks, like those in Space Engineers.
- **Also for desktop programs.** Basalt (a game launcher), Slate (a text editor)
  and the Quasar editor should run fully on Quasar: startup and shutdown,
  windows, drawing and UI.

Quasar does not promise Minecraft or Java behavior, or an exact copy of any other
game. What makes MattMC act like Minecraft lives in MattMC. A ported game can
keep its own save files, network messages and order of events by [replacing parts
of the engine](exact-games.md).

## What belongs in it

Every feature, issue and request goes through these questions before anything is
built. Write the answers in the issue or the commit. The same questions decide
whether existing code stays.

1. **Do Unity, Godot and Unreal have it built in?** Add-ons from their stores
   don't count. This is a strong hint, not a verdict:
    - If all three have it, Quasar very probably should too.
    - If none has it, Quasar probably shouldn't. Voxels are the big exception.
    - If only one or two have it, the next question matters most.
2. **Does it leave the rules to the game?** Think only of games that would use
   the feature. If it forces one game's rules on them, the engine takes the
   general part and leaves the rules out. It doesn't matter that many games won't
   use it at all. A game like Skyrim needs no blocks and MattMC needs no
   heightmap terrain, and both belong in Quasar.
3. **Does a game or program need it now?** Nothing new is added because it might
   be useful later. For existing features, "nothing uses it yet" is no reason to
   remove something an engine should have.
4. **What is the smallest clean and fast way to build it?** It is [written once,
   in a library](architecture.md#two-ways-to-use-a-feature-one-implementation)
   that works without the ECS, and its component only calls that library. It is
   named after what it does, not after the game that asked. If only some games
   need it, it is a feature that is off by default.

A request from MattMC, or a place on an approved list, doesn't skip these
questions. If a game only needs a setting or a hook to do the job itself, add
just that.

## Exceptions

These belong in Quasar even though Unity, Godot and Unreal don't offer them the
same way:

- **Voxels:** block worlds, water that flows through them, and ships and vehicles
  made of blocks, with many of them moving at once.
- **Parts for desktop programs:** code editing, the terminal, file pickers and
  whatever else Basalt, Slate and the Quasar editor have in common with other
  programs.

An exception only answers the first question. Voxel features still leave
Minecraft's own rules to MattMC, and Slate's own features stay in Slate.

## Where things live

Everything official is in the Quasar repository, as a crate or as an example.
There are no official add-ons. What doesn't belong in a crate goes into an example
if it shows something no other example does. Otherwise it stays in the game that
needs it.

## Examples

Most features split in two: the general part belongs in the engine, and the rules
in the game or an example.

| Feature | In the engine | In the game or an example |
|---|---|---|
| Block ships and vehicles | Grids that move, collide, break apart, carry passengers and are saved | What each block does, power, fuel and damage |
| Vehicles | Wheels, suspension, tracks, chase camera | Fuel, damage, who may drive |
| Seats | Sitting on anything: a chair, a cushion in a block world, a ship, a car | Which key sits down, and what sitting does |
| Inventory | Drag and drop for any UI part | Slots, stacks and how they split |
| Weather | Clouds, haze, wind, rain and snow | Kinds like "storm", and when they change |
| Hit freeze | Game speed, camera shake | When to freeze and for how long |
| Base building | Physics, and finding what the player points at | Pieces, snapping, what may go where |
| Saving | Saving a world or a ship safely | Where and when to save |
| Level formats | Scene files | One game's own format |
| Abilities and character stats | Nothing. Unreal has a [framework for them](https://dev.epicgames.com/documentation/en-us/unreal-engine/gameplay-ability-system-for-unreal-engine), but it brings the rules of RPGs and similar games with it | All of it |
| Visual scripting | Nothing. Unity and Unreal have it, but Quasar is Rust only | Nothing |

## Who decides

Whoever works on an issue, person or agent, decides clear cases and writes the
reason in the issue. An issue that doesn't belong is closed, with a note on where
the feature should live instead. The project owner decides new exceptions,
removals of public features, and anything unclear.
