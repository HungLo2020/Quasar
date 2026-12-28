//! The kinds of nodes that every graph can have.
use Usual::{Link, Needed, Number};
use Width::{Any, Is, Picture, Place};

/// How many numbers something is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// So many, from 1 to 4. One number is taken for each of them.
    Is(u8),
    /// As many as the widest of the node's inputs of this kind.
    Any,
    /// A place in a pattern: up to 3, and the others are 0.
    Place,
    /// A parameter that is a picture.
    Picture,
}

/// What an input is when nothing is said about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Usual {
    Number(f32),
    Link(&'static str),
    /// It has to be linked.
    Needed,
}

/// An input of a [`NodeKind`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Port {
    pub name: &'static str,
    pub width: Width,
    pub usual: Usual,
}

/// Something that is given to a graph: a name, how many numbers it is, and
/// what it is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub name: &'static str,
    pub width: u8,
    pub about: &'static str,
    /// How WGSL says it.
    pub(crate) code: &'static str,
}

/// What a [`Node`](crate::Node) can do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeKind {
    pub name: &'static str,
    /// One of [`GROUPS`].
    pub group: &'static str,
    pub about: &'static str,
    pub inputs: &'static [Port],
    /// [`Width::Any`] is that of its inputs.
    pub width: Width,
    /// Names for parts of what it gives, and which numbers they are.
    pub parts: &'static [(&'static str, &'static str)],
    /// WGSL with `$name` for each input, and `$T` for the type of
    /// [`Width::Any`].
    pub(crate) code: &'static str,
    /// The parts of `patterns.wgsl` that it needs.
    pub(crate) needs: &'static [&'static str],
    /// It compares neighboring pixels, which vertices don't have.
    pub only_surface: bool,
}

impl NodeKind {
    pub fn of(name: &str) -> Option<&'static Self> {
        KINDS.iter().find(|k| k.name == name)
    }

    pub fn input(&self, name: &str) -> Option<&'static Port> {
        self.inputs.iter().find(|p| p.name == name)
    }
}

/// What nodes are sorted by.
pub const GROUPS: &[&str] = &["Numbers", "Vectors", "Patterns", "Surface"];

const fn port(name: &'static str, width: Width, usual: Usual) -> Port {
    Port { name, width, usual }
}

const fn kind(
    group: &'static str,
    name: &'static str,
    about: &'static str,
    inputs: &'static [Port],
    width: Width,
    code: &'static str,
) -> NodeKind {
    NodeKind {
        name,
        group,
        about,
        inputs,
        width,
        parts: &[],
        code,
        needs: &[],
        only_surface: false,
    }
}

const fn needs(mut kind: NodeKind, needs: &'static [&'static str]) -> NodeKind {
    kind.needs = needs;
    kind
}

const fn parts(mut kind: NodeKind, parts: &'static [(&'static str, &'static str)]) -> NodeKind {
    kind.parts = parts;
    kind
}

const fn only_surface(mut kind: NodeKind) -> NodeKind {
    kind.only_surface = true;
    kind
}

const N: &str = GROUPS[0];
const V: &str = GROUPS[1];
const P: &str = GROUPS[2];
const S: &str = GROUPS[3];

const VALUE: &[Port] = &[port("value", Any, Number(0.0))];
const TWO: &[Port] = &[port("a", Any, Number(0.0)), port("b", Any, Number(0.0))];
const FACTORS: &[Port] = &[port("a", Any, Number(1.0)), port("b", Any, Number(1.0))];
const PATTERN: &[Port] = &[
    port("at", Place, Link("in.own_position")),
    port("scale", Is(1), Number(4.0)),
];

/// Every kind there is, group by group.
#[rustfmt::skip]
pub const KINDS: &[NodeKind] = &[
    kind(N, "add", "a + b", TWO, Any, "$a + $b"),
    kind(N, "subtract", "a - b", TWO, Any, "$a - $b"),
    kind(N, "multiply", "a × b", FACTORS, Any, "$a * $b"),
    kind(N, "divide", "a ÷ b", FACTORS, Any, "$a / $b"),
    kind(N, "power", "a to the power of b; a below 0 counts as 0", FACTORS, Any, "pow(max($a, $T(0.0)), $b)"),
    kind(N, "minimum", "the smaller one", TWO, Any, "min($a, $b)"),
    kind(N, "maximum", "the larger one", TWO, Any, "max($a, $b)"),
    kind(N, "remainder", "what is left of a after whole steps of b", FACTORS, Any, "$a - $b * floor($a / $b)"),
    kind(N, "mix", "from a, where the share is 0, to b, where it is 1", &[port("a", Any, Number(0.0)), port("b", Any, Number(1.0)), port("share", Is(1), Number(0.5))], Any, "mix($a, $b, $share)"),
    kind(N, "clamp", "not below low and not above high", &[port("value", Any, Number(0.0)), port("low", Any, Number(0.0)), port("high", Any, Number(1.0))], Any, "clamp($value, $low, $high)"),
    kind(N, "step", "0 below the edge, 1 above it", &[port("value", Any, Number(0.0)), port("edge", Any, Number(0.5))], Any, "step($edge, $value)"),
    kind(N, "smooth_step", "from 0 at low to 1 at high, without a corner", &[port("value", Any, Number(0.0)), port("low", Any, Number(0.0)), port("high", Any, Number(1.0))], Any, "smoothstep($low, $high, $value)"),
    kind(N, "rescale", "what lies between from_low and from_high, put between low and high", &[port("value", Any, Number(0.0)), port("from_low", Any, Number(0.0)), port("from_high", Any, Number(1.0)), port("low", Any, Number(0.0)), port("high", Any, Number(1.0))], Any, "$low + ($value - $from_low) / ($from_high - $from_low) * ($high - $low)"),
    kind(N, "one_minus", "1 - value", VALUE, Any, "$T(1.0) - $value"),
    kind(N, "absolute", "without its sign", VALUE, Any, "abs($value)"),
    kind(N, "floor", "the whole number below", VALUE, Any, "floor($value)"),
    kind(N, "fraction", "what is left without the whole number", VALUE, Any, "fract($value)"),
    kind(N, "square_root", "of what is below 0, 0", VALUE, Any, "sqrt(max($value, $T(0.0)))"),
    kind(N, "wave", "up and down between 0 and 1, once for each whole number", VALUE, Any, "$T(0.5) + $T(0.5) * sin($value * 6.2831853)"),
    kind(V, "vector2", "two numbers as one value", &[port("x", Is(1), Number(0.0)), port("y", Is(1), Number(0.0))], Is(2), "vec2<f32>($x, $y)"),
    kind(V, "vector3", "three numbers as one value", &[port("x", Is(1), Number(0.0)), port("y", Is(1), Number(0.0)), port("z", Is(1), Number(0.0))], Is(3), "vec3<f32>($x, $y, $z)"),
    kind(V, "vector4", "four numbers as one value", &[port("x", Is(1), Number(0.0)), port("y", Is(1), Number(0.0)), port("z", Is(1), Number(0.0)), port("w", Is(1), Number(1.0))], Is(4), "vec4<f32>($x, $y, $z, $w)"),
    kind(V, "length", "how long it is", &[port("value", Is(3), Number(0.0))], Is(1), "length($value)"),
    kind(V, "distance", "how far a is from b", &[port("a", Is(3), Number(0.0)), port("b", Is(3), Number(0.0))], Is(1), "distance($a, $b)"),
    kind(V, "dot", "1 for the same direction, 0 across, -1 for the opposite", &[port("a", Is(3), Number(0.0)), port("b", Is(3), Number(0.0))], Is(1), "dot($a, $b)"),
    kind(V, "cross", "the direction across both", &[port("a", Is(3), Number(0.0)), port("b", Is(3), Number(0.0))], Is(3), "cross($a, $b)"),
    kind(V, "direction", "the same direction, 1 long", &[port("value", Is(3), Needed)], Is(3), "normalize($value)"),
    needs(kind(P, "noise", "soft spots from 0 to 1", PATTERN, Is(1), "graph_noise($at * $scale)"), &["hash", "noise"]),
    needs(kind(P, "layered_noise", "like clouds or stone: four noises, each finer than the last", PATTERN, Is(1), "graph_layered_noise($at * $scale)"), &["hash", "noise", "layered_noise"]),
    parts(needs(kind(P, "cells", "how far the middle of the nearest cell is, and a number that each cell has for itself", PATTERN, Is(2), "graph_cells($at * $scale)"), &["hash", "cells"]), &[("distance", "x"), ("value", "y")]),
    needs(kind(P, "checker", "0 and 1 by turns, like a chessboard", &[port("at", Is(2), Link("in.uv")), port("scale", Is(1), Number(8.0))], Is(1), "graph_checker($at * $scale)"), &["checker"]),
    kind(P, "tile", "texture coordinates that repeat so often, moved by so much", &[port("at", Is(2), Link("in.uv")), port("times", Is(2), Number(1.0)), port("move", Is(2), Number(0.0))], Is(2), "$at * $times + $move"),
    needs(kind(P, "turn", "texture coordinates turned around a place; 1 is all the way", &[port("at", Is(2), Link("in.uv")), port("around", Is(2), Number(0.5)), port("turns", Is(1), Number(0.0))], Is(2), "graph_turn($at, $around, $turns)"), &["turn"]),
    parts(kind(S, "picture", "the color of a picture", &[port("picture", Picture, Needed), port("at", Is(2), Link("in.uv"))], Is(4), "textureSample($picture, repeating, $at)"), &[("color", "rgb"), ("opacity", "a")]),
    kind(S, "color", "a color as you pick it on a screen, or from a picture, as light", &[port("color", Is(3), Number(1.0))], Is(3), "chosen_color($color)"),
    only_surface(kind(S, "rim", "0 where you look straight at it, 1 at its edge; a higher sharpness is a thinner edge", &[port("sharpness", Is(1), Number(3.0)), port("normal", Is(3), Link("material.normal"))], Is(1), "pow(1.0 - clamp(dot(normalize($normal), in.toward_eye), 0.0, 1.0), max($sharpness, 0.001))")),
    only_surface(needs(kind(S, "bumps", "the normal of a surface that is so high in each place, in units of the world", &[port("height", Is(1), Number(0.0)), port("normal", Is(3), Link("material.normal"))], Is(3), "graph_bumps($height, in.position, $normal)"), &["bumps"])),
];

const fn source(name: &'static str, width: u8, code: &'static str, about: &'static str) -> Source {
    Source {
        name,
        width,
        about,
        code,
    }
}

/// `in.` for the surface.
#[rustfmt::skip]
pub const SURFACE_IN: &[Source] = &[
    source("uv", 2, "in.uv", "texture coordinates"),
    source("time", 1, "in.time", "seconds of game time"),
    source("position", 3, "in.position", "the place in the world"),
    source("own_position", 3, "in.own_position", "the place in the mesh"),
    source("normal", 3, "in.normal", "the direction the surface faces, without bumps"),
    source("toward_eye", 3, "in.toward_eye", "the direction to the camera"),
    source("color", 4, "in.color", "the color of the vertices"),
    source("pixel", 2, "in.pixel", "the place on the screen, in pixels"),
    source("front", 1, "select(0.0, 1.0, in.front)", "1 for the front of a triangle, 0 for its back"),
];

/// `in.` for vertices.
#[rustfmt::skip]
pub const SHAPE_IN: &[Source] = &[
    source("uv", 2, "out.uv", "texture coordinates"),
    source("time", 1, "in.time", "seconds of game time"),
    source("position", 3, "(in.place * vec4<f32>(out.position, 1.0)).xyz", "the place in the world"),
    source("own_position", 3, "out.position", "the place in the mesh"),
    source("own_normal", 3, "out.normal", "the direction the surface faces in the mesh"),
    source("color", 4, "in.color", "the color of the vertices"),
];

/// What a surface has, and what a graph can change: `material.` and `surface`.
#[rustfmt::skip]
pub const SURFACE: &[Source] = &[
    source("color", 3, "out.color", "the color in light"),
    source("glow", 3, "out.glow", "light of its own"),
    source("normal", 3, "out.normal", "the direction the surface faces, with bumps"),
    source("metal", 1, "out.metal", "1 is bare metal"),
    source("roughness", 1, "out.roughness", "0 is a mirror, 1 is chalk"),
    source("opacity", 1, "out.opacity", "1 is solid"),
    source("reflectance", 1, "out.reflectance", "how much it mirrors from straight ahead"),
    source("openness", 1, "out.openness", "how much light from around reaches it"),
    source("transmission", 1, "out.transmission", "how much light goes through"),
    source("thickness", 1, "out.thickness", "how far light goes through it"),
];

/// Only in `surface`: leaves pixels out.
pub const KEEP: Source = source(
    "keep",
    1,
    "",
    "where it isn't above 0, there is nothing, also in the shadow",
);

/// What a graph can change of vertices.
#[rustfmt::skip]
pub const SHAPE: &[Source] = &[
    source("position", 3, "out.position", "the place in the mesh"),
    source("normal", 3, "out.normal", "the direction the surface faces in the mesh"),
    source("uv", 2, "out.uv", "texture coordinates"),
];
