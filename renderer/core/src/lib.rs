pub mod analysis;
pub mod atlas;
pub mod brushes;
pub mod camera;
pub mod grid;
pub mod instances;
pub mod light;
pub mod lod;
pub mod mca;
pub mod mesher;
pub mod model;
pub mod pack;
pub use mesher::pick;
pub mod plan;
pub mod resources;
pub mod sample;
pub mod scene;
pub mod source;
pub mod stream;
pub mod top_map;
pub(crate) mod vanilla;
pub mod world;

pub fn ms(start: std::time::Instant, end: std::time::Instant) -> f64 {
    (end - start).as_secs_f64() * 1000.
}
