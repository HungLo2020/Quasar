#!/usr/bin/env python3
"""Draws the pictures and writes world.tilemap.json and tiles.json beside them.

The tiles of a terrain are one row of blocks.png: 47 of them, one for every mix
of neighbours, in the order that the layout `blob` has.
"""
import json
import random
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
S = 16
UP, RIGHT, DOWN, LEFT = 1, 4, 16, 64


class Picture:
    def __init__(self, width, height):
        self.size = (width, height)
        self.pixels = bytearray(width * height * 4)

    def dot(self, x, y, color, alpha=255):
        if 0 <= x < self.size[0] and 0 <= y < self.size[1]:
            at = (y * self.size[0] + x) * 4
            self.pixels[at : at + 4] = bytes((*color, alpha))

    def rect(self, x, y, w, h, color, alpha=255):
        for b in range(y, y + h):
            for a in range(x, x + w):
                self.dot(a, b, color, alpha)

    def rows(self, x, y, rows, colors):
        for b, row in enumerate(rows):
            for a, c in enumerate(row):
                if c in colors:
                    self.dot(x + a, y + b, colors[c])

    def save(self, name):
        def chunk(kind, data):
            body = kind + data
            return struct.pack("!I", len(data)) + body + struct.pack("!I", zlib.crc32(body))

        w, h = self.size
        line = w * 4
        raw = b"".join(b"\0" + self.pixels[y * line : (y + 1) * line] for y in range(h))
        head = struct.pack("!IIBBBBB", w, h, 8, 6, 0, 0, 0)
        (ROOT / name).write_bytes(
            b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
        )


def shade(color, by):
    return tuple(max(0, min(255, round(c * by))) for c in color)


# Terrains: name, color, how long to dig in seconds, the item it gives, and
# speckles. Walls are what is seen behind.
BLOCKS = [
    ("grass", (122, 84, 56), 0.25, "dirt", None),
    ("dirt", (122, 84, 56), 0.25, "dirt", None),
    ("stone", (112, 116, 128), 0.5, "stone", None),
    ("copper", (112, 116, 128), 0.7, "copper", (222, 132, 74)),
    ("crystal", (92, 92, 124), 0.9, "crystal", (120, 240, 255)),
    ("deep", (74, 58, 72), 0.9, "stone", None),
    ("obsidian", (46, 38, 66), 1.4, "stone", (104, 84, 150)),
]
WALLS = [("dirt wall", (62, 44, 34)), ("stone wall", (50, 52, 62)), ("deep wall", (40, 30, 40))]

masks = [
    m
    for m in range(256)
    if all(
        not m & corner or (m & a and m & b)
        for a, corner, b in [(1, 2, 4), (4, 8, 16), (16, 32, 64), (64, 128, 1)]
    )
]
assert len(masks) == 47


def terrain(picture, row, name, color, speckles, wall):
    for number, mask in enumerate(masks):
        rng = random.Random(f"{name} {number}")
        left, top = number * S, row * S
        # How far each pixel is from the nearest open side.
        far = {}
        for y in range(S):
            for x in range(S):
                sides = []
                if not mask & UP:
                    sides.append(y)
                if not mask & RIGHT:
                    sides.append(S - 1 - x)
                if not mask & DOWN:
                    sides.append(S - 1 - y)
                if not mask & LEFT:
                    sides.append(x)
                for bit, dx, dy in [(2, S - 1 - x, y), (8, S - 1 - x, S - 1 - y), (32, x, S - 1 - y), (128, x, y)]:
                    if not mask & bit:
                        sides.append(max(dx, dy))
                far[x, y] = min(sides, default=S)
                corner = [
                    (S - 1 - x, y, RIGHT, UP),
                    (S - 1 - x, S - 1 - y, RIGHT, DOWN),
                    (x, S - 1 - y, LEFT, DOWN),
                    (x, y, LEFT, UP),
                ]
                if any(a + b < 2 and not mask & s and not mask & t for a, b, s, t in corner):
                    far[x, y] = -1
        for (x, y), d in far.items():
            if d < 0:
                continue
            by = rng.choice([0.94, 1.0, 1.0, 1.0, 1.05])
            if (x * 7 + y * 13 + number * 5) % 37 == 0:
                by *= 0.84
            if not wall:
                by *= {0: 0.55, 1: 1.22}.get(d, 1.0)
            picture.dot(left + x, top + y, shade(color, by))
        if speckles:
            for _ in range(4):
                x, y = rng.randrange(3, 11), rng.randrange(3, 11)
                for a, b in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 1)]:
                    picture.dot(left + x + a, top + y + b, shade(speckles, 1.0 if a + b < 2 else 0.75))
        if name == "grass" and not mask & UP:
            for x in range(S):
                if far[x, 0] < 0:
                    continue
                for y in range(rng.choice([3, 4, 5])):
                    picture.dot(left + x, top + y, shade((92, 176, 72), 1.15 if y == 0 else 0.9))


def tiles_of(names):
    return [n for n in names for _ in masks]


blocks = Picture(47 * S, len(BLOCKS) * S)
for row, (name, color, _, _, speckles) in enumerate(BLOCKS):
    terrain(blocks, row, name, color, speckles, False)
blocks.save("blocks.png")
walls = Picture(47 * S, len(WALLS) * S)
for row, (name, color) in enumerate(WALLS):
    terrain(walls, row, name, color, None, True)
walls.save("walls.png")

# Things: one tile each.
WOOD, DARK, LIGHT = (164, 114, 66), (100, 66, 38), (206, 158, 100)
THINGS = ["platform", "ladder", "torch", "trunk", "leaves", "mushroom", "water", "lava"]
things = Picture(len(THINGS) * S, S)


def at(name):
    return THINGS.index(name) * S


things.rect(at("platform"), 0, 16, 5, WOOD)
things.rect(at("platform"), 0, 16, 1, LIGHT)
things.rect(at("platform"), 4, 16, 1, DARK)
things.rect(at("platform") + 7, 0, 1, 5, DARK)
for x in (3, 11):
    things.rect(at("ladder") + x, 0, 2, 16, WOOD)
    things.rect(at("ladder") + x + 1, 0, 1, 16, DARK)
for y in (2, 7, 12):
    things.rect(at("ladder") + 3, y, 10, 2, LIGHT)
things.rect(at("torch") + 7, 7, 2, 8, WOOD)
things.rect(at("torch") + 6, 3, 4, 5, (255, 170, 50))
things.rect(at("torch") + 7, 2, 2, 5, (255, 240, 150))
things.rect(at("trunk") + 4, 0, 8, 16, DARK)
things.rect(at("trunk") + 5, 0, 4, 16, WOOD)
rng = random.Random(4)
for y in range(16):
    for x in range(16):
        things.dot(at("leaves") + x, y, shade((62, 134, 60), rng.choice([0.8, 0.95, 1.0, 1.15])))
things.rect(at("mushroom") + 7, 10, 2, 6, (220, 224, 214))
things.rect(at("mushroom") + 4, 7, 8, 4, (92, 214, 190))
things.rect(at("mushroom") + 5, 6, 6, 1, (170, 255, 230))
things.rect(at("water"), 0, 16, 16, (47, 127, 224))
things.rect(at("lava"), 0, 16, 16, (255, 122, 24))
things.save("things.png")

# Items: 16 by 16 each.
ITEMS = ["pick", "dirt", "stone", "copper", "crystal", "platform", "ladder", "torch"]
items = Picture(len(ITEMS) * S, S)
for i in range(10):
    items.rect(3 + i, 13 - i, 2, 1, WOOD)
items.rows(0, 0, ["", "", "    ssssss", "   s    sss", "          sss", "          ss s", "           s s", "             s", "             s", "             s"], {"s": (190, 196, 208)})
for name, color, speckles in [
    ("dirt", BLOCKS[1][1], None),
    ("stone", BLOCKS[2][1], None),
    ("copper", (150, 96, 70), (240, 156, 92)),
    ("crystal", (70, 150, 190), (190, 255, 255)),
]:
    x = ITEMS.index(name) * S
    items.rect(x + 2, 3, 12, 11, shade(color, 0.6))
    items.rect(x + 3, 3, 10, 10, color)
    items.rect(x + 3, 3, 10, 2, shade(color, 1.25))
    if speckles:
        for a, b in [(5, 6), (9, 7), (6, 10), (10, 10)]:
            items.rect(x + a, b, 2, 2, speckles)
for name in ["platform", "ladder", "torch"]:
    for y in range(S):
        for x in range(S):
            i = (y * things.size[0] + at(name) + x) * 4
            if things.pixels[i + 3]:
                down = 5 if name == "platform" else 0
                items.dot(ITEMS.index(name) * S + x, y + down, tuple(things.pixels[i : i + 3]))
items.save("items.png")

# Who lives here: 12 by 20 frames of the miner, 16 by 12 of a crawler.
SKIN, SUIT, BOOT, LAMP, HAT = (236, 188, 146), (62, 104, 168), (54, 44, 48), (255, 236, 140), (214, 160, 52)
miner = Picture(12 * 4, 20)
body = [
    "",
    "   HHHHH",
    "  HHHHHLL",
    "  HHHHHLL",
    "  SSSSSS",
    "  SSSBSB",
    "  SSSSSS",
    "   SSSS",
    "  UUUUUU",
    " UUUUUUUU",
    " UUUUUUUU",
    " SUUUUUUS",
    "  UUUUUU",
    "  UUUUUU",
]
legs = [
    ["  UU  UU", "  UU  UU", "  UU  UU", "  UU  UU", "  BB  BB", "  BBB BBB"],
    ["   UUUU", "   UUUU", "   UUUU", "   UUU", "   BBB", "   BBBB"],
    ["  UU  UU", " UU    UU", " UU    UU", "UU     UU", "BB      BB", "BBB     BBB"],
    ["  UUUUUU", " UU   UUU", " UU   UU", " BB  UU", " BBB BB", "     BBB"],
]
colors = {"H": HAT, "L": LAMP, "S": SKIN, "U": SUIT, "B": BOOT}
for i, leg in enumerate(legs):
    miner.rows(i * 12, 0, body + leg, colors)
miner.save("miner.png")
SLIME, EYE = (126, 72, 150), (255, 96, 80)
crawler = Picture(16 * 3, 12)
frames = [
    ["", "", "     CCCCCC", "   CCCCCCCCCC", "  CCCCCCCCCCCC", " CCCCCCCCEECEEC", " CCCCCCCCEECEEC", " CCCCCCCCCCCCCC", " DDDDDDDDDDDDDD", "  D  D  D  D", " D  D  D  D"],
    ["", "", "     CCCCCC", "   CCCCCCCCCC", "  CCCCCCCCCCCC", " CCCCCCCCEECEEC", " CCCCCCCCEECEEC", " CCCCCCCCCCCCCC", " DDDDDDDDDDDDDD", "   D  D  D  D", "   D  D  D  D"],
    ["     CCCCCC", "   CCCCCCCCCC", "  CCCCCCCCEECEEC", "  CCCCCCCCEECEEC", "  CCCCCCCCCCCC", "  DDDDDDDDDDDD", "  D   D  D   D", " D   D    D   D"],
]
for i, frame in enumerate(frames):
    crawler.rows(i * 16, 0, frame, {"C": SLIME, "D": shade(SLIME, 0.6), "E": EYE})
crawler.save("crawler.png")


def prop(name, value):
    kind = {bool: "bool", str: "string", float: "float"}[type(value)]
    return {"name": name, "type": kind, "value": value}


def tileset(name, first, picture, columns, count, tiles):
    return {
        "first_gid": first,
        "name": name,
        "image": picture + ".png",
        "image_width": columns * S,
        "image_height": count // columns * S,
        "tile_width": S,
        "tile_height": S,
        "columns": columns,
        "tile_count": count,
        "tiles": {str(i): {"properties": p} for i, p in enumerate(tiles) if p},
    }


solid = []
for name, _, time, item, _ in BLOCKS:
    props = [prop("solid", True), prop("time", time), prop("item", item)]
    if name == "crystal":
        props += [prop("light", "#c8f4ff"), prop("light_strength", 0.7)]
    solid += [props] * 47
thing = {
    "platform": [prop("platform", True), prop("time", 0.15), prop("item", "platform")],
    "ladder": [prop("climb", True), prop("time", 0.15), prop("item", "ladder")],
    "torch": [prop("see_through", True), prop("light", "#ffd2a0"), prop("light_strength", 1.5), prop("time", 0.1), prop("item", "torch")],
    "mushroom": [prop("see_through", True), prop("light", "#a0f8dc"), prop("light_strength", 0.6), prop("time", 0.1)],
    "trunk": [prop("see_through", True), prop("time", 0.4), prop("item", "platform")],
    "leaves": [prop("see_through", True), prop("time", 0.1)],
    "water": [prop("liquid", "water")],
    "lava": [prop("liquid", "lava")],
}
wall_count, block_count = 47 * len(WALLS), 47 * len(BLOCKS)
world = {
    "quasar_version": 1,
    "tile_width": S,
    "tile_height": S,
    "width": 1,
    "height": 1,
    "infinite": True,
    "properties": [
        {"name": "autotile", "type": "file", "value": "tiles.json"},
        {"name": "liquids", "type": "file", "value": "liquids.json"},
    ],
    "tilesets": [
        tileset("walls", 1, "walls", 47, wall_count, []),
        tileset("blocks", 1 + wall_count, "blocks", 47, block_count, solid),
        tileset("things", 1 + wall_count + block_count, "things", len(THINGS), len(THINGS), [thing[t] for t in THINGS]),
    ],
    "layers": [
        {"id": i + 1, "name": name, "content": {"kind": "tiles", "chunks": []}}
        for i, name in enumerate(["walls", "things", "blocks"])
    ],
}
(ROOT / "world.tilemap.json").write_text(json.dumps(world, separators=(",", ":")) + "\n")

terrains = {}
for names, sheet in [([b[0] for b in BLOCKS], "blocks"), ([w[0] for w in WALLS], "walls")]:
    for row, name in enumerate(names):
        terrains[name] = {
            "tileset": sheet,
            "tiles": {"layout": "blob", "first": row * 47},
            "joins": [n for n in names if n != name],
        }
(ROOT / "tiles.json").write_text(json.dumps({"terrains": terrains}, indent=2) + "\n")
