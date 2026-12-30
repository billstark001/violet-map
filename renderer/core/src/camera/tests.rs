use super::*;
use serde_json::{Value, json};

const SIZE: [u32; 2] = [960, 720];
const ASPECT: f64 = 4. / 3.;

fn north() -> Camera {
    Camera {
        eye: [0.; 3],
        target: [0., 0., -5.],
        up: None,
        fov: None,
        ortho_height: None,
    }
}

fn change(c: &Camera, json: Value) -> Result<Camera> {
    c.adjusted(&serde_json::from_value(json)?, ASPECT)
}

fn close(a: [f64; 3], b: [f64; 3]) {
    assert!(DVec3::from(a).distance(b.into()) < 1e-9, "{a:?} != {b:?}");
}

#[test]
fn pixel_ray_roundtrips_and_matches_renderer() -> Result<()> {
    for ortho_height in [None, Some(20.)] {
        let c = Camera {
            eye: [-78., 102., -61.],
            target: [-90., 64., -103.],
            up: Some([1., 2., 3.]),
            fov: None,
            ortho_height,
        };
        let view_proj = glam::Mat4::from_cols_array(&c.matrices(ASPECT)?[0]);
        let [forward, _, _] = c.basis()?.map(DVec3::from);
        for px in [[0., 0.], [479.5, 359.5], [959., 719.], [501.25, 100.5]] {
            let ray = c.ray(px, SIZE)?;
            let origin = DVec3::from(ray.origin);
            let dir = DVec3::from(ray.direction);
            assert!((dir.length() - 1.).abs() < 1e-12);
            if ortho_height.is_some() {
                close(ray.direction, forward.to_array());
                assert!((origin - DVec3::from(c.eye)).dot(forward).abs() < 1e-12);
            } else {
                close(ray.origin, c.eye);
            }
            assert!((dir.dot(forward) * ray.min - NEAR).abs() < 1e-12);
            assert!((dir.dot(forward) * ray.max - 500.).abs() < 1e-9);
            let p = origin + dir * 19.;
            close(
                c.project(p.to_array(), SIZE)?.unwrap(),
                [px[0], px[1], 19. * dir.dot(forward)],
            );
            let ndc = view_proj.project_point3(p.as_vec3()).as_dvec3();
            assert!(((1. + ndc.x) * 480. - 0.5 - px[0]).abs() < 0.002);
            assert!(((1. - ndc.y) * 360. - 0.5 - px[1]).abs() < 0.002);
        }
    }
    Ok(())
}

#[test]
fn pixel_and_depth_boundaries() -> Result<()> {
    let c = north();
    close(c.ray([479.5, 359.5], SIZE)?.direction, [0., 0., -1.]);
    let top_left = c.ray([0., 0.], SIZE)?;
    assert!(top_left.direction[0] < 0. && top_left.direction[1] > 0.);
    for px in [[-1., 1.], [0., 720.], [960., 0.], [f64::NAN, 0.]] {
        assert!(c.ray(px, SIZE).is_err());
    }
    assert!(c.ray([0., 0.], [1, 0]).is_err());
    assert!(c.project(c.target, [0, 1]).is_err());
    assert!(c.project([100., 0., -1.], SIZE)?.unwrap()[0] > 960.);
    for z in [1., -0.01, -501.] {
        assert!(c.project([0., 0., z], SIZE)?.is_none());
    }
    Ok(())
}

#[test]
fn walk_dolly_turn_and_orbit_have_distinct_origins() -> Result<()> {
    let down = change(&north(), json!({"lookAt":[0,-3,-4]}))?;
    let c = change(
        &down,
        json!({"move":{"forward":3,"right":-1,"up":2,"dolly":5}}),
    )?;
    close(c.eye, [-1., -1., -7.]);
    close(c.target, [-1., -4., -11.]);
    let east = change(&north(), json!({"turn":{"yaw":90}}))?;
    assert_eq!(east.eye, [0.; 3]);
    assert_eq!(east.target, [5., 0., 0.]);
    let top = change(&east, json!({"turn":{"pitch":-90}}))?;
    close(top.basis()?[0], [0., -1., 0.]);
    let level = change(&top, json!({"turn":{"yaw":-90,"pitch":90}}))?;
    close(level.target, north().target);
    let orbit = change(
        &north(),
        json!({"orbit":{"around":[0,0,5],"yaw":90,"pitch":30}}),
    )?;
    close(orbit.target, [0., 0., 5.]);
    close(orbit.eye, [5. * 30f64.to_radians().cos(), 2.5, 5.]);
    Ok(())
}

#[test]
fn turn_and_orbit_preserve_custom_roll() -> Result<()> {
    for up in [[1., 0., 0.], [1., 2., 3.]] {
        let c = Camera {
            eye: [31.5, 31.5, 31.5],
            target: [31.5, 31.5, 22.5],
            up: Some(up),
            ..north()
        };
        for op in ["turn", "orbit"] {
            let zero = change(&c, json!({op:{"yaw":0,"pitch":0}}))?;
            assert_eq!(zero.eye, c.eye);
            assert_eq!(zero.target, c.target);
            assert_eq!(zero.up, c.up);
            let east = change(&c, json!({op:{"yaw":90}}))?;
            close(east.up.unwrap(), [-up[2], up[1], up[0]]);
            let turned = change(&c, json!({op:{"yaw":37,"pitch":19}}))?;
            let restored = change(&turned, json!({op:{"yaw":-37,"pitch":-19}}))?;
            close(restored.eye, c.eye);
            close(restored.target, c.target);
            close(restored.up.unwrap(), up);
        }
    }
    Ok(())
}

#[test]
fn vertical_presets_share_screen_right_and_survive_roundtrips() -> Result<()> {
    for (direction, sign) in [("top", -1.), ("bottom", 1.)] {
        let c = change(
            &north(),
            json!({"orthoHeight":16,"focus":{"from":[31,33,31],"direction":direction}}),
        )?;
        let [forward, right, up] = c.basis()?;
        close(forward, [0., sign, 0.]);
        close(right, [1., 0., 0.]);
        close(up, [0., 0., sign]);
        for (op, pitch) in [("turn", -sign * 20.), ("orbit", sign * 20.)] {
            let turned = change(&c, json!({op:{"yaw":25,"pitch":pitch}}))?;
            let back = change(&turned, json!({op:{"yaw":-25,"pitch":-pitch}}))?;
            close(back.eye, c.eye);
            close(back.target, c.target);
            close(back.up.unwrap(), up);
        }
    }
    Ok(())
}

#[test]
fn projection_switch_zoom_and_failure_validation() -> Result<()> {
    let c = north();
    let unchanged = c.adjusted(&Motion::default(), ASPECT)?;
    assert_eq!(
        serde_json::to_value(&unchanged)?,
        json!({"eye":c.eye,"target":c.target})
    );
    let ortho = change(&c, json!({"orthoHeight":40,"zoom":2}))?;
    assert_eq!(ortho.ortho_height, Some(20.));
    let perspective = change(&ortho, json!({"fov":90,"zoom":2}))?;
    assert!(perspective.ortho_height.is_none());
    assert!((perspective.fov.unwrap() - 53.13010235415598).abs() < 1e-10);
    for invalid in [
        json!({"orthoHeight":10,"fov":80}),
        json!({"fov":180}),
        json!({"zoom":0}),
        json!({"turn":{"pitch":91}}),
        json!({"move":{"typo":1}}),
        json!({"orbit":{"around":[0,0,0]}}),
        json!({"turn":{},"orbit":{}}),
        json!({"lookAt":[0,0,0]}),
        json!({"focus":{"from":[0,0,0],"coverage":0}}),
        json!({"focus":{"from":[0,0,0],"direction":"top","elevation":80}}),
    ] {
        assert!(change(&c, invalid.clone()).is_err(), "{invalid}");
    }
    Ok(())
}

#[test]
fn focus_includes_all_eight_outer_corners() -> Result<()> {
    for ortho_height in [None, Some(48.)] {
        let source = Camera {
            ortho_height,
            ..north()
        };
        for direction in [
            "north",
            "east",
            "south",
            "west",
            "northWest",
            "southWest",
            "northEast",
            "southEast",
            "top",
            "bottom",
            "current",
        ] {
            let c = change(
                &source,
                json!({"focus":{"from":[-2,80,-21],"to":[-50,64,-9],"direction":direction,"coverage":0.75}}),
            )?;
            close(c.target, [-25.5, 72.5, -14.5]);
            let mut max: f64 = 0.;
            for x in [-50., -1.] {
                for y in [64., 81.] {
                    for z in [-21., -8.] {
                        let [px, py, _] = c.project([x, y, z], SIZE)?.unwrap();
                        max = max
                            .max((px - 479.5).abs() / 480.)
                            .max((py - 359.5).abs() / 360.);
                    }
                }
            }
            assert!((max - 0.75).abs() < 1e-9, "{direction} {max}");
        }
    }
    let c = change(
        &north(),
        json!({"focus":{"from":[-2,0,4],"direction":"north","elevation":30}}),
    )?;
    close(c.target, [-1.5, 0.5, 4.5]);
    close(c.basis()?[0], [0., -0.5, 30f64.to_radians().cos()]);
    Ok(())
}

#[test]
fn voxel_traversal_clips_and_handles_negative_direction() {
    let ray = Ray {
        origin: [1.5, -2.5, -0.5],
        direction: [-1., 0., 0.],
        min: 0.1,
        max: 3.5,
    };
    let cells = ray.voxels([-4, -3, -1], [4, 1, 1]).collect::<Vec<_>>();
    assert_eq!(
        cells,
        vec![
            ([-1, -3, -1], 1.5, [1, 0, 0]),
            ([-2, -3, -1], 2.5, [1, 0, 0])
        ]
    );
    assert_eq!(ray.voxels([-4, -4, -1], [4, 1, 1]).count(), 0);
    assert_eq!(ray.voxels([-4, -3, -1], [4, 0, 1]).count(), 0);
    assert_eq!(
        ray.voxels([1, -3, -1], [3, 1, 1]).next(),
        Some(([1, -3, -1], 0.1, [0; 3]))
    );
    let aligned = Ray {
        origin: [0., 0., 0.],
        min: 0.,
        ..ray
    };
    assert_eq!(
        aligned.voxels([-1, 0, 0], [1; 3]).next(),
        Some(([-1, 0, 0], 0., [1, 0, 0]))
    );
    assert_eq!(aligned.voxels([-1, -1, 0], [1; 3]).count(), 0);
}

#[test]
fn diagonal_voxel_traversal_skips_edge_only_contacts() {
    let s = 1. / 3f64.sqrt();
    let ray = Ray {
        origin: [-2., 2., -2.],
        direction: [s, -s, s],
        min: 0.1,
        max: 100.,
    };
    let hits = ray.voxels([-1; 3], [2; 3]).collect::<Vec<_>>();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0], ([-1, 0, -1], 1. / s, [-1, 0, 0]));
    assert_eq!(hits[1], ([0, -1, 0], 2. / s, [-1, 0, 0]));
}
#[test]
fn distant_target_is_inside_both_projections() {
    for ortho_height in [None, Some(384.)] {
        let c = Camera {
            eye: [384., 268.8, 576.],
            target: [0.; 3],
            up: None,
            fov: None,
            ortho_height,
        };
        let matrix = glam::Mat4::from_cols_array(&c.matrices(4. / 3.).unwrap()[0]);
        for y in [-192., 0., 192.] {
            let p = matrix.project_point3(glam::Vec3::new(0., y, 0.));
            assert!((0.0..1.0).contains(&p.z));
        }
    }
}
#[test]
fn overhead_and_invalid_camera() {
    let mut c = Camera {
        eye: [32., 67., 142.],
        target: [32., 22., 32.],
        up: None,
        fov: None,
        ortho_height: None,
    };
    c.eye = [32., 120., 32.];
    c.ortho_height = Some(80.);
    assert!(c.matrices(4. / 3.).is_ok());
    c.up = Some([0., 1., 0.]);
    assert!(c.matrices(4. / 3.).is_err());
    c.up = None;
    c.eye = c.target;
    assert!(c.matrices(4. / 3.).is_err());
}
