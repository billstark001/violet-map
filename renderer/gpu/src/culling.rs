//! Conservative CPU frustum rejection. Bounds come from uploaded vertices,
//! including signs, rotated elements and quads overhanging the section.
use glam::{Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use violet_core::world::Mesh;

#[derive(Default, Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Cull {
    None,
    #[default]
    Frustum,
}

#[derive(Default, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawStats {
    pub batches: u32,
    pub triangles: u32,
    pub pass_triangles: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowStats>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowStats {
    pub size: u32,
    pub cached: bool,
    /// Additional triangles submitted to the light pass on this frame.
    pub triangles: u32,
}

#[derive(Default)]
pub struct Bounds {
    pub(crate) center: Vec3,
    pub(crate) half: Vec3,
}
impl Bounds {
    pub fn new(mesh: &Mesh, origin: Vec3) -> Self {
        let mut lo = [u16::MAX; 3];
        let mut hi = [0u16; 3];
        for v in &mesh.vertices {
            for a in 0..3 {
                lo[a] = lo[a].min(v.position[a]);
                hi[a] = hi[a].max(v.position[a]);
            }
        }
        let decode =
            |p: [u16; 3]| origin + (Vec3::from(p.map(f32::from)) / 65535. * 18. - Vec3::ONE);
        let (min, max) = (decode(lo), decode(hi));
        Self {
            center: (min + max) * 0.5,
            half: (max - min) * 0.5,
        }
    }
}

pub struct Frustum([Vec4; 6]);
impl Frustum {
    pub fn new(matrix: &[f32; 16]) -> Self {
        let m = Mat4::from_cols_array(matrix).transpose();
        let (x, y, z, w) = (m.x_axis, m.y_axis, m.z_axis, m.w_axis);
        // WGPU depth is 0 <= z <= w, unlike OpenGL's -w <= z <= w.
        Self([w + x, w - x, w + y, w - y, z, w - z])
    }
    pub fn visible(&self, b: &Bounds) -> bool {
        // Pad for matrix, origin and packed-coordinate rounding on the GPU.
        // Never drop an object crossing the near plane or touching a boundary.
        let epsilon = 0.001 + 16. * f32::EPSILON * b.center.abs().max_element();
        let extent = b.half + Vec3::splat(epsilon);
        for plane in self.0 {
            let n = plane.truncate();
            if n.dot(b.center) + plane.w + n.abs().dot(extent) < -epsilon {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_intersections_including_webgpu_near_plane() {
        let f = Frustum::new(&Mat4::IDENTITY.to_cols_array());
        let sees = |x, y, z| {
            f.visible(&Bounds {
                center: Vec3::new(x, y, z),
                half: Vec3::splat(0.25),
            })
        };
        assert!(sees(0., 0., -0.25) && sees(1.25, 0., 1.25));
        assert!(!sees(0., 0., -0.27) && !sees(0., 1.3, 0.5) && !sees(-1.4, 0., 0.5));
    }
}
