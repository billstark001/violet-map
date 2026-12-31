//! Ordinary Overworld terrain profiles for Java 26.4.1.
//!
//! The independent variables are continents, erosion, and *unfolded*
//! ridge noise. Relief also uses the folded peaks-and-valleys coordinate.
//! Only two neighboring profiles contribute at each level.
//! Coefficients were checked against the 26.4.1 client with amplified
//! terrain disabled. Keep arithmetic in f32, including the tangents.

fn mix(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

/// Cubic Hermite interpolation. A knot supplies a value and its derivative
/// in the input coordinate. Continue the tangent outside the knot range.
fn cubic(x: f32, knots: &[f32], point: impl Fn(usize) -> (f32, f32)) -> f32 {
    let right = knots.partition_point(|&k| k <= x);
    if right == 0 || right == knots.len() {
        let i = right.saturating_sub(1);
        let (value, slope) = point(i);
        return value + slope * (x - knots[i]);
    }
    let left = right - 1;
    let (a, da) = point(left);
    let (b, db) = point(right);
    let width = knots[right] - knots[left];
    let t = (x - knots[left]) / width;
    let change = b - a;
    let bend = mix(t, width * da - change, change - width * db);
    mix(t, a, b) + t * (1.0 - t) * bend
}

fn smooth(x: f32, knots: &[f32], value: impl Fn(usize) -> f32) -> f32 {
    cubic(x, knots, |i| (value(i), 0.0))
}

fn ramp(x: f32, lo: f32, hi: f32, a: f32, b: f32) -> f32 {
    smooth(x, &[lo, hi], |i| [a, b][i])
}

// From the coast to the interior, the same five ridge knots describe
// broad shelves, gentle hills and steep banks. Derivatives set the shape
// around the two inner shoulders and control the high-ridge extension.
fn bank(r: f32, levels: [f32; 5], initial: f32) -> f32 {
    let [_, b, c, d, e] = levels;
    let mid = (c - b) * 5.0;
    let slopes = [initial, mid, mid, (d - c) * 2.0, (e - d) * 0.7];
    cubic(r, &[-1.0, -0.4, 0.0, 0.4, 1.0], |i| (levels[i], slopes[i]))
}

fn mountains(r: f32, band: usize, stage: usize) -> f32 {
    if band < 2 {
        // Near the sea there are two linear profiles followed by a low
        // saddle. The very small plateau is the rounded density at zero.
        if stage < 2 {
            let (low, high) = [(-0.08880186, 0.69000006), (-0.115760356, 0.6400001)][stage];
            return cubic(r, &[-1.0, 1.0], |i| ([low, high][i], (high - low) * 0.5));
        }
        return cubic(
            r,
            &[-1.0, -0.75, -0.65, 0.5954547, 0.6054547, 1.0],
            |i| match i {
                0 | 1 => (-0.2222, 0.0),
                2 => (0.0, 0.0),
                3 => (2.9802322e-8, 0.0),
                4 => (2.9802322e-8, 0.2534563),
                _ => (0.100000024, 0.2534563),
            },
        );
    }
    let (low, center, peak) = match (band, stage) {
        (2, 0) => (0.20235021, 0.7161751, 1.23),
        (2, 1) => (0.2, 0.44682026, 0.88),
        (2, _) => (0.2, 0.30829495, 0.70000005),
        (_, 0) => (0.34792626, 0.9239631, 1.5),
        _ => (0.2, 0.5391705, 1.0),
    };
    // Where the valley floor is clamped to 0.2, the slope must come from
    // the upper half alone. Else use the full span to avoid rounding twice.
    let slope = if low == 0.2 {
        peak - center
    } else {
        (peak - low) * 0.5
    };
    cubic(r, &[-1.0, 0.0, 1.0], |i| {
        ([low, center, peak][i], if i == 0 { 0.0 } else { slope })
    })
}

fn land(band: usize, e: f32, r: f32) -> f32 {
    // Four mainland bands, in order of increasing continentalness.
    let floor = [-0.15, -0.1, -0.1, -0.05][band];
    let rise = [0.05, 0.05, 0.35, 0.5][band];
    let peak = rise * 1.2;
    let low = if band == 0 { 0.0 } else { 0.01 };
    let crest = if band == 0 { 0.0 } else { 0.1 };
    let plain = || bank(r, [floor, low, low, 3.0 * low, crest], 0.5);
    let eroded = || {
        let base = if band == 3 { 0.01 } else { -0.03 };
        bank(
            r,
            [-0.02, base, base, 3.0 * low, crest],
            if band == 3 { 0.015 } else { 0.0 },
        )
    };
    let stages: &[f32] = if band < 2 {
        &[-0.85, -0.7, -0.4, -0.35, -0.1, 0.2, 0.7]
    } else {
        &[
            -0.85, -0.7, -0.4, -0.35, -0.1, 0.2, 0.4, 0.45, 0.55, 0.58, 0.7,
        ]
    };
    smooth(e, stages, |i| match i {
        0..=2 => mountains(r, band, i),
        3 => bank(r, [floor - 0.15, rise, rise, rise, peak], 0.5),
        4 => {
            let toe = if band == 0 { 0.0 } else { rise * 0.02 };
            bank(r, [floor, toe, toe * 3.0, rise, peak], 0.5)
        }
        6 if band < 2 => eroded(),
        7 | 8 => smooth(r, &[-1.0, -0.4, 0.0], |j| match j {
            0 => floor,
            1 => plain(),
            _ => 0.17,
        }),
        10 => eroded(),
        _ => plain(),
    })
}

fn offset(c: f32, e: f32, r: f32) -> f32 {
    let bands = [
        -1.1, -1.02, -0.51, -0.44, -0.18, -0.16, -0.15, -0.1, 0.25, 1.0,
    ];
    smooth(c, &bands, |i| match i {
        0 => 0.044,
        1 | 2 => -0.2222,
        3 | 4 => -0.12,
        5 | 6 => land(0, e, r),
        _ => land(i - 6, e, r),
    }) - 0.50375
}

fn factor(c: f32, e: f32, w: f32, r: f32) -> f32 {
    smooth(c, &[-0.19, -0.15, -0.1, 0.03, 0.06], |i| {
        if i == 0 {
            return 3.95;
        }
        let base = [6.25, 5.47, 5.08, 4.69][i - 1];
        let valley = ramp(w, -0.2, 0.2, 6.3, base);
        let stages: &[f32] = if i < 4 {
            &[-0.6, -0.5, -0.35, -0.25, -0.1, 0.03, 0.35, 0.45, 0.55, 0.62]
        } else {
            &[
                -0.6, -0.5, -0.35, -0.25, -0.1, 0.03, 0.05, 0.4, 0.45, 0.55, 0.58,
            ]
        };
        smooth(e, stages, |j| match j {
            1 => ramp(w, -0.05, 0.05, 6.3, 2.67),
            4 => ramp(w, -0.05, 0.05, 2.67, 6.3),
            0 | 2 | 3 | 5 => valley,
            6 | 7 if i == 4 => ramp(r, 0.45, 0.7, valley, 1.56),
            8 | 9 if i == 4 => ramp(r, -0.7, -0.15, valley, 1.37),
            7 | 8 => ramp(r, -0.9, -0.69, base, ramp(w, 0.0, 0.1, base, 0.625)),
            _ => base,
        })
    })
}

fn jaggedness(c: f32, e: f32, w: f32, r: f32) -> f32 {
    if c <= -0.11 || e >= -0.375 || r <= 0.19999999 {
        return 0.0;
    }
    let strength = ramp(w, -0.01, 0.01, 0.63, 0.3);
    let ridge = |shoulder, summit| {
        smooth(r, &[0.19999999, 0.44999996, 1.0], |i| {
            [0.0, shoulder, summit][i]
        })
    };
    let high = ridge(0.0, strength);
    let profile = |a, b| smooth(e, &[-1.0, -0.78, -0.5775, -0.375], |i| [a, b, b, 0.0][i]);
    smooth(c, &[-0.11, 0.03, 0.65], |i| match i {
        0 => 0.0,
        1 => profile(high, high * 0.5),
        _ => profile(ridge(strength, strength), high),
    })
}

/// Return (offset including the global bias, factor, jaggedness).
/// The caller supplies raw ridge noise in `weirdness` and adds the Y
/// gradient to the returned offset when computing depth.
pub fn terrain(continentalness: f32, erosion: f32, weirdness: f32) -> (f32, f32, f32) {
    let c = continentalness;
    let e = erosion;
    let w = weirdness;
    let r = ((w.abs() - 2.0 / 3.0).abs() - 1.0 / 3.0) * -3.0;
    (offset(c, e, r), factor(c, e, w, r), jaggedness(c, e, w, r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_overworld_matches_java_26_4_1() {
        // Independent samples from TerrainProvider, CubicSpline.sample
        // and the global offset, including both signs of raw ridge noise.
        let reference = [
            ((-1.08, 0.0, 0.0), (-0.50134367, 3.95, 0.0)),
            ((-0.17, -0.8, -0.5), (-0.321835, 5.125, 0.0)),
            ((-0.12, -0.4, 0.77), (-0.4823214, 4.9474516, 0.0)),
            ((0.7, -0.9, 0.58), (0.7571339, 4.69, 0.24049568)),
            ((0.33, 0.5, -0.1), (-0.556311, 6.0484376, 0.0)),
            ((0.98, -0.5, -0.71), (0.43582726, 6.3, 0.36396304)),
            ((-0.02, -0.25, -0.3), (-0.4440609, 6.3, 0.0)),
            ((0.07, 0.68, 0.33), (-0.53223455, 4.69, 0.0)),
            ((0.0, 0.0, 0.0), (-0.60375005, 5.5499005, 0.0)),
            ((0.8, -1.0, 0.67), (0.9432387, 4.69, 0.3)),
        ];
        for ((c, e, w), expected) in reference {
            assert_eq!(terrain(c, e, w), expected, "c={c}, e={e}, w={w}");
        }
    }

    #[test]
    fn hermite_continues_the_endpoint_tangents() {
        let sample = |x| cubic(x, &[-1.0, 1.0], |i| [(0.0, 2.0), (1.0, -1.0)][i]);
        assert_eq!(sample(-2.0), -2.0);
        assert_eq!(sample(-1.0), 0.0);
        assert_eq!(sample(0.0), 1.25);
        assert_eq!(sample(1.0), 1.0);
        assert_eq!(sample(2.0), 0.0);
    }
}
