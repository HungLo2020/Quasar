#![cfg(any(
    feature = "spatial",
    feature = "tilemap",
    feature = "jobs",
    feature = "navmesh",
    feature = "voxel"
))]

#[cfg(any(feature = "spatial", feature = "jobs"))]
use quasar_nav::Grid;
#[cfg(any(feature = "spatial", feature = "tilemap", feature = "jobs"))]
use quasar_nav::GridCell;
#[cfg(any(feature = "tilemap", feature = "jobs"))]
use quasar_nav::SearchOptions;

#[cfg(feature = "spatial")]
#[test]
fn spatial_aabbs_block_cells_without_duplicating_physics_queries() {
    let mut grid = Grid::<2>::new([10, 10]).unwrap();
    let bounds = quasar_spatial::Aabb::new([2.2, 3.2], [4.8, 5.7]).unwrap();
    assert_eq!(grid.set_aabb_blocked(bounds, true).unwrap(), 9);
    for y in 3..6 {
        for x in 2..5 {
            assert!(grid.is_blocked(GridCell::new2(x, y)));
        }
    }
    assert_eq!(grid.set_aabb_blocked(bounds, false).unwrap(), 9);
    assert!(!grid.is_blocked(GridCell::new2(3, 4)));
    // A floor far larger than the grid covers all of it.
    let floor = quasar_spatial::Aabb::new([-1000.0, -1000.0], [1000.0, 1000.0]).unwrap();
    assert_eq!(grid.set_aabb_blocked(floor, true).unwrap(), 100);
}

#[cfg(feature = "voxel")]
#[test]
fn a_walkable_grid_that_is_too_large_is_an_error() {
    use quasar_nav::NavError;
    use quasar_nav::voxel::{VoxelNavBounds, walkable_grid};
    let mut schema = quasar_voxel::Schema::new();
    let block = schema.channel("block", quasar_voxel::StorageKind::Paletted, 0u16);
    let volume = quasar_voxel::Volume::<quasar_voxel::Cube16>::new(schema);
    let bounds = VoxelNavBounds {
        min: quasar_math::IVec3::ZERO,
        max: quasar_math::IVec3::new(2047, 2047, 1023),
    };
    assert!(matches!(
        walkable_grid(&volume, block, bounds, 2, |id| id != 0),
        Err(NavError::InvalidDimensions)
    ));
}

#[cfg(feature = "tilemap")]
#[test]
fn tilemap_adapter_consumes_metadata_without_a_renderer() {
    use quasar_tilemap::{Chunk, Layer, LayerContent, Map, Tileset};
    let cells = vec![0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0];
    let map = Map {
        quasar_version: 1,
        tile_width: 16,
        tile_height: 16,
        width: 4,
        height: 3,
        infinite: false,
        background: [0; 4],
        tilesets: vec![Tileset {
            first_gid: 1,
            name: "tiles".into(),
            image: "tiles.png".into(),
            image_width: 16,
            image_height: 16,
            tile_width: 16,
            tile_height: 16,
            columns: 1,
            tile_count: 1,
            margin: 0,
            spacing: 0,
            tiles: Default::default(),
            properties: vec![],
            metadata: Default::default(),
        }],
        layers: vec![Layer {
            id: 1,
            name: "nav".into(),
            visible: true,
            opacity: 1.0,
            offset: [0.0, 0.0],
            parallax: [1.0, 1.0],
            tint: [255; 4],
            content: LayerContent::Tiles {
                chunks: vec![Chunk {
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 3,
                    cells,
                }],
            },
            properties: vec![],
            metadata: Default::default(),
        }],
        properties: vec![],
        metadata: Default::default(),
    };
    let tiles = quasar_tilemap::Grid::new(&map, "solid").unwrap();
    let grid = quasar_nav::grid_from_tilemap(&tiles, 0, |gid| gid == 1).unwrap();
    assert_eq!(grid.dimensions(), [4, 3]);
    assert!(grid.is_blocked(GridCell::new2(1, 1)));
    assert!(grid.is_blocked(GridCell::new2(2, 1)));
    assert!(!grid.is_blocked(GridCell::new2(0, 0)));
    let path = grid
        .find_path(
            GridCell::new2(0, 0),
            GridCell::new2(3, 2),
            SearchOptions::default(),
        )
        .path()
        .unwrap();
    assert_eq!(path.nodes.last(), Some(&GridCell::new2(3, 2)));
}

#[cfg(feature = "jobs")]
#[test]
fn grid_paths_can_run_on_a_manual_job_pool() {
    use quasar_jobs::JobPool;
    let grid = Grid::<2>::new([16, 16]).unwrap();
    let pool = JobPool::manual();
    let handle = quasar_nav::spawn_grid_path(
        &pool,
        grid,
        GridCell::new2(0, 0),
        GridCell::new2(15, 15),
        SearchOptions::default(),
    )
    .unwrap();
    pool.run_all();
    let path = handle.wait().unwrap().path().unwrap();
    assert_eq!(path.nodes.len(), 16);
    pool.shutdown().unwrap();
}

#[cfg(feature = "navmesh")]
#[test]
fn navmesh_returns_world_points() {
    // Two quads on the ground, the second raised into a ramp.
    let mesh = quasar_nav::navmesh_support::NavMesh::new(
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [2.0, 1.0, 1.0],
        ],
        vec![[0, 1, 4], [4, 3, 0], [1, 2, 5], [5, 4, 1]],
    )
    .unwrap();
    let path = mesh
        .find_path(
            [0.1, 0.0, 0.9],
            [1.8, 0.8, 0.2],
            quasar_nav::SearchOptions::default(),
        )
        .unwrap();
    assert_eq!(path.first(), Some(&[0.1, 0.0, 0.9]));
    assert_eq!(path.last(), Some(&[1.8, 0.8, 0.2]));
    assert!(path.iter().flatten().all(|value| value.is_finite()));
    assert_eq!(
        mesh.find_corridor([0.1, 0.0, 0.9], [1.8, 0.8, 0.2], Default::default())
            .map(|c| c.len()),
        Some(4)
    );
}
