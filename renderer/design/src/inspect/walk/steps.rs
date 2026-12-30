//! Opt-in checks for each proposed A* edge. A tread's high point remains
//! the waypoint height, so adjoining legs share an unambiguous position.
use super::{CLEAR, Face, Options, Point, Walk, Waypoint, block, profile};
use crate::connections::Block;
use anyhow::{Result, ensure};
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Limits {
    max_step: f64,
    pub(super) min_clearance: f64,
    allow_jump: bool,
    width: i32,
}

impl Limits {
    fn offsets(self) -> std::ops::RangeInclusive<i32> {
        -((self.width - 1) / 2)..=self.width / 2
    }

    pub(super) fn parse(options: &Options) -> Result<Option<Self>> {
        if options.max_step.is_none()
            && options.min_clearance.is_none()
            && options.allow_jump.is_none()
            && options.width.is_none()
        {
            return Ok(None);
        }
        let limits = Self {
            max_step: options.max_step.unwrap_or(1.),
            min_clearance: options.min_clearance.unwrap_or(2.),
            allow_jump: options.allow_jump.unwrap_or(true),
            width: options.width.unwrap_or(1),
        };
        ensure!(
            (0.0..=1.0).contains(&limits.max_step),
            "expected maxStep between 0 and 1"
        );
        ensure!(
            limits.min_clearance.is_finite() && limits.min_clearance >= 2.,
            "expected finite minClearance >= 2"
        );
        ensure!(limits.width >= 1, "expected width >= 1");
        Ok(Some(limits))
    }
}

#[derive(Serialize)]
pub(super) struct Issue {
    problem: &'static str,
    at: [i64; 3],
    offset: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    rise: Option<f64>,
}

impl Issue {
    fn at(problem: &'static str, at: [i64; 3], offset: i32) -> Self {
        Self {
            problem,
            at,
            offset,
            rise: None,
        }
    }
}

/// A half-width corner cannot be used as a full-width low tread. An outer
/// stair has one high quadrant, an inner stair has three. Top stairs have a
/// flat walking surface. An unqualified vanilla stair defaults to north.
fn low_edge(state: &str, side: Face) -> bool {
    let block = Block::new(state);
    if block.custom() || !block.kind.ends_with("_stairs") || block.property("half") == Some("top") {
        return false;
    }
    let facing = Face::horizontal(block.property("facing").unwrap_or("north"));
    let Some(facing) = facing else { return false };
    match block.property("shape") {
        Some("inner_left" | "inner_right") => false,
        Some(shape @ ("outer_left" | "outer_right")) => {
            let [dx, _, dz] = facing.offset();
            let left = [dz, 0, -dx];
            side == facing.opposite()
                || if shape == "outer_left" {
                    side.opposite().offset() == left
                } else {
                    side.offset() == left
                }
        }
        _ => side == facing.opposite(),
    }
}

impl Walk<'_> {
    /// Locate the first obstruction in a column, including the unknown space
    /// outside the snapshot. For a top slab the lower half is still open.
    pub(super) fn headroom(
        &self,
        [x, b, z]: Point,
        foot: i64,
        required: f64,
    ) -> Result<Option<[i64; 3]>> {
        let top = foot as f64 / 2. + required;
        let mut y = i64::from(b) + 1;
        while (y as f64) < top {
            let at = [i64::from(x), y, i64::from(z)];
            let Some(state) = block(self.site, at)? else {
                return Ok(Some(at));
            };
            if profile(state) != CLEAR {
                let block = Block::new(state);
                if !block.custom()
                    && !block.waterlogged()
                    && block.kind.ends_with("_slab")
                    && block.property("type") == Some("top")
                    && y as f64 + 0.5 >= top
                {
                    return Ok(None);
                }
                return Ok(Some(at));
            }
            y += 1;
        }
        Ok(None)
    }

    /// An unavailable lane is a rejected move. A failed Site read must
    /// instead abort the query, including on script budget exhaustion.
    fn lane(
        &mut self,
        limits: Limits,
        p: Point,
        offset: i32,
        side: Face,
    ) -> Result<Result<Point, Issue>> {
        if offset == 0 {
            return Ok(Ok(p));
        }
        let [dx, _, dz] = side.offset();
        let [x, y, z] = p.map(i64::from);
        let at = [
            x + i64::from(offset * dz.abs()),
            y,
            z + i64::from(offset * dx.abs()),
        ];
        if let (Ok(x), Ok(z)) = (i32::try_from(at[0]), i32::try_from(at[2])) {
            let other = [x, p[1], z];
            if self.feet(other)? == self.heights[&p] {
                return Ok(Ok(other));
            }
            let foot = self.heights[&p].unwrap();
            if self.site.contains(other)
                && i64::from(profile(self.site.get(other)?)) == foot - 2 * y
                && let Some(blocked) = self.headroom(other, foot, limits.min_clearance)?
            {
                return Ok(Err(Issue::at("clearance", blocked, offset)));
            }
        }
        Ok(Err(Issue::at("width", at, offset)))
    }

    /// A snapped endpoint must have room for at least one orientation, even
    /// when the next requested point happens to snap to the same cell.
    pub(super) fn narrow(&mut self, limits: Limits, p: Point) -> Result<Option<Issue>> {
        let mut rejected = None;
        'axis: for side in [Face::North, Face::East] {
            for offset in limits.offsets() {
                if let Err(issue) = self.lane(limits, p, offset, side)? {
                    rejected = Some(issue);
                    continue 'axis;
                }
            }
            return Ok(None);
        }
        Ok(rejected)
    }

    /// Measure departure, boundary crossing and arrival separately. Query
    /// both ends of every parallel lane while searching, so a wider detour
    /// can win over a narrow shortcut. Even widths extend towards +X or +Z.
    pub(super) fn obstruction(
        &mut self,
        limits: Limits,
        p: Point,
        next: Point,
        side: Face,
    ) -> Result<Option<Issue>> {
        let from = self.heights[&p].unwrap();
        let to = self.heights[&next].unwrap();
        for offset in limits.offsets() {
            let a = match self.lane(limits, p, offset, side)? {
                Ok(p) => p,
                Err(issue) => return Ok(Some(issue)),
            };
            let b = match self.lane(limits, next, offset, side)? {
                Ok(p) => p,
                Err(issue) => return Ok(Some(issue)),
            };
            let exit = from - i64::from(low_edge(self.site.get(a)?, side));
            let entry = to - i64::from(low_edge(self.site.get(b)?, side.opposite()));
            for (rise, pos) in [(exit - from, a), (entry - exit, b), (to - entry, b)] {
                let rise = rise as f64 / 2.;
                let problem = if rise.abs() > limits.max_step {
                    "max_step"
                } else if rise > 0.5 && !limits.allow_jump {
                    "jump"
                } else {
                    continue;
                };
                return Ok(Some(Issue {
                    problem,
                    at: pos.map(i64::from),
                    offset,
                    rise: Some(rise),
                }));
            }
            // At the shared face the player still overlaps the lower cell.
            // Clearance at the highest point in each cell was checked by feet().
            let raised = exit.max(entry);
            if raised > from.min(to) {
                let lower = if from < to { a } else { b };
                if let Some(at) = self.headroom(lower, raised, 2.)? {
                    return Ok(Some(Issue::at("clearance", at, offset)));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn endpoint_issue(&mut self, limits: Limits, (x, y, z): Waypoint) -> Result<Issue> {
        let cell = y.floor() as i64;
        for below in [cell - 1, cell] {
            let at = [i64::from(x), below, i64::from(z)];
            let Some(state) = block(self.site, at)? else {
                continue;
            };
            let h = profile(state);
            let foot = 2 * below + i64::from(h);
            if h > 0 && foot.div_euclid(2) == cell {
                let p = [x, below as i32, z];
                if let Some(at) = self.headroom(p, foot, limits.min_clearance)? {
                    return Ok(Issue::at("clearance", at, 0));
                }
                if self.feet(p)?.is_some()
                    && let Some(issue) = self.narrow(limits, p)?
                {
                    return Ok(issue);
                }
                return Ok(Issue::at("foot_height", at, 0));
            }
        }
        Ok(Issue::at(
            "support",
            [i64::from(x), cell - 1, i64::from(z)],
            0,
        ))
    }

    /// Revisit just the outgoing edges of the closest reachable point for
    /// diagnostics. Avoid collecting rejection records for the whole search.
    pub(super) fn explain(
        &mut self,
        limits: Limits,
        p: Point,
        side: Face,
    ) -> Result<Option<Issue>> {
        let Some([x, b, z]) = side.step(p) else {
            return Ok(None);
        };
        let mut rejected = None;
        for step in [0, 1, -1] {
            let Some(y) = b.checked_add(step) else {
                continue;
            };
            let next = [x, y, z];
            if self.feet(next)?.is_some() {
                return self.obstruction(limits, p, next, side);
            }
            if self.site.contains(next) {
                let h = profile(self.site.get(next)?);
                if h > 0 {
                    let foot = i64::from(y) * 2 + i64::from(h);
                    rejected = Some(
                        if let Some(at) = self.headroom(next, foot, limits.min_clearance)? {
                            Issue::at("clearance", at, 0)
                        } else {
                            Issue::at("foot_height", next.map(i64::from), 0)
                        },
                    );
                }
            }
        }
        Ok(Some(rejected.unwrap_or_else(|| {
            Issue::at("support", [x.into(), b.into(), z.into()], 0)
        })))
    }
}
