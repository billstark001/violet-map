//! Explicit checks of required masonry or of a room's six-connected interior.
//! The caller supplies the intended bounds. Decorative spans are never inferred.
use super::Site;
use crate::{
    Point,
    connections::{Block, Face},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub from: Point,
    pub to: Point,
    /// Extend both ends of a horizontal beam down this many blocks.
    #[serde(default)]
    pub bearing_depth: u32,
    /// Instead of checking masonry, check whether this seed reaches the box boundary.
    pub sealed_from: Option<Point>,
    pub limit: Option<usize>,
}

struct Report {
    checked: usize,
    failures: usize,
    limit: usize,
    issues: Vec<Value>,
}

impl Report {
    fn fail(&mut self, site: &dyn Site, at: Point, code: &str) -> Result<()> {
        self.failures += 1;
        if self.limit == 0 || self.issues.len() < self.limit {
            let state = site.get(at)?;
            site.charge(256 + state.len())?;
            self.issues.push(json!({"at":at,"code":code,"state":state}));
        }
        Ok(())
    }

    fn member(&mut self, site: &dyn Site, p: Point, code: &str) -> Result<()> {
        let b = Block::new(site.get(p)?);
        self.checked += 1;
        if open(b.text) || !b.supports(Face::Up, false) || !b.supports(Face::Down, false) {
            self.fail(site, p, code)?;
        }
        Ok(())
    }
}

fn open(state: &str) -> bool {
    let b = Block::new(state);
    // A closed wooden door can be opened by a walker but seals a room.
    // Containers with an 'open' property (e.g. barrels) are still full cubes.
    if ["_door", "_trapdoor", "_fence_gate"]
        .iter()
        .any(|suffix| b.kind.ends_with(suffix))
    {
        return b.property("open") == Some("true");
    }
    super::walk::profile(state) == super::walk::CLEAR
        || b.fragile()
        || b.lantern_fixture()
        || b.fluid()
        || matches!(
            b.kind,
            "lever"
                | "tripwire_hook"
                | "bubble_column"
                | "chain"
                | "end_rod"
                | "flower_pot"
                | "lightning_rod"
                | "repeater"
                | "comparator"
        )
        || b.kind.ends_with("_chain")
        || b.kind.ends_with("_lightning_rod")
}

pub(super) fn inspect(site: &dyn Site, opt: &Options) -> Result<Value> {
    let lo: Point = std::array::from_fn(|i| opt.from[i].min(opt.to[i]));
    let hi: Point = std::array::from_fn(|i| opt.from[i].max(opt.to[i]));
    ensure!(
        site.contains(lo) && site.contains(hi),
        "structure outside selection"
    );
    let size = [0, 1, 2].map(|i| lo[i].abs_diff(hi[i]) as u128 + 1);
    let volume = size.iter().product::<u128>();
    ensure!(
        volume + 2 * u128::from(opt.bearing_depth) <= 1 << 20,
        "structure exceeds 1048576 cells"
    );
    let mut report = Report {
        checked: 0,
        failures: 0,
        limit: opt.limit.unwrap_or(40),
        issues: Vec::new(),
    };
    if let Some(seed) = opt.sealed_from {
        ensure!(
            opt.bearing_depth == 0,
            "sealedFrom cannot be combined with bearingDepth"
        );
        ensure!(
            (0..3).all(|i| (lo[i]..=hi[i]).contains(&seed[i])),
            "seed outside structure"
        );
        ensure!(open(site.get(seed)?), "sealedFrom must be in an open cell");
        site.charge(volume as usize * 16)?;
        // The volume bound guarantees that all relative indices fit in usize.
        let index = |p: Point| {
            let [x, y, z] = [0, 1, 2].map(|i| p[i].abs_diff(lo[i]) as usize);
            x + size[0] as usize * (z + size[2] as usize * y)
        };
        let mut seen = vec![false; volume as usize];
        let mut queue = VecDeque::from([seed]);
        seen[index(seed)] = true;
        while let Some(p) = queue.pop_front() {
            report.checked += 1;
            if (0..3).any(|i| p[i] == lo[i] || p[i] == hi[i]) {
                report.fail(site, p, "open_boundary")?;
                continue;
            }
            // Every neighbor of an interior cell is inside the checked box.
            for face in Face::ALL {
                let next = face.step(p).expect("interior neighbor");
                if !std::mem::replace(&mut seen[index(next)], true) && open(site.get(next)?) {
                    queue.push_back(next);
                }
            }
        }
    } else {
        if opt.bearing_depth > 0 {
            ensure!(
                size[1] == 1 && ((size[0] == 1) ^ (size[2] == 1)),
                "bearingDepth requires a horizontal, axis-aligned beam"
            );
            for [x, y, z] in [lo, hi] {
                let bottom = y
                    .checked_sub_unsigned(opt.bearing_depth)
                    .context("bearing outside selection")?;
                ensure!(site.contains([x, bottom, z]), "bearing outside selection");
                for h in bottom..y {
                    report.member(site, [x, h, z], "missing_bearing")?;
                }
            }
        }
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                for x in lo[0]..=hi[0] {
                    report.member(site, [x, y, z], "discontinuity")?;
                }
            }
        }
    }
    let mut result = json!({"checked":report.checked,"failures":report.failures,
        "omitted":report.failures-report.issues.len(),"bounds":[lo,hi]});
    result["issues"] = Value::Array(report.issues);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::{Inspection, tests::Fixture};

    #[test]
    fn beam_counts_both_ends_and_gaps_on_the_composed_site() -> Result<()> {
        let mut site = Fixture::new([-2, -1, -1], [5, 5, 4]);
        for x in -2..=2 {
            site.base([x, 1, 0], "oak_log[axis=x]")
        }
        site.set([0, 1, 0], "torch");
        let q: Inspection = serde_json::from_value(
            json!({"op":"structure","from":[2,1,0],"to":[-2,1,0],"bearingDepth":2,"limit":1}),
        )?;
        assert!(!q.needs_changes());
        let r = q.run(&site)?;
        assert_eq!(r["checked"], 9);
        assert_eq!(r["failures"], 5);
        assert_eq!(r["omitted"], 4);
        assert!(!q.passed(&r));
        for x in [-2, 2] {
            for y in -1..=0 {
                site.set([x, y, 0], "stone")
            }
        }
        site.set([0, 1, 0], "spruce_planks");
        assert!(q.passed(&q.run(&site)?));
        Ok(())
    }

    #[test]
    fn fixtures_cannot_support_a_beam_or_seal_a_hole() -> Result<()> {
        let mut site = Fixture::new([0; 3], [1; 3]);
        let q: Inspection =
            serde_json::from_value(json!({"op":"structure","from":[0,0,0],"to":[0,0,0]}))?;
        for state in [
            "oak_button",
            "end_rod",
            "ladder",
            "lever",
            "tripwire",
            "lightning_rod",
            "redstone_torch",
            "iron_chain",
            "powered_rail",
            "white_carpet",
        ] {
            site.set([0; 3], state);
            assert!(open(state), "{state}");
            assert!(!q.passed(&q.run(&site)?), "{state}");
        }
        assert!(!open("oak_door[open=false]"));
        assert!(open("oak_door[open=true]"));
        assert!(!open("barrel[open=true]"));
        Ok(())
    }

    #[test]
    fn bounded_room_only_leaks_through_faces() -> Result<()> {
        let mut site = Fixture::new([-1; 3], [3; 3]);
        let q: Inspection = serde_json::from_value(
            json!({"op":"structure","from":[-1,-1,-1],"to":[1,1,1],"sealedFrom":[0,0,0]}),
        )?;
        for f in Face::ALL {
            site.base(f.offset(), "glass")
        }
        assert!(q.passed(&q.run(&site)?));
        site.set([0, 0, 1], "cave_air");
        let r = q.run(&site)?;
        assert_eq!(r["failures"], 1);
        assert_eq!(r["issues"][0]["at"], json!([0, 0, 1]));
        site.set([0, 0, 0], "stone");
        assert!(q.run(&site).is_err());
        Ok(())
    }

    #[test]
    fn invalid_bounds_and_incompatible_modes_fail() -> Result<()> {
        let site = Fixture::new([0; 3], [200; 3]);
        for extra in [
            json!({"to":[1,2,3],"bearingDepth":1}),
            json!({"to":[200,1,0]}),
            json!({"to":[1,0,0],"bearingDepth":2}),
            json!({"to":[199,199,199]}),
            json!({"to":[1,1,1],"sealedFrom":[2,1,1]}),
            json!({"to":[1,0,0],"sealedFrom":[1,0,0],"bearingDepth":1}),
        ] {
            let mut q = extra;
            q["from"] = json!([0, 0, 0]);
            assert!(inspect(&site, &serde_json::from_value(q)?).is_err());
        }
        Ok(())
    }
}
