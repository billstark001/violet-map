use anyhow::{Result, ensure};
use glam::{DMat4, DVec3};
use serde::Deserialize;

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Camera {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub up: Option<[f64; 3]>,
    pub fov: Option<f64>,
    pub ortho_height: Option<f64>,
}

impl Camera {
    pub fn rotated(&self, angle: f64) -> Self {
        let (sin, cos) = (angle - 0.6).sin_cos();
        let x = self.eye[0] - self.target[0];
        let z = self.eye[2] - self.target[2];
        Self {
            eye: [
                self.target[0] + x * cos + z * sin,
                self.eye[1],
                self.target[2] + z * cos - x * sin,
            ],
            ..self.clone()
        }
    }

    pub fn matrices(&self, aspect: f64) -> Result<[[f32; 16]; 2]> {
        let eye = DVec3::from(self.eye);
        let target = DVec3::from(self.target);
        let direction = (target - eye)
            .try_normalize()
            .ok_or_else(|| anyhow::anyhow!("invalid eye/target"))?;
        // A straight-down view needs an up vector in the XZ plane.
        let up = self.up.map(DVec3::from).unwrap_or_else(|| {
            if direction.y.abs() > 0.9999 {
                -DVec3::Z
            } else {
                DVec3::Y
            }
        });
        ensure!(
            direction.cross(up).try_normalize().is_some(),
            "up must be nonzero and not parallel to view"
        );
        let view = DMat4::look_at_rh(eye, target, up.normalize());
        ensure!(
            aspect.is_finite() && aspect > 0.,
            "invalid camera aspect ratio"
        );
        // Keep the near-range projection stable. Automatic cameras for tall
        // snapshots can sit more than 500 blocks from the focus point.
        let far = (2.0 * eye.distance(target)).max(500.);
        let proj = if let Some(height) = self.ortho_height {
            ensure!(
                height > 0. && self.fov.is_none(),
                "orthoHeight must be positive and excludes fov"
            );
            let h = height / 2.;
            DMat4::orthographic_rh(-h * aspect, h * aspect, -h, h, 0.1, far)
        } else {
            let fov = self.fov.unwrap_or(45.);
            ensure!(
                fov > 0. && fov < 180.,
                "expected vertical FOV in (0,180) degrees"
            );
            DMat4::perspective_rh(fov.to_radians(), aspect, 0.1, far)
        };
        let m = (proj * view).as_mat4();
        let inv = proj.inverse().as_mat4();
        ensure!(m.is_finite() && inv.is_finite(), "non-finite camera matrix");
        Ok([m.to_cols_array(), inv.to_cols_array()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
