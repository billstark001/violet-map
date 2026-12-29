//! Absolute block deltas shared by the renderer and save exporter.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

#[derive(Deserialize)]
struct Plan {
    changes: Vec<(i32, i32, i32, String)>,
}

pub fn parse_state(text: &str) -> Result<Value> {
    let (id, properties) = match text.split_once('[') {
        Some((id, props)) => (id, Some(props.strip_suffix(']').context("missing ]")?)),
        None => (text, None),
    };
    let id = id.strip_prefix("minecraft:").unwrap_or(id);
    ensure!(
        crate::resources::block_defaults(id).is_some(),
        "unregistered block {id}"
    );
    let mut state = json!({"name":format!("minecraft:{id}"), "properties":{}});
    crate::resources::fill_defaults(&mut state)?;
    if let Some(properties) = properties {
        let mut seen = HashSet::new();
        for pair in properties.split(',') {
            let (key, value) = pair.split_once('=').context("expected property=value")?;
            ensure!(seen.insert(key), "duplicate property {key}");
            let field = state["properties"]
                .get_mut(key)
                .with_context(|| format!("unknown property {id}.{key}"))?;
            let valid = if matches!(field.as_str(), Some("true" | "false")) {
                matches!(value, "true" | "false")
            } else {
                !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            };
            ensure!(valid, "invalid property {key}={value}");
            *field = Value::String(value.to_owned());
        }
    }
    Ok(state)
}

fn resolve(plan: Plan, overworld: bool) -> Result<Vec<([i32; 3], Value)>> {
    let mut edits = BTreeMap::new();
    let mut rows = Vec::new();
    let mut states = HashMap::new();
    for (x, y, z, text) in plan.changes {
        ensure!(
            !overworld
                || ((-30_000_000..30_000_000).contains(&x)
                    && (-30_000_000..30_000_000).contains(&z)
                    && (-64..320).contains(&y)),
            "outside vanilla overworld at {x},{y},{z}"
        );
        if !states.contains_key(&text) {
            let state = parse_state(&text).with_context(|| format!("at {x},{y},{z}: {text}"))?;
            states.insert(text.clone(), state);
        }
        if overworld {
            edits.insert([x, y, z], text);
        } else {
            // A later restoration cannot authorize an intermediate write to
            // a protected block entity. Let the site validate every row.
            rows.push(([x, y, z], states[&text].clone()));
        }
    }
    if !overworld {
        return Ok(rows);
    }
    ensure!(!edits.is_empty(), "empty block plan");
    Ok(edits
        .into_iter()
        .map(|(pos, text)| (pos, states[&text].clone()))
        .collect())
}

/// Resolve all state names and defaults. Repeated coordinates use the last edit.
pub fn read(path: &Path) -> Result<Vec<([i32; 3], Value)>> {
    resolve(load(path)?, true)
}

/// Read a selection-local overlay in file order, retaining repeated positions.
/// The input grid checks bounds and protected cells. Empty overlays are valid.
pub fn read_overlay(path: &Path) -> Result<Vec<([i32; 3], Value)>> {
    resolve(load(path)?, false)
}

fn load(path: &Path) -> Result<Plan> {
    let bytes = std::fs::read(path).with_context(|| format!("opening {}", path.display()))?;
    Ok(serde_json::from_slice(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absolute_changes_validate_and_coalesce() -> Result<()> {
        let plan = serde_json::from_value(json!({"changes":[
            [-1,65,1,"stone"],[-1,65,1,"minecraft:oak_log[axis=z]"],[10,0,2,"oak_log"]
        ]}))?;
        let edits = resolve(plan, true)?;
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].1["properties"]["axis"], "z");
        assert_eq!(edits[1].1["properties"]["axis"], "y");
        for bad in [
            "unknown",
            "stone[axis=x]",
            "oak_log[axis=y,axis=x]",
            "lantern[hanging=1]",
        ] {
            assert!(parse_state(bad).is_err(), "{bad}");
        }
        Ok(())
    }
}
