//! Extra density terms used only by the final-density surface probe.
//! Coordinates are vertices of the 4 × 8 × 4 density lattice, so there
//! is no interpolation between vertices during the vertical search.
use crate::noise::Noise;
use crate::terrain::slide;

pub(crate) struct Caves {
    entrance: Noise,
    layer: Noise,
    cheese: Noise,
    roughness: Noise,
    modulation: Noise,
    tube: [Noise; 2],
    rarity: Noise,
    width: Noise,
    sheet: Noise,
    sheet_scale: Noise,
    elevation: Noise,
    thickness: Noise,
    pillar: Noise,
    pillar_frequency: Noise,
    pillar_width: Noise,
    noodle: Noise,
    noodle_width: Noise,
    ridges: [Noise; 2],
}

impl Caves {
    pub(crate) fn new(seed: i64) -> Self {
        let noise = |name| Noise::new(seed, name);
        Self {
            entrance: noise("cave_entrance"),
            layer: noise("cave_layer"),
            cheese: noise("cave_cheese"),
            roughness: noise("spaghetti_roughness"),
            modulation: noise("spaghetti_roughness_modulator"),
            tube: [noise("spaghetti_3d_1"), noise("spaghetti_3d_2")],
            rarity: noise("spaghetti_3d_rarity"),
            width: noise("spaghetti_3d_thickness"),
            sheet: noise("spaghetti_2d"),
            sheet_scale: noise("spaghetti_2d_modulator"),
            elevation: noise("spaghetti_2d_elevation"),
            thickness: noise("spaghetti_2d_thickness"),
            pillar: noise("pillar"),
            pillar_frequency: noise("pillar_rareness"),
            pillar_width: noise("pillar_thickness"),
            noodle: noise("noodle"),
            noodle_width: noise("noodle_thickness"),
            ridges: [noise("noodle_ridge_a"), noise("noodle_ridge_b")],
        }
    }

    pub(crate) fn density(&self, x: i32, y: i32, z: i32, slope: f32) -> f32 {
        let noise = |n: &Noise, horizontal: f64, vertical: f64| {
            n.sample(
                x as f64 * horizontal,
                y as f64 * vertical,
                z as f64 * horizontal,
            )
        };
        let at = |n: &Noise| noise(n, 1., 1.);
        let band =
            |n: &Noise, scale: f64| noise(n, scale.recip(), scale.recip()).abs() * scale as f32;
        let ridge =
            |pair: &[Noise; 2], scale: f64| band(&pair[0], scale).max(band(&pair[1], scale));

        let roughness = (-0.05 * at(&self.modulation) - 0.05) * (at(&self.roughness).abs() - 0.4);
        let rarity = noise(&self.rarity, 2., 1.);
        let scale = if rarity < -0.5 {
            0.75
        } else if rarity < 0. {
            1.
        } else if rarity < 0.5 {
            1.5
        } else {
            2.
        };
        let width = -0.011500001 * at(&self.width) - 0.0765;
        let tube = (ridge(&self.tube, scale) + width).clamp(-1., 1.);
        let fade = 0.3 + (y.clamp(-10, 30) + 10) as f32 * (-0.3 / 40.);
        let entrance = (noise(&self.entrance, 0.75, 0.5) + 0.37 + fade).min(roughness + tube);

        let rock = if slope < 1.5625 {
            slope.min(5. * entrance)
        } else {
            let layer = noise(&self.layer, 1., 8.);
            let pocket = (noise(&self.cheese, 1., 2. / 3.) + 0.27).clamp(-1., 1.)
                + (1.5 - 0.64 * slope).clamp(0., 0.5);
            let cavern = 4. * (layer * layer) + pocket;

            let thickness = -0.34999996 * noise(&self.thickness, 2., 1.) - 0.95;
            let r = noise(&self.sheet_scale, 2., 1.);
            let scale = if r < -0.75 {
                0.5
            } else if r < -0.5 {
                0.75
            } else if r < 0.5 {
                1.
            } else if r < 0.75 {
                2.
            } else {
                3.
            };
            let vertical = (8. * noise(&self.elevation, 1., 0.) - y as f32 / 8.).abs() + thickness;
            let sheet = (band(&self.sheet, scale) + 0.083 * thickness)
                .max(cube(vertical))
                .clamp(-1., 1.);
            let voids = cavern.min(entrance).min(sheet + roughness);
            let pillar = (2. * noise(&self.pillar, 25., 0.3) + (-at(&self.pillar_frequency) - 1.))
                * cube(at(&self.pillar_width) * 0.55 + 0.55);
            if pillar < 0.03 {
                voids
            } else {
                voids.max(pillar)
            }
        };
        let value = (slide(y, rock) * 0.64).clamp(-1., 1.);
        let solid = value * 0.5 - cube(value) / 24.;
        if y < -60 || at(&self.noodle) < 0. {
            return solid;
        }
        let a = noise(&self.ridges[0], 8. / 3., 8. / 3.).abs();
        let b = noise(&self.ridges[1], 8. / 3., 8. / 3.).abs();
        solid.min(-0.025 * at(&self.noodle_width) - 0.075 + 1.5 * a.max(b))
    }
}

fn cube(x: f32) -> f32 {
    x * x * x
}
