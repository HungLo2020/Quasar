//! Shadow maps of many lamps in one texture.
mod support;

use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::*;
use support::upload_color;

const SIZE: u32 = 160;

/// A floor with a post beside each lamp, seen from above.
struct Yard {
    gpu: Gpu,
    lit: SurfaceRenderState3D,
    white: vulkanic_gal::TextureView,
    floor: Mesh,
    post: Mesh,
    lamps: Vec<Vec3>,
    posts: Vec<Vec3>,

    revision: u64,
}

impl Yard {
    fn new() -> Self {
        let gpu = Gpu::headless().unwrap();
        let mesh = |data: MeshData| Mesh::upload(&gpu, &data.vertices, &data.indices).unwrap();
        Self {
            lit: SurfaceRenderState3D::new(&gpu, 64, MAX_SHADOW_MAPS).unwrap(),
            white: upload_color(&gpu, [255; 4]).unwrap().1,
            floor: mesh(MeshData::plane(10.0, 10.0, 1)),
            post: mesh(MeshData::cuboid([0.2, 0.5, 0.2])),
            lamps: Vec::new(),
            posts: Vec::new(),
            revision: 0,
            gpu,
        }
    }

    /// Lamps in a square, each with a post.
    fn with_lamps(side: i32) -> Self {
        let mut yard = Self::new();
        let step = 16.0 / side as f32;
        for i in 0..side * side {
            let at = Vec3::new((i % side) as f32, 0.0, (i / side) as f32) + 0.5;
            let at = at * step - 8.0;
            yard.lamps.push(Vec3::new(at.x, 1.5, at.z));
            yard.posts.push(Vec3::new(at.x + 0.6, 0.5, at.z));
        }
        yard
    }

    fn casters(&self) -> Vec<ShadowCaster<'_>> {
        let posts = self.posts.iter().map(|at| ShadowCaster {
            mesh: &self.post,
            model: Mat4::from_translation(*at),
            texture_view: self.white.clone(),
            alpha_cutoff: 0.0,
            opacity: 1.0,
            shader: None,
            revision: self.revision,
        });
        posts.collect()
    }

    fn maps(&self, size: u32) -> Vec<AtlasMap> {
        let lamps = self.lamps.iter().enumerate();
        let maps = lamps.map(|(i, at)| {
            let view = quasar_math::look_at(*at, *at - Vec3::Y, Vec3::Z).unwrap();
            AtlasMap {
                light_index: i,
                view_projection: quasar_math::perspective(2.4, 1.0, 0.05, 4.0).unwrap() * view,
                settings: ShadowSettings {
                    filter: ShadowFilter::Smooth,
                    normal_bias: 0.02,
                    ..ShadowSettings::default()
                },
                size,
                reach: Some((*at, 4.0)),
                others: Some(0),
            }
        });
        maps.collect()
    }

    fn picture(&mut self, atlas: &mut ShadowAtlas, maps: &[AtlasMap]) -> (Vec<u8>, usize) {
        let prepared = atlas.prepare(&self.gpu, maps, &self.casters()).unwrap();
        let (binding, drawn) = (prepared.binding().clone(), prepared.drawn.len());
        self.gpu.queue.submit([prepared.commands]);
        (self.lit_by(&binding), drawn)
    }

    fn lit_by(&mut self, shadows: &ShadowBinding) -> Vec<u8> {
        let lights: Vec<_> = (self.lamps.iter())
            .map(|at| Light::Point {
                position: at.to_array(),
                color: [1.0; 3],
                intensity: 1.0,
                range: 4.0,
                attenuation: Default::default(),
            })
            .collect();
        let mut material = LitMaterial::textured(&self.white);
        material.shading = ShadingModel::Diffuse;
        let draws = [SurfaceDraw3D {
            mesh: &self.floor,
            model: Mat4::IDENTITY,
            material: material.into(),
        }];
        let up = Vec3::new(0.0, 20.0, 0.0);
        let camera = LitCamera3D {
            view_projection: quasar_math::orthographic(-8.0, 8.0, -8.0, 8.0, 0.1, 40.0).unwrap()
                * quasar_math::look_at(up, Vec3::ZERO, Vec3::Z).unwrap(),
            position: up.to_array(),
        };
        let lighting = Lighting {
            ambient: [0.0; 3],
            lights: &lights,
            ..Lighting::default()
        };
        let target = OffscreenTarget::new(&self.gpu, SIZE, SIZE).unwrap();
        let lit = &mut self.lit;
        let frame = target.render(&self.gpu, |gpu, target| {
            let shadows = Some(shadows);
            let options = PassOptions::default();
            let work = lit.prepare(gpu, target, camera, lighting, &draws, shadows, options)?;
            Ok(vec![work.commands])
        });
        frame.unwrap().rgba
    }
}

/// The most that a pixel differs, and by how much they all do on average.
fn off(a: &[u8], b: &[u8]) -> (u8, f64) {
    let all = || a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    let sum: f64 = all().map(f64::from).sum();
    (all().max().unwrap(), sum / a.len() as f64)
}

/// Maps in squares of one texture look like those that have a layer each.
#[test]
#[ignore = "requires Vulkan"]
fn a_map_among_others_looks_like_one_by_itself() {
    let mut yard = Yard::with_lamps(4);
    let mut atlas = ShadowAtlas::new(&yard.gpu, AtlasConfig::default()).unwrap();
    let maps = yard.maps(256);
    let (picture, drawn) = yard.picture(&mut atlas, &maps);
    assert_eq!(drawn, 16);
    let config = ShadowConfig {
        resolution: 256,
        max_maps: 16,
        ..ShadowConfig::default()
    };
    let own = {
        let mut state = ShadowRenderState3D::new(&yard.gpu, config).unwrap();
        let casters = yard.casters();
        let views: Vec<_> = (maps.iter())
            .map(|m| ShadowView {
                light_index: m.light_index,
                view_projection: m.view_projection,
                settings: m.settings,
                casters: &casters,
            })
            .collect();
        let prepared = state.prepare(&yard.gpu, &views).unwrap();
        let binding = prepared.binding().clone();
        yard.gpu.queue.submit([prepared.commands]);
        binding
    };
    let own = yard.lit_by(&own);
    assert!(off(&picture, &own).0 <= 1, "{:?}", off(&picture, &own));
    // There are shadows at all.
    yard.posts.clear();
    let (empty, drawn) = yard.picture(&mut atlas, &maps);
    assert_eq!(drawn, 16);
    assert!(off(&picture, &empty).1 > 2.0, "{:?}", off(&picture, &empty));
}

#[test]
#[ignore = "requires Vulkan"]
fn only_what_changed_is_drawn_again() {
    let mut yard = Yard::with_lamps(5);
    let mut atlas = ShadowAtlas::new(&yard.gpu, AtlasConfig::default()).unwrap();
    let maps = yard.maps(512);
    let (first, drawn) = yard.picture(&mut atlas, &maps);
    assert_eq!(drawn, 25);
    let (again, drawn) = yard.picture(&mut atlas, &maps);
    assert!(again == first && drawn == 0, "{drawn}");
    // One post moves. The lamps around it see it.
    yard.posts[0].x += 0.3;
    let (moved, drawn) = yard.picture(&mut atlas, &maps);
    assert!((1..=4).contains(&drawn), "{drawn}");
    let mut fresh = ShadowAtlas::new(&yard.gpu, AtlasConfig::default()).unwrap();
    assert!(moved == yard.picture(&mut fresh, &maps).0);
    assert!(moved != first);
    // The same mesh in another shape.
    yard.revision += 1;
    assert_eq!(yard.picture(&mut atlas, &maps).1, 25);
    // What others draw.
    let mut more = yard.maps(512);
    more[3].others = None;
    more[4].others = Some(7);
    assert_eq!(yard.picture(&mut atlas, &more).1, 2);
    assert_eq!(yard.picture(&mut atlas, &more).1, 1);
    // A lamp that is away for a moment keeps its map.
    assert_eq!(yard.picture(&mut atlas, &maps[..20]).1, 2);
    assert_eq!(yard.picture(&mut atlas, &maps).1, 0);
    atlas.clear();
    assert_eq!(yard.picture(&mut atlas, &maps).1, 25);
}

/// Lamps come, go and change their size, until the texture is in pieces.
#[test]
#[ignore = "requires Vulkan"]
fn there_is_always_room_for_what_fits() {
    let mut yard = Yard::with_lamps(6);
    let config = AtlasConfig {
        page: 512,
        pages: 3,
        ..AtlasConfig::default()
    };
    let mut atlas = ShadowAtlas::new(&yard.gpu, config).unwrap();
    let mut random = 7u32;
    let mut next = |most: u32| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 16) % most
    };
    let all = yard.maps(128);
    for round in 0..60 {
        let there: Vec<_> = all.iter().filter(|_| next(3) > 0).copied().collect();
        let wanted: Vec<_> = (there.iter())
            .map(|_| AtlasRequest {
                maps: 1,
                size: 128 << next(3),
                least: 128,
            })
            .collect();
        let sizes = config.fit(&wanted);
        let maps: Vec<_> = (there.iter().zip(sizes))
            .filter(|(_, size)| *size > 0)
            .map(|(map, size)| AtlasMap { size, ..*map })
            .collect();
        let post = next(36) as usize;
        yard.posts[post].z += 0.05;
        let (picture, _) = yard.picture(&mut atlas, &maps);
        if round % 10 == 9 {
            let mut fresh = ShadowAtlas::new(&yard.gpu, config).unwrap();
            let fresh = yard.picture(&mut fresh, &maps).0;
            let off = off(&picture, &fresh);
            // Another place in the texture rounds a little differently.
            assert!(off.0 <= 1 && off.1 < 0.01, "round {round}: {off:?}");
        }
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn wrong_maps_are_refused() {
    let yard = Yard::with_lamps(1);
    let gpu = &yard.gpu;
    let new = |config| ShadowAtlas::new(gpu, config);
    let config = AtlasConfig::default();
    assert!(
        new(AtlasConfig {
            page: 300,
            ..config
        })
        .is_err()
    );
    assert!(new(AtlasConfig { pages: 0, ..config }).is_err());
    let mut atlas = new(config).unwrap();
    for size in [0, 100, 64, 4096] {
        assert!(atlas.prepare(gpu, &yard.maps(size), &[]).is_err(), "{size}");
    }
    assert!(atlas.prepare(gpu, &[], &[]).is_err());
    // Seven that need a layer each.
    let whole = yard.maps(2048)[0];
    let maps: Vec<_> = (0..7)
        .map(|i| AtlasMap {
            view_projection: whole.view_projection * Mat4::from_rotation_y(i as f32),
            ..whole
        })
        .collect();
    assert!(atlas.prepare(gpu, &maps, &[]).is_err());
    assert!(atlas.prepare(gpu, &maps[..6], &[]).is_ok());
}
