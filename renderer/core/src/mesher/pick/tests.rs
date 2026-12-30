use super::*;
use crate::{sample, scene::Instance};

fn unpack(v: f32) -> f64 {
    f64::from(f32::from(super::super::output::pack_position(v)) / 65535. * 18. - 1.)
}

fn north(x: f64, y: f64) -> Ray {
    Ray {
        origin: [x, y, 66.],
        direction: [0., 0., -1.],
        min: 0.1,
        max: 500.,
    }
}

fn empty() -> Scene {
    let mut scene = sample::world();
    for cell in &mut scene.cells {
        cell.state = 0;
    }
    scene
}

#[test]
fn closest_distinct_owners_clip_and_reuse_sections() {
    let mut scene = empty();
    scene
        .set(&[[8, 3, 42, 2], [8, 3, 13, 1], [8, 3, 3, 1]])
        .unwrap();
    let mut picker = Picker::new(&scene, 0);
    let ray = north(8.5, 3.5);
    assert!(picker.hits(&ray, 0).is_empty());
    let hits = picker.hits(&ray, 1);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].at, Some([8, 3, 42]));
    assert_eq!(hits[0].point, [8.5, 3.5, 32. + unpack(11.)]);
    assert!(DVec3::from(hits[0].normal).distance(DVec3::Z) < 1e-12);
    assert!(hits[0].transparent);
    assert_eq!(picker.sections.len(), 2);
    assert_eq!(picker.opaque(&ray).unwrap().at, Some([8, 3, 13]));
    let hits = picker.hits(&ray, 8);
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[1].at, Some([8, 3, 13]));
    assert!(!hits[1].transparent);
    assert_eq!(hits[2].at, Some([8, 3, 3]));
    let clip = Ray {
        min: 23.5,
        max: 53.,
        ..ray
    };
    let hits = picker.hits(&clip, 8);
    assert_eq!(
        hits.len(),
        1,
        "do not return backfaces behind the near plane"
    );
    assert_eq!(hits[0].at, Some([8, 3, 13]));
    assert!(picker.hits(&north(32., 3.5), 1).is_empty());
}

#[test]
fn adjacent_sections_meet_at_the_exact_face_edge() {
    let mut scene = empty();
    scene.set(&[[15, 3, 55, 1], [16, 3, 55, 1]]).unwrap();
    let mut picker = Picker::new(&scene, 0);
    // The two faces belong to different vertex buffers. Even a pixel
    // exactly on their common edge must see the wall.
    for x in [16. - 1e-5, 16., 16. + 1e-5] {
        let hits = picker.hits(&north(x, 3.5), 1);
        assert_eq!(hits.len(), 1, "gap at {x}");
        if x != 16. {
            assert_eq!(hits[0].at, Some([x.floor() as i32, 3, 55]));
        }
    }
}

#[test]
fn full_face_batch_preserves_owners_even_when_gpu_merges() {
    let mut scene = empty();
    let edits: Vec<_> = (0..16)
        .flat_map(|x| (0..16).map(move |y| [x, y, 55, 1]))
        .collect();
    scene.set(&edits).unwrap();
    let mut picker = Picker::new(&scene, 0);
    for i in 0..80 {
        for j in 0..80 {
            let ray = north((i as f64 + 0.5) / 5., (j as f64 + 0.5) / 5.);
            assert_eq!(picker.hits(&ray, 1)[0].at, Some([i / 5, j / 5, 55]));
        }
    }
    // Only this section and the three possible overhangs at x/y = 16.
    assert_eq!(picker.sections.len(), 4);
}

#[test]
fn instance_overhang_crosses_a_negative_section_edge_and_honors_binding() {
    let mut scene = empty();
    scene.origin[0] = -16;
    scene.set(&[[-1, 2, 43, 1]]).unwrap();
    let mut quads = scene.states[1].variants[0].quads.clone();
    for quad in &mut quads {
        for p in &mut quad.positions {
            p[0] += 0.75;
        }
    }
    scene.instances.push(Instance {
        position: [-1., 2., 43.],
        layer: Layer::Opaque,
        quads,
        block: Some(1),
    });
    let ray = north(0.5, 2.5);
    let hit = |scene: &Scene| Picker::new(scene, 0).hits(&ray, 1);
    assert_eq!(hit(&scene)[0].at, Some([-1, 2, 43]));
    scene.set(&[[-1, 2, 43, 0]]).unwrap();
    assert!(hit(&scene).is_empty());
    scene.instances[0].block = None;
    assert_eq!(hit(&scene)[0].at, None);
}

#[test]
fn holes_cutout_threshold_and_animation_select_the_right_surface() {
    let mut scene = empty();
    scene.set(&[[8, 8, 32, 2], [8, 8, 28, 1]]).unwrap();
    let sprite = scene.states[2].variants[0].quads[0].texture as usize;
    scene.atlas.table[sprite] = [4., 2., 0., 0.];
    scene
        .atlas
        .table
        .extend([[0., 0., 1., 1.], [0., 0., 0.5, 1.]]);
    scene.atlas.pixels[7] = 0;
    let hit = |scene: &Scene, tick, x| Picker::new(scene, tick).hits(&north(x, 8.3), 1)[0].at;
    assert_eq!(hit(&scene, 0, 8.75), Some([8, 8, 28]));
    assert_eq!(hit(&scene, 0, 8.25), Some([8, 8, 32]));
    assert_eq!(hit(&scene, 1, 8.75), Some([8, 8, 32]));
    assert_eq!(hit(&scene, 2, 8.75), Some([8, 8, 28]));
    scene.atlas.pixels[7] = 127;
    assert_eq!(hit(&scene, 0, 8.75), Some([8, 8, 32]));
    scene.states[2].layer = Layer::Cutout;
    assert_eq!(hit(&scene, 0, 8.75), Some([8, 8, 28]));
    scene.atlas.pixels[7] = 128;
    assert_eq!(hit(&scene, 0, 8.75), Some([8, 8, 32]));
}

#[test]
fn slab_gap_and_sloping_water_use_actual_geometry() {
    let mut scene = sample::liquids();
    scene
        .set(&[[8, 2, 8, 6], [8, 2, 6, 5], [12, 2, 8, 1], [13, 2, 8, 1]])
        .unwrap();
    let mut picker = Picker::new(&scene, 0);
    assert_eq!(picker.hits(&north(8.5, 2.25), 1)[0].at, Some([8, 2, 8]));
    assert_eq!(picker.hits(&north(8.5, 2.75), 1)[0].at, Some([8, 2, 6]));
    let down = |x| Ray {
        origin: [x, 20., 8.5],
        direction: [0., -1., 0.],
        min: 0.1,
        max: 500.,
    };
    let top = DVec3::from(picker.hits(&down(8.5), 1)[0].point);
    assert!(top.distance(DVec3::new(8.5, unpack(2.5), 8.5)) < 1e-12);
    let hits = picker.hits(&down(12.25), 4);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].at, Some([12, 2, 8]));
    assert!(hits[0].transparent);
    assert!((2. ..3.).contains(&hits[0].point[1]));
    assert!(hits[0].normal[0] < 0.);
    assert!(hits[0].normal[1] > 0.9);
}

#[test]
fn opaque_only_can_find_a_step_under_water_in_the_same_cell() {
    let mut scene = sample::liquids();
    scene.set(&[[9, 2, 10, 11]]).unwrap();
    let mut picker = Picker::new(&scene, 0);
    let ray = Ray {
        origin: [9.5, 10., 10.75],
        direction: [0., -1., 0.],
        min: 0.1,
        max: 40.,
    };
    let hits = picker.hits(&ray, 8);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].transparent);
    let step = picker.opaque(&ray).unwrap();
    assert_eq!(hits[0].at, step.at);
    assert!(!step.transparent);
    assert_eq!(step.point, [9.5, unpack(2.5), 10.75]);
}

#[test]
fn oblique_center_rays_have_no_cracks_along_the_quad_diagonal() {
    let mut scene = empty();
    scene.set(&[[8, 5, 8, 1]]).unwrap();
    let mut picker = Picker::new(&scene, 0);
    let mut camera = scene.camera.clone();
    camera.target = [
        (unpack(8.) + unpack(9.)) / 2.,
        (unpack(5.) + unpack(6.)) / 2.,
        unpack(9.),
    ];
    for x in -50..=50 {
        camera.eye = [x as f64, 35.1, 80.];
        let ray = camera.ray([40., 40.], [81, 81]).unwrap();
        let hit = picker.opaque(&ray).unwrap();
        assert_eq!(hit.at, Some([8, 5, 8]));
        assert!((DVec3::from(hit.point) - DVec3::from(camera.target)).length() < 1e-8);
    }
}
