#!/usr/bin/env python3
"""Draws the ground pictures. They repeat without seams because the noise
they are made of does. Needs numpy and Pillow."""
from pathlib import Path

import numpy
from PIL import Image

SIZE = 256
HERE = Path(__file__).parent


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


def save(name, value, spread, middle):
    grey = numpy.clip(middle + value * spread, 0.0, 1.0)
    # The file has as many shades as eyes can tell, and stays small.
    grey = numpy.round(grey * 63) * 4
    Image.fromarray(grey.astype(numpy.uint8)).save(HERE / name, optimize=True)


along = numpy.arange(SIZE)[:, None] / SIZE
ripples = numpy.sin(2 * numpy.pi * 14 * along + noise(1, 2.2) * 1.4)
save("sand.png", ripples * 0.7 + noise(2, 0.9) * 0.4, 0.09, 0.82)
cracks = -numpy.abs(noise(3, 1.4, (1.0, 0.5)))
save("rock.png", cracks * 1.2 + noise(4, 0.9) * 0.4, 0.17, 0.95)
save("grass.png", noise(5, 0.7) * 0.8 + noise(6, 1.6) * 0.5, 0.14, 0.75)
