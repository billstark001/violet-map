//! A section keeps one solid batch (including alpha-tested faces) and one OIT batch.
use crate::{light::Lighting, scene::Scene};

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [u16; 3],
    pub texture: u16,
    pub color: [u8; 4],
    pub uv: [f32; 2],
    pub light: [u8; 2],
    pub flags: [u8; 2],
}

#[derive(Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
}

impl Mesh {
    pub fn index_count(&self) -> usize {
        self.vertices.len() / 4 * 6
    }
}

#[derive(Default)]
pub struct SectionMesh {
    pub opaque: Mesh,
    pub glass: Mesh,
    pub visibility: u64,
}

impl Scene {
    pub fn sections(&self) -> usize {
        self.cells.len() / 4096
    }
    pub fn origin_of(&self, id: usize) -> [i32; 3] {
        let [_, ny, nz] = self.size.map(|v| v / 16);
        let offsets = [id / ny / nz, id % ny, id / ny % nz];
        std::array::from_fn(|i| self.origin[i] + 16 * offsets[i] as i32)
    }
    pub fn mesh(&self, id: usize) -> SectionMesh {
        let origin = self.origin_of(id);
        // Dense snapshots have no section occupancy flags. Avoid constructing
        // the 18³ light neighborhood for air above terrain. Editable cells
        // and independent instances are checked on every rebuild.
        let [width, _, depth] = self.size;
        let first = self.index(origin).unwrap();
        let empty = (0..16).all(|y| {
            (0..16).all(|z| {
                let offset = first + (y * depth + z) * width;
                self.cells[offset..offset + 16].iter().all(|c| c.state == 0)
            })
        });
        if empty
            && !self.instances.iter().any(|instance| {
                (0..3).all(|i| (0.0..16.0).contains(&(instance.position[i] - origin[i] as f32)))
            })
        {
            return SectionMesh {
                visibility: crate::mesher::VISIBILITY_ALL,
                ..Default::default()
            };
        }
        crate::mesher::mesh(self, origin)
    }

    pub fn blocks(&self) -> usize {
        self.cells.iter().filter(|c| c.state != 0).count()
    }

    // Include diagonal AO, fluid corners, face culling and, for relit columns,
    // adjacent sections sampling the boundary of a changed light field.
    pub(crate) fn affected(&self, p: [i32; 3], column: bool, dirty: &mut [bool]) {
        let [x, y, z] = std::array::from_fn(|i| (p[i] - self.origin[i]) as usize);
        let [sx, sy, sz] = self.size;
        let range = |v: usize, limit: usize| v.saturating_sub(1) / 16..=(v + 1).min(limit - 1) / 16;
        let levels = if column {
            0..=sy / 16 - 1
        } else {
            range(y, sy)
        };
        for cx in range(x, sx) {
            for cz in range(z, sz) {
                let base = (cx * (sz / 16) + cz) * (sy / 16);
                for level in levels.clone() {
                    dirty[base + level] = true;
                }
            }
        }
    }

    /// The furthest AO query checks permeability two steps along a face
    /// normal and one step in a tangent. Lighting-only edits need no extra work.
    pub(crate) fn affected_permeability(&self, p: [i32; 3], dirty: &mut [bool]) {
        for axis in 0..3 {
            let shift = match (p[axis] - self.origin[axis]).rem_euclid(16) {
                1 => -1,
                14 => 1,
                _ => continue,
            };
            let mut edge = p;
            edge[axis] += shift;
            self.affected(edge, false, dirty);
        }
    }

    /// Validate the entire batch before mutating the first cell. Last write wins.
    pub fn set(&mut self, changes: &[[i32; 4]]) -> anyhow::Result<Vec<usize>> {
        let mut pending = std::collections::HashMap::new();
        for &[x, y, z, state] in changes {
            let p = [x, y, z];
            let i = self.check_edit(p, state)?;
            pending.insert(i, (p, state as u16));
        }
        let mut dirty = vec![false; self.sections()];
        let mut relight = Vec::new();
        let frame = self.states.iter().find_map(|s| s.conduit.as_deref());
        for (i, (p, id)) in pending {
            if self.cells[i].state == id {
                continue;
            }
            if self.relight != Lighting::Stored {
                relight.push((i, self.cells[i].state));
            }
            let old = &self.states[self.cells[i].state as usize];
            if old.lighting.light_permeable != self.states[id as usize].lighting.light_permeable {
                self.affected_permeability(p, &mut dirty);
            }
            if let Some(frame) = frame
                && frame.member(&old.name) != frame.member(&self.states[id as usize].name)
            {
                for q in crate::model::Conduit::frame(p) {
                    if self.states[self.block(q)].conduit.is_some() {
                        self.affected(q, false, &mut dirty);
                    }
                }
            }
            self.cells[i].state = id;
            self.affected(p, false, &mut dirty);
        }
        if !relight.is_empty() {
            self.relight_edits(&relight, &mut dirty);
        }
        Ok((0..dirty.len()).filter(|&i| dirty[i]).collect())
    }

    pub fn edit(&mut self, mode: &str, toggle: bool) -> anyhow::Result<Vec<usize>> {
        if mode == "view" {
            return Ok(vec![]);
        }
        let edits = if mode == "brush" {
            &self.brush
        } else {
            &self.patch
        };
        let mut dirty = vec![mode == "full"; self.sections()];
        let mut changes = Vec::new();
        for &[x, y, z, id] in edits {
            let p = [x, y, z];
            self.affected(p, mode == "column", &mut dirty);
            if toggle {
                let i = self.index(p).unwrap();
                changes.push([
                    x,
                    y,
                    z,
                    if self.cells[i].state == id as u16 {
                        self.initial[&i].into()
                    } else {
                        id
                    },
                ]);
            }
        }
        if toggle {
            for id in self.set(&changes)? {
                dirty[id] = true;
            }
        }
        Ok((0..dirty.len()).filter(|&i| dirty[i]).collect())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dense_empty_section_keeps_instances_and_detects_new_cells() {
        let mut world = crate::sample::world();
        for cell in &mut world.cells {
            cell.state = 0;
        }
        let mesh = world.mesh(0);
        assert_eq!(mesh.visibility, crate::mesher::VISIBILITY_ALL);
        assert_eq!(mesh.opaque.index_count(), 0);
        world.instances.push(crate::scene::Instance {
            position: [2., 4., 8.],
            layer: crate::scene::Layer::Opaque,
            quads: world.states[1].variants[0].quads.clone(),
            block: None,
        });
        assert_eq!(world.mesh(0).opaque.index_count(), 36);
        assert_eq!(world.mesh(1).opaque.index_count(), 0);
        let index = world.index([15, 31, 15]).unwrap();
        world.cells[index].state = 1;
        assert_eq!(world.mesh(1).opaque.index_count(), 36);
    }

    #[test]
    fn sample_mesh_geometry_visibility_and_vertex_brightness() {
        let world = crate::sample::world();
        assert_eq!(world.blocks(), 41079);
        let mut triangles = [0; 2];
        let mut tones = [0usize; 256];
        let mut masks = std::collections::BTreeMap::new();
        for s in 0..48 {
            let section = world.mesh(s);
            *masks.entry(section.visibility).or_insert(0) += 1;
            for (layer, mesh) in [section.opaque, section.glass].iter().enumerate() {
                triangles[layer] += mesh.index_count() / 3;
                for v in &mesh.vertices {
                    tones[v.color[0] as usize] += 1;
                }
            }
        }
        assert_eq!(triangles, [48568, 18240]);
        // The geometry is the original browser fixture. The histogram
        // includes the client's AO and directional brightness quantization.
        let colors: Vec<_> = tones
            .into_iter()
            .enumerate()
            .filter(|&(_, n)| n != 0)
            .collect();
        assert_eq!(
            colors,
            [
                (51, 28),
                (61, 30),
                (76, 3080),
                (81, 29),
                (91, 6728),
                (102, 6098),
                (122, 8027),
                (127, 17258),
                (153, 35632),
                (163, 1298),
                (204, 38032),
                (255, 17376)
            ]
        );
        assert_eq!(
            masks.into_iter().collect::<Vec<_>>(),
            [
                (31907614780, 4),
                (32998403840, 4),
                (34089189180, 4),
                (34089189246, 36)
            ]
        );
    }

    #[test]
    fn permeability_changes_reach_one_row_past_the_normal_halo() {
        let mut world = crate::sample::world();
        // The next section starts at x = 16. Light-permeable glass at
        // x = 17 has no effect on the previous section, but brick does.
        assert_eq!(world.set(&[[17, 8, 8, 2]]).unwrap(), [12]);
        assert_eq!(world.set(&[[17, 8, 8, 1]]).unwrap(), [0, 12]);
        assert_eq!(world.set(&[[14, 8, 8, 1]]).unwrap(), [0, 12]);
        assert_eq!(world.set(&[[13, 8, 8, 1]]).unwrap(), [0]);
    }

    #[test]
    fn changing_a_frame_diagonally_remeshes_the_owning_conduit() -> anyhow::Result<()> {
        use crate::{atlas::Atlas, light::Lighting, model::Conduit, scene::Scene};
        use serde_json::json;

        let mut doc = json!({
            "origin":[0,0,0],"size":[32,16,32],
            "camera":{"eye":[0,2,5],"target":[0,0,0]},
            "biomes":[{"grass":[0,1,0],"foliage":[0,1,0],"water":[0,0,1]}],
            "blockInfo":{"minecraft:water":{"fluid":{"texture":"test:water"}}},
            "palette":[
                {"name":"minecraft:air"},
                {"name":"minecraft:water"},
                {"name":"minecraft:conduit","properties":{"waterlogged":"true"}},
                {"name":"minecraft:prismarine"}
            ]
        });
        doc["bundle"] = crate::resources::builtin()?;
        let sprite = json!({"u0":0,"v0":0,"u1":1,"v1":1});
        for skin in ["base", "cage", "closed_eye", "open_eye"] {
            doc["atlas"][format!("minecraft:entity/conduit/{skin}")] = sprite.clone();
        }
        doc["atlas"]["test:water"] = sprite.clone();
        doc["atlas"]["__missing__"] = sprite;
        let mut world = Scene::build(
            &doc,
            &[1, 0, 0, 240].repeat(32 * 16 * 32),
            Atlas::empty(),
            Lighting::Stored,
        )?;
        let mut changes = vec![[15, 8, 15, 2]];
        changes.extend(Conduit::frame([15, 8, 15]).map(|[x, y, z]| [x, y, z, 3]));
        world.set(&changes)?;
        let frame = world.states[2].conduit.as_ref().unwrap();
        let eye = |n| frame.pose(n).unwrap().quads.last().unwrap().texture as u16;
        let (closed, open) = (eye(41), eye(42));
        let has = |s: &Scene, eye| s.mesh(0).opaque.vertices.iter().any(|v| v.texture == eye);
        assert!(has(&world, open));
        assert!(world.set(&[[17, 8, 17, 1]])?.contains(&0));
        assert!(has(&world, closed));
        assert!(!has(&world, open));
        Ok(())
    }

    #[test]
    fn set_unions_neighbors_and_clips_at_world_edges() {
        let mut world = crate::sample::world();
        assert_eq!(
            world.set(&[[63, 47, 63, 2], [0, 0, 0, 1]]).unwrap(),
            [0, 47]
        );
        let dirty = world.set(&[[15, 15, 15, 1], [16, 15, 15, 2]]).unwrap();
        assert_eq!(dirty, [0, 1, 3, 4, 12, 13, 15, 16]);
    }

    #[test]
    fn set_uses_final_value_and_skips_unchanged_blocks() {
        let mut world = crate::sample::world();
        assert!(world.set(&[]).unwrap().is_empty());
        let changes = [[0, 0, 0, 1], [63, 47, 63, 1], [0, 0, 0, 0], [63, 47, 63, 2]];
        assert_eq!(world.set(&changes).unwrap(), [47]);
        assert_eq!(world.block([0, 0, 0]), 0);
        assert_eq!(world.block([63, 47, 63]), 2);
        assert!(world.set(&changes).unwrap().is_empty());
    }

    #[test]
    fn invalid_set_never_commits_part_of_a_batch() {
        let mut world = crate::sample::world();
        let original = world.cells.clone();
        for bad in [[64, 0, 0, 1], [0, 48, 0, 2], [0, 0, 64, 0], [0, 0, 0, 3]] {
            assert!(world.set(&[[63, 47, 63, 1], bad, [0, 0, 0, 1]]).is_err());
            assert_eq!(world.cells, original);
        }
    }

    #[test]
    fn edits_toggle_and_rebuild_only_dependent_sections() {
        let mut world = crate::sample::world();
        let original = world.cells.clone();
        assert!(world.edit("view", true).unwrap().is_empty());
        assert_eq!(world.edit("full", false).unwrap().len(), 48);
        assert_eq!(world.cells, original);
        assert_eq!(world.edit("patch", true).unwrap(), [34]);
        assert_eq!(world.blocks(), 41078);
        assert_eq!(world.edit("column", true).unwrap(), [33, 34, 35]);
        assert_eq!(world.cells, original);
        assert_eq!(world.edit("brush", true).unwrap(), [21, 22, 33, 34]);
        assert_eq!(world.blocks(), 41047);
        world.edit("brush", true).unwrap();
        assert_eq!(world.cells, original);
    }
}
