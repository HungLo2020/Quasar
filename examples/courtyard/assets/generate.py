#!/usr/bin/env python3
"""Makes the two figures: `hero.glb` with its clips, and `guard.glb`, who is
built differently, whose bones have other names, and who has no clips at all.
`takes.glb` has long clips for motion matching. Also makes the cloth of the
banners, and draws the paving.
Needs numpy and Pillow.

    python3 assets/generate.py
"""
import io
import json
import struct
from pathlib import Path

import numpy as np
from PIL import Image

ASSETS = Path(__file__).parent
HERE = ASSETS / "figures"
RATE = 30
SIDES = {"L": 1.0, "R": -1.0}
UP, AHEAD = np.array([0.0, 1.0, 0.0]), np.array([0.0, 0.0, 1.0])


# How figures are built. They look along +Z, and their left is +X.


def build(height=1.0, wide=1.0, thick=1.0, belly=0.0, arms_down=0.0, head=1.0):
    """Joints by name with the joint each hangs on, and round shapes between
    them: joint, where it starts and ends, and how thick it is there."""
    joints, shapes = {}, []

    def joint(name, parent, x, y, z):
        joints[name] = (parent, np.array([x * wide, y, z]) * height)

    # On the ground, and goes where the whole figure goes.
    joint("Root", None, 0, 0, 0)
    joint("Hips", "Root", 0, 0.98, 0)
    joint("Spine", "Hips", 0, 1.10, 0)
    joint("Chest", "Spine", 0, 1.27, 0)
    joint("Neck", "Chest", 0, 1.49, -0.01)
    joint("Head", "Neck", 0, 1.567, 0.008)
    for side, s in SIDES.items():
        joint(f"Shoulder.{side}", "Chest", 0.04 * s, 1.43, -0.01)
        way = np.array([np.cos(arms_down) * s, -np.sin(arms_down), 0.0])
        at = np.array([0.185 * s * wide, 1.43, -0.01])
        for name, parent, long in [
            ("UpperArm", "Shoulder", 0.0),
            ("LowerArm", "UpperArm", 0.27),
            ("Hand", "LowerArm", 0.25),
            ("Fingers", "Hand", 0.09),
        ]:
            at = at + way * long
            joints[f"{name}.{side}"] = (f"{parent}.{side}", at * height)
        joint(f"UpperLeg.{side}", "Hips", 0.095 * s, 0.93, 0)
        joint(f"LowerLeg.{side}", f"UpperLeg.{side}", 0.10 * s, 0.50, 0.005)
        joint(f"Foot.{side}", f"LowerLeg.{side}", 0.10 * s, 0.09, -0.02)
        joint(f"Toes.{side}", f"Foot.{side}", 0.10 * s, 0.03, 0.11)

    def shape(name, start, end, first, last, flat=1.0):
        at = joints[name][1]
        start, end = np.array(start) * height, np.array(end) * height
        shapes.append((name, at + start, at + end, first * height, last * height, flat))

    t = thick
    shape("Hips", [-0.06 * wide, 0, 0], [0.06 * wide, 0, 0], 0.115 * t, 0.115 * t, 0.9)
    shape("Spine", [0, -0.02, 0], [0, 0.12, 0], 0.125 * t, 0.13 * t, 0.85)
    if belly:
        shape("Spine", [0, 0, 0.05], [0, 0.06, 0.06], belly, belly * 0.9)
    shape("Chest", [-0.065 * wide, 0.03, 0], [0.065 * wide, 0.03, 0], 0.125 * t, 0.125 * t, 0.85)
    shape("Chest", [-0.10 * wide, 0.13, -0.01], [0.10 * wide, 0.13, -0.01], 0.075 * t, 0.075 * t)
    shape("Neck", [0, -0.03, 0], [0, 0.08, 0.005], 0.056 * t, 0.05 * t)
    shape("Head", [0, 0.055, 0.03], [0, 0.135, 0.005], 0.078 * head, 0.105 * head)
    shape("Head", [0, 0.075, 0.108], [0, 0.10, 0.10], 0.017, 0.010)
    for side, s in SIDES.items():
        way = np.array([np.cos(arms_down) * s, -np.sin(arms_down), 0.0])
        shape(f"Head", [0.10 * s * head, 0.10, -0.005], [0.103 * s * head, 0.12, -0.012], 0.018, 0.022, 0.6)
        shape(f"UpperArm.{side}", way * 0.0, way * 0.27, 0.062 * t, 0.045 * t)
        shape(f"LowerArm.{side}", way * 0.0, way * 0.06, 0.045 * t, 0.049 * t)
        shape(f"LowerArm.{side}", way * 0.06, way * 0.25, 0.049 * t, 0.032 * t)
        shape(f"Hand.{side}", way * 0.02, way * 0.08, 0.034, 0.040, 1.0)
        shape(f"Hand.{side}", way * 0.02 + [0, 0, 0.02], way * 0.075 + [0, -0.01, 0.062], 0.018, 0.013)
        shape(f"Fingers.{side}", way * 0.0, way * 0.075, 0.036, 0.022)
        shape(f"UpperLeg.{side}", [0, 0, 0], [0.005 * s, -0.43, 0.005], 0.092 * t, 0.060 * t)
        shape(f"LowerLeg.{side}", [0, 0, 0], [0, -0.12, -0.018], 0.060 * t, 0.062 * t)
        shape(f"LowerLeg.{side}", [0, -0.12, -0.018], [0, -0.40, -0.02], 0.062 * t, 0.042 * t)
        shape(f"Foot.{side}", [0, -0.035, -0.02], [0, -0.045, 0.10], 0.046, 0.042)
        shape(f"Toes.{side}", [0, 0.012, -0.01], [0, 0.008, 0.055], 0.043, 0.034)
    return joints, shapes


def cone(points, shape):
    """How far points are from a shape, less than 0 inside of it."""
    _, start, end, first, last, flat = shape
    points, start, end = (np.asarray(p) * [1, 1, 1 / flat] for p in (points, start, end))
    way = end - start
    along = np.clip(((points - start) @ way) / max(way @ way, 1e-9), 0, 1)
    off = np.linalg.norm(points - start - along[:, None] * way, axis=1)
    return (off - first - (last - first) * along) * min(flat, 1.0)


# Groups of shapes that melt together, so that arms don't melt into the body.
def limb(name):
    part, _, side = name.partition(".")
    if part in ("UpperArm", "LowerArm", "Hand", "Fingers"):
        return "arm" + side
    if part in ("UpperLeg", "LowerLeg", "Foot", "Toes"):
        return "leg" + side
    return "body"


def melt(a, b, soft):
    share = np.maximum(soft - np.abs(a - b), 0) / soft
    return np.minimum(a, b) - share * share * soft * 0.25


def field(points, shapes):
    limbs = {}
    for shape in shapes:
        name, off = limb(shape[0]), cone(points, shape)
        limbs[name] = melt(limbs[name], off, 0.035) if name in limbs else off
    out = limbs.pop("body")
    for off in limbs.values():
        out = melt(out, off, 0.04)
    return out


def surface(shapes, cell=0.0115):
    """A mesh around where the field is 0 (surface nets), and which way its
    corners face."""
    ends = np.array([p for s in shapes for p in (s[1] - s[3] - 0.03, s[1] + s[3] + 0.03,
                                                 s[2] - s[4] - 0.03, s[2] + s[4] + 0.03)])
    low, high = ends.min(0), ends.max(0)
    size = np.ceil((high - low) / cell).astype(int) + 1
    grid = np.stack(np.meshgrid(*[np.arange(n) for n in size], indexing="ij"), -1)
    values = field(low + grid.reshape(-1, 3) * cell, shapes).reshape(size)
    inside = values < 0
    corners = np.array([[x, y, z] for x in (0, 1) for y in (0, 1) for z in (0, 1)])
    total = np.zeros([*(size - 1), 3])
    count = np.zeros(size - 1)

    def part(array, at):
        return array[tuple(slice(o, n - 1 + o) for o, n in zip(at, size))]

    for a in corners:
        for axis in range(3):
            if a[axis]:
                continue
            b = a.copy()
            b[axis] = 1
            va, vb = part(values, a), part(values, b)
            cut = (va < 0) != (vb < 0)
            share = np.where(cut, va / np.where(cut, va - vb, 1), 0)
            total += np.where(cut[..., None], a + share[..., None] * (b - a), 0)
            count += cut
    used = count > 0
    index = np.full(size - 1, -1)
    index[used] = np.arange(used.sum())
    points = low + (np.argwhere(used) + total[used] / count[used][:, None]) * cell
    faces = []
    for axis in range(3):
        u, v = (axis + 1) % 3, (axis + 2) % 3
        shift = np.eye(3, dtype=int)
        ends = [slice(None)] * 3
        ends[axis] = slice(0, -1)
        other = [slice(None)] * 3
        other[axis] = slice(1, None)
        first, second = inside[tuple(ends)], inside[tuple(other)]
        at = np.argwhere(first != second)
        at = at[(at[:, u] > 0) & (at[:, v] > 0)]
        quad = [index[tuple((at - o).T)] for o in (shift[u] * 0, shift[u], shift[u] + shift[v], shift[v])]
        quad = np.stack(quad, 1)
        out = first[tuple(at.T)]
        quad = np.where(out[:, None], quad, quad[:, ::-1])
        faces += [quad[:, [0, 1, 2]], quad[:, [0, 2, 3]]]
    faces = np.concatenate(faces)
    e = 0.004
    normals = np.stack([field(points + d, shapes) - field(points - d, shapes)
                        for d in np.eye(3) * e], 1)
    normals /= np.linalg.norm(normals, axis=1, keepdims=True)
    return points, normals, faces


def weights(points, joints, shapes):
    """What each corner hangs on: the nearest bones that belong together."""
    names = list(joints)
    off = np.full([len(points), len(names)], 1.0)
    for shape in shapes:
        i = names.index(shape[0])
        off[:, i] = np.minimum(off[:, i], cone(points, shape))
    near = np.array([[a == b or joints[a][0] == b or joints[b][0] == a for b in names] for a in names])
    off = np.where(near[off.argmin(1)], off, 1.0)
    off -= off.min(1, keepdims=True)
    share = np.exp(-off / 0.016)
    share[share < 0.02] = 0
    order = np.argsort(-share, 1)[:, :4]
    share = np.take_along_axis(share, order, 1)
    return order, share / share.sum(1, keepdims=True)


# Colors, from the feet to the hair. A corner's place on the list goes from
# one to the next without jumps, so that the edges are clean lines.
def place_on_list(points, normals, joints, height):
    y = points[:, 1] / height
    out = np.interp(y, [0, 0.16, 0.24, 0.95, 1.0, 1.03, 1.08, 1.49, 1.53, 1.60, 1.70],
                    [0, 0.05, 0.12, 0.28, 0.33, 0.37, 0.42, 0.58, 0.68, 0.70, 0.78])
    sole = np.interp(y, [0.0, 0.012, 0.022], [0.0, 0.0, 0.05])
    out = np.where(y < 0.022, sole, np.maximum(out, 0.05))
    for side in SIDES:
        start = joints[f"UpperArm.{side}"][1]
        way = joints[f"Hand.{side}"][1] - start
        along = ((points - start) @ way) / (way @ way)
        off = np.linalg.norm(points - start - along[:, None] * way, axis=1)
        arm = (along > 0.05) & (off < 0.13 * height)
        sleeve = np.interp(along, [0.05, 0.5, 0.54, 0.6], [0.5, 0.56, 0.62, 0.70])
        out = np.where(arm, sleeve, out)
    # Hair: high up, and low at the back.
    head = joints["Head"][1] / height
    z = points[:, 2] / height - head[2]
    line = (y - head[1]) + np.interp(z, [-0.1, 0.0, 0.05, 0.09], [0.07, 0.0, -0.09, -0.115])
    hair = np.interp(line, [0.075, 0.10], [0.74, 0.92])
    return np.where(y > head[1] + 0.02, np.where(np.abs(points[:, 0]) > 0.092 * height,
                                                0.72, hair), out)


STEPS = [0.025, 0.085, 0.315, 0.39, 0.60, 0.83]


def ramp(colors):
    """Sole, boot, trousers, belt, shirt, skin and hair."""
    picture = np.zeros([4, 512, 3], np.uint8)
    at = (np.arange(512) + 0.5) / 512
    picture[:] = np.array(colors, np.uint8)[np.searchsorted(STEPS, at)]
    out = io.BytesIO()
    Image.fromarray(picture).save(out, "PNG", optimize=True)
    return out.getvalue()


# How they move.


def around(axis, angle):
    axis = np.asarray(axis, float)
    x, y, z = axis / np.linalg.norm(axis)
    c, s = np.cos(angle), np.sin(angle)
    k = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    return np.eye(3) * c + s * k + (1 - c) * np.outer([x, y, z], [x, y, z])


def frame(way, pole):
    """Turns what points down and has its front at +Z towards `way`."""
    y = -way / np.linalg.norm(way)
    x = np.cross(y, pole)
    x /= np.linalg.norm(x)
    return np.stack([x, y, np.cross(x, y)], 1)


def quaternion(m):
    t = np.trace(m)
    if t > 0:
        s = np.sqrt(t + 1) * 2
        q = [(m[2, 1] - m[1, 2]) / s, (m[0, 2] - m[2, 0]) / s, (m[1, 0] - m[0, 1]) / s, s / 4]
    else:
        i = int(np.argmax(np.diag(m)))
        j, k = (i + 1) % 3, (i + 2) % 3
        s = np.sqrt(1 + m[i, i] - m[j, j] - m[k, k]) * 2
        q = [0.0] * 4
        q[i], q[3] = s / 4, (m[k, j] - m[j, k]) / s
        q[j], q[k] = (m[j, i] + m[i, j]) / s, (m[k, i] + m[i, k]) / s
    q = np.array(q)
    return q / np.linalg.norm(q)


class Figure:
    """One moment: how each bone is turned, seen from the whole figure."""

    def __init__(self, joints):
        self.joints = joints
        self.turned = {name: np.eye(3) for name in joints}
        self.hips = joints["Hips"][1].copy()
        self.root = np.zeros(3)

    def body(self, hips, spine, chest, head):
        self.turned["Hips"] = hips
        self.turned["Spine"] = spine
        self.turned["Chest"] = chest
        self.turned["Neck"] = 0.5 * (chest + head)
        u, _, v = np.linalg.svd(self.turned["Neck"])
        self.turned["Neck"] = u @ v
        self.turned["Head"] = head

    def at(self, name):
        parent, place = self.joints[name]
        if name == "Hips":
            return self.hips
        return self.at(parent) + self.turned[parent] @ (place - self.joints[parent][1])

    def leg(self, side, ankle, foot, toes, knee=AHEAD):
        """Bends the leg so that the ankle is there."""
        hip = self.at(f"UpperLeg.{side}")
        lengths = [np.linalg.norm(self.joints[a][1] - self.joints[b][1]) for a, b in
                   ((f"UpperLeg.{side}", f"LowerLeg.{side}"), (f"LowerLeg.{side}", f"Foot.{side}"))]
        way = ankle - hip
        far = min(np.linalg.norm(way), sum(lengths) * 0.9985)
        way /= np.linalg.norm(way)
        pole = knee - way * (knee @ way)
        pole /= np.linalg.norm(pole)
        a, b = lengths
        bend = np.arccos(np.clip((a * a + far * far - b * b) / (2 * a * far), -1, 1))
        middle = hip + a * (np.cos(bend) * way + np.sin(bend) * pole)
        end = hip + way * far
        self.turned[f"UpperLeg.{side}"] = frame(middle - hip, pole)
        self.turned[f"LowerLeg.{side}"] = frame(end - middle, pole)
        self.turned[f"Foot.{side}"] = foot
        self.turned[f"Toes.{side}"] = toes

    def arm(self, side, down, swing, elbow, turn=0.0, hand=0.0):
        """`down` is how far it hangs from held out, `swing` goes ahead, and
        `elbow` is how much it bends."""
        s = SIDES[side]
        chest = self.turned["Chest"]
        self.turned[f"Shoulder.{side}"] = chest
        upper = chest @ around([1, 0, 0], -swing) @ around(AHEAD, -s * down) @ around([1, 0, 0], turn)
        lower = upper @ around(UP, -s * elbow)
        self.turned[f"UpperArm.{side}"] = upper
        self.turned[f"LowerArm.{side}"] = lower
        self.turned[f"Hand.{side}"] = lower @ around(UP, -s * hand)
        self.turned[f"Fingers.{side}"] = lower @ around(AHEAD, -s * 0.35) @ around(UP, -s * (hand + 0.1))


def ease(t):
    t = np.clip(t, 0, 1)
    return t * t * (3 - 2 * t)


def gait(joints, seconds, velocity, planted, lift, bob, low, lean, swing, elbow, apart=0.09, roll=1.0):
    """A step with each foot. A foot on the ground stays where it is, so it
    goes back under the hips exactly as fast as they go ahead."""
    frames = round(seconds * RATE)
    velocity = np.array(velocity, float)
    speed = np.linalg.norm(velocity)
    along = velocity / speed
    fast = along[2]
    out = []
    for f in range(frames + 1):
        phase = f / frames
        figure = Figure(joints)
        wave = lambda times, late=0.0: np.sin(2 * np.pi * (times * phase + late))
        legs = {}
        for side, s in SIDES.items():
            p = (phase + (0.0 if side == "L" else 0.5)) % 1.0
            travel = speed * seconds * planted
            if p < planted:
                q = p / planted
                place, up = travel * (0.5 - q), 0.0
                pitch = np.interp(q, [0, 0.15, 0.55, 1.0], [-0.35, 0, 0.0, 0.85]) * roll
                pitch = pitch if q > 0.15 else -0.35 * roll * (1 - ease(q / 0.15))
                pitch = 0.8 * roll * ease((q - 0.5) / 0.5) if q > 0.5 else pitch
            else:
                q = (p - planted) / (1 - planted)
                # Leaves and arrives as fast as the ground goes.
                t, back = q, -speed * seconds * (1 - planted)
                h = [2 * t**3 - 3 * t**2 + 1, t**3 - 2 * t**2 + t, -2 * t**3 + 3 * t**2, t**3 - t**2]
                place = -travel / 2 * h[0] + back * h[1] + travel / 2 * h[2] + back * h[3]
                up = lift * np.sin(np.pi * q ** 0.8) ** 1.3
                pitch = roll * (0.8 * (1 - ease(q / 0.55)) - 0.35 * ease((q - 0.45) / 0.55))
            legs[side] = (place, up, pitch, s)
        turn = swing * 0.22 * np.cos(2 * np.pi * phase) * fast
        sway = 0.018 * wave(1, 0.02) * (1.5 - speed / 5)
        figure.hips = joints["Hips"][1] + [sway, -low + bob * -np.cos(4 * np.pi * (phase - planted / 2 + 0.25) ), 0]
        tilt = around(along[[2, 1, 0]] * [1, 0, -1], lean)
        hips = around(UP, turn) @ around(AHEAD, -0.05 * wave(1, 0.02)) @ around([1, 0, 0], lean * fast * 0.4)
        chest = around(UP, -turn * 1.2) @ tilt
        figure.body(hips, around(UP, -turn * 0.2) @ around([1, 0, 0], lean * fast * 0.7), chest,
                    around([1, 0, 0], lean * fast * 0.25))
        for side, (place, up, pitch, s) in legs.items():
            ankle, toes = joints[f"Foot.{side}"][1], joints[f"Toes.{side}"][1]
            foot = around([1, 0, 0], pitch)
            ball = np.array([apart * s, toes[1], toes[2]])
            heel = np.array([apart * s, 0.0, ankle[2] - 0.05])
            pivot = ball if pitch > 0 else heel
            flat = np.array([apart * s, ankle[1], ankle[2]])
            at = pivot + foot @ (flat - pivot) + along * place + UP * up
            bent = around([1, 0, 0], min(pitch, 0) if up < 0.001 else pitch * 0.5)
            figure.leg(side, at, foot, bent, AHEAD + np.array([0.12 * s, 0, 0]))
            back = np.cos(2 * np.pi * (phase + (0.0 if side == "L" else 0.5)))
            figure.arm(side, 1.33 - 0.06 * speed / 4, -swing * back * max(fast, 0.35) + 0.05,
                       elbow - 0.25 * swing * back, turn=0.15)
        figure.root = velocity * phase * seconds
        figure.hips = figure.hips + figure.root
        out.append(figure)
    return out


def standing(joints, phase, still=1.0):
    figure = Figure(joints)
    breath = np.sin(2 * np.pi * phase)
    sway = np.sin(2 * np.pi * phase + 1.0)
    figure.hips = joints["Hips"][1] + [0.012 * sway * still, 0.0015 * breath, 0]
    figure.body(around(AHEAD, 0.015 * sway), around([1, 0, 0], 0.03),
                around([1, 0, 0], 0.03 - 0.02 * breath), around(UP, 0.06 * sway))
    for side, s in SIDES.items():
        ankle = joints[f"Foot.{side}"][1]
        turned = around(UP, 0.18 * s)
        at = np.array([0.115 * s, ankle[1], ankle[2] + (0.025 if s > 0 else -0.015)])
        figure.leg(side, at, turned, turned, AHEAD + np.array([0.25 * s, 0, 0]))
        figure.arm(side, 1.36 - 0.015 * breath, 0.02, 0.28, turn=0.1)
    return figure


def idle(joints):
    frames = 4 * RATE
    return [standing(joints, f / frames) for f in range(frames + 1)]


def wave(joints):
    out = []
    frames = 2 * RATE
    for f in range(frames + 1):
        phase = f / frames
        figure = standing(joints, phase)
        figure.arm("R", -0.35, 0.25, 0.0)
        beat = np.sin(4 * np.pi * phase)
        # The arm out to the side, and the lower one up and to and fro.
        upper = figure.turned["Chest"] @ around(AHEAD, -0.35) @ around([1, 0, 0], -0.2)
        lower = figure.turned["Chest"] @ around([1, 0, 0], -0.1) @ around(AHEAD, -1.35 + 0.38 * beat)
        figure.turned["UpperArm.R"] = upper
        figure.turned["LowerArm.R"] = lower @ around([1, 0, 0], 1.4)
        hand = lower @ around(AHEAD, 0.25 * np.sin(4 * np.pi * phase - 0.6)) @ around([1, 0, 0], 1.4)
        figure.turned["Hand.R"] = figure.turned["Fingers.R"] = hand
        figure.turned["Head"] = figure.turned["Head"] @ around(AHEAD, 0.08)
        out.append(figure)
    return out


def clips(joints):
    return {
        "Idle": idle(joints),
        "Walk": gait(joints, 1.0, [0, 0, 1.5], 0.60, 0.07, 0.018, 0.035, 0.05, 0.42, 0.35),
        "Run": gait(joints, 0.7, [0, 0, 4.5], 0.34, 0.20, 0.035, 0.085, 0.24, 0.75, 1.45, apart=0.06),
        "WalkLeft": gait(joints, 0.8, [1.1, 0, 0], 0.58, 0.05, 0.012, 0.05, 0.03, 0.15, 0.4, apart=0.14, roll=0.2),
        "WalkRight": gait(joints, 0.8, [-1.1, 0, 0], 0.58, 0.05, 0.012, 0.05, 0.03, 0.15, 0.4, apart=0.14, roll=0.2),
        "Wave": wave(joints),
    }


# Long takes, for motion matching: everything between standing, walking and
# running, and every turn.


class Path:
    """Where someone goes. Each part takes some seconds and says how fast to
    go ahead and to the left, and by how many degrees to turn left."""

    STEPS = 4 * RATE

    def __init__(self, parts):
        wanted, turns = [], []
        for seconds, ahead, left, turn in parts:
            steps = round(seconds * self.STEPS)
            wanted += [[left, ahead]] * steps
            t = (np.arange(steps) + 0.5) / steps
            turns += list(np.radians(turn) * 6 * t * (1 - t) / steps)
        self.seconds = len(wanted) / self.STEPS
        self.heading = np.cumsum(turns)
        # Speeds up and slows down softly.
        speed, now = np.zeros(2), []
        for to in np.array(wanted, float):
            off = to - speed
            most = 7.0 / self.STEPS
            speed = speed + off * min(1.0, most / max(np.linalg.norm(off), 1e-9))
            now.append(speed)
        soft = np.hanning(0.25 * self.STEPS + 2)[1:-1]
        pad = len(soft)
        now = np.pad(np.array(now), [(pad, pad), (0, 0)], mode="edge")
        now = np.stack([np.convolve(now[:, i], soft / soft.sum(), "same") for i in (0, 1)], 1)[pad:-pad]
        self.speed = now
        s, c = np.sin(self.heading), np.cos(self.heading)
        world = np.stack([now[:, 0] * c + now[:, 1] * s, now[:, 1] * c - now[:, 0] * s], 1)
        self.place = np.cumsum(world, 0) / self.STEPS
        turning = np.abs(np.gradient(self.heading)) * self.STEPS
        busy = np.linalg.norm(now, axis=1) + np.minimum(turning * 0.25, 0.8)
        # Steps begin a little before the body moves.
        self.busy = np.array([busy[max(i - 12, 0):i + 24].max() for i in range(len(busy))])

    def at(self, values, time):
        """`values` at a time in seconds."""
        x = np.clip(time * self.STEPS, 0, len(values) - 1)
        i = min(int(x), len(values) - 2)
        return values[i] + (values[i + 1] - values[i]) * (x - i)

    def stands(self):
        """When each foot is on the ground: from and to, by side."""
        phase, out = 0.0, {side: [[0.0, None]] for side in SIDES}
        down = {side: True for side in SIDES}
        for i, busy in enumerate(self.busy):
            planted = np.interp(busy, [0, 0.5, 1.5, 4.5], [0.72, 0.70, 0.60, 0.34])
            if busy < 0.08 and all(down.values()):
                continue
            around = np.interp(busy, [0, 0.5, 1.5, 4.5], [0.85, 0.95, 1.0, 0.7])
            phase += 1 / (around * self.STEPS)
            for side, late in (("L", 0.1), ("R", 0.6)):
                now = (phase + late) % 1.0 < planted
                if now != down[side]:
                    down[side] = now
                    if now:
                        out[side].append([i / self.STEPS, None])
                    else:
                        out[side][-1][1] = i / self.STEPS
        for all_of in out.values():
            if all_of[-1][1] is None:
                all_of[-1][1] = self.seconds
        return out

    def spot(self, start, end):
        """The time when the body is right above a foot that stands there."""
        if end - start < 1.0:
            return (start + end) / 2
        a, b = int(start * self.STEPS), int(end * self.STEPS)
        speed = np.linalg.norm(self.speed[a:b], axis=1)
        still = np.flatnonzero(speed < speed.min() + 0.02)
        return (a + still[len(still) // 2]) / self.STEPS


def turned_by(angle):
    return around(UP, angle)


def take(joints, parts):
    path = Path(parts)
    stands = path.stands()
    spots = {}
    for side, times in stands.items():
        spots[side] = []
        for start, end in times:
            middle = path.spot(start, end)
            x, z = path.at(path.place, middle)
            spots[side].append((np.array([x, 0, z]), path.at(path.heading, middle)))
    out = []
    beat = 0.0
    for f in range(int(path.seconds * RATE) + 1):
        time = min(f / RATE, path.seconds - 1e-3)
        left, ahead = path.at(path.speed, time)
        speed = np.hypot(left, ahead)
        heading = path.at(path.heading, time)
        x, z = path.at(path.place, time)
        body = turned_by(heading)
        side_on = min(abs(left) / max(speed, 0.3), 1.0)
        by = lambda idle, walk, run: np.interp(speed, [0, 1.5, 4.5], [idle, walk, run])
        roll = np.clip(ahead / 1.2, -0.3, 1.0)
        lift = by(0.05, 0.07, 0.20)
        legs, forward = {}, {}
        for side, s in SIDES.items():
            times = stands[side]
            i = max(k for k, (start, _) in enumerate(times) if start <= time)
            start, end = times[i]
            place, yaw = spots[side][i]
            up, pitch = 0.0, 0.0
            if time <= end or i + 1 == len(times):
                if start > 0:
                    pitch = -0.35 * roll * (1 - ease((time - start) / 0.09))
                if end < path.seconds and time > end - 0.26:
                    pitch = 0.8 * roll * ease(1 - (end - time) / 0.26)
            else:
                q = (time - end) / (times[i + 1][0] - end)
                to, then = spots[side][i + 1]
                place, yaw = place + (to - place) * ease(q), yaw + (then - yaw) * ease(q)
                up = lift * np.sin(np.pi * q ** 0.8) ** 1.3
                pitch = roll * (0.8 * (1 - ease(q / 0.55)) - 0.35 * ease((q - 0.45) / 0.55))
            legs[side] = (place, yaw, up, pitch, s)
            forward[side] = (body.T @ (place - [x, 0, z]))[2]
        figure = Figure(joints)
        figure.root, figure.turned["Root"] = np.array([x, 0, z]), body
        apart = forward["L"] - forward["R"]
        breath = 2 * np.pi * time / 4
        still = 1 - min(speed / 0.8, 1.0)
        # Up over a foot, and down between two of them.
        bob = by(0.0, 0.03, 0.04) * (0.5 - min(abs(apart) / by(0.5, 0.75, 1.1), 1.0))
        sway = 0.012 * np.sin(breath + 1) * still
        figure.hips = np.array([x, joints["Hips"][1][1] - by(0.004, 0.035, 0.085) - 0.02 * side_on + bob, z])
        figure.hips += body @ [sway, 0.0015 * np.sin(breath) * still, 0]
        turn = np.clip(-0.22 * apart, -0.25, 0.25) * (1 - side_on)
        lean = by(0.03, 0.05, 0.24) * np.clip(ahead / max(speed, 0.3), -0.5, 1.0) + 0.02 * still
        # Into the curve.
        turning = (path.at(path.heading, time + 0.05) - path.at(path.heading, time - 0.05)) / 0.1
        into = np.clip(-turning * speed * 0.035, -0.2, 0.2)
        ahead_of = path.at(path.heading, time + 0.25) - heading
        figure.body(body @ turned_by(turn) @ around(AHEAD, into * 0.5) @ around([1, 0, 0], lean * 0.4),
                    body @ turned_by(-turn * 0.2) @ around(AHEAD, into * 0.8) @ around([1, 0, 0], lean * 0.7),
                    body @ turned_by(-turn * 1.2) @ around(AHEAD, into) @ around([1, 0, 0], lean),
                    body @ turned_by(np.clip(ahead_of, -0.6, 0.6)) @ around([1, 0, 0], lean * 0.25))
        for side, (place, yaw, up, pitch, s) in legs.items():
            ankle, toes = joints[f"Foot.{side}"][1], joints[f"Toes.{side}"][1]
            foot = around([1, 0, 0], pitch)
            wide = (0.115 * still + (1 - still) * by(0.1, 0.09, 0.06)) + 0.04 * side_on
            wide = max(wide, 0.06)
            ball = np.array([0.1 * s, toes[1], toes[2]])
            heel = np.array([0.1 * s, 0.0, ankle[2] - 0.05])
            pivot = ball if pitch > 0 else heel
            flat = np.array([0.1 * s, ankle[1], ankle[2]])
            on = turned_by(yaw)
            at = place + on @ (pivot + foot @ (flat - pivot)) + UP * up
            out_by = turned_by(0.1 * s)
            bent = around([1, 0, 0], min(pitch, 0) if up < 0.001 else pitch * 0.5)
            knee = turned_by((yaw + heading) / 2) @ (AHEAD + np.array([0.15 * s, 0, 0]))
            figure.leg(side, at, on @ out_by @ foot, on @ out_by @ bent, knee)
            swing = np.clip(-forward[side] / 0.38, -1.2, 1.2) * by(0.0, 0.42, 0.75) * max(1 - side_on, 0.35)
            figure.arm(side, by(1.36, 1.31, 1.27) - 0.015 * np.sin(breath) * still, swing + 0.03,
                       by(0.28, 0.35, 1.45) + 0.25 * swing, turn=0.12)
        out.append(figure)
    return out


def takes(joints):
    """Every way to go on from every other one, to both sides."""
    walk, run, side = 1.5, 4.5, 1.4
    walking, running, sideways = [(1.5, 0, 0, 0)], [(1.0, 0, 0, 0)], [(1.0, 0, 0, 0)]
    for s in (1, -1):
        walking += [(2.2, walk, 0, 0), (1.6, 0, 0, 0)]
        for degrees, seconds in ((45, 0.7), (90, 0.9), (135, 1.0), (180, 1.1)):
            walking += [(1.5, walk, 0, 0), (seconds, walk, 0, s * degrees)]
        walking += [(1.2, walk, 0, 0), (1.3, 0, 0, 0)]
        for degrees, seconds in ((90, 0.8), (180, 1.1)):
            # Turns while they set out, and on the spot.
            walking += [(seconds, walk, 0, s * degrees), (1.2, walk, 0, 0), (1.3, 0, 0, 0),
                        (seconds + 0.2, 0, 0, -s * degrees), (0.9, 0, 0, 0)]
        running += [(1.8, run, 0, 0), (1.5, 0, 0, 0), (1.5, walk, 0, 0), (1.6, run, 0, 0), (1.5, walk, 0, 0)]
        for degrees, seconds in ((45, 0.6), (90, 0.8), (180, 1.1)):
            running += [(1.2, run, 0, 0), (seconds, run, 0, s * degrees)]
        running += [(1.0, run, 0, 0), (1.3, 0, 0, 0), (0.8, run, 0, s * 90), (1.0, run, 0, 0), (1.3, 0, 0, 0),
                    (1.0, run, 0, s * 180), (1.0, run, 0, 0), (1.3, 0, 0, 0)]
        sideways += [(1.8, 0, s * side, 0), (1.3, 0, 0, 0), (1.5, side, s * side * 0.5, 0), (1.5, 0, s * side, 0),
                     (1.5, -side, 0, 0), (1.5, 0, s * side, 0), (1.5, side, 0, 0), (1.3, 0, 0, 0),
                     (1.8, -side, 0, 0), (1.3, 0, 0, 0), (1.5, 0, s * side, 0), (1.5, 0, -s * side, 0),
                     (1.5, side * 0.7, s * side * 0.7, 0), (1.5, -side * 0.7, -s * side * 0.7, 0), (1.3, 0, 0, 0)]
    return {"Walking": take(joints, walking), "Running": take(joints, running), "Sideways": take(joints, sideways)}


# The file.


class File:
    def __init__(self):
        self.data, self.views, self.accessors = b"", [], []

    def view(self, data, target=None):
        self.data += b"\0" * (-len(self.data) % 4)
        view = {"buffer": 0, "byteOffset": len(self.data), "byteLength": len(data)}
        if target:
            view["target"] = target
        self.views.append(view)
        self.data += data
        return len(self.views) - 1

    def add(self, array, kind, target=None):
        array = np.asarray(array)
        types = {"f4": 5126, "u2": 5123, "u1": 5121, "u4": 5125}
        accessor = {"bufferView": self.view(array.tobytes(), target),
                    "componentType": types[array.dtype.str[1:]], "count": len(array), "type": kind}
        if array.dtype.kind == "f" and kind in ("VEC3", "SCALAR"):
            table = array.reshape(len(array), -1)
            accessor |= {"min": table.min(0).tolist(), "max": table.max(0).tolist()}
        self.accessors.append(accessor)
        return len(self.accessors) - 1


def eyes(joints, height, head):
    """Two dark balls."""
    points, normals, faces = [], [], []
    at = joints["Head"][1] + np.array([0, 0.105, 0.092 * head]) * height
    for s in SIDES.values():
        start = len(points)
        for i in range(7):
            for j in range(12):
                a, b = np.pi * i / 6, 2 * np.pi * j / 12
                way = np.array([np.sin(a) * np.cos(b), np.cos(a), np.sin(a) * np.sin(b)])
                points.append(at + (way * [0.012, 0.016, 0.012] + [0.034 * s * head, 0, 0]) * height)
                normals.append(way)
                if i < 6:
                    c = start + i * 12 + np.array([j, (j + 1) % 12, 12 + j, 12 + (j + 1) % 12])
                    faces += [[c[0], c[1], c[2]], [c[1], c[3], c[2]]]
    return np.array(points), np.array(normals), np.array(faces)


def animate(file, joints, moving):
    """Puts the clips `moving` into the file."""
    order = list(joints)
    animations = []
    for clip, moments in moving.items():
        times = file.add((np.arange(len(moments)) / RATE).astype("<f4"), "SCALAR")
        samplers, channels = [], []

        def track(joint, path, values, kind):
            samplers.append({"input": times, "output": file.add(values.astype("<f4"), kind)})
            channels.append({"sampler": len(samplers) - 1,
                             "target": {"node": order.index(joint), "path": path}})

        track("Root", "translation", np.array([m.root for m in moments]), "VEC3")
        hips = [m.turned["Root"].T @ (m.hips - m.root) for m in moments]
        track("Hips", "translation", np.array(hips), "VEC3")
        for joint in order:
            parent = joints[joint][0]
            turns = []
            for moment in moments:
                above = moment.turned[parent] if parent else np.eye(3)
                turn = quaternion(above.T @ moment.turned[joint])
                turns.append(-turn if turns and turn @ turns[-1] < 0 else turn)
            track(joint, "rotation", np.array(turns), "VEC4")
        animations.append({"name": clip, "samplers": samplers, "channels": channels})
    return animations


def bones(joints, named=lambda joint: joint):
    order, nodes = list(joints), []
    for joint in order:
        parent, place = joints[joint]
        rest = place - (joints[parent][1] if parent else 0)
        below = [order.index(j) for j in order if joints[j][0] == joint]
        node = {"name": named(joint), "translation": np.round(rest, 5).tolist()}
        if below:
            node["children"] = below
        nodes.append(node)
    return nodes


def save(name, model, file):
    model = {"asset": {"version": "2.0", "generator": "Quasar's courtyard example"}, **model,
             "bufferViews": file.views, "accessors": file.accessors, "buffers": [{"byteLength": len(file.data)}]}
    text = json.dumps(model, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    data = file.data + b"\0" * (-len(file.data) % 4)
    whole = struct.pack("<4sII", b"glTF", 2, 28 + len(text) + len(data))
    whole += struct.pack("<I4s", len(text), b"JSON") + text
    whole += struct.pack("<I4s", len(data), b"BIN\0") + data
    (HERE / f"{name}.glb").write_bytes(whole)
    print(f"{name}: {len(whole) // 1024} KB")


def write_takes(name):
    """Only bones and what they do: `hero.model.json` gives it to the hero."""
    joints, _ = build()
    file = File()
    animations = animate(file, joints, takes(joints))
    save(name, {"scene": 0, "scenes": [{"nodes": [0]}], "nodes": bones(joints), "animations": animations}, file)


def write(name, colors, names=None, moving=True, height=1.0, head=1.0, **more):
    joints, shapes = build(height=height, head=head, **more)
    named = lambda joint: (names or {}).get(joint, joint)
    order = list(joints)
    file = File()
    points, normals, faces = surface(shapes)
    hang, share = weights(points, joints, shapes)
    uv = np.stack([place_on_list(points, normals, joints, height), np.full(len(points), 0.5)], 1)
    e_points, e_normals, e_faces = eyes(joints, height, head)
    e_hang = np.zeros([len(e_points), 4], int) + order.index("Head")
    e_share = np.zeros([len(e_points), 4]) + [1, 0, 0, 0]
    primitives = []
    for material, (p, n, t, h, w, f) in enumerate([
        (points, normals, uv, hang, share, faces),
        (e_points, e_normals, np.full([len(e_points), 2], 0.5), e_hang, e_share, e_faces),
    ]):
        whole = np.round(w * 255).astype(int)
        whole[:, 0] += 255 - whole.sum(1)
        primitives.append({
            "attributes": {
                "POSITION": file.add(p.astype("<f4"), "VEC3", 34962),
                "NORMAL": file.add(n.astype("<f4"), "VEC3", 34962),
                "TEXCOORD_0": file.add(t.astype("<f4"), "VEC2", 34962),
                "JOINTS_0": file.add(h.astype("u1"), "VEC4", 34962),
                "WEIGHTS_0": file.add(whole.astype("u1"), "VEC4", 34962) ,
            },
            "indices": file.add(f.reshape(-1).astype("<u2"), "SCALAR", 34963),
            "material": material,
        })
        file.accessors[primitives[-1]["attributes"]["WEIGHTS_0"]]["normalized"] = True
    nodes = bones(joints, named)
    inverse = np.tile(np.eye(4), [len(order), 1, 1])
    inverse[:, 3, :3] = [-joints[j][1] for j in order]
    skin = {"joints": list(range(len(order))), "skeleton": 0,
            "inverseBindMatrices": file.add(inverse.astype("<f4"), "MAT4")}
    nodes.append({"name": name, "mesh": 0, "skin": 0})
    animations = animate(file, joints, clips(joints) if moving else {})
    picture = file.view(ramp(colors))
    matter = {"metallicFactor": 0.0, "roughnessFactor": 0.75}
    model = {
        "scene": 0, "scenes": [{"nodes": [0, len(nodes) - 1]}], "nodes": nodes,
        "meshes": [{"name": name, "primitives": primitives}], "skins": [skin],
        "materials": [
            {"name": "figure", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, **matter}},
            {"name": "eyes", "pbrMetallicRoughness": {
                "baseColorFactor": [0.015, 0.013, 0.012, 1], "metallicFactor": 0, "roughnessFactor": 0.25}},
        ],
        "textures": [{"source": 0, "sampler": 0}],
        "samplers": [{"magFilter": 9728, "minFilter": 9729, "wrapS": 33071, "wrapT": 33071}],
        "images": [{"bufferView": picture, "mimeType": "image/png"}],
    }
    if animations:
        model["animations"] = animations
    save(name, model, file)


def cloth(name, wide=1.0, long=2.0, columns=8, rows=24):
    """A flat piece that hangs from its upper edge. A shader moves it."""
    y, x = np.mgrid[0:rows + 1, 0:columns + 1]
    uv = np.stack([x / columns, y / rows], -1).reshape(-1, 2)
    points = np.stack([(uv[:, 0] - 0.5) * wide, -uv[:, 1] * long, uv[:, 0] * 0], 1)
    first = (y[:-1, :-1] * (columns + 1) + x[:-1, :-1]).reshape(-1, 1)
    below = first + columns + 1
    faces = np.concatenate([first, below, below + 1, first, below + 1, first + 1], 1)
    file = File()
    part = {
        "attributes": {
            "POSITION": file.add(points.astype("<f4"), "VEC3", 34962),
            "NORMAL": file.add(np.tile([0, 0, 1], [len(points), 1]).astype("<f4"), "VEC3", 34962),
            "TEXCOORD_0": file.add(uv.astype("<f4"), "VEC2", 34962),
        },
        "indices": file.add(faces.reshape(-1).astype("<u2"), "SCALAR", 34963),
        "material": 0,
    }
    save(name, {
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"name": name, "mesh": 0}],
        "meshes": [{"name": name, "primitives": [part]}],
        "materials": [{"name": "cloth", "doubleSided": True,
                       "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 0.9}}],
    }, file)


def paving(size=256):
    """Four slabs with gaps, in an image that repeats, and its bumps."""
    random = np.random.default_rng(3)
    y, x = np.mgrid[0:size, 0:size]
    half = size // 2
    shift = np.where(y < half, 0, half // 2)
    cx, cy = (x + shift) % half, y % half
    edge = np.minimum.reduce([cx, half - 1 - cx, cy, half - 1 - cy])
    slab = ((x + shift) // half % 2) + 2 * (y // half)
    waves = np.fft.fft2(random.standard_normal((size, size)))
    f = np.hypot(np.fft.fftfreq(size)[:, None], np.fft.fftfreq(size)[None]) * size
    grain = np.fft.ifft2(waves / np.maximum(f, 1) ** 1.1).real
    grain /= grain.std()
    top = np.clip(edge / 5, 0, 1)
    light = 0.74 + np.array([0.0, 0.05, 0.03, -0.03])[slab] + grain * 0.03
    light = light * (0.55 + 0.45 * top)
    color = light[..., None] * [1.0, 0.95, 0.86]
    height = top * 3 + grain * 0.35
    dx = np.roll(height, 1, 1) - np.roll(height, -1, 1)
    dy = np.roll(height, -1, 0) - np.roll(height, 1, 0)
    way = np.dstack([dx, dy, np.full_like(dx, 2.5)])
    way /= np.linalg.norm(way, axis=2, keepdims=True)
    (ASSETS / "materials").mkdir(exist_ok=True)
    for name, values in [("paving", color), ("paving_bumps", way * 0.5 + 0.5)]:
        values = np.round(np.clip(values, 0, 1) * 63) * 255 / 63
        Image.fromarray(values.astype(np.uint8)).save(ASSETS / "materials" / f"{name}.png", optimize=True)


GUARD_BONES = {"Root": "root", "Hips": "pelvis", "Spine": "back", "Chest": "ribs", "Neck": "neck", "Head": "skull"}
for _side in SIDES:
    for _bone, _other in {
        "Shoulder": "collar", "UpperArm": "arm", "LowerArm": "forearm", "Hand": "palm",
        "Fingers": "fingers", "UpperLeg": "thigh", "LowerLeg": "shin", "Foot": "foot", "Toes": "toes",
    }.items():
        GUARD_BONES[f"{_bone}.{_side}"] = f"{_side.lower()}_{_other}"

if __name__ == "__main__":
    HERE.mkdir(parents=True, exist_ok=True)
    paving()
    cloth("banner")
    write_takes("takes")
    write("hero", [(46, 40, 38), (92, 62, 44), (52, 66, 96), (60, 44, 34),
                   (196, 88, 52), (226, 172, 134), (74, 46, 30)])
    write("guard", [(24, 24, 26), (44, 44, 50), (70, 74, 70), (120, 96, 44),
                    (58, 98, 92), (168, 118, 86), (40, 38, 40)],
          names=GUARD_BONES, moving=False, height=0.93, wide=1.3, thick=1.28, belly=0.135,
          arms_down=0.85, head=1.12)
