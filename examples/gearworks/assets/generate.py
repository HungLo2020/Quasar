#!/usr/bin/env python3
"""Draws things.png beside it: a row of machines and a row of what is on the
belts, 16 by 16 pixels each."""
import struct
import zlib
from pathlib import Path

S = 16
W, H = 8 * S, 2 * S
pixels = bytearray(W * H * 4)


def rect(cell, x, y, w, h, color):
    left, top = cell % 8 * S, cell // 8 * S
    for b in range(y, y + h):
        for a in range(x, x + w):
            at = ((top + b) * W + left + a) * 4
            pixels[at : at + 4] = bytes((*color, 255))


def box(cell, color):
    dark = tuple(c * 5 // 9 for c in color)
    light = tuple(min(255, c * 5 // 4) for c in color)
    rect(cell, 0, 0, 16, 16, dark)
    rect(cell, 1, 1, 14, 14, color)
    rect(cell, 1, 1, 14, 1, light)
    rect(cell, 1, 1, 1, 14, light)


# The iron drill and the coal drill: a bit in a ring.
for cell, color in [(0, (96, 130, 168)), (1, (92, 92, 104))]:
    box(cell, color)
    rect(cell, 4, 4, 8, 8, (34, 38, 48))
    for x, y, w, h in [(7, 3, 2, 10), (3, 7, 10, 2), (6, 6, 4, 4)]:
        rect(cell, x, y, w, h, (214, 216, 222))
# The furnace: fire behind a grate.
box(2, (150, 108, 92))
rect(2, 3, 5, 10, 8, (40, 22, 18))
rect(2, 4, 8, 8, 4, (240, 120, 30))
rect(2, 5, 9, 6, 2, (255, 214, 90))
for x in (5, 8, 11):
    rect(2, x, 5, 1, 8, (60, 40, 36))
# The assembler: two arms over a gear.
box(3, (92, 148, 96))
rect(3, 5, 5, 6, 6, (206, 196, 120))
rect(3, 7, 3, 2, 10, (206, 196, 120))
rect(3, 3, 7, 10, 2, (206, 196, 120))
rect(3, 7, 7, 2, 2, (40, 60, 42))
# The generator: a bolt.
box(4, (176, 146, 72))
for x, y, w in [(8, 2, 3), (7, 4, 3), (6, 6, 5), (7, 8, 3), (6, 10, 3), (5, 12, 2)]:
    rect(4, x, y, w, 2, (255, 246, 170))
# The chest.
box(5, (156, 116, 68))
rect(5, 1, 6, 14, 1, (84, 58, 32))
rect(5, 7, 5, 2, 4, (228, 206, 120))
# The battery.
box(6, (86, 96, 140))
rect(6, 4, 2, 3, 2, (220, 90, 80))
rect(6, 9, 2, 3, 2, (110, 190, 240))
rect(6, 3, 6, 10, 7, (120, 230, 150))
# The pole, seen from above.
rect(7, 5, 5, 6, 6, (104, 72, 44))
rect(7, 1, 7, 14, 2, (150, 108, 66))
rect(7, 7, 7, 2, 2, (238, 220, 160))
# Ore, coal, a plate, a gear.
for cell, color, light in [(8, (122, 152, 190), (190, 212, 236)), (9, (44, 44, 52), (104, 104, 116))]:
    for x, y, w, h in [(3, 6, 6, 6), (8, 4, 5, 5), (9, 9, 4, 4)]:
        rect(cell, x, y, w, h, color)
        rect(cell, x + 1, y + 1, 2, 1, light)
rect(10, 2, 4, 12, 8, (168, 176, 188))
rect(10, 2, 4, 12, 1, (226, 230, 236))
for x, y, w, h in [(4, 4, 8, 8), (7, 2, 2, 12), (2, 7, 12, 2)]:
    rect(11, x, y, w, h, (222, 178, 74))
rect(11, 7, 7, 2, 2, (70, 50, 20))


def chunk(kind, data):
    body = kind + data
    return struct.pack("!I", len(data)) + body + struct.pack("!I", zlib.crc32(body))


raw = b"".join(b"\0" + pixels[y * W * 4 : (y + 1) * W * 4] for y in range(H))
head = struct.pack("!IIBBBBB", W, H, 8, 6, 0, 0, 0)
(Path(__file__).resolve().parent / "things.png").write_bytes(
    b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
)
