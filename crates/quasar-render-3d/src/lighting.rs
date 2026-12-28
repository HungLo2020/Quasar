//! Opt-in forward lighting. All inputs are ordinary caller-owned values/slices.
use super::*;

/// Default lit fragment source, also a starting point for custom shader variants.
pub const DEFAULT_LIT_FRAGMENT_SHADER: &str = concat!(
    "diagnostic(off, derivative_uniformity);\n",
    include_str!("lighting.wgsl"),
    include_str!("octahedron.wgsl"),
    include_str!("indirect.wgsl"),
    include_str!("surface.wgsl"),
    include_str!("surface_body.frag.wgsl"),
    include_str!("surface_main.frag.wgsl")
);

/// Shared WGSL lighting module: `Light`/`Lights`/`Shadow`/`Shadows`
/// records at their reserved group-0 bindings (3 lights, 5 shadow depth
/// array, 6 shadow records, 21 comparison sampler), `shadow_visibility`,
/// `lit_color`, `safe_normal`, sRGB helpers and `output_srgb`. Other
/// renderers include it (after any `diagnostic` directive) and bind
/// [`encode_lighting`] / [`ShadowBinding::records_bytes`] data so they light
/// identically to render-3d meshes, but for light from the surroundings:
/// that needs [`FULL_LIGHTING_WGSL`].
pub const LIGHTING_WGSL: &str = concat!(
    include_str!("lighting.wgsl"),
    include_str!("indirect_none.wgsl")
);
/// [`LIGHTING_WGSL`] with the light of an [`IndirectLight`](crate::IndirectLight):
/// the sky and rooms mirrored in things, and bounced light. It has five more
/// bindings in group 0, 24 to 28, which [`LitGroup`](crate::LitGroup) binds.
pub const FULL_LIGHTING_WGSL: &str = concat!(
    include_str!("lighting.wgsl"),
    include_str!("octahedron.wgsl"),
    include_str!("indirect.wgsl")
);
/// Group-0 binding of the lights storage buffer in [`LIGHTING_WGSL`].
pub const LIGHTS_BINDING: u32 = 3;
/// Group-0 binding of the shadow depth array.
pub const SHADOW_TEXTURE_BINDING: u32 = 5;
/// Group-0 binding of the shadow record storage buffer.
pub const SHADOW_RECORDS_BINDING: u32 = 6;
/// Group-0 binding of the shadow comparison sampler.
pub const SHADOW_SAMPLER_BINDING: u32 = 21;

/// Toon (cel) shading settings for [`ShadingModel::Toon`] materials.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToonSettings {
    /// Light bands (2 to 4 is typical).
    pub bands: u32,
    /// Band edge softness, 0 (hard) to 1.
    pub softness: f32,
    /// Rim light strength at silhouettes (0 = off).
    pub rim: f32,
}

impl Default for ToonSettings {
    fn default() -> Self {
        Self {
            bands: 3,
            softness: 0.08,
            rim: 0.25,
        }
    }
}

impl ToonSettings {
    pub(crate) fn valid(&self) -> bool {
        (1..=16).contains(&self.bands)
            && (0. ..=1.).contains(&self.softness)
            && self.rim.is_finite()
            && self.rim >= 0.
    }
}

/// Per-pass options of the shared lighting encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LightingOptions {
    pub fog: Option<Fog>,
    pub clusters: LightClusters,
    /// Band settings for [`ShadingModel::Toon`] materials in this pass.
    pub toon: ToonSettings,
}

/// Encodes the lights storage buffer read by [`LIGHTING_WGSL`] with default
/// [`LightingOptions`] (no fog, automatic clustering).
pub fn encode_lighting(
    camera: LitCamera3D,
    lighting: Lighting<'_>,
    max_lights: usize,
) -> GraphicsResult<Vec<u8>> {
    encode_lighting_with(camera, lighting, max_lights, &LightingOptions::default())
}

/// Floats in the lights header before the light array.
const LIGHT_HEADER_FLOATS: usize = 44 + crate::indirect::HEADER_FLOATS;

/// [`encode_lighting`] with explicit fog and clustering options.
pub fn encode_lighting_with(
    camera: LitCamera3D,
    lighting: Lighting<'_>,
    max_lights: usize,
    options: &LightingOptions,
) -> GraphicsResult<Vec<u8>> {
    if !camera.position.iter().all(|x| x.is_finite())
        || !positive_rgb(lighting.ambient)
        || lighting.lights.len() > max_lights
    {
        return Err(error("invalid lighting/camera or light budget exceeded"));
    }
    if options.fog.is_some_and(|f| !f.valid()) {
        return Err(error(
            "fog needs a non-negative colour, 0 <= start < end, non-negative height density/falloff and scattering, and at most 64 shaft steps",
        ));
    }
    if !options.toon.valid() {
        return Err(error(
            "toon shading needs 1..=16 bands, softness 0..=1 and rim >= 0",
        ));
    }
    let grid = cluster_lights(lighting.lights, camera.position, &options.clusters)?;
    let fog = options.fog;
    let light = |c| {
        if lighting.decode_colors {
            chosen_light(c)
        } else {
            c
        }
    };
    let fog_color = light(fog.map_or([0.; 3], |f| f.color));
    let ahead = fog.and_then(|f| f.sunward);
    let sunward = light(ahead.map_or([0.; 3], |s| s.color));
    let ambient = light(lighting.ambient);
    let mut values = Vec::with_capacity(LIGHT_HEADER_FLOATS + 16 * (lighting.lights.len() + 1));
    values.extend([
        ambient[0],
        ambient[1],
        ambient[2],
        0.,
        camera.position[0],
        camera.position[1],
        camera.position[2],
        0.,
        lighting.lights.len() as f32,
        f32::from(lighting.output_color_space == ColorSpace::Srgb),
        f32::from(grid.is_some()),
        f32::from(lighting.decode_colors),
        fog_color[0],
        fog_color[1],
        fog_color[2],
        f32::from(fog.is_some()),
        fog.map_or(0., |f| f.start),
        fog.map_or(1., |f| {
            if f.end.is_finite() {
                f.end
            } else {
                f.start + 1.
            }
        }),
        f32::from(fog.is_some_and(|f| f.end.is_finite())),
        0.,
    ]);
    let height = fog.and_then(|f| f.height);
    values.extend([
        height.map_or(0., |h| h.base),
        height.map_or(0., |h| h.density),
        height.map_or(0., |h| h.falloff),
        fog.map_or(0., |f| f.scattering),
        sunward[0],
        sunward[1],
        sunward[2],
        ahead.map_or(0., |s| s.sharpness),
        ahead.map_or(0., |s| s.direction.x),
        ahead.map_or(0., |s| s.direction.y),
        ahead.map_or(0., |s| s.direction.z),
        0.,
        options.toon.bands as f32,
        options.toon.softness,
        options.toon.rim,
        fog.map_or(0., |f| {
            if f.scattering > 0. {
                f.shafts as f32
            } else {
                0.
            }
        }),
    ]);
    match &grid {
        Some(grid) => values.extend([
            grid.origin[0],
            grid.origin[1],
            grid.origin[2],
            grid.cell_size,
            grid.dims[0] as f32,
            grid.dims[1] as f32,
            grid.dims[2] as f32,
            lighting.lights.len() as f32,
        ]),
        None => values.extend([0., 0., 0., 1., 0., 0., 0., 0.]),
    }
    values.extend(crate::indirect::header(lighting.indirect));
    for l in lighting.lights {
        let mut record = l.encoded()?;
        let color = light([record[8], record[9], record[10]]);
        record[8..11].copy_from_slice(&color);
        values.extend(record);
    }
    if let Some(grid) = grid {
        let globals = grid.globals.len() as u32;
        let lists = 1 + globals + 2 * grid.cells.len() as u32;
        let mut words: Vec<u32> = Vec::with_capacity((lists as usize) + grid.indices.len());
        words.push(globals);
        words.extend(&grid.globals);
        for (start, count) in &grid.cells {
            words.push(lists + start);
            words.push(*count);
        }
        words.extend(&grid.indices);
        words.resize(words.len().next_multiple_of(16), 0);
        values.extend(words.into_iter().map(f32::from_bits));
    }
    if values.len() == LIGHT_HEADER_FLOATS {
        values.resize(LIGHT_HEADER_FLOATS + 16, 0.);
    }
    Ok(bytes(values))
}

/// Lights buffer for a pass without lights (the shader still needs one
/// record to bind).
pub fn empty_lighting_bytes() -> Vec<u8> {
    vec![0; (LIGHT_HEADER_FLOATS + 16) * 4]
}

/// Color textures are decoded explicitly; GAL UNORM targets do not perform sRGB conversion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorSpace {
    #[default]
    Linear,
    Srgb,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadingModel {
    Unlit,
    Diffuse,
    #[default]
    BlinnPhong,
    /// Cel shading: light quantised into [`ToonSettings::bands`] with a
    /// hard specular highlight and an optional rim.
    Toon,
    /// Physically based: [`LitMaterial::metallic`] and
    /// [`LitMaterial::roughness`] decide how it shines. The metallic and
    /// roughness model of glTF, with GGX highlights.
    Realistic,
}

impl ShadingModel {
    /// The value lit shaders read (0 unlit, 1 diffuse, 2 Blinn-Phong,
    /// 3 toon, 4 realistic).
    pub const fn code(self) -> f32 {
        match self {
            Self::Unlit => 0.,
            Self::Diffuse => 1.,
            Self::BlinnPhong => 2.,
            Self::Toon => 3.,
            Self::Realistic => 4.,
        }
    }
}

/// How positional light falls off towards its range.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Attenuation {
    /// `(1 - d²/range²)²`.
    #[default]
    Smooth,
    /// Physically based `1/d²`, windowed to the range.
    InverseSquare,
    /// `(1 - d/range)^exponent`: 1 is linear, larger values hug the light
    /// (a flare), smaller ones spread an even pool (a lantern).
    Curve { exponent: f32 },
}

/// Directions point along emitted light rays. Colors/intensities are linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Light {
    Directional {
        direction: [f32; 3],
        color: [f32; 3],
        intensity: f32,
    },
    Point {
        position: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        range: f32,
        attenuation: Attenuation,
    },
    Spot {
        position: [f32; 3],
        direction: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        range: f32,
        inner_angle: f32,
        outer_angle: f32,
        attenuation: Attenuation,
        /// Projected pattern; [`LightCookie::NONE`] for a plain cone.
        cookie: LightCookie,
    },
}
impl Light {
    pub(crate) fn encoded(self) -> GraphicsResult<[f32; 16]> {
        let mut cookie = LightCookie::NONE;
        let (position, kind, direction, range, color, intensity, inner, outer, attenuation) =
            match self {
                Self::Directional {
                    direction,
                    color,
                    intensity,
                } => (
                    [0.; 3],
                    0.,
                    direction,
                    1.,
                    color,
                    intensity,
                    0.,
                    0.,
                    Attenuation::Smooth,
                ),
                Self::Point {
                    position,
                    color,
                    intensity,
                    range,
                    attenuation,
                } => (
                    position,
                    1.,
                    [0., -1., 0.],
                    range,
                    color,
                    intensity,
                    0.,
                    0.,
                    attenuation,
                ),
                Self::Spot {
                    position,
                    direction,
                    color,
                    intensity,
                    range,
                    inner_angle,
                    outer_angle,
                    attenuation,
                    cookie: spot_cookie,
                } => {
                    if !spot_cookie.valid() {
                        return Err(error("spot cookie needs 0 <= contrast <= 1"));
                    }
                    cookie = spot_cookie;
                    if !inner_angle.is_finite()
                        || !outer_angle.is_finite()
                        || inner_angle < 0.
                        || outer_angle <= inner_angle
                        || outer_angle >= std::f32::consts::FRAC_PI_2
                    {
                        return Err(error("spot half-angles require 0 <= inner < outer < pi/2"));
                    }
                    (
                        position,
                        2.,
                        direction,
                        range,
                        color,
                        intensity,
                        // A cone without a soft edge still needs one that
                        // the shader can tell from none.
                        inner_angle.cos().max(outer_angle.cos() + 1e-5),
                        outer_angle.cos(),
                        attenuation,
                    )
                }
            };
        let length = direction.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !position.iter().chain(&direction).all(|x| x.is_finite())
            || !length.is_finite()
            || length < 1e-6
            || !positive_rgb(color)
            || !intensity.is_finite()
            || intensity < 0.
            || !range.is_finite()
            || range <= 0.
        {
            return Err(error(
                "invalid light position/direction/color/intensity/range",
            ));
        }
        if let Attenuation::Curve { exponent } = attenuation
            && !(exponent.is_finite() && (0.01..=64.).contains(&exponent))
        {
            return Err(error("attenuation curve exponent must be in 0.01..=64"));
        }
        Ok([
            position[0],
            position[1],
            position[2],
            kind,
            direction[0] / length,
            direction[1] / length,
            direction[2] / length,
            range,
            color[0],
            color[1],
            color[2],
            intensity,
            inner,
            outer,
            match attenuation {
                Attenuation::Smooth => 0.,
                Attenuation::InverseSquare => 1.,
                Attenuation::Curve { exponent } => 2. + exponent,
            },
            f32::from_bits(cookie.packed()),
        ])
    }
}

/// Borrowed per-pass light data; never tied to entities, nodes or a global world.
#[derive(Clone, Copy, Debug)]
pub struct Lighting<'a> {
    pub ambient: [f32; 3],
    pub lights: &'a [Light],
    /// Use Linear for HDR/composition targets; encode only the final display pass.
    pub output_color_space: ColorSpace,
    /// Light, ambient and fog colors are as they look on a screen
    /// ([`chosen_light`] decodes them), and so are the colors of what else a
    /// pass draws, as far as its own documentation says so.
    pub decode_colors: bool,
    /// Light from the sky, from rooms and bounced off the scene, in place of
    /// `ambient`. Passes that can't show it use `ambient`.
    pub indirect: Option<&'a crate::IndirectLight>,
}
impl Default for Lighting<'_> {
    fn default() -> Self {
        Self {
            ambient: [0.03; 3],
            lights: &[],
            output_color_space: ColorSpace::Linear,
            decode_colors: false,
            indirect: None,
        }
    }
}
/// How opaque glass of that color (linear) is drawn, where
/// it is only blended with what is behind it ([`LitMaterial::transmission`]).
///
/// Dark glass hides more, and even clear glass a little, to be seen.
pub fn glass_opacity(transmission: f32, color: [f32; 3]) -> f32 {
    let clear = color.iter().sum::<f32>() / 3.;
    1. - 0.92 * (transmission * clear).clamp(0., 1.)
}
/// The light of a color as it looks on a screen (sRGB). Brighter ones than a
/// screen has keep how much brighter they are.
pub fn chosen_light(color: [f32; 3]) -> [f32; 3] {
    let most = color.into_iter().fold(1f32, f32::max);
    color.map(|c| {
        let c = c.max(0.) / most;
        let light = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
        light * most
    })
}
/// The bits of a half float for a number that isn't negative.
fn half_float(v: f32) -> u16 {
    // The smallest one that counts, and the largest there is.
    if v < 6.1e-5 {
        return 0;
    }
    let bits = v.min(65504.).to_bits();
    ((bits >> 13) - ((127 - 15) << 10)) as u16
}
/// Two half floats as the bits of one number. It is one if `a` is at most 1.
fn two_halves(a: f32, b: f32) -> f32 {
    f32::from_bits(u32::from(half_float(a)) << 16 | u32::from(half_float(b)))
}
/// Classic material parameters. Base tint, emissive and specular colors are linear.
/// Texture decoding is explicit; alpha is never gamma-corrected.
#[derive(Clone, Debug)]
pub struct LitMaterial {
    pub base: Material,
    pub shading: ShadingModel,
    pub specular: [f32; 3],
    pub shininess: f32,
    /// [`ShadingModel::Realistic`]: 1 is bare metal, 0 anything else.
    pub metallic: f32,
    /// [`ShadingModel::Realistic`]: 0 is a mirror, 1 is chalk.
    pub roughness: f32,
    /// [`ShadingModel::Realistic`]: how much of light from straight ahead is
    /// mirrored where there is no metal. Most things: 0.04. It also says how
    /// much light bends on its way in ([`Self::set_refraction`]).
    pub reflectance: f32,
    /// [`ShadingModel::Realistic`]: how much of the light goes through
    /// instead of lighting up its color, from 0 to 1. What is behind it is
    /// then seen through that color, and blurred if it is rough. Needs
    /// `base.transparent`, and [`SurfaceRenderState3D::set_behind`] to bend
    /// and blur.
    pub transmission: f32,
    /// How far light goes through it, in units of the mesh. 0 is a thin pane,
    /// which doesn't bend it.
    pub thickness: f32,
    pub emissive: [f32; 3],
    pub alpha_cutoff: f32,
    pub texture_color_space: ColorSpace,
}
impl LitMaterial {
    pub fn textured(texture_view: &TextureView) -> Self {
        Self {
            base: Material::textured(texture_view),
            shading: ShadingModel::BlinnPhong,
            specular: [0.2; 3],
            shininess: 32.,
            metallic: 0.,
            roughness: 0.6,
            reflectance: 0.04,
            transmission: 0.,
            thickness: 0.,
            emissive: [0.; 3],
            alpha_cutoff: 0.,
            texture_color_space: ColorSpace::Linear,
        }
    }
    /// Sets how much light bends on its way in, from the index of refraction:
    /// 1.33 for water, 1.5 for glass, 2.4 for diamond.
    pub fn set_refraction(&mut self, index: f32) {
        let index = index.clamp(1., 4.);
        self.reflectance = ((index - 1.) / (index + 1.)).powi(2);
    }
    /// Makes it glass or the like: `transmission` and `thickness` as in the
    /// fields, `index` as for [`Self::set_refraction`]. Its near side hides
    /// its far side, as what is drawn is what one sees through both.
    pub fn let_through(&mut self, transmission: f32, thickness: f32, index: f32) {
        (self.transmission, self.thickness) = (transmission, thickness);
        self.set_refraction(index);
        (self.base.transparent, self.base.depth_write) = (true, true);
    }
    /// How it lets light through, in one number: `transmission` and
    /// `thickness`.
    pub(crate) fn through(&self) -> f32 {
        if self.shading != ShadingModel::Realistic || self.transmission <= 0. {
            return 0.;
        }
        two_halves(self.transmission, self.thickness)
    }
    pub(crate) fn parameters(&self) -> [f32; 12] {
        let shine = if self.shading == ShadingModel::Realistic {
            [self.metallic, self.roughness, self.reflectance, 0.]
        } else {
            let [r, g, b] = self.specular;
            [r, g, b, self.shininess]
        };
        [
            shine[0],
            shine[1],
            shine[2],
            shine[3],
            self.emissive[0],
            self.emissive[1],
            self.emissive[2],
            self.alpha_cutoff,
            self.shading.code(),
            if self.texture_color_space == ColorSpace::Srgb {
                1.
            } else {
                0.
            },
            0.,
            0.,
        ]
    }
    pub(crate) fn valid(&self) -> bool {
        let part = |v: f32| (0. ..=1.).contains(&v);
        positive_rgb(self.specular)
            && part(self.metallic)
            && part(self.roughness)
            && part(self.reflectance)
            && part(self.transmission)
            && self.thickness.is_finite()
            && self.thickness >= 0.
            && positive_rgb([self.base.tint[0], self.base.tint[1], self.base.tint[2]])
            && (0. ..=1.).contains(&self.base.tint[3])
            && positive_rgb(self.emissive)
            && self.shininess.is_finite()
            && (1. ..=8192.).contains(&self.shininess)
            && self.alpha_cutoff.is_finite()
            && (0. ..=1.).contains(&self.alpha_cutoff)
    }
}

/// What a pass clears first.
#[derive(Clone, Copy, Debug, Default)]
pub struct LitPassOptions {
    pub pass: PassOptions,
}
impl From<PassOptions> for LitPassOptions {
    fn from(pass: PassOptions) -> Self {
        Self { pass }
    }
}

pub(crate) fn positive_rgb(rgb: [f32; 3]) -> bool {
    rgb.iter().all(|x| x.is_finite() && *x >= 0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glass_fits_in_two_half_floats() {
        for (v, bits) in [
            (0.0, 0),
            (1e-6, 0),
            (0.5, 0x3800),
            (1.0, 0x3c00),
            (3.0, 0x4200),
        ] {
            assert_eq!(half_float(v), bits, "{v}");
        }
        assert_eq!(half_float(1e9), 0x7bff);
        assert_eq!(two_halves(1., 3.).to_bits(), 0x3c00_4200);
        assert!(glass_opacity(1., [1.; 3]) < 0.1 && glass_opacity(1., [0.; 3]) == 1.);
        assert_eq!(glass_opacity(0., [1.; 3]), 1.);
    }
    #[test]
    fn light_validation_rejects_invalid_directions_ranges_and_cones() {
        assert!(
            Light::Directional {
                direction: [0.; 3],
                color: [1.; 3],
                intensity: 1.
            }
            .encoded()
            .is_err()
        );
        assert!(
            Light::Point {
                position: [0.; 3],
                color: [1.; 3],
                intensity: 1.,
                range: 0.,
                attenuation: Attenuation::Smooth
            }
            .encoded()
            .is_err()
        );
        assert!(
            Light::Spot {
                position: [0.; 3],
                direction: [0., 0., -1.],
                color: [1.; 3],
                intensity: 1.,
                range: 5.,
                inner_angle: 0.5,
                outer_angle: 0.4,
                attenuation: Attenuation::Smooth,
                cookie: LightCookie::NONE,
            }
            .encoded()
            .is_err()
        );
    }
}
