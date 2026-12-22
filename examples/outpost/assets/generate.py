#!/usr/bin/env python3
"""Draws items.png, the pictures of the items: 16 by 16 pixels each, side by side."""
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
ITEMS = 6
W, H = 16 * ITEMS, 16
pixels = bytearray(W * H * 4)
WOOD, DARK, LIGHT = (150, 102, 58), (98, 64, 36), (196, 146, 92)
STONE, SHADE, SHINE = (132, 136, 144), (88, 92, 100), (176, 180, 188)


def rect(item, x, y, w, h, color):
    for b in range(y, y + h):
        for a in range(x, x + w):
            at = (b * W + item * 16 + a) * 4
            pixels[at : at + 4] = bytes((*color, 255))


# Wood: two logs.
for x, y in [(2, 3), (3, 9)]:
    rect(0, x, y, 11, 5, WOOD)
    rect(0, x, y + 4, 11, 1, DARK)
    rect(0, x + 9, y, 3, 5, LIGHT)
    rect(0, x + 10, y + 2, 1, 1, DARK)
# Stone.
rect(1, 3, 5, 10, 8, STONE)
rect(1, 5, 3, 6, 2, STONE)
rect(1, 5, 4, 4, 3, SHINE)
rect(1, 3, 11, 10, 2, SHADE)
# Floor: planks seen from above.
for row in range(4):
    rect(2, 1, 1 + row * 3 + row // 2, 14, 3, WOOD if row % 2 else LIGHT)
    rect(2, 1, 3 + row * 3 + row // 2, 14, 1, DARK)
# Wall.
rect(3, 1, 2, 14, 12, WOOD)
for x in (1, 5, 10, 14):
    rect(3, x, 2, 1, 12, DARK)
rect(3, 1, 2, 14, 1, LIGHT)
# Doorway.
rect(4, 1, 2, 14, 12, WOOD)
rect(4, 5, 5, 6, 9, DARK)
rect(4, 6, 6, 4, 8, LIGHT)
rect(4, 9, 10, 1, 1, DARK)
# Chest.
rect(5, 2, 4, 12, 9, WOOD)
rect(5, 2, 4, 12, 3, LIGHT)
rect(5, 2, 7, 12, 1, DARK)
rect(5, 7, 6, 2, 3, STONE)


def chunk(kind, data):
    body = kind + data
    return struct.pack("!I", len(data)) + body + struct.pack("!I", zlib.crc32(body))


raw = b"".join(b"\0" + pixels[y * W * 4 : (y + 1) * W * 4] for y in range(H))
(ROOT / "items.png").write_bytes(
    b"\x89PNG\r\n\x1a\n"
    + chunk(b"IHDR", struct.pack("!2I5B", W, H, 8, 6, 0, 0, 0))
    + chunk(b"IDAT", zlib.compress(raw, 9))
    + chunk(b"IEND", b"")
)
