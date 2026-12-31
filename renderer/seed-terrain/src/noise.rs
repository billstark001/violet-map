//! Scalar noise for the 26.4.1 vanilla Overworld. Coordinates and offsets
//! are doubles. Interpolation and accumulation round to single precision.

const GOLDEN: u64 = 0x9e37_79b9_7f4a_7c15;
const SILVER: u64 = 0x6a09_e667_f3bc_c909;

struct Random {
    lo: u64,
    hi: u64,
}

impl Random {
    fn named(seed: i64, salt: u128) -> Self {
        // SplitMix64 finalizer on two successive positions in the seed stream.
        fn mix(x: u64) -> u64 {
            let x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        }
        let start = (seed as u64) ^ SILVER;
        Self {
            lo: mix(start),
            hi: mix(start.wrapping_add(GOLDEN)),
        }
        .fork()
        .salted(salt)
    }

    fn salted(&self, salt: u128) -> Self {
        let lo = self.lo ^ (salt >> 64) as u64;
        let hi = self.hi ^ salt as u64;
        if lo | hi == 0 {
            Self {
                lo: GOLDEN,
                hi: SILVER,
            }
        } else {
            Self { lo, hi }
        }
    }

    fn fork(&mut self) -> Self {
        Self {
            lo: self.next(),
            hi: self.next(),
        }
    }

    // xoroshiro128++ 1.0, with arithmetic modulo 2^64.
    fn next(&mut self) -> u64 {
        let a = self.lo;
        let b = self.hi;
        let result = a.wrapping_add(b).rotate_left(17).wrapping_add(a);
        self.hi = (a ^ b).rotate_left(28);
        self.lo = a.rotate_left(49) ^ (a ^ b) ^ ((a ^ b) << 21);
        result
    }

    fn offset(&mut self) -> f64 {
        (self.next() >> 11) as f64 * (256.0 / (1_u64 << 53) as f64)
    }

    // Multiply-high range reduction on the low 32 bits, with rejection.
    fn bounded(&mut self, n: u32) -> usize {
        loop {
            let product = (self.next() as u32 as u64) * u64::from(n);
            let low = product as u32;
            if low >= n || low >= n.wrapping_neg() % n {
                return (product >> 32) as usize;
            }
        }
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + t * (b - a)
}

struct Perlin {
    permutation: [u8; 256],
    offset: [f64; 3],
}

impl Perlin {
    fn new(random: &mut Random) -> Self {
        let offset = std::array::from_fn(|_| random.offset());
        let mut permutation = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            permutation.swap(i, i + random.bounded((256 - i) as u32));
        }
        Self {
            permutation,
            offset,
        }
    }

    #[inline]
    fn sample(&self, point: [f64; 3], smear: f64) -> f32 {
        fn axis(coord: f64, offset: f64) -> (usize, f64) {
            // Keep the lattice phase while preserving fractional precision.
            const PERIOD: f64 = 33_554_432.0;
            let wrapped = if (-PERIOD * 0.5..PERIOD * 0.5).contains(&coord) {
                coord
            } else {
                coord - (coord / PERIOD + 0.5).floor() * PERIOD
            };
            let value = wrapped + offset;
            let lattice = value.floor();
            ((lattice as i32 & 255) as usize, value - lattice)
        }
        fn fade(t: f32) -> f32 {
            t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
        }
        // Two nonzero components per gradient. A small table avoids eight
        // independent sets of data-dependent branches for every sample.
        fn dot(h: usize, x: f32, y: f32, z: f32) -> f32 {
            #[rustfmt::skip]
            const GRADIENTS: [[f32; 3]; 16] = [
                [ 1., 1., 0.], [-1., 1., 0.], [ 1.,-1., 0.], [-1.,-1., 0.],
                [ 1., 0., 1.], [-1., 0., 1.], [ 1., 0.,-1.], [-1., 0.,-1.],
                [ 0., 1., 1.], [ 0.,-1., 1.], [ 0., 1.,-1.], [ 0.,-1.,-1.],
                [ 1., 1., 0.], [ 0.,-1., 1.], [-1., 1., 0.], [ 0.,-1.,-1.],
            ];
            let [a, b, c] = GRADIENTS[h & 15];
            a * x + b * y + c * z
        }

        let (i, x) = axis(point[0], self.offset[0]);
        let (j, y) = axis(point[1], self.offset[1]);
        let (k, z) = axis(point[2], self.offset[2]);
        let x = x as f32;
        let z = z as f32;
        let tx = fade(x);
        let ty = fade(y as f32);
        // The blended terrain sampler snaps the gradient displacement along Y
        // while preserving the original fraction in the interpolation curve.
        let y = if smear > 0.0 {
            let cap = if point[1] >= 0.0 { y.min(point[1]) } else { y };
            y - (cap / smear + f64::from(1e-7_f32)).floor() * smear
        } else {
            y
        } as f32;
        let perm = |index: usize| usize::from(self.permutation[index & 255]);
        let col = |x| {
            let a = perm(x) + j;
            [perm(a) + k, perm(a + 1) + k]
        };
        let left = col(i);
        let right = col(i + 1);
        let slice = |dz: usize| {
            let z = z - dz as f32;
            let row = |dy: usize| {
                let y = y - dy as f32;
                let a = dot(perm(left[dy] + dz), x, y, z);
                let b = dot(perm(right[dy] + dz), x - 1.0, y, z);
                lerp(a, b, tx)
            };
            lerp(row(0), row(1), ty)
        };
        lerp(slice(0), slice(1), fade(z))
    }
}

// Fixed stream identifiers are the big-endian MD5 bytes of the ASCII names
// "octave_-1" to "octave_-16", "minecraft:terrain" and "minecraft:<name>".
// The namespace is significant. No world-specific input is stored here.
const OCTAVES: [u128; 16] = [
    0xdffa22b534c5f608_b9b67517d3665ca9,
    0xb4a24d7a84e7677b_023ff9668e89b5c4,
    0x53d39c6752dac858_bcd1c5a80ab65b3e,
    0xbd90d5377ba1b762_c07317d419a7548d,
    0x6d7b49e7e429850a_2e3063c622a24777,
    0xe51c98ce7d1de664_5f9478a733040c45,
    0xf11268128982754f_257a1d670430b0aa,
    0x0ef68ec68504005e_48b6bf93a2789640,
    0x082fe255f8be6631_4e96119e22dedc81,
    0x36d326eed40efeb2_5be9ce18223c636a,
    0x0fd787bfbc403ec3_74a4a31ca21b48b8,
    0xb198de63a8012672_7b84cad43ef7b5a8,
    0xd1fc8a05be565eca_dc2a3915cbdda25b,
    0xfc0027cef9683114_b758d3954dcbfdd3,
    0x7eee475a921c6cf5_f2bd39426f8da413,
    0xc613bf766619f992_954753f86691b86a,
];
const TERRAIN: u128 = 0x1ee555222ef96f14_e2bedfdbebe43d33;

#[rustfmt::skip]
fn parameters(name: &str) -> (u128, i32, &'static [f64]) {
    match name.strip_prefix("minecraft:").unwrap_or(name) {
        "offset" => (0x080518cf6af25384_3f3dfb40a54febd5, -3, &[1., 1., 1., 0.]),
        "continentalness" => (0x83886c9d0ae3a662_afa638a61b42e8ad, -9, &[1., 1., 2., 2., 2., 1., 1., 1., 1.]),
        "erosion" => (0xd02491e6058f6fd8_4792512c94c17a80, -9, &[1., 1., 0., 1., 1.]),
        "ridge" => (0xefc8ef4d36102b34_1beeeb324a0f24ea, -7, &[1., 2., 1., 0., 0., 0.]),
        "jagged" => (0xf902c0a7c9daa994_71ecd96a8da5e503, -16, &[1.; 16]),
        "temperature" => (0x5c7e6b29735f0d7f_f7d86f1bbc734988, -10, &[1.5, 0., 1., 0., 0., 0.]),
        "vegetation" => (0x81bb4d22e8dc168e_f1c8b4bea16303cd, -8, &[1., 1., 0., 0., 0., 0.]),
        "cave_entrance" => (0xf1008a17493d9a65_bd1ce09e8bc70ea0, -7, &[0.4, 0.5, 1.]),
        "cave_layer" => (0x4dfe67be2ef51a83_5a4ae8c4423e7206, -8, &[1.]),
        "cave_cheese" => (0xb159093bc7baaa50_53abc45424417c20, -8, &[0.5, 1., 2., 1., 2., 1., 0., 2., 0.]),
        "pillar" => (0xd4defd1400fa5347_ccb6785451feaa1c, -7, &[1., 1.]),
        "pillar_rareness" => (0x8ddd6be7cd4b24d0_0485e8665333197a, -8, &[1.]),
        "pillar_thickness" => (0x1a28cb2542f8308d_c4bba10b7fc7168c, -8, &[1.]),
        "noodle" => (0xd23ce12b0c37e44b_66b1fdfbf6a474f3, -8, &[1.]),
        "noodle_thickness" => (0x2fa49bbe949d4212_5f82c95251d19891, -8, &[1.]),
        "noodle_ridge_a" => (0x86172ac1315f6026_4a664470c7d7205f, -7, &[1.]),
        "noodle_ridge_b" => (0xeb232b4b89fdde91_031ee565ead84e5c, -7, &[1.]),
        "spaghetti_3d_1" => (0xa5053f53ce3f5840_834fa38a3ded87b7, -7, &[1.]),
        "spaghetti_3d_2" => (0xb9a6367335a0ceef_d61ccfd0fac10ac3, -7, &[1.]),
        "spaghetti_3d_rarity" => (0xee4780c98d93a439_be45d334fdb76d2c, -11, &[1.]),
        "spaghetti_3d_thickness" => (0x897e1f20ad2d2b27_f4142f5a58d1d5ab, -8, &[1.]),
        "spaghetti_2d" => (0x34748c98fa19c477_2a02051eb9e9b9cd, -7, &[1.]),
        "spaghetti_2d_modulator" => (0x95e07097e4685522_0232deaf95eb5fed, -11, &[1.]),
        "spaghetti_2d_elevation" => (0x29dd5fcf38d9edcd_5bb1d7a839f6d4ab, -8, &[1.]),
        "spaghetti_2d_thickness" => (0x37e5cb432b85f4c8_e5e16b35b407aebc, -11, &[1.]),
        "spaghetti_roughness" => (0x7aed57fd327d6591_d495a3593e4d67bd, -5, &[1.]),
        "spaghetti_roughness_modulator" => (0xe19387d2ceaf4eaa_cacdcd34e1bc2003, -8, &[1.]),
        _ => panic!("unknown Overworld noise: {name}"),
    }
}

struct Layer {
    source: Perlin,
    frequency: f64,
    weight: f32,
}

pub(crate) struct Noise {
    layers: Box<[Layer]>,
}

impl Noise {
    pub(crate) fn new(seed: i64, name: &str) -> Self {
        let (salt, first, amplitudes) = parameters(name);
        let mut root = Random::named(seed, salt);
        let generators = [root.fork(), root.fork()];
        // The complete frequency range sets persistence, including trailing
        // zeros. Deviation normalization uses only the nonzero octave span.
        let n = amplitudes.len();
        let span = (amplitudes.iter().rposition(|v| *v != 0.0).unwrap() + 1) as f64;
        let base =
            ((1 << (n - 1)) as f64 / ((1 << n) - 1) as f64) * (5.0 / 3.0) * span / (span + 1.0);
        let mut layers = Vec::with_capacity(n * 2);
        for (i, &amplitude) in amplitudes.iter().enumerate() {
            if amplitude == 0.0 {
                continue;
            }
            let octave = (-first) as usize - i;
            let weight = (base * amplitude / (1 << i) as f64) as f32;
            let salt = OCTAVES[octave - 1];
            for (rng, scale) in generators.iter().zip([1.0, 1.0181268882175227]) {
                layers.push(Layer {
                    source: Perlin::new(&mut rng.salted(salt)),
                    frequency: scale / (1 << octave) as f64,
                    weight,
                });
            }
        }
        Self {
            layers: layers.into_boxed_slice(),
        }
    }

    pub(crate) fn sample(&self, x: f64, y: f64, z: f64) -> f32 {
        let mut result = 0.0;
        for layer in &self.layers {
            let f = layer.frequency;
            result += layer.source.sample([x * f, y * f, z * f], 0.0) * layer.weight;
        }
        result
    }

    pub(crate) fn sample_2d(&self, x: f64, z: f64) -> f32 {
        self.sample(x, 0.0, z)
    }
}

/// The Overworld base_3d_noise draws all 40 permutations consecutively from
/// a single terrain stream. Sampling order can differ from initialization order.
pub(crate) struct BlendedNoise {
    sources: Box<[Perlin]>,
}

impl BlendedNoise {
    pub(crate) fn new(seed: i64) -> Self {
        let mut rng = Random::named(seed, TERRAIN);
        Self {
            sources: (0..40).map(|_| Perlin::new(&mut rng)).collect(),
        }
    }

    pub(crate) fn sample(&self, x: i32, y: i32, z: i32) -> f32 {
        const XZ: f64 = 684.412 * 0.25;
        const Y: f64 = 684.412 * 0.125;
        let stack = |layers: &[Perlin], horizontal: f64, vertical: f64, mut weight: f32| {
            let point = [
                f64::from(x) * horizontal,
                f64::from(y) * vertical,
                f64::from(z) * horizontal,
            ];
            let mut freq = 1.0;
            let mut sum = 0.0;
            for source in layers {
                sum += source.sample(point.map(|p| p * freq), vertical * 8.0 * freq) * weight;
                weight *= 2.0;
                freq *= 0.5;
            }
            sum
        };
        let blend = stack(&self.sources[32..], XZ / 80.0, Y / 160.0, 0.05) + 0.5;
        let a = || stack(&self.sources[..16], XZ, Y, 1.0 / 65536.0);
        let b = || stack(&self.sources[16..32], XZ, Y, 1.0 / 65536.0);
        if blend <= 0.0 {
            a()
        } else if blend >= 1.0 {
            b()
        } else {
            lerp(a(), b(), blend)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference bits from the vanilla Java Edition 26.4.1 Overworld RandomState.
    // Exact comparisons catch unintended changes to intermediate rounding.
    #[test]
    fn normal_noise_at_fractional_coordinates() {
        let (x, y, z) = (-1.0, 14.2, 9.0 / 7.0);
        for (name, xyz, xz) in [
            ("cave_cheese", 0x3e98_1ee5, 0x3ed6_1805),
            ("cave_entrance", 0xbd41_eb9f, 0x3d60_5163),
            ("cave_layer", 0xbced_1508, 0xbb92_0f20),
            ("continentalness", 0xbf2e_3f83, 0xbf1a_4f4d),
            ("erosion", 0x3e78_ab1a, 0x3e82_1c9d),
            ("jagged", 0x3ed7_ba30, 0x3ed7_4ea4),
            ("noodle", 0x3ed0_afc4, 0x3ec1_7808),
            ("noodle_ridge_a", 0x3ee1_46f7, 0x3ebe_ae75),
            ("noodle_ridge_b", 0x3ed3_7822, 0x3ee4_89fc),
            ("noodle_thickness", 0x3d79_e1b0, 0x3d81_0134),
            ("offset", 0xbe26_3258, 0x3e8d_218f),
            ("pillar", 0xbe64_83ae, 0xbe47_ee6c),
            ("pillar_rareness", 0x3e9e_1584, 0x3e83_49ac),
            ("pillar_thickness", 0x3eae_f3ff, 0x3ebb_320e),
            ("ridge", 0x3ec7_da07, 0xbd4a_3353),
            ("spaghetti_2d", 0xbe3a_a870, 0xbe12_1e68),
            ("spaghetti_2d_elevation", 0xbe33_81b4, 0xbdd8_a89c),
            ("spaghetti_2d_modulator", 0x3d0f_eddf, 0x3d48_2948),
            ("spaghetti_2d_thickness", 0x3e6d_45c4, 0x3e70_511a),
            ("spaghetti_3d_1", 0xbe8d_42d8, 0xbec1_a3aa),
            ("spaghetti_3d_2", 0xbe84_0a48, 0xbdd0_df5a),
            ("spaghetti_3d_rarity", 0x3cc7_4333, 0x3c4b_364c),
            ("spaghetti_3d_thickness", 0xbde1_ebb0, 0xbe02_a132),
            ("spaghetti_roughness", 0x3d5a_db1a, 0x3eb9_3218),
            ("spaghetti_roughness_modulator", 0x3e0e_e9f0, 0x3e18_38db),
            ("temperature", 0x3e26_0b61, 0x3e28_791e),
            ("vegetation", 0xbe29_15c1, 0xbe11_76fc),
        ] {
            let noise = Noise::new(-1, name);
            assert_eq!(noise.sample(x, y, z).to_bits(), xyz, "{name} 3D");
            assert_eq!(noise.sample_2d(x, z).to_bits(), xz, "{name} 2D");
        }
    }

    #[test]
    fn namespaced_noise_with_high_seed_bit() {
        let offset = Noise::new(i64::MIN, "minecraft:offset");
        assert_eq!(
            offset
                .sample_2d(-10_000_000.0, 29_999_999.0 / 7.0)
                .to_bits(),
            0xbe2e_339a
        );
    }

    #[test]
    fn jagged_noise_wraps_scaled_coordinates_at_world_border() {
        let jagged = Noise::new(0, "jagged");
        let x = -30_000_000.0 * 1_500.0;
        let z = 29_999_999.0 * 1_500.0;
        assert_eq!(jagged.sample_2d(x, z).to_bits(), 0x3e0d_a235);
    }

    #[test]
    fn blended_noise_at_height_and_coordinate_extremes() {
        for (seed, x, y, z, expected) in [
            (0, 0, 0, 0, 0x3cb8_f6ba),
            (-1, 8, -8, -16, 0x3e5c_232c),
            (1_234_567_890_123_456_789, -3, 71, 9, 0x3ec5_02a4),
            (i64::MIN, -50_000, 316, 40_000, 0x3d2b_2b38),
            (i64::MAX, -30_000_000, 0, 29_999_999, 0xbe1d_a65d),
            (0, 4_096, -64, 1_024, 0x3f20_3995),
            (-1, -123, 75, 945, 0x3db6_4017),
            (1_234_567_890_123_456_789, 1, 1, -1, 0x3dae_60f0),
            (i64::MIN, 2_400, 88, 1_304, 0xbe38_c24f),
        ] {
            let actual = BlendedNoise::new(seed).sample(x, y, z);
            assert_eq!(actual.to_bits(), expected, "({x}, {y}, {z})");
        }
    }
}
