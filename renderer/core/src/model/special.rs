//! Static client model layers. State-dependent skins and transforms are
//! resolved once during palette baking, never in the per-cell mesher.
use super::{Baker, CachedVariant, Quad, Variant, matches_key, normal_dir, normalize};
use crate::scene::State;
use glam::DVec3;
use serde_json::Value;
use std::sync::Arc;

/// Only the two active poses are extra. The usual variant remains the shell.
pub(crate) struct Conduit {
    materials: Vec<String>,
    active: usize,
    hunting: usize,
    closed: Variant,
    open: Variant,
}

impl Conduit {
    pub(crate) fn member(&self, name: &str) -> bool {
        self.materials.iter().any(|m| m == name)
    }

    /// The union of three perpendicular 5×5 rings contains 42 positions.
    pub(crate) fn frame([x, y, z]: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
        (0i32..125).filter_map(move |index| {
            let i = index / 25 - 2;
            let j = index / 5 % 5 - 2;
            let k = index % 5 - 2;
            ((i == 0 || j == 0 || k == 0) && i.abs().max(j.abs()).max(k.abs()) == 2).then_some([
                x + i,
                y + j,
                z + k,
            ])
        })
    }

    pub(crate) fn count<'a>(&self, p: [i32; 3], at: impl Fn([i32; 3]) -> &'a State) -> usize {
        let [x, y, z] = p;
        for i in x - 1..=x + 1 {
            for j in y - 1..=y + 1 {
                for k in z - 1..=z + 1 {
                    if at([i, j, k])
                        .fluid
                        .as_ref()
                        .is_none_or(|f| f.kind.as_ref() != "minecraft:water")
                    {
                        return 0;
                    }
                }
            }
        }
        Self::frame(p).filter(|&q| self.member(&at(q).name)).count()
    }

    pub(crate) fn pose(&self, count: usize) -> Option<&Variant> {
        if count >= self.hunting {
            Some(&self.open)
        } else if count >= self.active {
            Some(&self.closed)
        } else {
            None
        }
    }
}

impl Baker<'_> {
    pub(crate) fn conduit(&mut self, state: &Value) -> Option<Box<Conduit>> {
        let name = state["name"].as_str()?;
        let parts = self.bundle["renderers"]["blocks"][name].as_array()?;
        let frame = parts.first()?.get("frame")?;
        let active = usize::try_from(frame["active"].as_u64()?).ok()?;
        let hunting = usize::try_from(frame["hunting"].as_u64()?).ok()?;
        if !self.bundle["blockstates"][name].is_null()
            && self.build(state).iter().any(|(_, q)| !q.is_empty())
        {
            return None;
        }
        let pose = |count| {
            let mut parts = vec![];
            self.attach_parts(state, &mut parts, count);
            parts.pop().map(|(_, q)| Variant {
                weight: 1,
                quads: q.to_vec(),
            })
        };
        Some(Box::new(Conduit {
            materials: frame["materials"]
                .as_array()?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            active,
            hunting,
            closed: pose(active)?,
            open: pose(hunting)?,
        }))
    }

    pub(super) fn attach_parts(
        &self,
        state: &Value,
        variants: &mut Vec<CachedVariant>,
        frame: usize,
    ) {
        let Some(name) = state["name"].as_str() else {
            return;
        };
        let Some(parts) = self.bundle["renderers"]["blocks"][name].as_array() else {
            return;
        };
        let properties = &state["properties"];
        let ordinary = !self.bundle["blockstates"][name].is_null()
            && variants.iter().any(|(_, q)| !q.is_empty());
        let mut extra = Vec::new();
        for part in parts {
            // Modern signs and beds have real, pack-defined block models.
            // Bell supports, lecterns and tables need an additional part.
            if ordinary && part["overlay"] != true {
                continue;
            }
            if part["minFrame"].as_u64().is_some_and(|n| n > frame as u64)
                || part["maxFrame"].as_u64().is_some_and(|n| n < frame as u64)
            {
                continue;
            }
            if let Some(when) = part["when"].as_str()
                && !matches_key(when, properties)
            {
                continue;
            }
            let (Some(model), Some(sprite)) = (part["model"].as_str(), part["texture"].as_str())
            else {
                continue;
            };
            let Some(texture) = self.textures.get(normalize(sprite).as_ref()).copied() else {
                continue;
            };
            let Some(rows) = self.bundle["models"][normalize(model).as_ref()]["quads"].as_array()
            else {
                continue;
            };
            let color = part["color"].as_u64().unwrap_or(0xffffff);
            let color = [16, 8, 0].map(|shift| (color >> shift) as u8);
            let angle = match part["rotation"].as_str() {
                Some("facing") => match properties["facing"].as_str() {
                    Some("west") => 90.,
                    Some("north") => 180.,
                    Some("east") => 270.,
                    _ => 0.,
                },
                Some("rotation") => {
                    let turn = properties["rotation"]
                        .as_str()
                        .and_then(|n| n.parse::<u8>().ok())
                        .unwrap_or(0);
                    f64::from(turn % 16) * 22.5
                }
                _ => 0.,
            };
            let (sin, cos) = angle.to_radians().sin_cos();
            for row in rows {
                if let Some(q) = quad(row, texture, color, sin, cos) {
                    extra.push(q);
                }
            }
        }
        if extra.is_empty() {
            return;
        }
        if !ordinary {
            variants.clear();
            variants.push((1, extra.into()));
        } else {
            // Preserve weighted block alternatives and shared model templates.
            for (_, quads) in variants {
                *quads = Arc::from_iter(quads.iter().chain(&extra).cloned());
            }
        }
    }
}

fn quad(row: &Value, texture: u32, color: [u8; 3], sin: f64, cos: f64) -> Option<Quad> {
    // One origin plus two adjacent corners of a parallelogram. The fourth
    // corner is implied in both block and normalized texture coordinates.
    let points: &[Value; 15] = row.as_array()?.as_slice().try_into().ok()?;
    let mut v = [[0.; 5]; 4];
    for (index, value) in points.iter().enumerate() {
        let n = i32::try_from(value.as_i64()?).ok()?;
        v[[0, 1, 3][index / 5]][index % 5] = f64::from(n) / 65536.;
    }
    v[2] = std::array::from_fn(|j| v[1][j] + v[3][j] - v[0][j]);
    let positions = v.map(|[x, y, z, _, _]| {
        let (x, z) = (x - 0.5, z - 0.5);
        DVec3::new(0.5 + cos * x - sin * z, y, 0.5 + sin * x + cos * z)
    });
    Some(Quad {
        face: normal_dir(&positions),
        positions: positions.map(|p| p.as_vec3().to_array()),
        uvs: v.map(|[_, _, _, u, w]| [u as f32, w as f32]),
        uv_scale: [1.; 2],
        texture,
        cull: None,
        tint: -1,
        color,
        shade: true,
        shade_direction: None,
        light_emission: 0,
        ao: false,
    })
}
