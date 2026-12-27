//! Relight the dense scene directly. Only the outer scene bounds stop propagation.
use crate::scene::Scene;
use anyhow::{Result, ensure};

#[derive(Clone, Copy)]
struct Grid {
    width: usize,
    plane: usize,
    len: usize,
}

impl Grid {
    fn new(scene: &Scene) -> Self {
        let [width, _, depth] = scene.size;
        Self {
            width,
            plane: width * depth,
            len: scene.cells.len(),
        }
    }

    #[inline]
    fn neighbors(self, i: usize, mut visit: impl FnMut(usize, bool)) {
        if i >= self.plane {
            visit(i - self.plane, true);
        }
        if i + self.plane < self.len {
            visit(i + self.plane, false);
        }
        let xz = i % self.plane;
        if xz >= self.width {
            visit(i - self.width, false);
        }
        if xz + self.width < self.plane {
            visit(i + self.width, false);
        }
        let x = xz % self.width;
        if x > 0 {
            visit(i - 1, false);
        }
        if x + 1 < self.width {
            visit(i + 1, false);
        }
    }

    fn mark(self, scene: &Scene, i: usize, dirty: &mut [bool]) {
        let [x, y, z] = scene.origin;
        let p = [
            x + (i % self.width) as i32,
            y + (i / self.plane) as i32,
            z + (i % self.plane / self.width) as i32,
        ];
        scene.affected(p, false, dirty);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    Sky = 1,
    Block = 2,
}
use Channel::{Block, Sky};

impl Channel {
    fn read(self, scene: &Scene, i: usize) -> u8 {
        let light = scene.cells[i].light;
        match self {
            Sky => light >> 4,
            Block => light & 15,
        }
    }

    fn write(self, scene: &mut Scene, i: usize, value: u8) {
        let light = &mut scene.cells[i].light;
        *light = match self {
            Sky => (*light & 15) | (value << 4),
            Block => (*light & 240) | value,
        };
    }

    fn transmit(self, level: u8, filter: u8, down: bool) -> u8 {
        if self == Sky && down && level == 15 && filter == 0 {
            15
        } else {
            level.saturating_sub(filter.max(1))
        }
    }

    /// Best value supported by a local source or the current neighbors.
    fn supported(self, scene: &Scene, grid: Grid, i: usize) -> u8 {
        let state = &scene.states[scene.cells[i].state as usize];
        let mut best = match self {
            Sky if i + grid.plane >= grid.len && state.filter == 0 => 15,
            Sky => 0,
            Block => state.emit,
        };
        if state.filter < 15 && best < 15 {
            grid.neighbors(i, |j, _| {
                // Incoming light travels down from the cell above.
                let next = self.transmit(self.read(scene, j), state.filter, j == i + grid.plane);
                best = best.max(next);
            });
        }
        best
    }
}

/// Brightest first. A direct ray can extend the current bucket downwards.
#[derive(Default)]
struct Queue([Vec<usize>; 16]);

impl Queue {
    fn push(&mut self, i: usize, level: u8) {
        if level > 1 {
            self.0[level as usize].push(i);
        }
    }

    fn spread(
        &mut self,
        scene: &mut Scene,
        grid: Grid,
        channel: Channel,
        writable: impl Fn(usize) -> bool,
        mut increased: impl FnMut(&Scene, usize),
    ) {
        for level in (2..=15).rev() {
            while let Some(i) = self.0[level as usize].pop() {
                if channel.read(scene, i) != level {
                    continue;
                }
                grid.neighbors(i, |j, down| {
                    let old = channel.read(scene, j);
                    if old >= level || !writable(j) {
                        return;
                    }
                    let filter = scene.states[scene.cells[j].state as usize].filter;
                    let next = channel.transmit(level, filter, down);
                    if next > old {
                        channel.write(scene, j, next);
                        self.push(j, next);
                        increased(scene, j);
                    }
                });
            }
        }
    }
}

pub(super) fn rebuild(scene: &mut Scene) {
    build_channel(scene, Sky, &[]);
    build_channel(scene, Block, &[]);
}

/// Flags apply to full-height 16×16 columns. Saved channels are fixed boundary
/// conditions, never destinations, even when the other channel is missing.
pub(super) fn fill_missing(scene: &mut Scene, missing: &[(i32, i32, bool, bool)]) -> Result<()> {
    let grid = Grid::new(scene);
    let mut mask = vec![0u8; grid.plane];
    let [x0, _, z0] = scene.origin.map(|p| p / 16);
    let [nx, _, nz] = scene.size.map(|n| (n / 16) as i32);
    let mut channels = 0;
    for &(cx, cz, sky, block) in missing {
        ensure!(
            (x0..x0 + nx).contains(&cx) && (z0..z0 + nz).contains(&cz),
            "invalid light column"
        );
        let start = 16 * ((cx - x0) as usize + grid.width * (cz - z0) as usize);
        let flags = sky as u8 | ((block as u8) << 1);
        channels |= flags;
        for z in 0..16 {
            let row = start + z * grid.width;
            for slot in &mut mask[row..row + 16] {
                *slot |= flags;
            }
        }
    }
    for channel in [Sky, Block] {
        if channels & channel as u8 != 0 {
            build_channel(scene, channel, &mask);
        }
    }
    Ok(())
}

fn build_channel(scene: &mut Scene, channel: Channel, mask: &[u8]) {
    let grid = Grid::new(scene);
    let writable = |i: usize| mask.is_empty() || mask[i % grid.plane] & channel as u8 != 0;
    let mut queue = Queue::default();
    // Fill direct sun top-down without queueing the entire sky volume.
    for i in (0..grid.len).rev() {
        if !writable(i) {
            continue;
        }
        let state = &scene.states[scene.cells[i].state as usize];
        let value = match channel {
            Sky if state.filter == 0
                && (i + grid.plane >= grid.len || Sky.read(scene, i + grid.plane) == 15) =>
            {
                15
            }
            Sky => 0,
            Block => {
                queue.push(i, state.emit);
                state.emit
            }
        };
        channel.write(scene, i, value);
    }
    // Only dark cells beside sunlight or a stored boundary need to start a wave.
    if channel == Sky || !mask.is_empty() {
        for i in 0..grid.len {
            let old = channel.read(scene, i);
            if old >= 14 || !writable(i) {
                continue;
            }
            let next = channel.supported(scene, grid, i);
            if next > old {
                channel.write(scene, i, next);
                queue.push(i, next);
            }
        }
    }
    queue.spread(scene, grid, channel, writable, |_, _| {});
}

pub(super) fn repair(scene: &mut Scene, edits: &[(usize, u16)], dirty: &mut [bool]) {
    let grid = Grid::new(scene);
    for channel in [Sky, Block] {
        // Probe every edited site against the same previous light field.
        // A changed material in darkness often needs no light work at all.
        let mut changed = Vec::new();
        let (mut brighten, mut dim) = (false, false);
        for &(i, previous) in edits {
            let before = &scene.states[previous as usize];
            let after = &scene.states[scene.cells[i].state as usize];
            if before.filter != after.filter || (channel == Block && before.emit != after.emit) {
                let old = channel.read(scene, i);
                let next = channel.supported(scene, grid, i);
                if next != old {
                    brighten |= next > old;
                    dim |= next < old;
                    changed.push((i, old));
                }
            }
        }
        if changed.is_empty() {
            continue;
        }
        // Remove everything that could depend on an old path. A cell with
        // equal support from elsewhere is restored in the second pass.
        if dim {
            for &(i, _) in &changed {
                channel.write(scene, i, 0);
            }
            let mut head = 0;
            while head < changed.len() {
                let (i, old) = changed[head];
                head += 1;
                if old <= 1 {
                    continue;
                }
                grid.neighbors(i, |j, down| {
                    let value = channel.read(scene, j);
                    if value == 0 || value > old {
                        return;
                    }
                    let filter = scene.states[scene.cells[j].state as usize].filter;
                    if value <= channel.transmit(old, filter, down) {
                        changed.push((j, value));
                        channel.write(scene, j, 0);
                    }
                });
            }
        }
        // A pure decrease can only refill cleared cells. A pure increase
        // clears none. Only mixed batches need a membership bit per cell.
        let mut cleared = if dim && brighten {
            vec![0u64; grid.len.div_ceil(64)]
        } else {
            Vec::new()
        };
        let mut queue = Queue::default();
        for &(i, _) in &changed {
            if !cleared.is_empty() {
                cleared[i / 64] |= 1 << (i % 64);
            }
            let next = channel.supported(scene, grid, i);
            channel.write(scene, i, next);
            queue.push(i, next);
        }
        queue.spread(
            scene,
            grid,
            channel,
            |_| true,
            |scene, i| {
                if brighten && (cleared.is_empty() || cleared[i / 64] & (1 << (i % 64)) == 0) {
                    grid.mark(scene, i, dirty);
                }
            },
        );
        for (i, old) in changed {
            if old != channel.read(scene, i) {
                grid.mark(scene, i, dirty);
            }
        }
    }
}
