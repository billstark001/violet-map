use crate::scene::State;

pub(super) const EPS: f64 = 1e-4;

#[derive(Clone, Copy, Debug)]
pub(super) struct Shape {
    pub min: f64,
    pub max: f64,
    fluid: Option<u32>,
}

pub(super) fn local(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, tail)| tail)
}

pub(super) fn air(name: &str) -> bool {
    matches!(
        name,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

fn thin(name: &str) -> bool {
    matches!(
        name,
        "air"
            | "cave_air"
            | "void_air"
            | "short_grass"
            | "grass"
            | "tall_grass"
            | "fern"
            | "large_fern"
            | "dead_bush"
            | "seagrass"
            | "tall_seagrass"
            | "kelp"
            | "kelp_plant"
            | "vine"
            | "cave_vines"
            | "cave_vines_plant"
            | "glow_lichen"
            | "spore_blossom"
            | "redstone_wire"
            | "tripwire"
            | "tripwire_hook"
            | "lever"
            | "ladder"
            | "chain"
            | "lantern"
            | "soul_lantern"
            | "flower_pot"
            | "brown_mushroom"
            | "red_mushroom"
            | "crimson_fungus"
            | "warped_fungus"
            | "nether_sprouts"
            | "weeping_vines"
            | "weeping_vines_plant"
            | "twisting_vines"
            | "twisting_vines_plant"
            | "pointed_dripstone"
            | "amethyst_cluster"
            | "large_amethyst_bud"
            | "medium_amethyst_bud"
            | "small_amethyst_bud"
            | "rail"
            | "powered_rail"
            | "detector_rail"
            | "activator_rail"
    ) || [
        "_sapling",
        "_flower",
        "_tulip",
        "_torch",
        "_button",
        "_banner",
        "_coral",
        "_coral_fan",
        "_wall_fan",
        "_roots",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

impl Shape {
    pub fn of(state: &State, fluid: Option<u32>) -> Option<Self> {
        let name = local(&state.name);
        if air(&state.name) || (!state.occludes && fluid.is_none() && thin(name)) {
            return None;
        }
        let props = &state.properties;
        let number = |key: &str| {
            props[key]
                .as_f64()
                .or_else(|| props[key].as_str()?.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(0.)
        };
        let (mut min, mut max) = (0., 1.);
        if let Some(water) = &state.fluid {
            max = f64::from(water.amount) / 9.;
            if !thin(name)
                && let Some(model) = state.variants.first()
            {
                for quad in &model.quads {
                    for point in quad.positions {
                        max = max.max(f64::from(point[1]).min(1.));
                    }
                }
            }
        } else if name.ends_with("_slab") {
            match props["type"].as_str() {
                Some("top") => min = 0.5,
                Some("double") => {}
                _ => max = 0.5,
            }
        } else if name == "snow" {
            max = number("layers").clamp(1., 8.) / 8.;
        } else if name.ends_with("_carpet")
            || name == "lily_pad"
            || name.ends_with("_pressure_plate")
        {
            max = 1. / 16.;
        } else if matches!(name, "farmland" | "dirt_path") {
            max = 15. / 16.;
        } else if name.ends_with("_trapdoor") && props["open"] != "true" {
            if props["half"] == "top" {
                min = 13. / 16.;
            } else {
                max = 3. / 16.;
            }
        }
        Some(Self { min, max, fluid })
    }

    pub fn has_fluid(self) -> bool {
        self.fluid.is_some()
    }

    pub fn side_max(self, above: Option<Self>) -> f64 {
        if self.fluid.is_some() && above.is_some_and(|a| a.fluid == self.fluid) {
            1.
        } else {
            self.max
        }
    }
}
