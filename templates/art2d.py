#!/usr/bin/env python3
"""Makes the pictures, sounds and maps of the 2D project template
(templates/game2d). Run it after changing something here; its output is
checked in. Needs Pillow."""
import json
import math
import random
import struct
import wave
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).parent / "game2d"
ASSETS = HERE / "assets"
random.seed(7)


def write(path, value):
    """As the editor writes it, so that saving there shows only what changed."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def picture(w, h):
    image = Image.new("RGBA", (w, h))
    return image, ImageDraw.Draw(image)


def save(image, name):
    path = ASSETS / name
    path.parent.mkdir(parents=True, exist_ok=True)
    image.save(path, optimize=True)


def hero():
    """16 by 24 pixels: 2 frames idle, 4 run, 1 jump, 2 climb."""
    image, d = picture(16 * 9, 24)
    skin, hair, shirt, belt, legs = "#eec49a", "#7a3e34", "#3f6fb0", "#f0b83c", "#2f2b4a"
    feet = [(5, 9), (5, 9), (2, 11), (5, 8), (10, 3), (8, 6), (3, 11), (5, 9), (5, 9)]
    for f in range(9):
        x, bob = f * 16, 1 if f in (1, 3, 5) else 0
        climbs = f >= 7
        d.rectangle([x + 4, 2 + bob, x + 11, 9 + bob], fill=hair if climbs else skin)
        d.rectangle([x + 3, 1 + bob, x + 12, 4 + bob], fill=hair)
        if not climbs:
            d.rectangle([x + 9, 6 + bob, x + 9, 7 + bob], fill="#1e1828")
        d.rectangle([x + 4, 10 + bob, x + 11, 17], fill=shirt)
        d.rectangle([x + 4, 15 + bob, x + 11, 15 + bob], fill=belt)
        for i, at in enumerate(feet[f]):
            up = 2 if (climbs and i == f - 7) or f == 6 else 0
            d.rectangle([x + at, 18, x + at + 2, 23 - up], fill=legs)
        if climbs:
            for i, at in enumerate((2, 12)):
                y = 6 if i == f - 7 else 10
                d.rectangle([x + at, y, x + at + 1, y + 4], fill=skin)
        else:
            y = 9 if f == 6 else 12 + bob
            d.rectangle([x + 12, y, x + 13, y + 3], fill=skin)
    save(image, "sprites/hero.png")
    sheet = """{
  "image": "sprites/hero.png",
  "frame": [16, 24],
  "clips": {
    "idle": { "frames": [0, 1], "fps": 2 },
    "run": { "frames": [2, 3, 4, 5], "fps": 10 },
    "jump": { "frames": [6], "fps": 1 },
    "climb": { "frames": [7, 8], "fps": 5 }
  }
}
"""
    (ASSETS / "sprites/hero.sprites.json").write_text(sheet)


def coin():
    image, d = picture(12 * 4, 12)
    for f, half in enumerate((5, 3, 1, 3)):
        x = f * 12
        d.ellipse([x + 5 - half, 0, x + 6 + half, 11], fill="#e09a28")
        if half > 1:
            d.ellipse([x + 6 - half, 1, x + 5 + half, 10], fill="#ffd65a")
        d.rectangle([x + 5, 4, x + 6, 7], fill="#fff2b0")
    save(image, "sprites/coin.png")
    sheet = """{
  "image": "sprites/coin.png",
  "frame": [12, 12],
  "clips": {
    "spin": { "frames": [0, 1, 2, 3], "fps": 8 }
  }
}
"""
    (ASSETS / "sprites/coin.sprites.json").write_text(sheet)


def door():
    image, d = picture(16, 32)
    d.rectangle([0, 1, 15, 31], fill="#6b4a30")
    d.rectangle([2, 3, 13, 31], fill="#3a2a22")
    d.rectangle([3, 4, 12, 31], fill="#8a5c38")
    for x in (6, 9):
        d.line([x, 4, x, 31], fill="#744a2c")
    d.rectangle([10, 18, 11, 19], fill="#ffd65a")
    save(image, "sprites/door.png")


GRASS, DIRT, STONE, BRICK, PLATFORM, LADDER, TORCH, FLOWER, WALL, SKY = range(1, 11)


def tiles():
    """16 by 16 pixels each, eight in a row."""
    image, d = picture(16 * 8, 16 * 2)

    def rough(i, colour, darker):
        x, y = (i - 1) % 8 * 16, (i - 1) // 8 * 16
        d.rectangle([x, y, x + 15, y + 15], fill=colour)
        for _ in range(10):
            px, py = x + random.randrange(15), y + random.randrange(15)
            d.rectangle([px, py, px + 1, py], fill=darker)
        return x, y

    x, y = rough(GRASS, "#76523a", "#654430")
    d.rectangle([x, y, x + 15, y + 4], fill="#5f9e4a")
    d.rectangle([x, y, x + 15, y + 1], fill="#7cc05c")
    for k in range(0, 16, 4):
        d.rectangle([x + k, y + 5, x + k + 1, y + 6], fill="#5f9e4a")
    rough(DIRT, "#76523a", "#654430")
    rough(STONE, "#6d7084", "#5c5f72")
    for i, colours in ((BRICK, ("#8a8ea6", "#5c5f72")), (WALL, ("#34364a", "#2a2b3c"))):
        x, y = (i - 1) % 8 * 16, (i - 1) // 8 * 16
        d.rectangle([x, y, x + 15, y + 15], fill=colours[1])
        for row in range(4):
            for k in range(-1, 2):
                left = max(0, k * 8 + row % 2 * 4)
                right = min(15, k * 8 + row % 2 * 4 + 6)
                if right > left:
                    d.rectangle([x + left, y + row * 4, x + right, y + row * 4 + 2], fill=colours[0])
    x = (PLATFORM - 1) * 16
    d.rectangle([x, 0, x + 15, 3], fill="#b07a46")
    d.rectangle([x, 3, x + 15, 4], fill="#7a5230")
    x = (LADDER - 1) * 16
    for k in (3, 11):
        d.rectangle([x + k, 0, x + k + 1, 15], fill="#a06e40")
    for k in (2, 7, 12):
        d.rectangle([x + 3, k, x + 12, k + 1], fill="#c08a54")
    x = (TORCH - 1) * 16
    d.rectangle([x + 7, 7, x + 8, 14], fill="#7a5230")
    d.ellipse([x + 5, 1, x + 10, 8], fill="#ff9a34")
    d.ellipse([x + 6, 3, x + 9, 7], fill="#ffe08a")
    x = (FLOWER - 1) * 16
    d.rectangle([x + 7, 9, x + 7, 15], fill="#5f9e4a")
    d.rectangle([x + 5, 6, x + 9, 8], fill="#e8607a")
    d.rectangle([x + 6, 5, x + 8, 9], fill="#e8607a")
    d.rectangle([x + 7, 7, x + 7, 7], fill="#ffd65a")
    save(image, "maps/tiles.png")


SIGNS = {"#": DIRT, "=": GRASS, "s": STONE, "b": BRICK}
THINGS = {"-": PLATFORM, "H": LADDER, "i": TORCH, "f": FLOWER}


def tile_map(name, rows, wall):
    width, height = max(map(len, rows)), len(rows)
    rows = [r.ljust(width) for r in rows]

    def layer(i, name, cells):
        chunk = {"x": 0, "y": 0, "width": width, "height": height, "cells": cells}
        content = {"kind": "tiles", "chunks": [chunk]}
        return {"id": i, "name": name, "content": content}

    flat = "".join(rows)
    layers = [
        layer(1, "back", [wall] * len(flat)) if wall else layer(1, "back", [0] * len(flat)),
        layer(2, "ground", [SIGNS.get(c, 0) for c in flat]),
        layer(3, "things", [THINGS.get(c, 0) for c in flat]),
    ]
    yes = lambda name: [{"name": name, "type": "bool", "value": True}]
    kinds = {i - 1: {"properties": yes("solid")} for i in (GRASS, DIRT, STONE, BRICK)}
    kinds[PLATFORM - 1] = {"properties": yes("platform")}
    kinds[LADDER - 1] = {"properties": yes("climb")}
    glow = [{"name": "light", "type": "string", "value": "#ffd9a8"}]
    kinds[TORCH - 1] = {"properties": glow}
    tiles = {
        "first_gid": 1, "name": "tiles", "image": "tiles.png",
        "image_width": 128, "image_height": 32, "tile_width": 16, "tile_height": 16,
        "columns": 8, "tile_count": 16, "tiles": kinds,
    }
    made = {
        "quasar_version": 1, "tile_width": 16, "tile_height": 16,
        "width": width, "height": height, "tilesets": [tiles], "layers": layers,
    }
    path = ASSETS / f"maps/{name}.tilemap.json"
    write(path, made)


# One tile is one unit; the top left corner is at 0, 0.
MAIN = """
b                                              b
b                                              b
b                                              b
b                                              b
b                                              b
b                                              b
b                      --H---                  b
b                        H                     b
b                        H                     b
b              ----      H          ====       b
b                        H          ####       b
b        ===             H                     b
b        ###    f        H     ==          f   b
b   f    ###   ====    ======  ##   f   =======b
================###==f=######==##============##b
################################################
################################################
""".strip("\n").split("\n")
CAVE = """
ssssssssssssssssssssssssssssssss
s                              s
s                              s
s                              s
s       i          i           s
s                              s
s            ---H--            s
s               H              s
s     bb        H       bb   i s
s  i  bb   i    H       bb     s
s     bb        H   i   bb     s
ssssssssssssssssssssssssssssssss
ssssssssssssssssssssssssssssssss
""".strip("\n").split("\n")


def sound(name, seconds, at):
    rate = 22050
    path = ASSETS / f"sounds/{name}.wav"
    path.parent.mkdir(parents=True, exist_ok=True)
    data = b"".join(
        struct.pack("<h", int(max(-1, min(1, at(i / rate))) * 30000)) for i in range(int(rate * seconds))
    )
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(data)


hero()
coin()
door()
tiles()
tile_map("main", MAIN, 0)
tile_map("cave", CAVE, WALL)
turn = 2 * math.pi
sound("jump", 0.16, lambda t: 0.35 * math.sin(turn * (260 * t + 900 * t * t)) * math.exp(-9 * t))
sound(
    "coin",
    0.28,
    lambda t: 0.3 * math.sin(turn * (880 if t < 0.07 else 1320) * t) * math.exp(-9 * t),
)


def at(x, y, z=0):
    return {"translation": [x, y, z]}


def scene(name, level, player, camera_colour, coins, door_at, to, extra):
    """The scenes are ordinary files too: change them in the editor, then
    leave this function alone or bring it up to date."""
    nodes = [
        {"id": "level", "components": {
            "Transform": at(0, level),
            "TileMap": {"map": f"maps/{name}.tilemap.json"},
            "Collider": {}}},
        {"id": "player", "components": {
            "Transform": at(*player),
            "Player": {},
            "Sprite": {"image": "sprites/hero.sprites.json", "size": [1, 1.5], "smooth": False, "layer": 5},
            "Animation": {"clip": "idle"},
            "Character": {},
            "Collider": {"shape": {"kind": "capsule", "radius": 0.35, "height": 1.5}}}},
        {"id": "camera", "parent": "player", "components": {
            "Transform": at(0, 1.5, 100),
            "Camera": {"projection": {"kind": "orthographic", "height": 13}, "clear_color": camera_colour}}},
        {"id": "door", "components": {
            "Transform": at(*door_at),
            "Sprite": {"image": "sprites/door.png", "size": [1, 2], "smooth": False, "layer": 3},
            "Collider": {"trigger": True, "shape": {"kind": "box", "size": [0.4, 1.8, 1]}},
            "Door": {"to": to}}},
        {"id": "coins", "components": {"Transform": {}}},
    ]
    for i, place in enumerate(coins, 1):
        nodes.append({"id": f"coin-{i}", "parent": "coins", "components": {
            "Transform": at(*place),
            "Sprite": {"image": "sprites/coin.sprites.json", "size": [0.75, 0.75], "smooth": False, "layer": 4},
            "Animation": {"clip": "spin"},
            "Coin": {},
            "Collider": {"trigger": True}}})
    nodes += extra
    nodes += [
        {"id": "hud", "components": {
            "UiPlace": {"offset": [16, 16]},
            "UiPanel": {"layout": "row", "align": "center", "padding": 10}}},
        {"id": "coin-picture", "parent": "hud", "components": {
            "UiPlace": {"size": [28, 28]},
            "UiPicture": {"image": "sprites/coin.png", "area": [0, 0, 12, 12]}}},
        {"id": "score", "name": "score", "parent": "hud", "components": {"UiPlace": {}, "UiLabel": {"text": "0", "size": 24}}},
    ]
    path = HERE / f"scenes/{name}.scene.json"
    write(path, {"format": 1, "name": name, "nodes": nodes})


hint = {"id": "hint", "components": {
    "Transform": at(5, 7.5),
    "Text": {"text": "A and D walk, Space jumps, W climbs", "size": 0.5, "color": [1, 1, 1, 0.9]}}}
scene("main", 17, (5, 4), [0.36, 0.62, 0.88, 1],
      [(10.5, 7), (19.5, 9), (21.5, 9), (24, 12), (27.5, 12), (36, 9), (37.5, 9)],
      (44.5, 5), "cave", [hint])
torch_light = {"id": "dark", "components": {
    "Lighting2d": {"ambient": [0.06, 0.06, 0.1], "daylight": [0, 0, 0]}}}
lamp = {"id": "lamp", "parent": "player", "components": {
    "Transform": {}, "Light2d": {"color": [1, 0.85, 0.6], "range": 7, "flicker": 0.1}}}
scene("cave", 13, (3, 3), [0.02, 0.02, 0.04, 1],
      [(14.5, 8), (19.5, 8), (24.5, 6), (11.5, 3)], (29.5, 3), "main", [torch_light, lamp])
