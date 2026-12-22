//! The editor for Voxel Blocks: `cargo run --release -p voxel-blocks-editor`.
//! It is never part of the shipped game.
fn main() -> std::process::ExitCode {
    quasar::editor::run(voxel_blocks::game::VoxelBlocks::default())
}
