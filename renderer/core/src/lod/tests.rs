use super::*;
use crate::{
    sample::world,
    scene::Fluid,
    top_map::{Approach, sample},
};
use serde_json::json;

fn palette() -> Palette {
    Palette::new(&json!({
        "atlasIndex": {"test:brick":{}, "test:glass":{}},
        "avgColors": {"test:brick":[0.8,0.72,0.59,1.], "test:glass":[0.17,0.51,0.66,0.42]}
    }))
}

fn digest<T: Copy + Into<u32>>(values: &[T]) -> u32 {
    values
        .iter()
        .fold(0x811c9dc5, |h, &v| (h ^ v.into()).wrapping_mul(0x01000193))
}

#[test]
fn tower_matches_browser_lod() {
    let scene = world();
    let mut colors = palette();
    // Numeric FNV-1a checksums of positions, colors, lights and indices from
    // meshLodChunk on the same two-color tower. Includes a ragged step grid.
    for (cx, cz, step, sky, expected) in [
        (
            0,
            0,
            1,
            true,
            [1717901833, 510866725, 3369723765, 1039115687],
        ),
        (
            1,
            3,
            2,
            true,
            [2934923777, 1897973189, 396464069, 3769358661],
        ),
        (
            2,
            2,
            3,
            true,
            [2918818121, 599079621, 2665879173, 2706906645],
        ),
        (0, 1, 4, true, [11833963, 2357353221, 1847943557, 122063317]),
        (
            3,
            0,
            8,
            false,
            [1436913685, 2233735829, 586390661, 1001351357],
        ),
        (
            1,
            2,
            16,
            false,
            [2822569637, 1544350721, 887656581, 1694160701],
        ),
    ] {
        let m = mesh(&scene, cx, cz, step, sky, &mut colors).unwrap();
        assert_eq!(
            [
                digest(&m.positions),
                digest(&m.colors),
                digest(&m.lights),
                digest(&m.indices)
            ],
            expected,
            "column {cx},{cz}, step {step}"
        );
    }
}

#[test]
fn dark_section_can_have_a_sunlit_top_at_the_section_boundary() -> anyhow::Result<()> {
    use crate::{
        mca::{Column, Section, air},
        stream::Stream,
    };
    let init = json!({"blockInfo":{"minecraft:stone":{"occludes":true, "filter":15}}});
    let mut stream = Stream::new(init.clone(), &[], &[])?;
    let mut palette = Palette::new(&init);
    let mut col = Column::default();
    col.sections.insert(
        -1,
        Section {
            states: vec![json!({"name":"minecraft:stone","properties":{}})],
            sky: vec![0; 2048],
            ..Default::default()
        },
    );
    col.sections.insert(
        0,
        Section {
            states: vec![air()],
            sky: vec![255; 2048],
            ..Default::default()
        },
    );
    stream.put_column("0,0", 0, 0, true, col, false)?;
    let scene = stream.prepare("0,0")?.unwrap();
    assert!(!scene.section_has_sky(-1));
    let ground = mesh(scene, 0, 0, 16, true, &mut palette).unwrap();
    assert_eq!(ground.max[1], 0.);
    // Unloaded columns must not expose the entire dark underground wall.
    assert_eq!(ground.indices.len(), 6);
    assert_eq!(&ground.lights[..2], &[255, 0]);
    Ok(())
}

#[test]
fn dark_sections_keep_sunlit_cliffs_and_overhangs() -> anyhow::Result<()> {
    use crate::{
        mca::{Column, Section, air},
        stream::Stream,
    };
    let init = json!({"blockInfo":{"minecraft:stone":{"occludes":true,"filter":15}}});
    let mut stream = Stream::new(init.clone(), &[], &[])?;
    let mut palette = Palette::new(&init);
    let column = |solid, lit_center| {
        let mut col = Column::default();
        for y in -1..=1 {
            let rock = solid && y >= 0;
            let mut sky = vec![if rock { 0 } else { 255 }; 2048];
            if lit_center && y == 0 {
                // Force a full scan. This buried light cannot reach any face.
                sky[1092] = 15;
            }
            col.sections.insert(
                y,
                Section {
                    states: vec![if rock {
                        json!({"name":"minecraft:stone"})
                    } else {
                        air()
                    }],
                    sky,
                    ..Default::default()
                },
            );
        }
        col
    };
    for (x, z) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        stream.put_column(&format!("{x},{z}"), x, z, true, column(false, false), false)?;
    }
    let mut render = |lit| -> anyhow::Result<_> {
        stream.put_column("0,0", 0, 0, true, column(true, lit), false)?;
        let scene = stream.prepare("0,0")?.unwrap();
        assert_eq!(scene.section_has_sky(0), lit);
        Ok(mesh(scene, 0, 0, 4, true, &mut palette).unwrap())
    };
    let actual = render(false)?;
    let reference = render(true)?;
    assert_eq!(actual.min[1], 0.);
    assert_eq!(actual.positions, reference.positions);
    assert_eq!(actual.lights, reference.lights);
    Ok(())
}

#[test]
fn stacked_water_has_no_submerged_bottom_faces_between_voxels() {
    let mut scene = crate::sample::liquids();
    scene
        .set(&[[3, 4, 3, 1], [3, 5, 3, 3], [3, 6, 3, 10]])
        .unwrap();
    let mut colors = palette();
    let m = mesh(&scene, 0, 0, 1, true, &mut colors).unwrap();
    // Three rings of side faces, one exposed bottom and one surface.
    assert_eq!(m.indices.len(), (4 * 3 + 2) * 6);
    scene.set(&[[3, 5, 3, 8]]).unwrap();
    let m = mesh(&scene, 0, 0, 1, true, &mut colors).unwrap();
    assert!(m.indices.len() > (4 * 3 + 2) * 6);
}

#[test]
fn partial_heights_neighbor_clipping_and_negative_y() {
    let mut scene = world();
    scene.origin = [-16, -16, -16];
    for cell in &mut scene.cells {
        cell.state = 0;
    }
    scene.states[1].name = "test:brick_slab".into();
    scene.states[1].properties = json!({"type":"top"});
    scene.states[2].fluid = Fluid::parse(
        "test:fluid",
        2,
        &json!({"texture":"test:glass", "tint":"none"}),
        &std::collections::HashMap::from([("test:glass".into(), 1)]),
    );
    scene.states[2].variants.clear();
    let mut colors = palette();
    assert!(mesh(&scene, -1, -1, 1, true, &mut colors).is_none());
    scene.set(&[[-1, -3, -1, 2], [0, -3, -1, 1]]).unwrap();
    let m = mesh(&scene, -1, -1, 1, true, &mut colors).unwrap();
    assert_eq!(m.min, [15., -3., 15.]);
    assert_eq!(m.max, [16., -3. + 6. / 9., 16.]);
    // The top slab across the chunk boundary covers the upper side of water.
    assert_eq!(m.indices.len(), 36);
    let last = &m.positions[m.positions.len() - 12..];
    let y = |v: f64| ((v + 2048.) / 4096. * 65535.).round() as u16;
    assert_eq!([last[1], last[7]], [y(-2.5), y(-3.)]);
}

#[test]
fn top_and_bottom_keep_nearest_surface_and_light() {
    let mut scene = world();
    for cell in &mut scene.cells {
        cell.state = 0;
    }
    scene
        .set(&[[1, 2, 1, 1], [1, 3, 1, 2], [1, 4, 1, 2], [2, 0, 1, 2]])
        .unwrap();
    let i = scene.index([1, 5, 1]).unwrap();
    scene.cells[i].light = 0x95;
    let i = scene.index([1, 1, 1]).unwrap();
    scene.cells[i].light = 0x17;
    let mut colors = palette();
    colors.prepare(&scene);
    let top = sample(&scene, &colors, 1, 1, Approach::Top).unwrap();
    assert_eq!((top.y, top.state, top.sky, top.block), (4, 2, 9, 5));
    let bottom = sample(&scene, &colors, 1, 1, Approach::Bottom).unwrap();
    assert_eq!(
        (bottom.y, bottom.state, bottom.sky, bottom.block),
        (2, 1, 1, 7)
    );
    assert_eq!(bottom.color, [0.8, 0.72, 0.59]);
    let glass = sample(&scene, &colors, 2, 1, Approach::Bottom).unwrap();
    assert_eq!([glass.sky, glass.block], [0, 0]);
    assert_eq!(glass.color, [0.17, 0.51, 0.66]);
    for i in 0..3 {
        let expected =
            bottom.color[i] * 0.58_f64.powi(2) + glass.color[i] * (1. - 0.58_f64.powi(2));
        assert!((top.color[i] - expected).abs() < 1e-12);
    }
    assert!(sample(&scene, &colors, 3, 1, Approach::Top).is_none());
}

#[test]
fn lod_and_maps_share_water_coverage_height_and_sprite_opacity() {
    let mut scene = crate::sample::liquids();
    let i = scene.index([1, 8, 1]).unwrap();
    for opacity in [0.25, 0.75] {
        let mut palette = Palette::new(&json!({
            "avgColors": {"test:block":[1,0,0,1], "test:water":[1,1,1,opacity]}
        }));
        // A red model and blue-tinted water make the exposed area directly
        // observable in both the opaque LOD and the projected map colors.
        let top = [1. - opacity, 0., opacity];
        let host = [1., 0., 0.];
        let water = [0., 0., 1.];
        let step = [1. - opacity * 0.5, 0., opacity * 0.5];
        for (state, height, up, down) in [
            (1, 8. / 9., water, water),  // ordinary water
            (2, 8. / 9., water, water),  // waterlogged light, level=7
            (3, 8. / 9., water, water),  // bubble column
            (4, 8. / 9., top, host),     // bottom slab
            (5, 1., host, top),          // top slab
            (6, 0.5, host, host),        // dry bottom slab
            (9, 8. / 9., water, water),  // seagrass
            (10, 3. / 9., water, water), // flowing water
            (11, 1., step, host),        // stair, half of tread above the waterline
        ] {
            scene.cells[i].state = state;
            let lod = mesh(&scene, 0, 0, 1, true, &mut palette).unwrap();
            assert_eq!(lod.max[1], (8. + height) as f32, "state {state}");
            assert_eq!(
                &lod.colors[..3],
                &up.map(|x: f64| (x * 255.).round() as u8),
                "state {state}"
            );
            for (view, color) in [(Approach::Top, up), (Approach::Bottom, down)] {
                let top = sample(&scene, &palette, 1, 1, view).unwrap();
                assert_eq!((top.state, top.y), (usize::from(state), 8));
                assert_eq!(top.color, color, "state {state} {view:?}");
            }
        }
    }
}
