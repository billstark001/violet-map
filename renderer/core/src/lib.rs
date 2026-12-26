pub mod atlas;
pub mod camera;
pub mod instances;
pub mod light;
pub mod mca;
pub mod mesher;
pub mod model;
pub mod pack;
pub mod resources;
pub mod sample;
pub mod scene;
pub mod source;
pub mod top_map;
pub mod world;

pub fn ms(start: std::time::Instant, end: std::time::Instant) -> f64 {
    (end - start).as_secs_f64() * 1000.
}
pub mod analysis;
pub mod lod;
pub mod stream;
