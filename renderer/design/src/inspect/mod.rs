//! One inspection API for exported grids, sparse design layers and native scripts.
//! States are registry-normalized strings without a minecraft: prefix.
use crate::{Base, Host, Point, Projection};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{cell::Cell, collections::BTreeMap};

pub mod check;
pub mod corridor;
mod input;
pub mod structure;
#[cfg(test)]
mod tests;
pub mod walk;

pub use input::Input;

pub trait Site {
    fn origin(&self) -> Point;
    fn size(&self) -> [usize; 3];
    fn original(&self, p: Point) -> Result<&str>;
    fn get(&self, p: Point) -> Result<&str>;
    fn changes(&self) -> Result<Vec<Point>>;
    fn contains(&self, p: Point) -> bool {
        let origin = self.origin();
        let size = self.size();
        (0..3).all(|i| {
            usize::try_from(i64::from(p[i]) - i64::from(origin[i])).is_ok_and(|v| v < size[i])
        })
    }
    fn default_property(&self, kind: &str, name: &str) -> Option<&str> {
        violet_core::resources::default_property(kind, name)
    }
    /// Native callers are unmetered. Scripts share a budget with the design transaction.
    fn charge(&self, _units: usize) -> Result<()> {
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Inspection {
    Check(check::Options),
    Walk(walk::Options),
    Corridor(corridor::Options),
    Structure(structure::Options),
    Batch {
        queries: BTreeMap<String, Inspection>,
    },
}

impl Inspection {
    pub fn run(&self, site: &dyn Site) -> Result<Value> {
        match self {
            Self::Check(options) => check::inspect(site, *options),
            Self::Walk(options) => walk::inspect(site, options.clone()),
            Self::Corridor(options) => corridor::inspect(site, options.clone()),
            Self::Structure(options) => structure::inspect(site, options),
            Self::Batch { queries } => {
                anyhow::ensure!(!queries.is_empty(), "no inspection queries");
                let mut reports = serde_json::Map::new();
                for (name, query) in queries {
                    anyhow::ensure!(!name.trim().is_empty(), "missing inspection name");
                    site.charge(name.len() + 16)?;
                    reports.insert(
                        name.clone(),
                        query
                            .run(site)
                            .with_context(|| format!("inspection {name}"))?,
                    );
                }
                Ok(Value::Object(reports))
            }
        }
    }

    pub fn passed(&self, report: &Value) -> bool {
        match self {
            Self::Check(options) => {
                report["errors"] == 0 && (!options.strict || report["warnings"] == 0)
            }
            Self::Walk(_) => report["reachable"] == true,
            Self::Corridor(_) | Self::Structure(_) => report["failures"] == 0,
            Self::Batch { queries } => queries
                .iter()
                .all(|(key, query)| query.passed(&report[key])),
        }
    }

    pub fn needs_changes(&self) -> bool {
        match self {
            Self::Check(_) => true,
            Self::Batch { queries } => queries.values().any(Self::needs_changes),
            _ => false,
        }
    }

    pub fn on_projection(self, base: &Base, projection: &Projection) -> Result<Value> {
        self.run(&Projected {
            base,
            projection,
            remaining: None,
        })
    }
}

struct Projected<'a> {
    base: &'a Base,
    projection: &'a Projection,
    remaining: Option<&'a Cell<usize>>,
}

impl Site for Projected<'_> {
    fn origin(&self) -> Point {
        self.base.origin
    }
    fn size(&self) -> [usize; 3] {
        self.base.size
    }
    fn original(&self, p: Point) -> Result<&str> {
        self.charge(1)?;
        self.base.original(p)
    }
    fn get(&self, p: Point) -> Result<&str> {
        self.charge(1)?;
        self.projection.get(self.base, p)
    }
    fn changes(&self) -> Result<Vec<Point>> {
        self.charge(self.projection.len().saturating_mul(4))?;
        Ok(self.projection.rows(self.base).map(|(p, _)| p).collect())
    }
    fn charge(&self, units: usize) -> Result<()> {
        if let Some(remaining) = self.remaining {
            remaining.set(
                remaining
                    .get()
                    .checked_sub(units)
                    .context("inspection budget exhausted")?,
            );
        }
        Ok(())
    }
}

impl Host {
    /// Evaluate against what would actually be published, including derived
    /// connections and hidden layers. Nothing is published by this operation.
    pub fn inspect(&mut self, request: Inspection) -> Result<Value> {
        self.charge(self.stack.layers.iter().map(|l| l.count()).sum())?;
        let (projection, _) = Projection::default().refresh(&self.base, &self.stack)?;
        let remaining = Cell::new(self.budget);
        let result = request.run(&Projected {
            base: &self.base,
            projection: &projection,
            remaining: Some(&remaining),
        });
        self.budget = remaining.get();
        result
    }
}
