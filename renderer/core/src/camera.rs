use anyhow::{Result, ensure};
use glam::{DMat4, DVec3};
use serde::{Deserialize, Serialize};

mod motion;
mod voxels;
pub use motion::{Direction, Focus, Motion, Orbit, Translation, Turn};

const NEAR: f64 = 0.1;
const DEFAULT_FOV: f64 = 45.;

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Camera {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fov: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ortho_height: Option<f64>,
}

/// Distances along a unit direction, clipped to the camera frustum. In an
/// orthographic view each ray starts at its own point on the eye plane.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Ray {
    pub origin: [f64; 3],
    pub direction: [f64; 3],
    pub min: f64,
    pub max: f64,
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

    fn view(&self) -> Result<DMat4> {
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
        ensure!(view.is_finite(), "non-finite camera view");
        Ok(view)
    }

    fn projection(&self, aspect: f64) -> Result<(DMat4, f64)> {
        ensure!(
            aspect.is_finite() && aspect > 0.,
            "invalid camera aspect ratio"
        );
        // Keep the near-range projection stable. Automatic cameras for tall
        // snapshots can sit more than 500 blocks from the focus point.
        let far = (2.0 * DVec3::from(self.eye).distance(self.target.into())).max(500.);
        let proj = if let Some(height) = self.ortho_height {
            ensure!(
                height.is_finite() && height > 0. && self.fov.is_none(),
                "orthoHeight must be positive and excludes fov"
            );
            let h = height / 2.;
            DMat4::orthographic_rh(-h * aspect, h * aspect, -h, h, NEAR, far)
        } else {
            let fov = self.fov.unwrap_or(DEFAULT_FOV);
            ensure!(
                fov > 0. && fov < 180.,
                "expected vertical FOV in (0,180) degrees"
            );
            DMat4::perspective_rh(fov.to_radians(), aspect, NEAR, far)
        };
        ensure!(
            proj.is_finite() && proj.x_axis.x > 0. && proj.y_axis.y > 0.,
            "invalid camera projection"
        );
        Ok((proj, far))
    }

    pub fn matrices(&self, aspect: f64) -> Result<[[f32; 16]; 2]> {
        let view = self.view()?;
        let (proj, _) = self.projection(aspect)?;
        let m = (proj * view).as_mat4();
        let inv = proj.inverse().as_mat4();
        ensure!(m.is_finite() && inv.is_finite(), "non-finite camera matrix");
        Ok([m.to_cols_array(), inv.to_cols_array()])
    }

    /// Unit world directions for the center ray, screen right and screen up.
    pub fn basis(&self) -> Result<[[f64; 3]; 3]> {
        let v = self.view()?;
        Ok([-v.row(2), v.row(0), v.row(1)].map(|a| a.truncate().to_array()))
    }

    /// Top-left is pixel (0,0). Fractional indices address subpixel positions.
    pub fn ray(&self, pixel: [f64; 2], size: [u32; 2]) -> Result<Ray> {
        let [w, h] = size.map(f64::from);
        let [x, y] = pixel;
        ensure!(
            (-0.5..w - 0.5).contains(&x) && (-0.5..h - 0.5).contains(&y),
            "pixel outside image"
        );
        let (proj, far) = self.projection(w / h)?;
        let [forward, right, up] = self.basis()?.map(DVec3::from);
        let offset = right * ((2. * (x + 0.5) / w - 1.) / proj.x_axis.x)
            + up * ((1. - 2. * (y + 0.5) / h) / proj.y_axis.y);
        let eye = DVec3::from(self.eye);
        let (origin, vector) = if self.ortho_height.is_some() {
            (eye + offset, forward)
        } else {
            (eye, forward + offset)
        };
        let length = vector.length();
        ensure!(
            origin.is_finite() && length > 0. && (far * length).is_finite(),
            "invalid camera ray"
        );
        Ok(Ray {
            origin: origin.to_array(),
            direction: (vector / length).to_array(),
            min: NEAR * length,
            max: far * length,
        })
    }

    /// Inverse of ray: pixel x/y and forward depth. Retain off-screen x/y so
    /// callers can tell which way to pan, but reject points outside clip depth.
    pub fn project(&self, point: [f64; 3], size: [u32; 2]) -> Result<Option<[f64; 3]>> {
        let [w, h] = size.map(f64::from);
        let (proj, far) = self.projection(w / h)?;
        let local = self
            .view()?
            .transform_vector3(DVec3::from(point) - DVec3::from(self.eye));
        ensure!(local.is_finite(), "invalid world point");
        let depth = -local.z;
        if !(NEAR..=far).contains(&depth) {
            return Ok(None);
        }
        let ndc = proj.project_point3(local);
        let x = (1. + ndc.x) * w / 2. - 0.5;
        let y = (1. - ndc.y) * h / 2. - 0.5;
        ensure!(x.is_finite() && y.is_finite(), "non-finite screen position");
        Ok(Some([x, y, depth]))
    }
}

#[cfg(test)]
mod tests;
