#![cfg(feature = "model-assets")]
use quasar_assets::model::*;
use quasar_frame::Gpu;
use quasar_frame::OffscreenTarget;
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::*;
fn model(color: [u8; 4], unlit: bool) -> Model3D {
    let vertices = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]]
        .into_iter()
        .zip([[0., 1.], [1., 1.], [1., 0.], [0., 0.]])
        .map(|(position, uv)| ModelVertex {
            position,
            normal: [0., 0., 1.],
            uv,
        })
        .collect();
    Model3D {
        primitives: vec![ModelPrimitive {
            name: "quad".into(),
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
            material: 0,
            skin: None,
            colors: None,
            levels: Vec::new(),
        }],
        instances: vec![ModelInstance {
            node: 0,
            name: "part".into(),
            primitive: 0,
            transform: Mat4::IDENTITY.to_cols_array_2d(),
            skin: None,
        }],
        materials: vec![ModelMaterial {
            base_texture: Some(0),
            metallic: 0.,
            unlit,
            ..ModelMaterial::default()
        }],
        images: vec![ModelImage::new(1, 1, color.to_vec())],
        textures: vec![ModelTexture {
            image: 0,
            sampler: ModelSampler::default(),
        }],
        ..Model3D::default()
    }
}
fn gal() -> Gpu {
    Gpu::headless().unwrap()
}
fn camera() -> LitCamera3D {
    LitCamera3D {
        position: [0., 0., 3.],
        view_projection: quasar_math::orthographic(-1., 1., -1., 1., 0.1, 10.).unwrap()
            * Mat4::from_translation(Vec3::new(0., 0., -3.)),
    }
}
fn center(image: &[u8]) -> [u8; 4] {
    image[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4]
        .try_into()
        .unwrap()
}
#[test]
#[ignore = "requires GPU"]
fn uploaded_generations_keep_pending_commands_alive_and_reject_invalid_replacements() {
    let gal = gal();
    let data = model([255, 0, 0, 0], true);
    let mut old = UploadedModel::upload(&gal, &data, ModelUploadOptions::default()).unwrap();
    let mut renderer = SurfaceRenderState3D::with_submission(
        &gal,
        0,
        0,
        SubmissionConfig {
            instancing: true,
            ..SubmissionConfig::default()
        },
    )
    .unwrap();
    let target = OffscreenTarget::new(&gal, 64, 64).unwrap();
    old.bind_samplers(&gal, &mut renderer).unwrap();
    let old_commands = renderer
        .prepare(
            &gal,
            target.target(),
            camera(),
            Lighting::default(),
            &old.draws(Mat4::IDENTITY),
            None,
            PassOptions::default(),
        )
        .unwrap()
        .commands;
    old.release(&gal).unwrap();
    renderer.clear_bindings(&gal).unwrap();
    let mut bad = data.clone();
    bad.primitives[0].material = 99;
    assert!(UploadedModel::upload(&gal, &bad, ModelUploadOptions::default()).is_err());
    let mut data = data;
    data.images[0] = ModelImage::new(1, 1, vec![0, 255, 0, 255]);
    let mut new = UploadedModel::upload(&gal, &data, ModelUploadOptions::default()).unwrap();
    new.bind_samplers(&gal, &mut renderer).unwrap();
    let new_commands = renderer
        .prepare(
            &gal,
            target.target(),
            camera(),
            Lighting::default(),
            &new.draws(Mat4::IDENTITY),
            None,
            PassOptions::default(),
        )
        .unwrap()
        .commands;
    let green = target.render(&gal, |_, _| Ok(vec![new_commands])).unwrap();
    assert_eq!(center(&green.rgba), [0, 255, 0, 255]);
    let red = target.render(&gal, |_, _| Ok(vec![old_commands])).unwrap();
    assert_eq!(center(&red.rgba), [255, 0, 0, 255]);
    old.release(&gal).unwrap();
    old.release(&gal).unwrap();
    assert!(old.bounds().is_none());
    assert!(old.draws(Mat4::IDENTITY).is_empty());
    old.release(&gal).unwrap();
    renderer.clear_bindings(&gal).unwrap();
    new.release(&gal).unwrap();
    renderer.release(&gal).unwrap();
    target.release(&gal).unwrap();

    gal.wait().unwrap();
}
#[test]
#[ignore = "requires GPU"]
fn uploaded_mips_and_sampler_overrides_preserve_linear_color_energy() {
    let gal = gal();
    let mut data = model([255; 4], true);
    let checks = (0..64).flat_map(|i| {
        if (i % 8 + i / 8) % 2 == 0 {
            [0, 0, 0, 255]
        } else {
            [255; 4]
        }
    });
    data.images[0] = ModelImage::new(8, 8, checks.collect());
    data.textures[0].sampler.mip = Some(TextureFilter::Nearest);
    let mut uploaded = UploadedModel::upload(&gal, &data, ModelUploadOptions::default()).unwrap();
    let mut renderer = SurfaceRenderState3D::new(&gal, 0, 0).unwrap();
    let target = OffscreenTarget::new(&gal, 64, 64).unwrap();
    uploaded.bind_samplers(&gal, &mut renderer).unwrap();
    let image = target
        .render(&gal, |gal, t| {
            Ok(vec![
                renderer
                    .prepare(
                        gal,
                        t,
                        camera(),
                        Lighting::default(),
                        &uploaded.draws(Mat4::from_scale(Vec3::new(0.05, 0.05, 1.))),
                        None,
                        PassOptions::default(),
                    )?
                    .commands,
            ])
        })
        .unwrap();
    let c = center(&image.rgba);
    assert!(
        (123..=132).contains(&c[0]),
        "color-correct mip should decode to half linear energy: {c:?}"
    );
    let view = uploaded.draws(Mat4::IDENTITY)[0]
        .material
        .lit
        .base
        .texture_view
        .clone();
    assert_eq!(view.texture().mip_level_count(), 4);
    renderer.release(&gal).unwrap();
    uploaded.release(&gal).unwrap();
    target.release(&gal).unwrap();

    gal.wait().unwrap();
}
#[test]
#[ignore = "requires GPU"]
fn face_policies_and_mirrored_transforms_match_authored_materials() {
    let mut gal = gal();
    let data = model([255; 4], false);
    let options = ModelUploadOptions {
        material_conversion: MaterialConversion::ClassicApproximation,
        ..ModelUploadOptions::default()
    };
    assert!(UploadedModel::upload(&gal, &data, ModelUploadOptions::default()).is_err());
    let mut single = UploadedModel::upload(&gal, &data, options).unwrap();
    let mut data = data;
    data.materials[0].double_sided = true;
    let mut double = UploadedModel::upload(&gal, &data, options).unwrap();
    let mut renderer = SurfaceRenderState3D::with_submission(
        &gal,
        1,
        0,
        SubmissionConfig {
            instancing: true,
            ..SubmissionConfig::default()
        },
    )
    .unwrap();
    let target = OffscreenTarget::new(&gal, 64, 64).unwrap();
    let lights = [Light::Directional {
        direction: [0., 0., -1.],
        color: [1.; 3],
        intensity: 1.,
    }];
    let render =
        |gal: &mut Gpu, renderer: &mut SurfaceRenderState3D, asset: &UploadedModel, root: Mat4| {
            asset.bind_samplers(gal, renderer).unwrap();
            target
                .render(gal, |gal, t| {
                    Ok(vec![
                        renderer
                            .prepare(
                                gal,
                                t,
                                camera(),
                                Lighting {
                                    ambient: [0.; 3],
                                    lights: &lights,
                                    ..Lighting::default()
                                },
                                &asset.draws(root),
                                None,
                                PassOptions::default(),
                            )?
                            .commands,
                    ])
                })
                .unwrap()
                .rgba
        };
    assert!(center(&render(&mut gal, &mut renderer, &single, Mat4::IDENTITY))[0] > 200);
    assert!(
        center(&render(
            &mut gal,
            &mut renderer,
            &single,
            Mat4::from_rotation_y(std::f32::consts::PI)
        ))[0]
            < 30
    );
    assert!(
        center(&render(
            &mut gal,
            &mut renderer,
            &double,
            Mat4::from_rotation_y(std::f32::consts::PI)
        ))[0]
            > 200
    );
    assert!(
        center(&render(
            &mut gal,
            &mut renderer,
            &single,
            Mat4::from_scale(Vec3::new(-1., 1., 1.))
        ))[0]
            > 200
    );
    renderer.release(&gal).unwrap();
    single.release(&gal).unwrap();
    double.release(&gal).unwrap();
    target.release(&gal).unwrap();

    gal.wait().unwrap();
}

/// A card reads whole blocks as they are. The rest is unpacked for it.
#[test]
#[ignore = "requires GPU"]
fn packed_pictures_have_the_colors_of_their_blocks() {
    use quasar_pictures::{PackedFormat, PackedPicture};
    // What is drawn has linear numbers.
    let linear = |c: u8| ((f32::from(c) / 255.0 + 0.055) / 1.055).powf(2.4) * 255.0;
    // One color all over: twice the same end, and 0 for each pixel.
    let orange = 0xfc00u16.to_le_bytes();
    let bc1 = [&orange[..], &orange, &[0; 4]].concat();
    let number = |n: u8| [n, n, 0, 0, 0, 0, 0, 0];
    let bc3 = [&number(255)[..], &bc1].concat();
    let bc5 = [number(200), number(90)].concat();
    let gal = gal();
    for (format, block, wants) in [
        (PackedFormat::Bc1, bc1, [255, 130, 0]),
        (PackedFormat::Bc3, bc3, [255, 130, 0]),
        (PackedFormat::Bc4, number(200).to_vec(), [200, 0, 0]),
        (PackedFormat::Bc5, bc5, [200, 90, 0]),
    ] {
        for side in [8u32, 6] {
            let blocks = |side: u32| block.repeat((side.div_ceil(4) * side.div_ceil(4)) as usize);
            let levels = vec![blocks(side), blocks(side / 2)];
            let picture = PackedPicture::new((side, side), format, true, levels).unwrap();
            let mut data = model([0; 4], true);
            data.images = vec![picture.into()];
            let uploaded = UploadedModel::upload(&gal, &data, ModelUploadOptions::default());
            let uploaded = uploaded.unwrap();
            let mut renderer = SurfaceRenderState3D::new(&gal, 0, 0).unwrap();
            uploaded.bind_samplers(&gal, &mut renderer).unwrap();
            let draws = uploaded.draws(Mat4::IDENTITY);
            let image = OffscreenTarget::new(&gal, 64, 64)
                .unwrap()
                .render(&gal, |gal, target| {
                    let (light, options) = (Lighting::default(), PassOptions::default());
                    let pass =
                        renderer.prepare(gal, target, camera(), light, &draws, None, options);
                    Ok(vec![pass?.commands])
                });
            let seen = center(&image.unwrap().rgba);
            let near =
                (seen.iter().zip(wants)).all(|(a, b)| (f32::from(*a) - linear(b)).abs() < 3.0);
            assert!(near, "{format:?} {side}: {seen:?} instead of {wants:?}");
            renderer.release(&gal).unwrap();
        }
    }
    gal.wait().unwrap();
}

#[test]
#[ignore = "requires GPU"]
fn emissive_maps_glow_per_texel() {
    let gal = gal();
    let mut data = model([0, 0, 0, 255], true);
    // A dark material whose emissive map lights only the left half red.
    // (The map shares the base texture's sampler, so keep each half two
    // texels wide and sample inside it.)
    let colors = [
        [255, 0, 0, 255],
        [255, 0, 0, 255],
        [0, 0, 0, 255],
        [0, 0, 0, 255],
    ];
    data.images.push(ModelImage::new(4, 1, colors.concat()));
    data.textures.push(ModelTexture {
        image: 1,
        sampler: ModelSampler {
            mag: TextureFilter::Nearest,
            min: TextureFilter::Nearest,
            mip: None,
            ..ModelSampler::default()
        },
    });
    data.materials[0].emissive = [1., 1., 1.];
    data.materials[0].emissive_texture = Some(1);
    let uploaded = UploadedModel::upload(&gal, &data, ModelUploadOptions::default()).unwrap();
    let mut renderer = SurfaceRenderState3D::new(&gal, 0, 0).unwrap();
    uploaded.bind_samplers(&gal, &mut renderer).unwrap();
    let target = OffscreenTarget::new(&gal, 64, 64).unwrap();
    let image = target
        .render(&gal, |gal, target| {
            Ok(vec![
                renderer
                    .prepare(
                        gal,
                        target,
                        camera(),
                        Lighting::default(),
                        &uploaded.draws(Mat4::IDENTITY),
                        None,
                        PassOptions::default(),
                    )?
                    .commands,
            ])
        })
        .unwrap()
        .rgba;
    let at = |x: usize| -> [u8; 4] {
        image[(32 * 64 + x) * 4..(32 * 64 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(at(16), [255, 0, 0, 255], "glowing texels");
    assert_eq!(at(48), [0, 0, 0, 255], "dark texels");
    // Emissive maps must share the base texture's UVs.
    let mut bad = data.clone();
    bad.materials[0].emissive_uv.scale = [2., 2.];
    assert!(UploadedModel::upload(&gal, &bad, ModelUploadOptions::default()).is_err());
    renderer.release(&gal).unwrap();
    gal.wait().unwrap();
}
#[test]
#[ignore = "requires GPU"]
fn realistic_models_keep_their_maps() {
    let gal = gal();
    let mut data = model([255; 4], false);
    let material = &mut data.materials[0];
    material.metallic = 0.5;
    material.roughness = 0.8;
    material.emissive = [0.1, 0., 0.];
    material.emissive_strength = 2.;
    material.metallic_roughness_texture = Some(1);
    material.occlusion_texture = Some(2);
    material.occlusion_strength = 0.5;
    // Another size than the other map's.
    data.images
        .push(ModelImage::new(2, 2, [9, 200, 30, 255].repeat(4)));
    data.images.push(ModelImage::new(1, 1, vec![0, 7, 7, 255]));
    let map = |image| ModelTexture {
        image,
        sampler: ModelSampler::default(),
    };
    data.textures.extend([map(1), map(2)]);
    let upload = |material_conversion| {
        let options = ModelUploadOptions {
            material_conversion,
            ..Default::default()
        };
        UploadedModel::upload(&gal, &data, options).unwrap()
    };
    let classic = upload(MaterialConversion::ClassicApproximation);
    let draws = classic.draws(Mat4::IDENTITY);
    assert_eq!(draws[0].material.lit.shading, ShadingModel::BlinnPhong);
    assert!(draws[0].material.finish_map.is_none());
    let realistic = upload(MaterialConversion::Realistic);
    let draws = realistic.draws(Mat4::IDENTITY);
    let material = &draws[0].material;
    assert_eq!(material.lit.shading, ShadingModel::Realistic);
    assert_eq!((material.lit.metallic, material.lit.roughness), (0.5, 0.8));
    assert_eq!(material.lit.emissive, [0.2, 0., 0.]);
    assert_eq!(material.finish_map.as_ref().unwrap().occlusion, 0.5);
    // Half of the light from around arrives: black openness, half of it used.
    let target = OffscreenTarget::new(&gal, 64, 64).unwrap();
    let mut renderer = SurfaceRenderState3D::new(&gal, 0, 0).unwrap();
    realistic.bind_samplers(&gal, &mut renderer).unwrap();
    let lighting = Lighting {
        ambient: [0.8; 3],
        ..Default::default()
    };
    let picture = target
        .render(&gal, |gpu, target| {
            let options = PassOptions::default();
            let pass = renderer.prepare(gpu, target, camera(), lighting, &draws, None, options)?;
            Ok(vec![pass.commands])
        })
        .unwrap();
    let [r, g, b, _] = center(&picture.rgba).map(i32::from);
    assert!((g - 102).abs() < 6 && g == b, "{r} {g} {b}");
    assert!((r - g - 51).abs() < 3, "{r} {g} {b}");
    let layered = finish_image(None, Some(&data.images[1]), None).unwrap();
    assert_eq!(layered.rgba()[..4], [255, 200, 255, 255]);
}
