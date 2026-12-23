# Nightwatch's models

From [Kenney](https://kenney.nl), unchanged, under
[CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/). Each folder has the
author's `License.txt`, and `manifest.json` the SHA-256 of every file and of the
archive it came from.

| Files | Source |
|---|---|
| `blaster-kit/`: `blaster-d.glb`, `blaster-f.glb`, `crate-medium.glb`, `crate-wide.glb`, `Textures/colormap.png` | [Blaster Kit 2.1](https://kenney.nl/assets/blaster-kit) |
| `survival-kit/`: `barrel.glb`, `workbench.glb`, `metal-panel.glb`, `Textures/colormap.png` | [Survival Kit 2.0](https://kenney.nl/assets/survival-kit) |

The game gives them other colours and moves the magazine when a gun is reloaded.

To change them, copy this folder and start the game with `--asset-root PATH`, or
set `assets.root` in its settings file or `NIGHTWATCH_ASSET_ROOT`. F5 loads them
again while the game runs; if a file is broken, the old models stay.
