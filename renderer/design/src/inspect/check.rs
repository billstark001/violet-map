//! Local survival checks over an overlay and its six-neighbor boundary.
//! These checks do not attempt to simulate placement order or game ticks.
use super::Site;
use crate::{
    Point,
    connections::{Block, Face, Family},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    /// Limit only the sample list. Zero requests every issue.
    pub limit: usize,
    /// A reporting policy for callers. It does not reclassify warnings.
    pub strict: bool,
    pub connected: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            limit: 40,
            strict: false,
            connected: false,
        }
    }
}

#[derive(Default)]
struct Report {
    errors: usize,
    warnings: usize,
    counts: BTreeMap<&'static str, usize>,
    issues: Vec<Value>,
}

#[derive(Clone, Copy)]
enum Severity {
    Error,
    Warning,
}
use Severity::*;

impl Report {
    fn record(&mut self, limit: usize, severity: Severity, code: &'static str) -> bool {
        *self.counts.entry(code).or_default() += 1;
        match severity {
            Error => self.errors += 1,
            Warning => self.warnings += 1,
        }
        limit == 0 || self.issues.len() < limit
    }
    fn finish(self, changed: usize) -> Value {
        let mut result = json!({
            "changed": changed,
            "errors": self.errors,
            "warnings": self.warnings,
            "counts": self.counts,
            "omitted": self.errors+self.warnings-self.issues.len(),
        });
        result["issues"] = Value::Array(self.issues);
        result
    }
}

struct Inspector<'a> {
    site: &'a dyn Site,
    changed: HashSet<Point>,
    limit: usize,
    report: Report,
}

fn neighbor(p: Point, side: Face) -> Result<Point> {
    side.step(p).context("neighbor coordinate overflow")
}

impl<'a> Inspector<'a> {
    fn read(&self, p: Point) -> Result<Option<Block<'a>>> {
        if self.site.contains(p) {
            Ok(Some(Block::new(self.site.get(p)?)))
        } else {
            Ok(None)
        }
    }
    fn property(&self, block: Block<'a>, name: &str) -> Option<&'a str> {
        block
            .property(name)
            .or_else(|| self.site.default_property(block.kind, name))
    }
    fn affected(&self, p: Point, q: Point) -> bool {
        self.changed.contains(&p) || self.changed.contains(&q)
    }
    fn issue(&mut self, severity: Severity, code: &'static str, p: Point, q: Point) -> Result<()> {
        if self.report.record(self.limit, severity, code) {
            let level = match severity {
                Error => "error",
                Warning => "warning",
            };
            let state = self.site.get(p)?;
            let other = self.read(q)?.map(|block| block.text);
            self.site
                .charge(384 + state.len() + other.map_or(0, str::len))?;
            self.report.issues.push(json!({
                "severity":level,
                "code":code,
                "at":p,
                "state":state,
                "neighbor":q,
                "neighborState":other,
            }));
        }
        Ok(())
    }

    fn fixture(&mut self, p: Point, side: Face, code: &'static str, center: bool) -> Result<()> {
        let q = neighbor(p, side)?;
        if !self.affected(p, q) {
            return Ok(());
        }
        match self.read(q)? {
            None => self.issue(Warning, "outside_snapshot", p, q),
            Some(support) if !support.custom() && !support.supports(side.opposite(), center) => {
                self.issue(Error, code, p, q)
            }
            _ => Ok(()),
        }
    }

    fn door(&mut self, p: Point, block: Block<'a>) -> Result<()> {
        let lower = self.property(block, "half") == Some("lower");
        let q = neighbor(p, if lower { Face::Up } else { Face::Down })?;
        if lower {
            self.fixture(p, Face::Down, "door_floor", false)?;
        }
        if self.affected(p, q) {
            // Report mismatching shared properties only from the lower half.
            let expected = if lower { "upper" } else { "lower" };
            let valid = self.read(q)?.is_some_and(|peer| {
                peer.kind == block.kind
                    && self.property(peer, "half") == Some(expected)
                    && (!lower
                        || ["facing", "hinge", "open", "powered"]
                            .iter()
                            .all(|key| self.property(block, key) == self.property(peer, key)))
            });
            if !valid {
                self.issue(Error, "door_halves", p, q)?;
            }
        }
        if lower && let Some(facing) = self.property(block, "facing").and_then(Face::horizontal) {
            let side = match facing {
                Face::North => Face::East,
                Face::East => Face::South,
                Face::South => Face::West,
                Face::West => Face::North,
                _ => unreachable!(),
            };
            let right = neighbor(p, side)?;
            if self.affected(p, right)
                && let Some(peer) = self.read(right)?
                && peer.kind == block.kind
                && self.property(peer, "half") == Some("lower")
                && self.property(peer, "facing") == Some(facing.name())
                && (self.property(block, "hinge") != Some("left")
                    || self.property(peer, "hinge") != Some("right"))
            {
                self.issue(Warning, "paired_door_hinges", p, right)?;
            }
        }
        Ok(())
    }

    fn support(&mut self, p: Point, block: Block<'a>) -> Result<()> {
        let k = block.kind;
        if block.lantern_fixture() {
            let side = if self.property(block, "hanging") == Some("true") {
                Face::Up
            } else {
                Face::Down
            };
            return self.fixture(p, side, "lantern_support", true);
        }
        if matches!(
            k,
            "ladder" | "wall_torch" | "soul_wall_torch" | "redstone_wall_torch"
        ) {
            return match self.property(block, "facing").and_then(Face::horizontal) {
                Some(side) => self.fixture(p, side.opposite(), "wall_backing", false),
                None => self.issue(Error, "invalid_facing", p, p),
            };
        }
        if k.ends_with("_pressure_plate") || matches!(k, "torch" | "redstone_torch" | "soul_torch")
        {
            return self.fixture(p, Face::Down, "center_support", true);
        }
        if k.ends_with("_door") {
            return self.door(p, block);
        }
        let q = neighbor(p, Face::Down)?;
        if !self.affected(p, q) {
            return Ok(());
        }
        let falling = matches!(
            k,
            "sand"
                | "red_sand"
                | "gravel"
                | "anvil"
                | "chipped_anvil"
                | "damaged_anvil"
                | "suspicious_sand"
                | "suspicious_gravel"
                | "dragon_egg"
        ) || k.ends_with("_concrete_powder");
        if falling {
            if self
                .read(q)?
                .is_some_and(|b| b.air() || b.fluid() || b.fragile())
            {
                self.issue(Error, "gravity", p, q)?;
            }
        } else if k.ends_with("_carpet") {
            if self.read(q)?.is_some_and(Block::air) {
                self.issue(Error, "carpet_support", p, q)?;
            }
        } else if block.flower() || k.ends_with("_tulip") || k.ends_with("_sapling") {
            let floor = self.read(q)?.filter(|b| !b.custom()).map(|b| b.kind);
            if self.property(block, "half") == Some("upper") {
                if floor != Some(k) {
                    self.issue(Error, "plant_halves", p, q)?;
                }
            } else if let Some(kind) = floor
                && !matches!(
                    kind,
                    "dirt"
                        | "grass_block"
                        | "podzol"
                        | "coarse_dirt"
                        | "rooted_dirt"
                        | "moss_block"
                        | "pale_moss_block"
                        | "mud"
                        | "mycelium"
                        | "farmland"
                )
            {
                self.issue(Error, "plant_soil", p, q)?;
            }
        }
        Ok(())
    }

    fn edges(&mut self, p: Point, block: Block<'a>, group: Family) -> Result<()> {
        for side in Face::SIDES {
            let q = neighbor(p, side)?;
            if !self.affected(p, q) {
                continue;
            }
            let Some(peer) = self.read(q)? else { continue };
            if peer.custom() {
                continue;
            }
            let linked = block.linked(side);
            let expected = group.connects(side, peer);
            if Family::of(peer.kind).is_some() {
                // Both ends are checked, including an unchanged end. Emit one issue.
                if p < q && (linked != expected || peer.linked(side.opposite()) != expected) {
                    self.issue(Error, "connection_pair", p, q)?;
                }
            } else if peer.air() || peer.fluid() {
                if linked {
                    self.issue(Error, "dangling_connection", p, q)?;
                }
            } else if linked != expected {
                self.issue(Warning, "connection_face", p, q)?;
            }
        }
        Ok(())
    }

    fn outlets(&mut self, p: Point, block: Block<'a>) -> Result<()> {
        let original = Block::new(self.site.original(p)?);
        let existed = (original.kind == block.kind && original.fluid()) || original.waterlogged();
        for side in std::iter::once(Face::Down).chain(Face::SIDES) {
            let q = neighbor(p, side)?;
            if self.affected(p, q)
                && self.read(q)?.is_some_and(Block::air)
                && !(existed && Block::new(self.site.original(q)?).air())
            {
                self.issue(Warning, "fluid_outlet", p, q)?;
            }
        }
        Ok(())
    }

    fn structural(&self, p: Point) -> Result<bool> {
        Ok(self.read(p)?.is_some_and(|b| {
            b.custom()
                || !b.air()
                    && !b.fluid()
                    && !b.fragile()
                    && !matches!(b.kind, "wheat" | "carrots" | "potatoes" | "beetroots")
                    && !b.kind.ends_with("_leaves")
                    && !b.kind.ends_with("_carpet")
        }))
    }

    fn detached(&mut self) -> Result<()> {
        // Face-adjacent components of changed structural cells. An unchanged
        // structural neighbor is a possible anchor, even above the component.
        let mut remaining = BTreeSet::new();
        for &p in &self.changed {
            if self.structural(p)? {
                remaining.insert(p);
            }
        }
        while let Some(seed) = remaining.pop_first() {
            let mut anchored = false;
            let mut group = vec![seed];
            let mut next = 0;
            while next < group.len() {
                let p = group[next];
                next += 1;
                for side in Face::ALL {
                    let q = neighbor(p, side)?;
                    if remaining.remove(&q) {
                        group.push(q);
                    } else if !anchored && !self.changed.contains(&q) && self.structural(q)? {
                        anchored = true;
                    }
                }
            }
            if !anchored && self.report.record(self.limit, Warning, "detached_group") {
                let state = self.site.get(seed)?;
                self.site.charge(320 + state.len())?;
                self.report.issues.push(json!({
                    "severity":"warning",
                    "code":"detached_group",
                    "at":seed,
                    "state":state,
                    "blocks":group.len(),
                }));
            }
        }
        Ok(())
    }
}

pub fn inspect(site: &dyn Site, options: Options) -> Result<Value> {
    let edits = site.changes()?;
    // Reserve script budget before allocating the affected positions, the
    // membership set and, optionally, the component search state.
    let cost = if options.connected { 192 } else { 128 };
    site.charge(edits.len().saturating_mul(cost))?;
    let mut affected = Vec::with_capacity(edits.len().saturating_mul(7));
    for &p in &edits {
        ensure!(site.contains(p), "change outside snapshot {p:?}");
        affected.push(p);
        for face in Face::ALL {
            if let Some(q) = face.step(p)
                && site.contains(q)
            {
                affected.push(q)
            }
        }
    }
    affected.sort_unstable();
    affected.dedup();
    let mut scan = Inspector {
        site,
        changed: edits.into_iter().collect(),
        report: Report::default(),
        limit: options.limit,
    };
    for p in affected {
        let block = Block::new(site.get(p)?);
        if block.air() || block.custom() {
            continue;
        }
        scan.support(p, block)?;
        if let Some(group) = Family::of(block.kind) {
            scan.edges(p, block, group)?;
        }
        if block.fluid() || block.waterlogged() {
            scan.outlets(p, block)?;
        }
    }
    if options.connected {
        scan.detached()?;
    }
    Ok(scan.report.finish(scan.changed.len()))
}
