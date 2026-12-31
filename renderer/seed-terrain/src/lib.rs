//! Offline surface estimates for the normal Java 26.4.1 Overworld.
//! The native and WebAssembly entry points share the same sampler and grid.

mod biome;
mod caves;
mod noise;
mod spline;
mod terrain;

pub use terrain::{Generator, Method, WATER_Y};

use serde::Serialize;
use std::fmt::Write;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

const LIMIT: i32 = 30_000_000;

#[derive(Serialize)]
pub struct Node {
    pub x: i32,
    pub z: i32,
    pub ground: i32,
    pub biome: &'static str,
}

#[derive(Serialize)]
pub struct Tile {
    version: &'static str,
    dimension: &'static str,
    method: &'static str,
    pub x: i32,
    pub z: i32,
    pub size: i32,
    pub step: i32,
    #[serde(rename = "waterY")]
    water_y: i32,
    pub nodes: Vec<Node>,
    pub ground: Vec<Vec<i32>>,
    pub surface: Vec<Vec<i32>>,
    pub water: Vec<Vec<bool>>,
}

impl Generator {
    /// A square of blocks, indexed by [local z][local x]. The sparse grid
    /// includes the far edges, even when the origin is off the world lattice.
    pub fn predict(
        &self,
        x: i32,
        z: i32,
        size: i32,
        step: i32,
        method: Method,
    ) -> Result<Tile, &'static str> {
        if !(1..=512).contains(&size)
            || !matches!(step, 4 | 8 | 16)
            || ![x, z]
                .into_iter()
                .all(|v| (-LIMIT..=LIMIT - size).contains(&v))
        {
            return Err("Expected a 1–512 block square inside the world and step 4, 8 or 16");
        }
        let left = x.div_euclid(step) * step;
        let top = z.div_euclid(step) * step;
        let width = (x + size - 1 - left) / step + 2;
        let depth = (z + size - 1 - top) / step + 2;
        let mut nodes = Vec::with_capacity((width * depth) as usize);
        for i in 0..width {
            for j in 0..depth {
                let (x, z) = (left + i * step, top + j * step);
                let column = self.column(x, z);
                let ground = column.ground(method)?;
                nodes.push(Node {
                    x,
                    z,
                    ground,
                    biome: column.biome(ground),
                });
            }
        }
        let mut ground = Vec::with_capacity(size as usize);
        let mut surface = Vec::with_capacity(size as usize);
        let mut water = Vec::with_capacity(size as usize);
        for j in z - top..z - top + size {
            let row: Vec<_> = (x - left..x - left + size)
                .map(|i| {
                    let corner = (i / step * depth + j / step) as usize;
                    interpolate(&nodes, corner, depth as usize, i % step, j % step, step)
                })
                .collect();
            surface.push(row.iter().map(|&y| y.max(WATER_Y)).collect());
            water.push(row.iter().map(|&y| y < WATER_Y).collect());
            ground.push(row);
        }
        Ok(Tile {
            version: "26.4.1",
            dimension: "minecraft:overworld",
            method: match method {
                Method::Slope => "slope",
                Method::Final => "final",
            },
            x,
            z,
            size,
            step,
            water_y: WATER_Y,
            nodes,
            ground,
            surface,
            water,
        })
    }
}

// Integer weights keep half-block ties exact. Floor division after adding
// half the denominator rounds toward positive infinity, including below zero.
fn interpolate(nodes: &[Node], k: usize, stride: usize, dx: i32, dz: i32, step: i32) -> i32 {
    let col = |i: usize| nodes[i].ground * (step - dz) + nodes[i + 1].ground * dz;
    let sum = (step - dx) * col(k) + dx * col(k + stride);
    (sum + step * step / 2).div_euclid(step * step)
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn predict_json(
    seed: i64,
    x: i32,
    z: i32,
    size: i32,
    step: i32,
    method: &str,
) -> Result<String, String> {
    let method = match method {
        "slope" => Method::Slope,
        "final" => Method::Final,
        _ => return Err("Unknown method".into()),
    };
    let tile = Generator::new(seed).predict(x, z, size, step, method)?;
    serde_json::to_string(&tile).map_err(|e| e.to_string())
}

/// Batch coordinates cross the WASM boundary only once. Timing excludes I/O,
/// seed setup, dense interpolation and JSON/CSV encoding.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Probe {
    generator: Generator,
    points: Vec<i32>,
    seed: i64,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl Probe {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(seed: i64, points: Vec<i32>) -> Result<Self, String> {
        if points.is_empty()
            || !points.len().is_multiple_of(2)
            || points
                .iter()
                .any(|&n| n % 4 != 0 || !(-LIMIT..=LIMIT).contains(&n))
        {
            return Err("Expected pairs of four-block lattice coordinates".into());
        }
        Ok(Self {
            generator: Generator::new(seed),
            points,
            seed,
        })
    }

    pub fn evaluate(&self) -> Result<String, String> {
        let wrong = Generator::new(self.seed ^ 0x5a5a5a5a);
        let mut out = String::from("x,z,macro,pre,slope,density,wrong,biome\n");
        for &[x, z] in self.points.as_chunks::<2>().0 {
            let c = self.generator.column(x, z);
            let ground = c.ground(Method::Slope)?;
            writeln!(
                out,
                "{x},{z},{},{},{ground},{},{},{}",
                c.macro_height(),
                c.hint(),
                c.ground(Method::Final)?,
                wrong.column(x, z).ground(Method::Slope)?,
                c.biome(ground)
            )
            .unwrap();
        }
        Ok(out)
    }

    pub fn run(&self, route: u32) -> Result<i32, String> {
        if route >= 4 {
            return Err("Unknown timing route".into());
        }
        let mut tally = 0i32;
        for &[x, z] in self.points.as_chunks::<2>().0 {
            let c = self.generator.column(x, z);
            let h = match route {
                0 => c.macro_height(),
                2 => c.ground(Method::Final)?,
                _ => c.ground(Method::Slope)?,
            };
            tally = tally.wrapping_add(h);
            if route == 3 {
                tally = tally.wrapping_add(c.biome(h).len() as i32);
            }
        }
        Ok(tally)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_ties_round_up() {
        let nodes = [-3, -3, 0, 0].map(|ground| Node {
            x: 0,
            z: 0,
            ground,
            biome: "",
        });
        assert_eq!(interpolate(&nodes, 0, 2, 4, 4, 8), -1);
    }

    #[test]
    fn batch_matches_java_and_rejects_invalid_coordinates() {
        let probe = Probe::new(0, vec![-72, 0]).unwrap();
        assert_eq!(
            probe.evaluate().unwrap(),
            "x,z,macro,pre,slope,density,wrong,biome\n-72,0,64,56,63,62,47,forest\n"
        );
        for (route, expected) in [64, 63, 62, 69].into_iter().enumerate() {
            assert_eq!(probe.run(route as u32), Ok(expected));
        }
        assert!(probe.run(4).is_err());
        for coords in [vec![], vec![0], vec![-1, 0], vec![0, LIMIT + 4]] {
            assert!(Probe::new(0, coords).is_err());
        }
    }

    #[test]
    fn public_seed_and_shared_boundaries() {
        let g = Generator::new(0);
        let a = g.predict(-32, -32, 64, 8, Method::Slope).unwrap();
        assert_eq!(a.nodes.len(), 81);
        assert_eq!(a.nodes[40].biome, "river");
        assert_eq!(a.ground[32][32], 55);
        assert_eq!(a.surface[33][33], 62);
        assert!(a.water[33][33]);
        let b = g.predict(-3, -5, 16, 8, Method::Slope).unwrap();
        for i in 0..16 {
            assert_eq!(b.ground[i], a.ground[i + 27][29..45]);
        }
        assert!(g.predict(i32::MAX, 0, 512, 4, Method::Slope).is_err());
    }
}
