//! Scene-wide propagation and independent light channels for streamed columns.
use crate::scene::Scene;
mod world;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lighting {
    /// Use the save's lighting, filling only missing channels on load.
    Stored,
    /// Reproduce the original JS fallback, one 16×16 column at a time.
    Column,
    /// Propagate across all loaded columns, including after edits.
    World,
}

fn propagate(levels: &mut [u8], filter: &[u8], sky: bool, queue: &mut Vec<usize>) {
    let mut head = 0;
    while head < queue.len() {
        let i = queue[head];
        head += 1;
        let l = levels[i];
        if l <= 1 {
            continue;
        }
        let mut visit = |j: usize, down: bool| {
            let f = filter[j];
            let next = if sky && down && l == 15 && f == 0 {
                15
            } else {
                l.saturating_sub(f.max(1))
            };
            if next > levels[j] {
                levels[j] = next;
                queue.push(j);
            }
        };
        if i >= 256 {
            visit(i - 256, true);
        }
        if i + 256 < filter.len() {
            visit(i + 256, false);
        }
        if i & 240 != 0 {
            visit(i - 16, false);
        }
        if i & 240 != 240 {
            visit(i + 16, false);
        }
        if i & 15 != 0 {
            visit(i - 1, false);
        }
        if i & 15 != 15 {
            visit(i + 1, false);
        }
    }
    queue.clear()
}

impl Scene {
    pub(crate) fn initialize_lighting(
        &mut self,
        missing: &[(i32, i32, bool, bool)],
    ) -> anyhow::Result<()> {
        match self.relight {
            Lighting::Stored if !missing.is_empty() => world::fill_missing(self, missing)?,
            Lighting::Stored => {}
            Lighting::World => world::rebuild(self),
            Lighting::Column => {
                for x in 0..self.size[0] / 16 {
                    for z in 0..self.size[2] / 16 {
                        self.light_column(
                            self.origin[0] / 16 + x as i32,
                            self.origin[2] / 16 + z as i32,
                            true,
                            true,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn relight_edits(&mut self, edits: &[(usize, u16)], dirty: &mut [bool]) {
        match self.relight {
            Lighting::Stored => {}
            Lighting::World => world::repair(self, edits, dirty),
            Lighting::Column => {
                let [sx, _, sz] = self.size;
                let columns: std::collections::BTreeSet<_> = edits
                    .iter()
                    .map(|&(i, _)| (i % sx / 16, i / sx % sz / 16))
                    .collect();
                for (x, z) in columns {
                    self.update_lighting(
                        self.origin[0] / 16 + x as i32,
                        self.origin[2] / 16 + z as i32,
                        true,
                        true,
                        dirty,
                    );
                }
            }
        }
    }

    pub(crate) fn light_column(&mut self, cx: i32, cz: i32, sky: bool, block: bool) {
        self.update_lighting(cx, cz, sky, block, &mut [])
    }
    fn update_lighting(&mut self, cx: i32, cz: i32, sky: bool, block: bool, dirty: &mut [bool]) {
        let base = self.index([cx * 16, self.origin[1], cz * 16]).unwrap();
        let [sx, sy, sz] = self.size;
        let count = sy * 256;
        let offset = |i: usize| base + (i & 15) + sx * ((i >> 4 & 15) + sz * (i >> 8));
        // For live edits, invalidate only the sections sampling a changed light.
        // Snapshot a single 16x16 column, not the whole world.
        let old: Vec<_> = if dirty.is_empty() {
            Vec::new()
        } else {
            (0..count).map(|i| self.cells[offset(i)].light).collect()
        };
        let mut filter = Vec::with_capacity(count);
        let mut levels = vec![0u8; count];
        let mut queue = Vec::with_capacity(count);
        for (i, level) in levels.iter_mut().enumerate() {
            let state = &self.states[self.cells[offset(i)].state as usize];
            filter.push(state.filter);
            if block && state.emit != 0 {
                *level = state.emit;
                queue.push(i);
            }
        }
        if block {
            propagate(&mut levels, &filter, false, &mut queue);
            for (i, l) in levels.iter().enumerate() {
                let t = &mut self.cells[offset(i)].light;
                *t = (*t & 240) | l;
            }
        }
        if sky {
            levels.fill(0);
            for col in 0..256 {
                for y in (0..sy).rev() {
                    let i = y * 256 + col;
                    if filter[i] > 0 {
                        break;
                    }
                    levels[i] = 15;
                    queue.push(i);
                }
            }
            propagate(&mut levels, &filter, true, &mut queue);
            for (i, l) in levels.iter().enumerate() {
                let t = &mut self.cells[offset(i)].light;
                *t = (*t & 15) | (l << 4);
            }
        }
        for (i, previous) in old.into_iter().enumerate() {
            if previous != self.cells[offset(i)].light {
                let p = [
                    cx * 16 + (i & 15) as i32,
                    self.origin[1] + (i >> 8) as i32,
                    cz * 16 + ((i >> 4) & 15) as i32,
                ];
                self.affected(p, false, dirty);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank(fill: u16) -> Scene {
        let mut scene = crate::sample::world();
        scene.relight = Lighting::World;
        scene.states[2].emit = 15;
        for cell in &mut scene.cells {
            cell.state = fill;
        }
        scene
    }

    // Compare both nibbles of every cell and the precise section invalidation
    // set. Rebuilding here also gives the next edit a known-good starting state.
    fn check_edit(scene: &mut Scene, edits: &[[i32; 4]]) -> Vec<usize> {
        let before = scene.cells.clone();
        let dirty = scene.set(edits).unwrap();
        let incremental = scene.cells.clone();
        scene.initialize_lighting(&[]).unwrap();
        let [sx, _, sz] = scene.size;
        let [x, y, z] = scene.origin;
        let mut expected = vec![false; scene.sections()];
        for (i, cell) in scene.cells.iter().enumerate() {
            assert_eq!(*cell, incremental[i], "at index {i} after {edits:?}");
            if *cell != before[i] {
                let p = [
                    x + (i % sx) as i32,
                    y + (i / sx / sz) as i32,
                    z + (i / sx % sz) as i32,
                ];
                scene.affected(p, false, &mut expected);
                if scene.states[before[i].state as usize]
                    .lighting
                    .light_permeable
                    != scene.states[cell.state as usize].lighting.light_permeable
                {
                    scene.affected_permeability(p, &mut expected);
                }
            }
        }
        let expected: Vec<_> = (0..expected.len()).filter(|&i| expected[i]).collect();
        assert_eq!(dirty, expected);
        dirty
    }

    #[test]
    fn lamps_cross_columns_and_survive_loss_of_an_alternate_source() {
        let mut s = blank(0);
        s.initialize_lighting(&[]).unwrap();
        check_edit(&mut s, &[[12, 12, 12, 2]]);
        assert_eq!(s.light([16, 12, 12]), [15, 11]);
        assert_eq!(s.light([16, 16, 16]), [15, 3]);
        check_edit(&mut s, &[[15, 12, 12, 1]]);
        assert_eq!(s.light([16, 12, 12]), [15, 9]);
        check_edit(&mut s, &[[15, 12, 12, 0], [14, 12, 12, 2]]);
        let dirty = check_edit(&mut s, &[[12, 12, 12, 0]]);
        assert!(!dirty.contains(&12));
        assert_eq!(s.light([16, 12, 12]), [15, 13]);
        check_edit(&mut s, &[[14, 12, 12, 0]]);
        assert_eq!(s.light([16, 12, 12]), [15, 0]);
        check_edit(&mut s, &[[63, 12, 0, 2], [8, 12, 63, 2]]);
        assert_eq!(s.light([0, 12, 1]), [15, 0]);
        assert_eq!(s.light([8, 13, 0]), [15, 0]);
    }

    #[test]
    fn sealed_columns_match_the_original_js_fallback() {
        let mut s = crate::sample::world();
        s.states[2].emit = 12;
        s.states[2].filter = 3;
        for (i, cell) in s.cells.iter_mut().enumerate() {
            if i % 16 == 0 || i / 64 % 16 == 0 {
                cell.state = 1;
            }
        }
        s.relight = Lighting::Column;
        s.initialize_lighting(&[]).unwrap();
        let reference = s.cells.clone();
        s.relight = Lighting::World;
        s.initialize_lighting(&[]).unwrap();
        for (i, cell) in s.cells.iter().enumerate() {
            assert_eq!(*cell, reference[i], "at index {i}");
        }
    }

    #[test]
    fn sunlight_in_a_deep_shaft_reaches_the_neighboring_tunnel() {
        let mut s = blank(1);
        s.origin = [-16, -32, -16];
        for y in -32..16 {
            let i = s.index([-1, y, -1]).unwrap();
            s.cells[i].state = 0;
        }
        for x in 0..6 {
            let i = s.index([x, -30, -1]).unwrap();
            s.cells[i].state = 0;
        }
        s.initialize_lighting(&[]).unwrap();
        assert_eq!(s.light([-1, -32, -1]), [15, 0]);
        assert_eq!(s.light([5, -30, -1]), [9, 0]);
        let dirty = check_edit(&mut s, &[[-1, 10, -1, 1]]);
        assert!(dirty.contains(&12));
        assert_eq!(s.light([5, -30, -1]), [0, 0]);
        check_edit(&mut s, &[[-1, 10, -1, 0]]);
        assert_eq!(s.light([5, -30, -1]), [9, 0]);
    }

    #[test]
    fn missing_channels_use_fixed_neighbors_without_overwriting_saved_light() {
        let mut s = blank(0);
        s.origin = [-16, 0, 0];
        s.relight = Lighting::Stored;
        for (i, cell) in s.cells.iter_mut().enumerate() {
            cell.light = 0x31;
            cell.state = u16::from(i >= 4096);
        }
        let source = s.index([-1, 0, 4]).unwrap();
        s.cells[source].light = 0x8e;
        s.initialize_lighting(&[(0, 0, false, true)]).unwrap();
        assert_eq!(s.light([0, 0, 4]), [3, 13]);
        s.initialize_lighting(&[(0, 0, true, false)]).unwrap();
        assert_eq!(s.light([0, 0, 4]), [7, 13]);
        assert_eq!(s.light([-1, 0, 4]), [8, 14]);
        assert_eq!(s.light([16, 0, 4]), [3, 1]);
        assert!(s.initialize_lighting(&[(i32::MAX, 0, true, true)]).is_err());
    }

    #[test]
    fn batched_filtered_emitter_edits_match_full_rebuilds() {
        let mut s = blank(0);
        s.states[2].filter = 3;
        s.states[2].emit = 12;
        s.initialize_lighting(&[]).unwrap();
        let mut seed = 123_u32;
        let mut draw = |limit| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) % limit) as i32
        };
        for _ in 0..8 {
            let edits: Vec<_> = (0..48)
                .map(|_| [13 + draw(6), draw(48), 13 + draw(6), draw(3)])
                .collect();
            check_edit(&mut s, &edits);
        }
    }

    #[test]
    fn falloff_filter_and_column_boundary() {
        let mut l = [0; 512];
        let mut f = [0; 512];
        l[15] = 15;
        f[14] = 3;
        propagate(&mut l, &f, false, &mut vec![15]);
        assert_eq!([l[14], l[16], l[31], l[271]], [12, 0, 14, 14]);
        l.fill(0);
        l[256] = 15;
        propagate(&mut l, &f, true, &mut vec![256]);
        assert_eq!([l[0], l[1]], [15, 14]);
    }
    #[test]
    fn edit_rebuilds_neighbors_that_sample_the_new_light() {
        let mut scene = crate::sample::world();
        // Start with no emitters and preserve sky while changing a lamp.
        scene.relight = Lighting::Column;
        scene.states[2].emit = 15;
        for cell in &mut scene.cells {
            cell.state = 0;
        }
        let dirty = scene.set(&[[12, 12, 12, 2]]).unwrap();
        assert_eq!(scene.light([15, 12, 12]), [15, 12]);
        assert_eq!(scene.light([16, 12, 12]), [15, 0]);
        // x=12 is outside the adjacent section's AO halo, but its light
        // reaches x=15 and can be sampled from x=16.
        assert!(dirty.contains(&12));
        assert!(dirty.len() < scene.sections());
        assert!(scene.set(&[[12, 12, 12, 2]]).unwrap().is_empty());
        assert_eq!(scene.set(&[[12, 12, 12, 0]]).unwrap(), dirty);
        assert_eq!(scene.light([15, 12, 12]), [15, 0]);
    }

    #[test]
    fn one_missing_channel_preserves_the_other() {
        let mut s = crate::sample::world();
        let i = s.index([1, 1, 1]).unwrap();
        s.cells[i].light = 0x87;
        s.light_column(0, 0, true, false);
        assert_eq!(s.cells[i].light, 0xf7);
        s.light_column(0, 0, false, true);
        assert_eq!(s.cells[i].light, 0xf0);
    }
}
