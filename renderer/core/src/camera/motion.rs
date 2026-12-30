use super::{Camera, DEFAULT_FOV, NEAR};
use anyhow::{Context, Result, ensure};
use glam::DVec3;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Motion {
    #[serde(rename = "move", skip_serializing_if = "Option::is_none")]
    pub translation: Option<Translation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_at: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orbit: Option<Orbit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fov: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ortho_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<Focus>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Translation {
    pub forward: f64,
    pub right: f64,
    pub up: f64,
    pub dolly: f64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Turn {
    pub yaw: f64,
    pub pitch: f64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Orbit {
    pub around: Option<[f64; 3]>,
    pub yaw: f64,
    pub pitch: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Focus {
    pub from: [i32; 3],
    pub to: Option<[i32; 3]>,
    #[serde(default)]
    pub direction: Direction,
    pub elevation: Option<f64>,
    pub coverage: Option<f64>,
}

/// Compass names describe where the observer stands relative to the box.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    #[default]
    Current,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
    NorthWest,
    Top,
    Bottom,
}

// At a pole, screen right still records heading. This also lets yaw rotate
// the image while looking straight down, without perturbing the center ray.
fn heading(forward: DVec3, right: DVec3) -> DVec3 {
    let horizontal = forward.with_y(0.);
    if horizontal.length_squared() > 1e-24 {
        horizontal.normalize()
    } else {
        DVec3::Y.cross(right).try_normalize().unwrap_or(-DVec3::Z)
    }
}

fn aim(horizontal: DVec3, pitch: f64) -> Result<(DVec3, DVec3)> {
    ensure!(
        (-90.0..=90.0).contains(&pitch),
        "resulting pitch must be in [-90,90] degrees"
    );
    let (sin, cos) = pitch.to_radians().sin_cos();
    let forward = if pitch.abs() == 90. {
        DVec3::Y * pitch.signum()
    } else {
        horizontal * cos + DVec3::Y * sin
    };
    let up = horizontal.cross(DVec3::Y).cross(forward);
    Ok((forward, up))
}

fn rotated(forward: DVec3, right: DVec3, yaw: f64, pitch: f64) -> Result<(DVec3, DVec3)> {
    ensure!(yaw.is_finite(), "invalid yaw");
    let level = heading(forward, right);
    // Exact quarter turns keep grid-aligned rays on the intended side of
    // an integer block boundary.
    let (sin, cos) = match yaw.rem_euclid(360.) {
        0. => (0., 1.),
        90. => (1., 0.),
        180. => (0., -1.),
        270. => (-1., 0.),
        angle => angle.to_radians().sin_cos(),
    };
    let horizontal = level * cos + level.cross(DVec3::Y) * sin;
    let old_pitch = forward.y.atan2(forward.with_y(0.).length()).to_degrees();
    let angle = old_pitch + pitch;
    // A return trip to a pole may land a few ulps beyond it.
    let angle = if (angle.abs() - 90.).abs() <= 1e-10 {
        90. * angle.signum()
    } else {
        angle
    };
    aim(horizontal, angle)
}

// Carry the supplied up vector in the local, unrolled frame. Preserve both
// its roll and any component along the sight line (look_at permits either).
fn carry_up(source: [DVec3; 3], forward: DVec3, level_up: DVec3) -> [f64; 3] {
    let [old_forward, old_right, guide] = source;
    let right = heading(old_forward, old_right).cross(DVec3::Y);
    let up = right.cross(old_forward);
    let next = forward.cross(level_up) * guide.dot(right)
        + level_up * guide.dot(up)
        + forward * guide.dot(old_forward);
    next.to_array()
}

impl Focus {
    fn orientation(&self, camera: &Camera) -> Result<(DVec3, DVec3)> {
        use Direction::*;
        let [forward, right, up] = camera.basis()?.map(DVec3::from);
        let toward = match self.direction {
            Current if self.elevation.is_none() => return Ok((forward, up)),
            Current => heading(forward, right),
            North => DVec3::Z,
            NorthEast => DVec3::Z - DVec3::X,
            East => -DVec3::X,
            SouthEast => -DVec3::Z - DVec3::X,
            South => -DVec3::Z,
            SouthWest => -DVec3::Z + DVec3::X,
            West => DVec3::X,
            NorthWest => DVec3::Z + DVec3::X,
            Top | Bottom => {
                ensure!(self.elevation.is_none(), "top and bottom exclude elevation");
                return Ok(if matches!(self.direction, Top) {
                    (-DVec3::Y, -DVec3::Z)
                } else {
                    (DVec3::Y, DVec3::Z)
                });
            }
        };
        let default = if matches!(
            self.direction,
            NorthEast | SouthEast | SouthWest | NorthWest
        ) {
            35.
        } else {
            0.
        };
        aim(toward.normalize(), -self.elevation.unwrap_or(default))
    }

    fn fit(&self, camera: &mut Camera, aspect: f64) -> Result<()> {
        let coverage = self.coverage.unwrap_or(0.8);
        ensure!(coverage > 0. && coverage <= 1., "coverage must be in (0,1]");
        let a = DVec3::from(self.from.map(f64::from));
        let b = DVec3::from(self.to.unwrap_or(self.from).map(f64::from));
        // Block endpoints are inclusive, so even one block spans a unit cube.
        let center = (a + b + DVec3::ONE) * 0.5;
        let half = ((a - b).abs() + DVec3::ONE) * 0.5;
        let (forward, up) = self.orientation(camera)?;
        let right = forward.cross(up);
        let (proj, _) = camera.projection(aspect)?;
        let mut distance: f64 = 0.;
        let mut height: f64 = 0.;
        for x in [-half.x, half.x] {
            for y in [-half.y, half.y] {
                for z in [-half.z, half.z] {
                    let corner = DVec3::new(x, y, z);
                    let depth = corner.dot(forward);
                    let extent =
                        (corner.dot(right).abs() / aspect).max(corner.dot(up).abs()) / coverage;
                    // Each perspective corner must fit at its own depth. Also
                    // stay in front of the nearest face at extreme wide angles.
                    if camera.ortho_height.is_some() {
                        distance = distance.max(1. - depth);
                        height = height.max(2. * extent);
                    } else {
                        distance = distance.max((extent * proj.y_axis.y).max(NEAR * 2.) - depth);
                    }
                }
            }
        }
        if camera.ortho_height.is_some() {
            camera.ortho_height = Some(height);
        }
        camera.eye = (center - forward * distance).to_array();
        camera.target = center.to_array();
        camera.up = Some(up.to_array());
        Ok(())
    }
}

impl Camera {
    /// Construct a new pose without changing the source camera or scene.
    pub fn adjusted(&self, motion: &Motion, aspect: f64) -> Result<Self> {
        let mut c = self.clone();
        let actions = [
            motion.turn.is_some(),
            motion.look_at.is_some(),
            motion.orbit.is_some(),
            motion.focus.is_some(),
        ];
        ensure!(
            actions.into_iter().filter(|&a| a).count() <= 1,
            "choose one of turn, lookAt, orbit or focus"
        );
        ensure!(
            motion.focus.is_none() || motion.translation.is_none(),
            "focus sets the eye and excludes move"
        );
        if motion.fov.is_some() || motion.ortho_height.is_some() {
            c.fov = motion.fov;
            c.ortho_height = motion.ortho_height;
        }
        c.projection(aspect)?;
        if let Some(zoom) = motion.zoom {
            ensure!(zoom.is_finite() && zoom > 0., "zoom must be positive");
            if let Some(h) = &mut c.ortho_height {
                ensure!(
                    motion.focus.is_none(),
                    "orthographic focus sets the scale, use coverage instead of zoom"
                );
                *h /= zoom;
            } else {
                let half = c.fov.unwrap_or(DEFAULT_FOV).to_radians() * 0.5;
                c.fov = Some(2. * (half.tan() / zoom).atan().to_degrees());
            }
        }
        let [forward, right, screen_up] = c.basis()?.map(DVec3::from);
        let source = [forward, right, c.up.map(DVec3::from).unwrap_or(screen_up)];
        let mut eye = DVec3::from(c.eye);
        let mut target = DVec3::from(c.target);
        if let Some(step) = &motion.translation {
            let level = heading(forward, right);
            let delta = level * step.forward
                + level.cross(DVec3::Y) * step.right
                + DVec3::Y * step.up
                + forward * step.dolly;
            eye += delta;
            target += delta;
            c.eye = eye.to_array();
            c.target = target.to_array();
        }
        if let Some(turn) = &motion.turn
            && (turn.yaw % 360. != 0. || turn.pitch != 0.)
        {
            let (direction, up) = rotated(forward, right, turn.yaw, turn.pitch)?;
            c.target = (eye + direction * eye.distance(target)).to_array();
            c.up = Some(carry_up(source, direction, up));
        } else if let Some(point) = motion.look_at {
            c.target = point;
            c.up = None;
        } else if let Some(orbit) = &motion.orbit {
            let pivot = orbit.around.map(DVec3::from).unwrap_or(target);
            if pivot != target || orbit.yaw % 360. != 0. || orbit.pitch != 0. {
                let radius = pivot - eye;
                let sight = radius
                    .try_normalize()
                    .context("orbit center coincides with eye")?;
                let (direction, up) = rotated(sight, right, orbit.yaw, -orbit.pitch)?;
                c.eye = (pivot - direction * radius.length()).to_array();
                c.target = pivot.to_array();
                c.up = Some(carry_up(source, direction, up));
            }
        } else if let Some(focus) = &motion.focus {
            focus.fit(&mut c, aspect)?;
        }
        c.matrices(aspect)?;
        Ok(c)
    }
}
