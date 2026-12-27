//! Per-scene in-memory brushes for both native and web viewers. Validate the
//! entire command before updating blocks and relighting the affected area.
use crate::scene::Scene;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

const MAX_CELLS: usize = 1 << 20;
const MAX_COMMANDS: usize = 128;

pub fn palette(world: &Scene, name: Option<&str>) -> Vec<Value> {
    world
        .states
        .iter()
        .enumerate()
        .filter(|(_, state)| name.is_none_or(|name| state.name == name))
        .map(|(index, state)| {
            json!({
                "index": index, "name": state.name, "properties": state.properties
            })
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum State {
    Index(u16),
    Name(String),
    Named {
        name: String,
        #[serde(default)]
        properties: BTreeMap<String, String>,
    },
}

impl State {
    fn resolve(&self, world: &Scene) -> Result<i32> {
        let (name, properties) = match self {
            Self::Index(index) => {
                ensure!(
                    usize::from(*index) < world.states.len(),
                    "unknown palette index {index}"
                );
                return Ok(i32::from(*index));
            }
            Self::Name(name) => (name, None),
            Self::Named { name, properties } => (name, Some(properties)),
        };
        let mut matches = world.states.iter().enumerate().filter(|(_, state)| {
            state.name == *name
                && properties.is_none_or(|props| {
                    props
                        .iter()
                        .all(|(k, v)| state.properties[k].as_str() == Some(v))
                })
        });
        let (index, _) = matches
            .next()
            .with_context(|| format!("no matching state for {name} in this palette"))?;
        ensure!(
            matches.next().is_none(),
            "ambiguous state {name}, specify more properties or a palette index"
        );
        Ok(index as i32)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fill {
    from: [i32; 3],
    to: [i32; 3],
    state: State,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sphere {
    center: [i32; 3],
    radius: i32,
    state: State,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
enum Stroke {
    Fill(Fill),
    Sphere(Sphere),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    edits: Vec<Stroke>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Drawing<T> {
    #[serde(flatten)]
    view: Request,
    #[serde(flatten)]
    tool: T,
}

impl Stroke {
    fn expand(
        self,
        world: &Scene,
        remaining: &mut usize,
        changes: &mut Vec<[i32; 4]>,
    ) -> Result<()> {
        let (low, high, sphere, state): ([i32; 3], [i32; 3], _, _) = match self {
            Self::Fill(Fill { from, to, state }) => (
                std::array::from_fn(|i| from[i].min(to[i])),
                std::array::from_fn(|i| from[i].max(to[i])),
                None,
                state,
            ),
            Self::Sphere(Sphere {
                center,
                radius,
                state,
            }) => {
                ensure!(radius >= 0, "radius must be nonnegative");
                let mut low = center;
                let mut high = center;
                for i in 0..3 {
                    low[i] = center[i]
                        .checked_sub(radius)
                        .context("sphere outside coordinate range")?;
                    high[i] = center[i]
                        .checked_add(radius)
                        .context("sphere outside coordinate range")?;
                }
                (low, high, Some((center, i64::from(radius).pow(2))), state)
            }
        };
        let state = state.resolve(world)?;
        world.check_edit(low, state)?;
        world.check_edit(high, state)?;
        let volume = (0..3).try_fold(1usize, |n, i| {
            n.checked_mul(low[i].abs_diff(high[i]) as usize + 1)
        });
        *remaining = volume
            .and_then(|n| remaining.checked_sub(n))
            .context("brush bounding boxes exceed 1048576 cells")?;
        for y in low[1]..=high[1] {
            for z in low[2]..=high[2] {
                for x in low[0]..=high[0] {
                    if let Some(([a, b, c], squared)) = sphere
                        && i64::from(x - a).pow(2)
                            + i64::from(y - b).pow(2)
                            + i64::from(z - c).pow(2)
                            > squared
                    {
                        continue;
                    }
                    changes.push([x, y, z, state]);
                }
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    mode: String,
    #[serde(default)]
    changes: Vec<[i32; 4]>,
    toggle: Option<bool>,
}

fn draw(world: &Scene, input: Value) -> Result<Request> {
    let (mut request, edits) = match input["mode"].as_str() {
        Some("fill") => {
            let Drawing::<Fill> { view, tool } = serde_json::from_value(input)?;
            (view, vec![Stroke::Fill(tool)])
        }
        Some("sphere") => {
            let Drawing::<Sphere> { view, tool } = serde_json::from_value(input)?;
            (view, vec![Stroke::Sphere(tool)])
        }
        Some("batch") => {
            let Drawing::<Batch> { view, tool } = serde_json::from_value(input)?;
            ensure!(!tool.edits.is_empty(), "batch requires at least one stroke");
            (view, tool.edits)
        }
        _ => return Ok(serde_json::from_value(input)?),
    };
    ensure!(
        request.changes.is_empty() && request.toggle.is_none(),
        "drawing does not accept changes or toggle"
    );
    let mut remaining = MAX_CELLS;
    for (i, stroke) in edits.into_iter().enumerate() {
        stroke
            .expand(world, &mut remaining, &mut request.changes)
            .with_context(|| format!("stroke {}", i + 1))?;
    }
    Ok(request)
}

struct Delta {
    position: [i32; 3],
    before: u16,
    after: u16,
}
type Operation = Box<[Delta]>;

#[derive(Default)]
pub struct History {
    undo: VecDeque<Operation>,
    redo: Vec<Operation>,
    cells: usize,
}

#[derive(Serialize)]
pub struct Report {
    pub changed: usize,
    pub undo: usize,
    pub redo: usize,
}

pub struct Edit {
    pub dirty: Vec<usize>,
    pub report: Option<Report>,
}

impl History {
    fn report(&self, changed: usize) -> Report {
        Report {
            changed,
            undo: self.undo.len(),
            redo: self.redo.len(),
        }
    }

    fn replay(&mut self, world: &mut Scene, mut request: Request) -> Result<Edit> {
        ensure!(
            request.changes.is_empty() && request.toggle.is_none(),
            "undo/redo do not accept changes or toggle"
        );
        let undo = request.mode == "undo";
        let op = if undo {
            self.undo.back()
        } else {
            self.redo.last()
        }
        .with_context(|| format!("nothing to {}", request.mode))?;
        request.changes = op
            .iter()
            .map(|d| {
                let [x, y, z] = d.position;
                [x, y, z, i32::from(if undo { d.before } else { d.after })]
            })
            .collect();
        let changed = op.len();
        let dirty = world.set(&request.changes)?;
        if undo {
            self.redo.push(self.undo.pop_back().unwrap());
        } else {
            self.undo.push_back(self.redo.pop().unwrap());
        }
        Ok(Edit {
            dirty,
            report: Some(self.report(changed)),
        })
    }

    /// Apply a command without render options. Keep this history with its own
    /// scene and use the returned section IDs to update the renderer.
    pub fn apply(&mut self, world: &mut Scene, input: Value) -> Result<Edit> {
        let request = draw(world, input)?;
        let mode = request.mode.as_str();
        let toggle = request.toggle.unwrap_or(mode != "full");
        let direct = matches!(mode, "fill" | "sphere" | "batch" | "set");
        ensure!(
            direct || request.changes.is_empty(),
            "changes require mode set"
        );
        let edits = match mode {
            "undo" | "redo" => return self.replay(world, request),
            _ if direct => &request.changes,
            "brush" if toggle => &world.brush,
            "patch" | "column" | "full" if toggle => &world.patch,
            "view" | "brush" | "patch" | "column" | "full" => {
                return Ok(Edit {
                    dirty: world.edit(mode, false)?,
                    report: None,
                });
            }
            _ => anyhow::bail!("Unknown frame mode: {mode}"),
        };
        // Record each position once. Read the final state after Scene::set
        // resolves overlapping strokes and the preset toggle rules.
        let mut seen = HashSet::new();
        let mut deltas = Vec::new();
        for &[x, y, z, state] in edits {
            let position = [x, y, z];
            let index = world.check_edit(position, state)?;
            if seen.insert(index) {
                ensure!(seen.len() <= MAX_CELLS, "too many positions in one edit");
                deltas.push(Delta {
                    position,
                    before: world.cells[index].state,
                    after: 0,
                });
            }
        }
        drop(seen);
        let dirty = if direct {
            world.set(&request.changes)?
        } else {
            world.edit(mode, toggle)?
        };
        deltas.retain_mut(|d| {
            d.after = world.block(d.position) as u16;
            d.after != d.before
        });
        let changed = deltas.len();
        if changed > 0 {
            self.cells -= self.redo.drain(..).map(|op| op.len()).sum::<usize>();
            self.cells += changed;
            self.undo.push_back(deltas.into_boxed_slice());
            while self.cells > MAX_CELLS || self.undo.len() > MAX_COMMANDS {
                self.cells -= self.undo.pop_front().unwrap().len();
            }
        }
        Ok(Edit {
            dirty,
            report: Some(self.report(changed)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    #[test]
    fn names_are_scene_local_and_must_resolve_unambiguously() -> Result<()> {
        let mut world = sample::world();
        world.states[2].name = "test:brick".into();
        world.states[1].properties = json!({"facing":"north","open":"true"});
        world.states[2].properties = json!({"facing":"east","open":"true"});
        assert_eq!(palette(&world, Some("test:brick")).len(), 2);
        let resolve = |v| serde_json::from_value::<State>(v)?.resolve(&world);
        assert_eq!(resolve(json!(1))?, 1);
        assert_eq!(
            resolve(json!({"name":"test:brick","properties":{"facing":"east"}}))?,
            2
        );
        for invalid in [
            json!(3),
            json!(-1),
            json!("test:brick"),
            json!("test:missing"),
            json!({"name":"test:brick","properties":{"open":"true"}}),
            json!({"name":"test:brick","properties":{"open":true}}),
            json!({"name":"test:brick","properties":{"facing":"down"}}),
            json!({"name":"minecraft:air","propertiez":{}}),
        ] {
            assert!(resolve(invalid.clone()).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn inclusive_fill_and_integer_sphere_are_atomic_and_reversible() -> Result<()> {
        let mut world = sample::world();
        let initial = world.cells.clone();
        let mut history = History::default();
        let fill = json!({"mode":"fill","from":[16,16,16],"to":[15,15,15],"state":"test:glass"});
        let Edit {
            dirty,
            report: edit,
        } = history.apply(&mut world, fill.clone())?;
        assert_eq!(dirty, [0, 1, 3, 4, 12, 13, 15, 16]);
        assert_eq!(edit.unwrap().changed, 8);
        assert!(history.apply(&mut world, fill)?.dirty.is_empty());
        let after = world.cells.clone();
        let sphere = json!({"mode":"sphere","center":[1,1,1],"radius":1,"state":1});
        assert_eq!(
            history.apply(&mut world, sphere)?.report.unwrap().changed,
            7
        );
        assert_eq!(world.block([1, 2, 1]), 1);
        assert_eq!(world.block([1, 2, 2]), 0);
        history.apply(&mut world, json!({"mode":"undo"}))?;
        assert_eq!(world.cells, after);
        for invalid in [
            json!({"mode":"sphere","center":[0,0,0],"radius":1,"state":1}),
            json!({"mode":"sphere","center":[0,0,0],"radius":-1,"state":1}),
            json!({"mode":"sphere","center":[i32::MIN,0,0],"radius":1,"state":1}),
            json!({"mode":"fill","from":[0,0,0],"to":[1,1,1],"state":1,"typo":true}),
            json!({"mode":"undo","camera":{"eye":[0,0,0],"target":[0,0,0]}}),
            json!({"mode":"redo","toggle":false}),
            json!({"mode":"batch","edits":[
                {"mode":"fill","from":[0,0,0],"to":[1,1,1],"state":1},
                {"mode":"sphere","center":[0,0,0],"radius":2,"state":0}
            ]}),
        ] {
            assert!(
                history.apply(&mut world, invalid.clone()).is_err(),
                "{invalid}"
            );
            assert_eq!(world.cells, after);
            assert_eq!(history.redo.len(), 1);
        }
        history.apply(
            &mut world,
            json!({"mode":"set","changes":[[0,0,0,1],[0,0,0,0]]}),
        )?;
        history.apply(&mut world, json!({"mode":"redo"}))?;
        history.apply(&mut world, json!({"mode":"undo"}))?;
        history.apply(&mut world, json!({"mode":"undo"}))?;
        assert_eq!(world.cells, initial);
        Ok(())
    }

    #[test]
    fn overlapping_batch_is_one_step_and_a_new_edit_discards_redo() -> Result<()> {
        let mut world = sample::world();
        let initial = world.cells.clone();
        let mut history = History::default();
        let batch = json!({"mode":"batch","edits":[
            {"mode":"fill","from":[0,0,0],"to":[2,2,2],"state":1},
            {"mode":"sphere","center":[1,1,1],"radius":1,"state":"minecraft:air"}
        ]});
        let report = history.apply(&mut world, batch)?.report.unwrap();
        assert_eq!((report.changed, report.undo, report.redo), (20, 1, 0));
        assert_eq!(world.block([1, 1, 1]), 0);
        assert_eq!(world.block([0, 0, 0]), 1);
        history.apply(&mut world, json!({"mode":"undo"}))?;
        assert_eq!(world.cells, initial);
        history.apply(&mut world, json!({"mode":"patch"}))?;
        assert!(history.apply(&mut world, json!({"mode":"redo"})).is_err());
        history.apply(&mut world, json!({"mode":"undo"}))?;
        assert_eq!(world.cells, initial);
        for _ in 0..=MAX_COMMANDS {
            history.apply(&mut world, json!({"mode":"patch"}))?;
        }
        assert_eq!(history.undo.len(), MAX_COMMANDS);
        assert_eq!(history.cells, MAX_COMMANDS);
        Ok(())
    }
}
