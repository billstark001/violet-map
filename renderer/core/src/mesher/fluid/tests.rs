use super::*;

#[test]
fn flowing_top_uvs_agree_with_rotating_by_the_flow_angle() {
    // A step in either axis is a difference of two drops, in ninths.
    for x in -15..=15 {
        for z in -15..=15 {
            if x == 0 && z == 0 {
                continue;
            }
            let (dx, dz) = (x as f32 / 9., z as f32 / 9.);
            let angle = dz.atan2(dx) - std::f32::consts::FRAC_PI_2;
            let (s, c) = angle.sin_cos();
            for ([u, v], [x, _, z]) in flow_uv(dx, dz).into_iter().zip(CORNERS[1]) {
                let (x, z) = (x * 8. - 4., z * 8. - 4.);
                assert!((u - (8. + x * c + z * s)).abs() < 0.00001);
                assert!((v - (8. - x * s + z * c)).abs() < 0.00001);
            }
        }
    }
}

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
fn uniform_water_matches_the_full_stencil_across_a_section_edge() {
    let mut scene = crate::sample::liquids();
    let surface = |scene: &crate::scene::Scene, y: usize| {
        let view = Neighborhood::new(scene, [0; 3]);
        let xyz = [15, y, 8];
        let cell = crate::mesher::halo_index(xyz);
        let mut mesh = SectionMesh::default();
        view.emit_fluid(
            &mut mesh,
            cell,
            xyz.map(|n| n as f32),
            xyz.map(|n| n as i32),
            scene.states[1].fluid.as_ref().unwrap(),
        );
        mesh.glass.vertices
    };
    for cell in &mut scene.cells {
        cell.state = 1;
    }
    assert!(surface(&scene, 8).is_empty());
    for y in (0..16).rev() {
        let uniform = surface(&scene, y as usize);
        // At y = 0 the bottom face also borders air outside this fixture.
        assert_eq!(uniform.len(), if y == 0 { 12 } else { 8 });
        // A bubble column has an identical source but a different palette
        // key. This forces the general height and flow calculations.
        scene.set(&[[16, y, 9, 3]]).unwrap();
        let mixed = surface(&scene, y as usize);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&uniform),
            bytemuck::cast_slice::<_, u8>(&mixed)
        );
        if y < 15 {
            scene.set(&[[16, y, 9, 1], [16, y + 1, 9, 1]]).unwrap();
            let bank = surface(&scene, y as usize);
            assert!(bank[2].position[1] > uniform[2].position[1]);
            scene.set(&[[16, y + 1, 9, 0]]).unwrap();
        }
        let start = scene.index([0, y, 0]).unwrap();
        for cell in &mut scene.cells[start..start + scene.size[0] * scene.size[2]] {
            cell.state = 0;
        }
    }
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
fn fluid_bottom_uvs_follow_world_axes_and_brightness_rounds_per_face() {
    // FluidRenderer maps both horizontal surfaces by (x,z) and rounds
    // directional brightness. The two surfaces have opposite winding.
    let mut scene = crate::sample::liquids();
    scene.set(&[[15, 8, 8, 1]]).unwrap();
    let mesh = scene.mesh(0).glass;
    for (top, bottom) in mesh.vertices[..4]
        .iter()
        .zip(mesh.vertices[8..12].iter().rev())
    {
        assert_eq!(top.position[0], bottom.position[0]);
        assert_eq!(top.position[2], bottom.position[2]);
        assert_eq!(top.uv, bottom.uv);
    }
    assert_eq!(mesh.vertices[8].color[2], 128);
    scene.cardinal = crate::scene::CardinalLighting::Nether;
    let mesh = scene.mesh(0).glass;
    assert_eq!(
        [0, 8, 12, 28].map(|i| mesh.vertices[i].color[2]),
        [230, 230, 184, 138]
    );
}

#[test]
fn a_solid_rendering_roof_across_a_section_edge_hides_the_backward_surface() {
    let mut scene = crate::sample::liquids();
    // A pack may change the model without changing the state query used
    // by FluidState.shouldRenderBackwardUpFace.
    scene.states[6].lighting.solid_render = true;
    scene.states[6].occludes = true;
    scene.set(&[[15, 8, 8, 1]]).unwrap();
    for x in 14..=16 {
        for z in 7..=9 {
            scene.set(&[[x, 9, z, 6]]).unwrap();
        }
    }
    assert_eq!(scene.mesh(0).glass.index_count(), 10 * 6);
    scene.set(&[[16, 9, 9, 0]]).unwrap();
    assert_eq!(scene.mesh(0).glass.index_count(), 11 * 6);
}

#[test]
fn solid_corner_samples_can_allow_downhill_flow_over_a_section_edge() {
    let mut scene = crate::sample::liquids();
    scene.set(&[[15, 8, 8, 1], [16, 7, 8, 1]]).unwrap();
    let mut east = |state| {
        scene.set(&[[16, 8, 8, state]]).unwrap();
        let v = scene.mesh(0).glass.vertices[1];
        (v.position[1], v.texture, v.uv)
    };
    let air = east(0);
    let slab = east(6);
    assert!(air.0 < slab.0);
    assert_ne!(air.1, slab.1);
    for state in [12, 13] {
        // Cobweb and bamboo sapling count as solid for height averaging,
        // but the flowing sprite still points toward the lower water.
        assert_eq!(east(state), (slab.0, air.1, air.2));
    }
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
