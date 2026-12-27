use super::*;
use crate::{
    mesher::{geometry::CORNERS, halo_index},
    scene::{CardinalLighting, Scene},
};
use serde_json::Value;

#[test]
fn packed_ao_matches_independent_channels_for_every_light_pair() {
    let scene = crate::sample::world();
    let mut view = Neighborhood::new(&scene, [0; 3]);
    let cell = halo_index([8; 3]);
    let base = cell + 324;
    // All eight samples around the top face share the same input here.
    // Varying all nibbles covers dark replacement, partial sky fill and
    // the largest possible sum in each byte.
    for center in u8::MIN..=u8::MAX {
        let (sky, block) = (center >> 4, center & 15);
        let bright = sky > 2 || block > 2;
        for sample in u8::MIN..=u8::MAX {
            let (s, b) = (sample >> 4, sample & 15);
            for row in [base - 18, base, base + 18] {
                for p in &mut view.points[row - 1..=row + 1] {
                    [p.sky, p.block] = [s, b];
                }
            }
            [view.points[base].sky, view.points[base].block] = [sky, block];
            let s = if bright && s == 0 { sky } else { s };
            let b = if bright && sample == 0 { block } else { b };
            let expected = [(sky + 3 * s) * 4, (block + 3 * b) * 4];
            for corner in view.corners(cell, [8; 3], 1, true) {
                assert_eq!([corner.sky, corner.block], expected);
            }
        }
    }
}

// Same block and light field as tools/LightingReference.java. Solid blocks
// in the second row above the stair close one diagonal of the top plane.
fn stair(center: [i32; 3]) -> Scene {
    let mut scene = crate::sample::world();
    scene.cells.fill(crate::scene::Cell {
        state: 0,
        biome: 0,
        light: 0,
    });
    scene.states[2].lighting =
        crate::vanilla::resolve("minecraft:stone_brick_stairs", &Value::Null, &Value::Null);
    for y in -1..=2 {
        for z in -1..=1 {
            for x in -1..=1 {
                let p = [center[0] + x, center[1] + y, center[2] + z];
                let i = scene.index(p).unwrap();
                let c = &mut scene.cells[i];
                if matches!(
                    (x, y, z),
                    (-1, 1, 0) | (1, 0, -1) | (0, 1, -1) | (-1, 2, 0) | (0, 2, -1)
                ) {
                    c.state = 1;
                } else {
                    c.light = (((6 + 2 * x + 3 * y + z) << 4) | (7 - x - y + 2 * z)) as u8;
                    if p == center {
                        c.state = 2;
                    }
                }
            }
        }
    }
    scene
}

fn face(dir: usize, low: bool) -> Quad {
    let mut positions = CORNERS[dir];
    // FaceInfo's winding for this comparison is the reverse of our GPU quads.
    positions.swap(1, 3);
    for [x, y, _] in &mut positions {
        if low {
            *y *= 0.5;
        } else {
            *y = 0.5 + *y * 0.5;
            *x = 0.5 + *x * 0.5;
        }
    }
    Quad {
        positions,
        uvs: [[0.; 2]; 4],
        uv_scale: [16.; 2],
        texture: 0,
        face: dir,
        cull: (!low && dir != 4).then_some(dir),
        tint: -1,
        color: [255; 3],
        shade_direction: None,
        light_emission: 0,
        shade: true,
        ao: true,
    }
}

#[test]
fn partial_and_inset_stair_faces_match_client_across_section_edges() {
    // Brightness and packed sky/block coordinates captured from Java 26.4.1
    // BlockModelLighter with the two cuboids used by block/stairs.
    let expected: [[(u8, u8, u8); 4]; 6] = [
        [
            (255, 104, 100),
            (255, 100, 132),
            (255, 132, 116),
            (204, 124, 92),
        ],
        [
            (178, 154, 86),
            (229, 156, 110),
            (255, 168, 104),
            (204, 156, 80),
        ],
        [(122, 100, 72), (142, 82, 78), (163, 75, 84), (142, 88, 78)],
        [
            (204, 136, 136),
            (204, 112, 144),
            (204, 128, 136),
            (204, 152, 128),
        ],
        [
            (122, 88, 108),
            (137, 72, 108),
            (153, 96, 132),
            (153, 120, 124),
        ],
        [
            (153, 160, 104),
            (153, 136, 112),
            (122, 124, 88),
            (122, 148, 80),
        ],
    ];
    for center in [[8; 3], [15; 3], [16; 3]] {
        let scene = stair(center);
        let view = Neighborhood::new(&scene, center.map(|v| v & !15));
        let cell = halo_index(center.map(|v| v as usize & 15));
        for (index, samples) in expected.into_iter().enumerate() {
            let quad = face(index.max(1), index == 0);
            let vertices = view.shading(&quad, cell, center, [1.; 3], true);
            for (vertex, (rgb, sky, block)) in vertices.iter().zip(samples) {
                let unorm = |v| (f32::from(v) * 255. / 240.).round() as u8;
                assert_eq!(
                    *vertex,
                    Shading {
                        rgb: [rgb; 3],
                        sky: unorm(sky),
                        block: unorm(block)
                    },
                    "center {center:?} face {index}"
                );
            }
        }
    }
}

#[test]
fn mirrored_half_face_weights_and_cull_metadata_do_not_bias_midpoints() {
    let center = [8; 3];
    let scene = stair(center);
    let view = Neighborhood::new(&scene, [0; 3]);
    let shade = |q: &Quad| view.shading(q, halo_index([8; 3]), center, [1.; 3], true);
    let mut q = face(1, false);
    let east = shade(&q);
    q.cull = Some(4);
    assert_eq!(east, shade(&q));
    for p in &mut q.positions {
        p[0] -= 0.5;
    }
    let west = shade(&q);
    assert_eq!(east[0], west[3]);
    assert_eq!(east[1], west[2]);
    assert_ne!(west[0], west[3]);
}

#[test]
fn flat_face_samples_adjacent_light_without_inheriting_emissive_rendering() {
    let center = [8; 3];
    let mut scene = stair(center);
    let east = scene.index([9, 8, 8]).unwrap();
    scene.cells[east].state = 1;
    scene.states[1].lighting =
        crate::vanilla::resolve("minecraft:magma_block", &Value::Null, &Value::Null);
    let view = Neighborhood::new(&scene, [0; 3]);
    let mut q = face(5, false);
    q.ao = false;
    let cell = halo_index([8; 3]);
    let sample = view.points[cell + 1];
    assert_eq!([sample.sky, sample.block], [15, 15]);
    let flat = view.shading(&q, cell, center, [1.; 3], true);
    assert!(flat.iter().all(|v| [v.sky, v.block] == [8 * 17, 6 * 17]));
}

#[test]
fn flat_insets_emission_and_cardinal_override_use_resolved_state() {
    let center = [8; 3];
    let mut scene = stair(center);
    scene.cardinal = CardinalLighting::Nether;
    let mut q = face(4, false);
    q.ao = false;
    q.shade_direction = Some(0);
    q.light_emission = 4;
    let sample = |scene: &Scene, q: &Quad| {
        Neighborhood::new(scene, [0; 3]).shading(q, halo_index([8; 3]), center, [1.; 3], true)
    };
    let nether = sample(&scene, &q);
    assert_eq!(
        nether,
        [Shading {
            rgb: [229; 3],
            sky: 102,
            block: 119
        }; 4]
    );
    q.ao = true;
    q.light_emission = 10;
    scene.states[2].emit = 13;
    let lit = sample(&scene, &q);
    assert!(lit.iter().all(|v| v.sky == 170 && v.block == 221));
    scene.states[2].lighting.emissive = true;
    let lit = sample(&scene, &q);
    assert!(lit.iter().all(|v| v.sky == 255 && v.block == 255));
}
