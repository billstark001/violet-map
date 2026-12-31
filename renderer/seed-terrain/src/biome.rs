//! Nearest climate region in the ordinary 26.4.1 Overworld.
//!
//! The surface regions tile a box in five dimensions, repeated at depths
//! zero and one. Classify that box directly, then compare the five cave
//! regions with the nearest surface. No spatial index or per-sample storage.

fn quantize(value: f32) -> i32 {
    (value * 10_000.0) as i32
}

/// All six arguments are sampled climate values, before integer quantization.
/// Intervals include their lower endpoint only. Exact ties follow linear
/// registration order. The game's spatial index can instead reuse its last
/// match, which would make independent samples depend on traversal order.
pub fn classify(
    temperature: f32,
    humidity: f32,
    continentalness: f32,
    erosion: f32,
    depth: f32,
    weirdness: f32,
) -> &'static str {
    let [t, h, c, e, d, w] = [
        temperature,
        humidity,
        continentalness,
        erosion,
        depth,
        weirdness,
    ]
    .map(quantize);
    // Only the two outer cave ranges extend past normal weirdness. Within
    // that range no cave can be closer to either surface in these depth bands.
    if !((-10000..10000).contains(&w) && (d < 1000 || (9500..10500).contains(&d)))
        && let Some(name) = cave(t, h, c, e, d, w)
    {
        return name;
    }
    let temperature = [-4500, -1500, 2000, 5500].partition_point(|&v| v <= t);
    let humidity = [-3500, -1000, 1000, 3000].partition_point(|&v| v <= h);
    surface(temperature, humidity, c, e, w)
}

// Each score omits the same sum of squared input coordinates. Factoring it
// out keeps squared distance comparisons exact even for extreme inputs.
fn axis(x: i32, lo: i32, hi: i32) -> i64 {
    // Even a point (lo == hi) has distance one at its upper endpoint.
    let near = i64::from(if x < lo { lo } else { x.min(hi - 1) });
    near * (near - 2 * i64::from(x))
}

fn cave(t: i32, h: i32, c: i32, e: i32, d: i32, w: i32) -> Option<&'static str> {
    let ordinary = |x| axis(x, -10000, 10000);
    let shared = ordinary(t) + ordinary(h) + ordinary(e) + ordinary(w);
    let mut best = shared + axis(c, -12000, 10000) + axis(d, 0, 0).min(axis(d, 10000, 10000));
    let mut name = None;
    let mut consider = |biome, score| {
        if score < best {
            name = Some(biome);
            best = score;
        }
    };
    let shallow = axis(d, 2000, 9000);
    let dry = axis(h, -10000, 7000) + shallow;
    consider(
        "dripstone_caves",
        dry + ordinary(t) + axis(c, 8000, 10000) + ordinary(e) + ordinary(w),
    );
    consider(
        "lush_caves",
        shallow + ordinary(t) + axis(h, 7000, 10000) + ordinary(c) + ordinary(e) + ordinary(w),
    );
    consider(
        "sulfur_caves",
        dry + ordinary(t) + axis(c, -1900, 5500) + axis(e, 4500, 10000) + axis(w, -11000, -8500),
    );
    consider(
        "deep_dark",
        ordinary(t)
            + ordinary(h)
            + ordinary(c)
            + axis(e, -10000, -3750)
            + axis(d, 11000, 11000)
            + ordinary(w),
    );
    consider(
        "ice_caves",
        dry + axis(t, -10000, -8000) + axis(c, -10500, -1900) + ordinary(e) + axis(w, 5000, 11000),
    );
    name
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Relief {
    Valley,
    Low,
    Middle,
    High,
    Peak,
}

fn relief(w: i32) -> Relief {
    // Fold both wings about the river, respecting half-open intervals.
    let magnitude = if w < 0 { -1 - w } else { w };
    match magnitude {
        ..500 => Relief::Valley,
        500..2666 => Relief::Low,
        4000..5666 | 7666..9333 => Relief::High,
        5666..7666 => Relief::Peak,
        _ => Relief::Middle,
    }
}

fn surface(t: usize, h: usize, c: i32, e: i32, w: i32) -> &'static str {
    use Relief::*;
    if c < -10500 {
        return "mushroom_fields";
    }
    if c < -1900 {
        return match (t, c < -4550) {
            (0, true) => "deep_frozen_ocean",
            (0, false) => "frozen_ocean",
            (1, true) => "deep_cold_ocean",
            (1, false) => "cold_ocean",
            (2, true) => "deep_ocean",
            (2, false) => "ocean",
            (3, true) => "deep_lukewarm_ocean",
            (3, false) => "lukewarm_ocean",
            _ => "warm_ocean",
        };
    }

    let coast = c < -1100;
    let inland = c >= 300;
    let far = c >= 3000;
    let band = relief(w);
    let variant = w >= -500;
    // -0.78f * 10000 truncates to -7799 in Java.
    let erosion = [-7799, -3750, -2225, 500, 4500, 5500].partition_point(|&v| v <= e);
    if erosion == 6 && !coast && band <= Middle && t != 0 {
        return if t <= 2 { "swamp" } else { "mangrove_swamp" };
    }
    if band == Valley {
        if inland && erosion <= 1 {
            return lowlands(t, h, true, true);
        }
        return if t == 0 { "frozen_river" } else { "river" };
    }
    if erosion == 5 {
        if !inland && variant && t >= 2 && h < 4 {
            return "windswept_savanna";
        }
        if (inland && band >= Middle || band == Peak) && t <= 2 {
            return match (t, h) {
                (0..=1, 0..=1) => "windswept_gravelly_hills",
                (_, 0..=2) => "windswept_hills",
                _ => "windswept_forest",
            };
        }
    }
    if coast && band <= Middle {
        if erosion <= 2 {
            return "stony_shore";
        }
        if (band == Low && !(variant && erosion == 5)) || (!variant && erosion >= 4) {
            return match t {
                0 => "snowy_beach",
                4 => "desert",
                _ => "beach",
            };
        }
    }

    let summit = (band == Peak && (erosion == 0 || erosion == 1 && inland))
        || (band == High && erosion == 0 && inland);
    let slope =
        (band >= Middle && erosion == 0 && !coast) || (band == High && erosion == 1 && inland);
    let plateau = inland
        && (erosion == 2 && (far && band == Middle || band >= High)
            || far && (erosion == 1 && band == Middle || erosion == 3 && band >= High));
    let foothill = match band {
        Valley => false,
        Low => inland && erosion <= 1,
        Middle | High => !coast && erosion == 1,
        Peak => erosion == 1,
    };
    if summit {
        return match t {
            4 => badlands(h, variant),
            3 => "stony_peaks",
            _ if variant => "frozen_peaks",
            _ => "jagged_peaks",
        };
    }
    if slope || foothill && t == 0 {
        return match t {
            4 => badlands(h, variant),
            3 => uplands(t, h, variant),
            _ if h < 2 => "snowy_slopes",
            _ => "grove",
        };
    }
    if plateau {
        return uplands(t, h, variant);
    }
    let arid = foothill || inland && erosion <= 3 || !coast && band == Low && erosion <= 1;
    lowlands(t, h, variant, arid)
}

fn badlands(h: usize, variant: bool) -> &'static str {
    match h {
        0..=1 if variant => "eroded_badlands",
        0..=2 => "badlands",
        _ => "wooded_badlands",
    }
}

fn uplands(t: usize, h: usize, variant: bool) -> &'static str {
    match (t, h) {
        (0, 0) if variant => "ice_spikes",
        (0, 0..=2) => "snowy_plains",
        (0, _) => "snowy_taiga",
        (1, 0) | (2, 0..=1) if variant => "cherry_grove",
        (1, 4) if variant => "old_growth_pine_taiga",
        (1, 4) => "old_growth_spruce_taiga",
        (1, 3) if !variant => "taiga",
        (1, 2) if !variant => "forest",
        (2, 4) => "pale_garden",
        (2, 3) if variant => "birch_forest",
        (2, 2) if variant => "forest",
        (1..=2, _) => "meadow",
        (3, 0..=1) => "savanna_plateau",
        (3, 4) => "jungle",
        (3, _) => "forest",
        _ => badlands(h, variant),
    }
}

fn lowlands(t: usize, h: usize, variant: bool, arid: bool) -> &'static str {
    match (t, h) {
        (0, 0) if variant => "ice_spikes",
        (0, 2) if variant => "snowy_taiga",
        (0, 0..=2) => "snowy_plains",
        (0, 3) => "snowy_taiga",
        (0, 4) | (1, 3) => "taiga",
        (1, 0) if variant => "dappled_forest",
        (1, 0..=1) | (2, 1) => "plains",
        (1, 4) if variant => "old_growth_pine_taiga",
        (1, 4) => "old_growth_spruce_taiga",
        (2, 0) if variant => "sunflower_plains",
        (2, 0) => "flower_forest",
        (2, 3) if variant => "old_growth_birch_forest",
        (2, 3) => "birch_forest",
        (2, 4) => "dark_forest",
        (3, 0..=1) => "savanna",
        (3, 2) if variant => "plains",
        (3, 3) if variant => "sparse_jungle",
        (3, 4) if variant => "bamboo_jungle",
        (3, 3..=4) => "jungle",
        (4, _) if arid => badlands(h, variant),
        (4, _) => "desert",
        _ => "forest",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn quantized_edges_are_half_open() {
        assert_eq!(quantize(-0.78), -7799);
        assert_eq!(quantize(-0.00019), -1);
        assert_eq!(quantize(0.00019), 1);
        let water = |w| classify(0.0, 0.0, 0.0, 0.0, 0.0, w);
        assert_eq!(water(-0.0501), "forest");
        assert_eq!(water(-0.05), "river");
        assert_eq!(water(0.0499), "river");
        assert_eq!(water(0.05), "forest");
        let mountain = |e| classify(0.0, 0.0, 0.0, e, 0.0, 0.65);
        assert_eq!(mountain(-0.7801), "frozen_peaks");
        assert_eq!(mountain(-0.78), "forest");
    }

    #[test]
    fn cave_distance_competes_with_both_surfaces() {
        let inland = |d| classify(0.0, 0.0, 0.9, 0.0, d, 0.0);
        assert_eq!(inland(0.0999), "river");
        assert_eq!(inland(0.1), "dripstone_caves");
        assert_eq!(inland(0.9499), "dripstone_caves");
        assert_eq!(inland(0.95), "river");
        // Both shallow cave types are 1000 quantized units away.
        assert_eq!(classify(0.0, 0.6, 0.7, 0.0, 0.4, 0.0), "dripstone_caves");
        assert_eq!(classify(0.0, 0.8, 0.9, 0.0, 0.5, 0.0), "lush_caves");
        assert_eq!(classify(0.0, 0.0, 0.0, 0.5, 0.5, -0.9), "sulfur_caves");
        assert_eq!(classify(-0.9, 0.0, -0.4, 0.0, 0.5, 0.6), "ice_caves");
        assert_eq!(classify(0.0, 0.0, 0.0, -0.4, 1.05, 0.0), "deep_dark");
        // Beyond the usual weirdness range, a cave can win near the surface.
        assert_eq!(classify(-0.9, 0.0, -0.4, 0.0, 0.09, 1.1), "ice_caves");
    }

    #[test]
    fn both_surfaces_span_the_same_climate_regions() {
        let mut biomes = BTreeSet::new();
        for t in [-0.9, -0.3, 0.0, 0.4, 0.8] {
            for h in [-0.7, -0.2, 0.0, 0.2, 0.6] {
                for c in [-1.1, -0.7, -0.24, -0.15, 0.0, 0.12, 0.42] {
                    for e in [-0.85, -0.6, -0.3, 0.0, 0.22, 0.52, 0.68] {
                        for w in [
                            -0.97, -0.8, -0.66, -0.45, -0.36, -0.19, 0.0, 0.17, 0.35, 0.46, 0.66,
                            0.77, 0.96,
                        ] {
                            let biome = classify(t, h, c, e, 0.0, w);
                            assert_eq!(biome, classify(t, h, c, e, 1.0, w));
                            biomes.insert(biome);
                        }
                    }
                }
            }
        }
        assert_eq!(biomes.len(), 52);
    }
}
