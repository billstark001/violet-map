//! Cardinal walking routes with half-block floors and one-block jumps.
//! Nodes identify supporting blocks. Heights are measured in half blocks
//! internally so negative slab heights and whole-cell requests remain exact.
use super::Site;
use crate::{Point, connections::Face};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};

mod steps;
#[cfg(test)]
mod tests;
use steps::Limits;

pub type Waypoint = (i32, f64, i32);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub points: Vec<Waypoint>,
    pub radius: i32,
    pub min_y: Option<i32>,
    pub max_y: Option<i32>,
    pub path: bool,
    pub max_step: Option<f64>,
    pub min_clearance: Option<f64>,
    pub allow_jump: Option<bool>,
    pub width: Option<i32>,
}

fn valid_height(y: f64) -> bool {
    y.is_finite()
        && (2. * y).fract() == 0.
        && (i32::MIN as f64..=i32::MAX as f64).contains(&y.floor())
}

/// Parse the CLI's absolute X,Y,Z foot coordinate. Whole Y means the foot
/// cell (including a slab in that cell), half Y names a specific elevation.
pub fn coordinate(raw: &str) -> Result<Waypoint> {
    let mut fields = raw.split(',').map(str::trim);
    let x = fields.next().context("missing X")?.parse()?;
    let y = fields.next().context("missing Y")?.parse()?;
    let z = fields.next().context("missing Z")?.parse()?;
    ensure!(
        fields.next().is_none() && valid_height(y),
        "expected x,y,z with integral x,z and whole or half y"
    );
    Ok((x, y, z))
}

pub(super) fn validate(points: &[Waypoint]) -> Result<()> {
    ensure!(points.len() >= 2, "supply at least two points");
    ensure!(
        points.iter().all(|&(_, y, _)| valid_height(y)),
        "expected whole or half foot heights"
    );
    Ok(())
}

const OBSTACLE: i8 = -1;
pub(super) const CLEAR: i8 = 0;
const HALF: i8 = 1;
const FULL: i8 = 2;

/// Approximate collision height in half blocks. Obstacles block passage but
/// cannot support a player. Stairs use the high edge, thin decor is passable.
pub(super) fn profile(state: &str) -> i8 {
    let block = crate::connections::Block::new(state);
    let kind = block.kind;
    if block.waterlogged() || block.lantern_fixture() {
        return OBSTACLE;
    }
    if block.custom() {
        return FULL;
    }
    match kind {
        "water" | "lava" | "bubble_column" | "powder_snow" | "magma_block" | "cactus"
        | "sweet_berry_bush" | "wither_rose" | "cobweb" | "fire" | "soul_fire" | "campfire"
        | "soul_campfire" | "pointed_dripstone" | "iron_bars" | "lightning_rod" | "bamboo"
        | "stonecutter" | "end_rod" | "nether_portal" | "end_portal" | "end_gateway"
        | "water_cauldron" | "lava_cauldron" | "seagrass" | "tall_seagrass" | "kelp"
        | "kelp_plant" | "chain" | "flower_pot" | "barrier" => OBSTACLE,
        "air" | "cave_air" | "void_air" | "short_grass" | "tall_grass" | "fern" | "large_fern"
        | "dead_bush" | "dandelion" | "poppy" | "azure_bluet" | "cornflower" | "oxeye_daisy"
        | "sunflower" | "lilac" | "rose_bush" | "peony" | "sugar_cane" | "torch" | "wall_torch"
        | "redstone_wire" | "tripwire" | "rail" | "grass" | "firefly_bush" | "wildflowers"
        | "pink_petals" | "leaf_litter" | "vine" | "ladder" | "light" | "wheat" | "carrots"
        | "beetroots" | "potatoes" => CLEAR,
        "snow" => {
            if matches!(block.property("layers"), Some("5" | "6" | "7" | "8")) {
                HALF
            } else {
                CLEAR
            }
        }
        _ if kind == "iron_door" || kind.ends_with("_fence_gate") => {
            if block.property("open") == Some("true") {
                CLEAR
            } else {
                OBSTACLE
            }
        }
        _ if ["_wall", "_fence", "_pane", "_bars", "_chain", "_trapdoor"]
            .iter()
            .any(|v| kind.ends_with(v)) =>
        {
            OBSTACLE
        }
        _ if [
            "_door",
            "_torch",
            "_sign",
            "_banner",
            "_button",
            "_pressure_plate",
            "_rail",
            "_carpet",
            "_tulip",
            "_sapling",
        ]
        .iter()
        .any(|v| kind.ends_with(v)) =>
        {
            CLEAR
        }
        _ if kind.ends_with("_slab")
            && !matches!(block.property("type"), Some("double" | "top")) =>
        {
            HALF
        }
        _ => FULL,
    }
}

/// Outside cells remain unknown. Wider intermediates allow diagnostics at
/// the edge of the coordinate range without wrapping into another column.
pub(super) fn block(site: &dyn Site, [x, y, z]: [i64; 3]) -> Result<Option<&str>> {
    let (Ok(x), Ok(y), Ok(z)) = (i32::try_from(x), i32::try_from(y), i32::try_from(z)) else {
        return Ok(None);
    };
    let p = [x, y, z];
    if site.contains(p) {
        Ok(Some(site.get(p)?))
    } else {
        Ok(None)
    }
}

fn position([x, _, z]: Point, h: i64) -> Value {
    if h % 2 == 0 {
        json!([x, h / 2, z])
    } else {
        json!([x, h as f64 / 2., z])
    }
}

struct Walk<'a> {
    site: &'a dyn Site,
    low: i32,
    high: i32,
    heights: HashMap<Point, Option<i64>>,
    limits: Option<Limits>,
}

impl Walk<'_> {
    fn clear(&self, x: i32, y: i64, z: i32) -> Result<bool> {
        Ok(block(self.site, [x.into(), y, z.into()])?.is_some_and(|s| profile(s) == CLEAR))
    }

    fn feet(&mut self, p @ [x, b, z]: Point) -> Result<Option<i64>> {
        if let Some(cached) = self.heights.get(&p) {
            return Ok(*cached);
        }
        if !self.site.contains(p) {
            return Ok(None);
        }
        self.site.charge(16)?;
        let h = profile(self.site.get(p)?);
        let b = i64::from(b);
        let foot = 2 * b + i64::from(h);
        let valid = h > 0
            && (i64::from(self.low)..=i64::from(self.high)).contains(&foot.div_euclid(2))
            && match self.limits {
                Some(limits) => self.headroom(p, foot, limits.min_clearance)?.is_none(),
                None => self.clear(x, b + 1, z)? && self.clear(x, b + 2, z)?,
            };
        let value = valid.then_some(foot);
        self.heights.insert(p, value);
        Ok(value)
    }

    // Lexicographic ties keep a snapped waypoint identical for both legs.
    fn nearby(&mut self, (x, y, z): Waypoint, radius: i32) -> Result<Option<Point>> {
        let requested = (2. * y) as i64;
        let r = i64::from(radius);
        let mut best = None;
        self.site
            .charge(((2 * r + 1).pow(2) * (2 * r + 2)) as usize)?;
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let distance = dx * dx + dz * dz;
                if distance > radius * radius {
                    continue;
                }
                let (Some(x), Some(z)) = (x.checked_add(dx), z.checked_add(dz)) else {
                    continue;
                };
                for b in requested.div_euclid(2) - 1 - r..=requested.div_euclid(2) + r {
                    let Ok(b) = i32::try_from(b) else {
                        continue;
                    };
                    let point = [x, b, z];
                    if let Some(h) = self.feet(point)? {
                        let aligned = if requested % 2 == 0 {
                            h.div_euclid(2) * 2
                        } else {
                            h
                        };
                        if (aligned - requested).abs() <= 2 * r {
                            let score = (4 * i64::from(distance) + (h - requested).pow(2), point);
                            if best.is_none_or(|old| score < old) {
                                if let Some(limits) = self.limits
                                    && self.narrow(limits, point)?.is_some()
                                {
                                    continue;
                                }
                                best = Some(score);
                            }
                        }
                    }
                }
            }
        }
        Ok(best.map(|(_, p)| p))
    }

    fn diagnose(&self, [x, y, z]: [i64; 3]) -> Result<Value> {
        let [below, feet, head, above] = [
            block(self.site, [x, y - 1, z])?,
            block(self.site, [x, y, z])?,
            block(self.site, [x, y + 1, z])?,
            block(self.site, [x, y + 2, z])?,
        ];
        self.site.charge(
            192 + [below, feet, head, above]
                .into_iter()
                .flatten()
                .map(str::len)
                .sum::<usize>()
                / 4,
        )?;
        Ok(json!({"footCell":[x,y,z],"below":below,"feet":feet,"head":head,"above":above}))
    }

    fn route(
        &mut self,
        start: Option<Point>,
        goal: Option<Point>,
        include_path: bool,
    ) -> Result<Value> {
        let (Some(start), Some(goal)) = (start, goal) else {
            return Ok(json!({"reachable":false,"steps":null,"reason":"no_safe_endpoint"}));
        };
        // A single move can change both horizontal and vertical position.
        let lower_bound = |[x, b, z]: Point| {
            (u64::from(x.abs_diff(goal[0])) + u64::from(z.abs_diff(goal[2])))
                .max(u64::from(b.abs_diff(goal[1])))
        };
        let mut best = start;
        let mut cost = HashMap::from([(start, 0u64)]);
        let mut parent = HashMap::new();
        // A* priority: minimum total bound, most steps already taken, XYZ.
        let mut queue = BinaryHeap::from([Reverse((lower_bound(start), Reverse(0u64), start))]);
        while let Some(Reverse((_, Reverse(steps), p @ [x, b, z]))) = queue.pop() {
            self.site.charge(16)?;
            if steps != cost[&p] {
                continue;
            }
            if lower_bound(p) < lower_bound(best) {
                best = p;
            }
            if p == goal {
                let mut result = json!({"reachable":true,"steps":steps});
                if include_path {
                    let mut path = Vec::new();
                    let mut node = p;
                    loop {
                        self.site.charge(64)?;
                        path.push(position(node, self.heights[&node].unwrap()));
                        if node == start {
                            break;
                        }
                        node = parent[&node];
                    }
                    path.reverse();
                    result["path"] = Value::Array(path);
                }
                return Ok(result);
            }
            let y = self.heights[&p].unwrap();
            for side in Face::SIDES {
                let Some([nx, _, nz]) = side.step([x, b, z]) else {
                    continue;
                };
                for step in [0, 1, -1] {
                    let Some(nb) = b.checked_add(step) else {
                        continue;
                    };
                    let next = [nx, nb, nz];
                    let Some(h) = self.feet(next)? else {
                        continue;
                    };
                    if cost.get(&next).is_some_and(|&v| v <= steps + 1) {
                        continue;
                    }
                    if let Some(limits) = self.limits {
                        if self.obstruction(limits, p, next, side)?.is_some() {
                            continue;
                        }
                    } else if (h - y).abs() > 2 {
                        continue;
                    } else if h != y {
                        let [lx, _, lz] = if y < h { p } else { next };
                        // While stepping up, the raised head must still clear the lower column.
                        if !self.clear(lx, (h.max(y) + 1).div_euclid(2) + 1, lz)? {
                            continue;
                        }
                    }
                    self.site.charge(if include_path { 48 } else { 32 })?;
                    cost.insert(next, steps + 1);
                    if include_path {
                        parent.insert(next, p);
                    }
                    queue.push(Reverse((
                        steps + 1 + lower_bound(next),
                        Reverse(steps + 1),
                        next,
                    )));
                }
            }
        }
        let [x, _, z] = best;
        let elevation = self.heights[&best].unwrap();
        let mut result = json!({"reachable":false,"steps":null,"reason":"disconnected",
            "nearestReachable":position(best,elevation),"visited":cost.len(),"surroundings":{}});
        for side in Face::SIDES {
            let [dx, _, dz] = side.offset();
            let mut detail = self.diagnose([
                i64::from(x) + i64::from(dx),
                elevation.div_euclid(2),
                i64::from(z) + i64::from(dz),
            ])?;
            if let Some(limits) = self.limits
                && let Some(issue) = self.explain(limits, best, side)?
            {
                detail["blockedBy"] = json!(issue);
            }
            result["surroundings"][side.name()] = detail;
        }
        Ok(result)
    }
}

pub fn inspect(site: &dyn Site, options: Options) -> Result<Value> {
    validate(&options.points)?;
    let limits = Limits::parse(&options)?;
    ensure!(
        (0..=4).contains(&options.radius),
        "expected radius between 0 and 4"
    );
    let bottom = site.origin()[1];
    let top = i64::from(bottom) + i64::from(i32::try_from(site.size()[1])?) - 1;
    let low = options.min_y.unwrap_or(bottom);
    let high = options.max_y.unwrap_or(i32::try_from(top)?);
    ensure!(low <= high, "min-y exceeds max-y");
    let mut walk = Walk {
        site,
        low,
        high,
        heights: HashMap::new(),
        limits,
    };
    let mut points = Vec::new();
    let mut segments = Vec::new();
    let mut previous = None;
    let mut reachable = true;
    for (i, point @ (x, y, z)) in options.points.into_iter().enumerate() {
        site.charge(384)?;
        let node = walk.nearby(point, options.radius)?;
        let requested = position([x, 0, z], (2. * y) as i64);
        let actual = node.map_or(Value::Null, |n| position(n, walk.heights[&n].unwrap()));
        let shifted = requested != actual;
        let mut detail = json!({"requested":requested,"actual":actual});
        if shifted {
            detail["atRequest"] = walk.diagnose([x.into(), y.floor() as i64, z.into()])?;
            if let Some(limits) = limits
                && node.is_none()
            {
                detail["atRequest"]["blockedBy"] = json!(walk.endpoint_issue(limits, point)?);
            }
        }
        points.push(detail);
        if i > 0 {
            let mut segment = json!({"from":i-1,"to":i});
            let leg = walk.route(previous, node, options.path)?;
            reachable &= leg["reachable"] == true;
            if let Value::Object(fields) = leg {
                segment.as_object_mut().unwrap().extend(fields);
            }
            segments.push(segment);
        }
        previous = node;
    }
    let mut result = json!({"reachable":reachable,
        "model":"cardinal steps, one-block jumps, two-block clearance, stairs at high edge",
        "radius":options.radius,"footCellY":[low,high]});
    if let Some(limits) = limits {
        result["model"] = json!("cardinal steps, directional half-block treads, transverse width");
        result["limits"] = json!(limits);
    }
    result["points"] = Value::Array(points);
    result["segments"] = Value::Array(segments);
    Ok(result)
}
