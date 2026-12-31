use crate::{
    biome,
    caves::Caves,
    noise::{BlendedNoise, Noise},
    spline,
};
use std::sync::OnceLock;

pub const WATER_Y: i32 = 62;
const FLOOR: i32 = -64;
const CEILING: i32 = 320;
const STEP: i32 = 8;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Method {
    Slope,
    Final,
}

/// Reuse one instance for a batch. The slope path never initializes cave noise.
pub struct Generator {
    seed: i64,
    shift: Noise,
    continents: Noise,
    erosion: Noise,
    ridge: Noise,
    temperature: Noise,
    vegetation: Noise,
    jagged: Noise,
    blended: BlendedNoise,
    caves: OnceLock<Caves>,
}

pub(crate) struct Column<'a> {
    generator: &'a Generator,
    x: i32,
    z: i32,
    sx: f64,
    sz: f64,
    continents: f32,
    erosion: f32,
    ridge: f32,
    offset: f32,
    factor: f32,
    jaggedness: f32,
}

impl Generator {
    pub fn new(seed: i64) -> Self {
        let noise = |name| Noise::new(seed, name);
        Self {
            seed,
            shift: noise("offset"),
            continents: noise("continentalness"),
            erosion: noise("erosion"),
            ridge: noise("ridge"),
            temperature: noise("temperature"),
            vegetation: noise("vegetation"),
            jagged: noise("jagged"),
            blended: BlendedNoise::new(seed),
            caves: OnceLock::new(),
        }
    }

    pub(crate) fn column(&self, x: i32, z: i32) -> Column<'_> {
        let u = x as f64 * 0.25;
        let v = z as f64 * 0.25;
        let sx = u + 4. * self.shift.sample_2d(u, v) as f64;
        let sz = v + 4. * self.shift.sample(v, u, 0.) as f64;
        let continents = self.continents.sample_2d(sx, sz);
        let erosion = self.erosion.sample_2d(sx, sz);
        let ridge = self.ridge.sample_2d(sx, sz);
        let (offset, factor, jaggedness) = spline::terrain(continents, erosion, ridge);
        Column {
            generator: self,
            x,
            z,
            sx,
            sz,
            continents,
            erosion,
            ridge,
            offset,
            factor,
            jaggedness,
        }
    }
}

fn scale(d: f32) -> f32 {
    if d > 0. { d * 4. } else { d }
}

pub(crate) fn slide(y: i32, value: f32) -> f32 {
    if y > 240 {
        let alpha = 1. - (y.min(256) - 240) as f32 / 16.;
        -0.078125 + alpha * (value + 0.078125)
    } else if y < -40 {
        let alpha = (y.max(FLOOR) - FLOOR) as f32 * (1. / 24.);
        0.1171875 + alpha * (value - 0.1171875)
    } else {
        value
    }
}

impl Column<'_> {
    fn depth(&self, y: i32) -> f32 {
        1. - y as f32 / 128. + self.offset
    }

    pub(crate) fn macro_height(&self) -> i32 {
        (self.depth(0) as f64 * 128. + 0.5).floor() as i32
    }

    // The preliminary bound uses smooth terrain, excluding jagged peaks,
    // blended 3D noise and cave terms.
    pub(crate) fn hint(&self) -> i32 {
        let bound = (128. - 128. * (0.2734375 / self.factor - self.offset)).clamp(-40., 320.);
        let mut y = (bound / 8.).floor() as i32 * STEP;
        while y > FLOOR {
            let rough = (scale(self.depth(y) * self.factor) - 0.703125).clamp(-64., 64.);
            if slide(y, rough) > 0.390625 {
                break;
            }
            y -= STEP;
        }
        y
    }

    pub(crate) fn ground(&self, method: Method) -> Result<i32, &'static str> {
        let g = self.generator;
        let (x, z) = (self.x, self.z);
        let jagged = if self.jaggedness == 0. {
            0.
        } else {
            let n = g.jagged.sample_2d(x as f64 * 1500., z as f64 * 1500.);
            self.jaggedness * if n < 0. { n * 0.5 } else { n }
        };
        let caves = (method == Method::Final).then(|| g.caves.get_or_init(|| Caves::new(g.seed)));
        let sample = |y| {
            let slope = scale((self.depth(y) + jagged) * self.factor) + g.blended.sample(x, y, z);
            match caves {
                Some(c) => c.density(x, y, z, slope),
                None => slope,
            }
        };
        cross(self.hint(), sample)
    }

    pub(crate) fn biome(&self, height: i32) -> &'static str {
        // Grid nodes are multiples of four. Quantize the flooded Y to the
        // same quart lattice used by the climate sampler.
        let g = self.generator;
        biome::classify(
            g.temperature.sample_2d(self.sx, self.sz),
            g.vegetation.sample_2d(self.sx, self.sz),
            self.continents,
            self.erosion,
            self.depth(height.max(WATER_Y) & !3),
            self.ridge,
        )
    }
}

fn cross(hint: i32, sample: impl Fn(i32) -> f32) -> Result<i32, &'static str> {
    let mut y = (hint + 24).clamp(FLOOR, CEILING);
    let mut above = sample(y);
    while above.is_finite() && above > 0. && y < CEILING {
        y += STEP;
        above = sample(y);
    }
    while y > FLOOR && above.is_finite() && above <= 0. {
        y -= STEP;
        let below = sample(y);
        if below.is_finite() && below > 0. {
            // Match the Java probe's float subtraction followed by a double division.
            let dy = (STEP as f64 * below as f64 / (below - above) as f64).floor() as i32;
            return Ok(y + dy.min(STEP - 1));
        }
        above = below;
    }
    Err("No bounded density crossing in the Overworld")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bracket_and_interpolate() {
        assert_eq!(cross(0, |y| 48. - y as f32), Ok(47));
        assert_eq!(cross(96, |y| -11.25 - y as f32), Ok(-12));
        assert!(cross(0, |_| 1.).is_err());
        assert!(cross(0, |_| -1.).is_err());
        assert!(cross(0, |_| f32::NAN).is_err());
        assert!(
            cross(0, |y| if y == 24 {
                f32::INFINITY
            } else {
                48. - y as f32
            })
            .is_err()
        );
    }
}
