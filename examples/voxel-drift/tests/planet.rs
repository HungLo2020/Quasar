//! The cube planet: up depends on position for gravity, the camera, sky
//! light and which side of a block grows moss.
use quasar_math::{DVec3, IVec3, Vec3};
use quasar_voxel::{AIR, Face, Layer};
use voxel_drift::GeometryUpdate;
use voxel_drift::content::mat;
use voxel_drift::planet::{PLANET, Planet, RADIUS, UP, Walker};
use voxel_drift::world::{DriftWorld, Input};

#[test]
fn moss_grows_on_whichever_side_is_up() {
    let mut planet = Planet::new(7, DVec3::ZERO);
    let mut out = Vec::new();
    planet.update_meshes(&mut out);
    let mut moss_faces = std::collections::BTreeMap::<Face, usize>::new();
    for update in &out {
        let GeometryUpdate::Upload {
            grid, mesh, origin, ..
        } = update
        else {
            continue;
        };
        assert_eq!(*grid, PLANET);
        for (layer, buffers) in &mesh.layers {
            assert_eq!(*layer, Layer::Opaque);
            for q in buffers.quads.iter().filter(|q| q.material == mat::MOSS) {
                let face = q.face.expect("cube faces");
                // The cell the face belongs to: inside the quad, behind it.
                let centre = q.positions.iter().copied().sum::<Vec3>() / 4.0;
                let cell = (origin.as_vec3() + centre - q.normal * 0.5)
                    .floor()
                    .as_ivec3();
                assert_eq!(face, UP.at(cell), "moss faces the cell's up at {cell}");
                *moss_faces.entry(face).or_default() += 1;
            }
        }
    }
    // Every face of the cube has moss facing out.
    assert_eq!(moss_faces.len(), 6, "{moss_faces:?}");
}

#[test]
fn radial_sky_light_reaches_every_face_and_tunnels_are_darker() {
    let mut planet = Planet::new(7, DVec3::ZERO);
    for face in Face::ALL {
        let n = face.normal().as_vec3();
        let point = planet.surface_point(n);
        let above = (point + n * 0.5).floor().as_ivec3();
        assert!(!planet.solid(above));
        assert_eq!(UP.at(above), face);
        assert_eq!(
            planet.grid.volume.get(planet.sky_light, above),
            15,
            "open sky above the {face:?} face"
        );
    }
    // Dig a shaft straight down into the top face, then a side room off
    // it: the room's far end is out of the sky's direct reach.
    let top = planet.surface_point(Vec3::Y);
    for i in 0..6 {
        planet.brush(top - Vec3::Y * (i as f32 * 1.5), 1.2, None);
    }
    let room = top - Vec3::Y * 7.5 + Vec3::X * 4.0;
    planet.brush(room, 1.6, None);
    planet.brush(room + Vec3::X * 2.0, 1.6, None);
    let shaft = (top - Vec3::Y * 7.5).floor().as_ivec3();
    let far = (room + Vec3::X * 2.5).floor().as_ivec3();
    assert!(!planet.solid(far));
    let sky = |p: IVec3| planet.grid.volume.get(planet.sky_light, p);
    assert_eq!(sky(shaft), 15, "the open shaft keeps full sky light");
    assert!(sky(far) < 12, "the side room is darker: {}", sky(far));
    // Incremental relighting after the digs matches a full recompute.
    let reference = planet.reference_light();
    for c in planet.grid.volume.chunk_coords() {
        for i in 0..4096 {
            let p =
                c * 16 + <quasar_voxel::Cube16 as quasar_voxel::ChunkLayout>::local(i).as_ivec3();
            for channel in [planet.sky_light, planet.block_light] {
                assert_eq!(
                    planet.grid.volume.get(channel, p),
                    reference.get(channel, p),
                    "light at {p}"
                );
            }
        }
    }
    // Crystals glow in the dark.
    let lit = planet
        .grid
        .volume
        .chunk_coords()
        .into_iter()
        .flat_map(|c| {
            (0..4096).map(move |i| {
                c * 16 + <quasar_voxel::Cube16 as quasar_voxel::ChunkLayout>::local(i).as_ivec3()
            })
        })
        .filter(|&p| planet.grid.volume.get(planet.block, p) == u32::from(AIR))
        .filter(|&p| planet.grid.volume.get(planet.block_light, p) > 0)
        .count();
    assert!(lit > 10, "crystal light in {lit} cells");
}

#[test]
fn walking_over_an_edge_turns_up_onto_the_next_face() {
    let planet = Planet::new(7, DVec3::ZERO);
    // Land on the +Z face near the -X edge, heading for it.
    let mut walker = Walker::land(&planet, Vec3::new(-0.6, 0.1, 1.0), Vec3::NEG_X);
    assert!(walker.up.z > 0.6, "starts standing on +Z: {}", walker.up);
    for _ in 0..30 {
        walker.step(&planet, [0.0, 0.0], [0.0, 0.0], false, 1.0 / 60.0);
    }
    assert!(walker.on_ground, "settles on the ground");
    for _ in 0..600 {
        walker.step(&planet, [1.0, 0.0], [0.0, 0.0], false, 1.0 / 60.0);
        // Never inside a block, never flung off the planet.
        let feet = (walker.position + walker.up * 0.5).floor().as_ivec3();
        assert!(!planet.solid(feet), "inside a block at {}", walker.position);
        let height = walker.position.length();
        assert!(height < RADIUS as f32 * 1.8, "left the planet: {height}");
        // The heading stays level with the ground.
        assert!(walker.heading.dot(walker.up).abs() < 1e-3);
    }
    assert!(walker.up.x < -0.6, "now standing on -X: {}", walker.up);
    // Jumping lifts off along up and lands again.
    for _ in 0..30 {
        walker.step(&planet, [0.0, 0.0], [0.0, 0.0], false, 1.0 / 60.0);
    }
    assert!(walker.on_ground, "stands on the new face");
    let before = walker.position.dot(walker.up);
    walker.step(&planet, [0.0, 0.0], [0.0, 0.0], true, 1.0 / 60.0);
    for _ in 0..10 {
        walker.step(&planet, [0.0, 0.0], [0.0, 0.0], false, 1.0 / 60.0);
    }
    assert!(walker.position.dot(walker.up) > before + 0.5);
    for _ in 0..120 {
        walker.step(&planet, [0.0, 0.0], [0.0, 0.0], false, 1.0 / 60.0);
    }
    assert!(walker.on_ground);
}

#[test]
fn landing_taking_off_and_drilling_the_planet() {
    let mut world = DriftWorld::new(0xd51f7, 2);
    world.land();
    let walker = world.walker.expect("walking");
    assert_eq!(world.camera.up(), walker.up);
    // Look straight down and drill.
    let mut input = Input {
        look: [0.0, -2.0],
        ..Input::default()
    };
    world.update(input);
    input.look = [0.0, 0.0];
    input.primary = true;
    world.update(input);
    assert_eq!(world.stats.digs, 1, "{:?}", world.target);
    assert!(!world.planet.grid.volume.edited_chunks().is_empty());
    world.update(Input {
        land: true,
        ..Input::default()
    });
    assert!(world.walker.is_none() && world.camera.view.is_none());
    assert_eq!(world.camera.up(), Vec3::Y);
}
