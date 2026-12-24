#![doc = include_str!("../README.md")]
mod changes;
mod detail;
mod grounds;
mod land;
mod picture;
mod plants;
mod shape;

pub use changes::{Changes, PATCH, Squares};
pub use detail::{Detail, DetailSettings, Drawn, Node, TILE, Tile};
pub use grounds::{Cover, Ground, Grounds, Layers, MAX_GROUNDS, TerrainError, set_ground};
pub use land::{Area, Brush, Hit, Land, LandPart, LandSettings, Stroke, patchy};
pub use picture::HeightPicture;
pub use plants::{
    MAX_PLANTS, PLANT_PATCH, Plant, PlantId, PlantKind, PlantKinds, PlantShape, PlantSquare, Plants,
};
pub use shape::{Hills, PictureShape, TerrainShape};
