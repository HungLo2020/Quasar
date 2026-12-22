#!/usr/bin/env python3
"""Draws the pictures of the materials: colors, bumps (`_bumps`) and how
rough each place is (`_rough`). They repeat without seams because the noise
they are made of does. Needs numpy and Pillow."""
from pathlib import Path

import numpy
from PIL import Image

SIZE = 256
HERE = Path(__file__).parent / "materials"


def noise(seed, slope, squeeze=(1.0, 1.0)):
    """Noise with less of everything small the higher `slope` is."""
    random = numpy.random.default_rng(seed)
    y = numpy.fft.fftfreq(SIZE)[:, None] * SIZE * squeeze[1]
    x = numpy.fft.fftfreq(SIZE)[None, :] * SIZE * squeeze[0]
    strength = 1.0 / numpy.maximum(numpy.hypot(x, y), 1.0) ** slope
    strength[0, 0] = 0.0
    waves = numpy.fft.fft2(random.standard_normal((SIZE, SIZE))) * strength
    field = numpy.fft.ifft2(waves).real
    return field / field.std()


def save(name, values):
    values = numpy.round(numpy.clip(values, 0.0, 1.0) * 63) * 255 / 63
    Image.fromarray(values.astype(numpy.uint8)).save(HERE / name, optimize=True)


def bumps(name, height, strength):
    """The way each place faces, from how high it is (in pixels)."""
    x = (numpy.roll(height, 1, 1) - numpy.roll(height, -1, 1)) * strength
    y = (numpy.roll(height, -1, 0) - numpy.roll(height, 1, 0)) * strength
    facing = numpy.dstack([x, y, numpy.ones_like(x) * 2.0])
    facing /= numpy.linalg.norm(facing, axis=2, keepdims=True)
    save(name, facing * 0.5 + 0.5)


def colored(value, color):
    return numpy.clip(value, 0.0, 1.0)[..., None] * numpy.array(color)


across = numpy.arange(SIZE)[None, :].repeat(SIZE, 0)
down = across.T


def joints(count, wide):
    """1 in the middle of each of `count` by `count` tiles, 0 between them."""
    step = SIZE // count
    away = [numpy.minimum(p % step, step - 1 - p % step) for p in (across, down)]
    return numpy.clip((numpy.minimum(*away) - wide / 2) / 2, 0.0, 1.0)


# Polished tiles, with dull joints. Every other one is a little darker.
tile = joints(2, 2)
checks = (across // (SIZE // 2) + down // (SIZE // 2)) % 2
veins = numpy.abs(noise(1, 1.7))
stone = 0.62 - checks * 0.3 - numpy.exp(-veins * 9) * 0.12 + noise(2, 1.2) * 0.02
save("tiles.png", colored(stone * tile + 0.25 * (1 - tile), (1.0, 0.95, 0.88)))
save("tiles_rough.png", 0.07 + 0.05 * numpy.clip(noise(3, 1.6), 0, 2) + 0.8 * (1 - tile))
bumps("tiles_bumps.png", tile * 1.5, 0.7)

# Four boards with grain along them.
board = across // (SIZE // 4)
grain = noise(4, 1.1, (1.0, 12.0)) * 0.6 + noise(5, 1.8, (1.0, 6.0)) * 0.5
grain += numpy.array([0.4, -0.5, 0.1, -0.2])[board]
gap = numpy.clip(numpy.minimum(across % 64, 63 - across % 64) / 2, 0.0, 1.0)
save("planks.png", colored((0.62 + grain * 0.07) * (0.35 + 0.65 * gap), (1.0, 0.7, 0.42)))
save("planks_rough.png", 0.55 - grain * 0.06 + 0.3 * (1 - gap))
bumps("planks_bumps.png", gap * 2.0 + grain * 0.35, 0.8)

# Plaster has only bumps: its color is in the material's file.
bumps("plaster_bumps.png", noise(6, 1.3) * 0.6, 0.7)

slabs = joints(4, 3)
rough = noise(7, 1.2)
save("stone.png", colored((0.6 + rough * 0.05) * (0.45 + 0.55 * slabs), (1.0, 0.96, 0.9)))
bumps("stone_bumps.png", slabs * 2.5 + rough * 0.5, 0.8)

blades = noise(8, 0.6) * 0.6 + noise(9, 1.6) * 0.5
save("meadow.png", colored(0.42 + blades * 0.09, (0.62, 1.0, 0.34)))
