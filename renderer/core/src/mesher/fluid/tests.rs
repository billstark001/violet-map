use super::*;

#[test]
fn solid_and_empty_cells_have_different_corner_weights() {
    let mut h = [0.; 9];
    h[4] = SOURCE_HEIGHT;
    let isolated = SOURCE_HEIGHT * 10. / 12.;
    assert_eq!(corners(h), [isolated; 4]);
    // No cardinal water links this otherwise full diagonal to the cell.
    h[0] = 1.;
    assert_eq!(corners(h), [isolated; 4]);
    h[1] = SOURCE_HEIGHT;
    assert_eq!(corners(h)[0], 1.);
    h.fill(-1.);
    h[4] = 1. / 9.;
    assert_eq!(corners(h), [1. / 9.; 4]);
}

#[test]
fn ordinary_water_and_hosted_sources_have_identical_geometry_and_tints() {
    let mut scene = crate::sample::liquids();
    let position = [8, 8, 8];
    let index = scene.index(position).unwrap();
    let mut mesh = |state| {
        scene.cells[index].state = state;
        scene.mesh(0).glass
    };
    let expected = mesh(1);
    // Both windings at the air interface and sides, one bottom.
    assert_eq!(expected.index_count(), 11 * 6);
    assert_eq!(expected.vertices[0].color, [0, 0, 255, 255]);
    for state in [2, 3, 9] {
        let actual = mesh(state);
        assert_eq!(actual.vertices.len(), expected.vertices.len());
        for (v, other) in actual.vertices.iter().zip(&expected.vertices) {
            assert_eq!(v.position, other.position);
            assert_eq!(v.color, other.color);
            assert_eq!(v.texture, other.texture);
        }
    }
    assert!(mesh(10).vertices[0].position[1] < expected.vertices[0].position[1]);
}

#[test]
fn slab_boundary_coverage_and_channel_wise_light() {
    let mut scene = crate::sample::liquids();
    for (y, light) in [(7, 0x8c), (8, 0x65), (9, 0xa3)] {
        let i = scene.index([8, y, 8]).unwrap();
        scene.cells[i].light = light;
    }
    let i = scene.index([8, 8, 8]).unwrap();
    scene.cells[i].state = 1;
    let mesh = scene.mesh(0);
    assert_eq!(mesh.glass.vertices[0].light, [170, 85]);
    assert_eq!(mesh.glass.vertices[8].light, [136, 204]);
    scene.cells[i].state = 4;
    let mesh = scene.mesh(0);
    assert_eq!(scene.states[4].cover, [16, 0, 8, 8, 8, 8]);
    assert_eq!(mesh.opaque.index_count(), 36);
    assert_eq!(mesh.glass.index_count(), 10 * 6);
    assert!(
        mesh.glass
            .vertices
            .iter()
            .all(|v| f32::from(v.position[1]) * 18. / 65535. - 1. >= 8.499)
    );
    scene.cells[i].state = 5;
    assert_eq!(scene.states[5].cover, [0, 16, 0, 0, 0, 0]);
    assert_eq!(scene.mesh(0).glass.index_count(), 9 * 6);
}

#[test]
fn shared_boundary_uses_fluid_identity_and_overlay_material() {
    let mut scene = crate::sample::liquids();
    scene.set(&[[15, 8, 8, 1], [16, 8, 8, 2]]).unwrap();
    assert_eq!(scene.mesh(0).glass.index_count(), 9 * 6);
    assert_eq!(scene.mesh(1).glass.index_count(), 9 * 6);
    scene.set(&[[16, 8, 8, 8]]).unwrap();
    // Two fluids sharing the same sprite must not suppress one another.
    assert_eq!(scene.mesh(0).glass.index_count(), 11 * 6);
    scene.set(&[[16, 8, 8, 7]]).unwrap();
    let mesh = scene.mesh(0);
    assert_eq!(mesh.glass.index_count(), 10 * 6);
    assert_eq!(mesh.glass.vertices.last().unwrap().texture, 3);
    scene.set(&[[16, 8, 8, 10]]).unwrap();
    // A lower neighbor of the same type rotates the top sprite.
    assert_eq!(scene.mesh(0).glass.vertices[0].texture, 2);
}

#[test]
fn biome_blend_uses_four_quarts_at_negative_chunk_edges() {
    let mut scene = crate::sample::liquids();
    scene.origin = [-16, 0, -16];
    let water = scene.states[1].fluid.as_ref().unwrap();
    let mut red = scene.biomes[0];
    red.water = [1., 0., 0.];
    scene.biomes.push(red);
    for z in -16..0 {
        for x in 0..16 {
            let i = scene.index([x, 8, z]).unwrap();
            scene.cells[i].biome = 1;
        }
    }
    for x in -3..3 {
        let r = ((x as f32 + 3.) / 5.).clamp(0., 1.);
        let actual = scene.fluid_tint(water, [x, 8, -7]);
        assert!((actual[0] - r).abs() < 1e-6 && (actual[2] + r - 1.).abs() < 1e-6);
    }
    // Missing columns must not introduce a plains-colored stripe.
    scene.biome_neighbors = 1 << 4;
    assert_eq!(scene.fluid_tint(water, [-1, 8, -7]), [0., 0., 1.]);
}
