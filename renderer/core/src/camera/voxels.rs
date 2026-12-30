use super::Ray;

// Account for the few rounding steps in a plane intersection without
// introducing a fixed spatial bias that can skip thin intervals.
fn tied(a: f64, b: f64) -> bool {
    (a - b).abs() <= 8. * f64::EPSILON * a.abs().max(1.)
}

impl Ray {
    /// Traverse a half-open box front to back. Return (cell, distance, entry
    /// normal). A clipped start inside a cell has no entry face. Cross all
    /// simultaneous planes together and prefer X, Y, Z in that order for
    /// the normal so that an exact edge hit has a stable adjacent cell.
    pub fn voxels(
        &self,
        origin: [i32; 3],
        size: [usize; 3],
    ) -> impl Iterator<Item = ([i32; 3], f64, [i32; 3])> + use<> {
        let Ray {
            origin: start,
            direction,
            min,
            max,
        } = *self;
        let low = origin.map(i64::from);
        let high: [i64; 3] = std::array::from_fn(|i| {
            low[i]
                .saturating_add(i64::try_from(size[i]).unwrap_or(i64::MAX))
                .min(i64::from(i32::MAX) + 1)
        });
        let mut t = min;
        let mut end = max;
        let mut step = [0; 3];
        for i in 0..3 {
            let d = direction[i];
            let lo = low[i] as f64;
            let hi = high[i] as f64;
            if d == 0. {
                if !(lo..hi).contains(&start[i]) {
                    end = f64::NEG_INFINITY;
                }
            } else {
                step[i] = if d > 0. { 1 } else { -1 };
                let a = (lo - start[i]) / d;
                let b = (hi - start[i]) / d;
                t = t.max(a.min(b));
                end = end.min(a.max(b));
            }
        }
        let crossing = move |i: usize, cell: i64| {
            let plane = cell + i64::from(step[i] > 0);
            (plane as f64 - start[i]) / direction[i]
        };
        let mut cell = [0i64; 3];
        let mut normal = [0; 3];
        let mut next = [f64::INFINITY; 3];
        if t.is_finite() && t < end {
            for i in 0..3 {
                let p = direction[i].mul_add(t, start[i]);
                cell[i] = p.floor() as i64;
                if step[i] != 0 {
                    let edge = p.round();
                    if tied(t, (edge - start[i]) / direction[i]) {
                        cell[i] = edge as i64 - i64::from(step[i] < 0);
                        if normal == [0; 3] {
                            normal[i] = -step[i];
                        }
                    }
                    next[i] = crossing(i, cell[i]);
                }
            }
        }
        std::iter::from_fn(move || {
            if !t.is_finite() || t >= end || (0..3).any(|i| !(low[i]..high[i]).contains(&cell[i])) {
                return None;
            }
            let hit = (cell.map(|n| n as i32), t, normal);
            t = next[0].min(next[1]).min(next[2]);
            normal = [0; 3];
            for i in 0..3 {
                if tied(t, next[i]) {
                    cell[i] += i64::from(step[i]);
                    if normal == [0; 3] {
                        normal[i] = -step[i];
                    }
                    // Recompute from the ray, avoiding accumulated error on
                    // long diagonal traversals.
                    next[i] = crossing(i, cell[i]);
                }
            }
            Some(hit)
        })
    }
}
