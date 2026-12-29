//! Placement lists and reverse edits for one composed design.
use super::{Base, Point, Projection, Section, Stack};
use anyhow::{Context, Result};
use serde::Serializer;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

struct Step<'a> {
    layer: usize,
    point: Point,
    before: &'a str,
    after: &'a str,
}

fn materials<'a>(states: impl Iterator<Item = &'a str>) -> Map<String, Value> {
    let mut counts = HashMap::new();
    for state in states {
        let name = state.split('[').next().unwrap_or(state);
        *counts.entry(name).or_insert(0usize) += 1;
    }
    let mut kinds: Vec<_> = counts.into_iter().collect();
    kinds.sort_unstable_by_key(|&(name, n)| (std::cmp::Reverse(n), name));
    kinds
        .into_iter()
        .map(|(name, n)| (name.into(), n.into()))
        .collect()
}

// Use doubled quotes and CRLF for spreadsheet readers.
fn field(writer: &mut impl Write, text: &str) -> std::io::Result<()> {
    // Spreadsheet applications evaluate even quoted formula cells. Preserve
    // the exact layer name in JSON and mark such CSV labels as literal text.
    let formula = text
        .trim_start_matches(|c: char| c.is_whitespace() || c.is_control() || c == '\u{feff}')
        .starts_with(['=', '+', '-', '@']);
    if formula || text.contains([',', '"', '\r', '\n']) {
        let prefix = if formula { "'" } else { "" };
        write!(writer, "\"{prefix}{}\"", text.replace('"', "\"\""))
    } else {
        writer.write_all(text.as_bytes())
    }
}

fn write_bundle(
    base: &Base,
    stack: &Stack,
    view: &Projection,
    reverse: &mut impl Write,
    report: &mut impl Write,
    csv: &mut impl Write,
) -> Result<()> {
    // Attribute each final block to its highest visible contribution. Competing
    // edits and hand overrides do not add extra entries to the placement list.
    let mut sources: BTreeMap<u32, Vec<(usize, &Section)>> = BTreeMap::new();
    for (index, layer) in stack.layers.iter().enumerate() {
        if !stack.hidden(layer) {
            for (&tile, cells) in layer.cells.iter().chain(&layer.overrides) {
                sources.entry(tile).or_default().push((index, cells));
            }
        }
    }
    let mut steps = Vec::with_capacity(view.len());
    let mut counts = vec![0usize; stack.layers.len()];
    let mut columns = HashSet::new();
    let mut lo = [i32::MAX; 3];
    let mut hi = [i32::MIN; 3];
    for (point, after) in view.rows(base) {
        let (tile, index) = base.address(point)?;
        let layer = sources
            .get(&tile)
            .and_then(|v| v.iter().rev().find(|(_, cells)| cells.contains_key(&index)))
            .map(|&(layer, _)| layer)
            .with_context(|| format!("no visible layer at {point:?}"))?;
        counts[layer] += 1;
        columns.insert((point[0].div_euclid(16), point[2].div_euclid(16)));
        for i in 0..3 {
            lo[i] = lo[i].min(point[i]);
            hi[i] = hi[i].max(point[i]);
        }
        steps.push(Step {
            layer,
            point,
            before: base.original(point)?,
            after,
        });
    }
    let phases: Map<_, _> = stack
        .layers
        .iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|(layer, n)| (layer.name.clone(), n.into()))
        .collect();
    let mut summary = json!({
        "dataVersion":base.data_version,
        "changed": steps.len(),
        "columns":columns.len(),
        "phases":phases,
        "placed":materials(steps.iter().map(|s|s.after)),
        "removed":materials(steps.iter().map(|s|s.before)),
        "bounds":(!steps.is_empty()).then_some([lo,hi]),
    });
    // Preserve unknown source states verbatim in the reverse plan, and flag
    // any states that this installation cannot replay.
    let unavailable: std::collections::BTreeSet<_> = steps
        .iter()
        .map(|s| s.before)
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|text| violet_core::plan::parse_state(text).is_err())
        .collect();
    if !unavailable.is_empty() {
        summary["unsupportedReverseStates"] = json!(unavailable);
    }
    serde_json::to_writer_pretty(&mut *report, &summary)?;
    report.write_all(b"\n")?;

    steps.sort_unstable_by_key(|s| s.point);
    reverse.write_all(b"{\"changes\":")?;
    serde_json::Serializer::new(&mut *reverse).collect_seq(steps.iter().map(|s| {
        let [x, y, z] = s.point;
        (x, y, z, s.before)
    }))?;
    reverse.write_all(b"}\n")?;

    steps.sort_unstable_by_key(|s| {
        let [x, y, z] = s.point;
        (s.layer, y, z, x)
    });
    csv.write_all(b"\xef\xbb\xbfphase,x,y,z,before,after\r\n")?;
    for step in steps {
        let [x, y, z] = step.point;
        field(csv, &stack.layers[step.layer].name)?;
        write!(csv, ",{x},{y},{z},")?;
        field(csv, step.before)?;
        csv.write_all(b",")?;
        field(csv, step.after)?;
        csv.write_all(b"\r\n")?;
    }
    Ok(())
}

/// Add .reverse.json, .report.json and .steps.csv next to a full snapshot
/// delta. The caller owns the primary plan. Never truncate existing files.
pub fn export_bundle(base: &Base, stack: &Stack, view: &Projection, plan: &Path) -> Result<()> {
    let mut created = Vec::new();
    let result = (|| -> Result<()> {
        let mut open = |suffix: &str| -> Result<_> {
            let path = plan.with_extension(suffix);
            let file =
                File::create_new(&path).with_context(|| format!("creating {}", path.display()))?;
            created.push(path);
            Ok(BufWriter::new(file))
        };
        let mut reverse = open("reverse.json")?;
        let mut report = open("report.json")?;
        let mut csv = open("steps.csv")?;
        write_bundle(base, stack, view, &mut reverse, &mut report, &mut csv)?;
        reverse.flush()?;
        report.flush()?;
        csv.flush()?;
        Ok(())
    })();
    if let Err(mut error) = result {
        for path in created {
            if let Err(e) = fs::remove_file(&path) {
                error = error.context(format!(
                    "removing {} after export failed: {e}",
                    path.display()
                ));
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Host;
    use std::{env, sync::Arc, time::SystemTime};

    #[test]
    fn reverse_preserves_but_flags_unknown_states() -> Result<()> {
        let mut base = Base::blank([0; 3], [1; 3])?;
        base.palette[0] = "custom:light[mode=high]".to_owned();
        base.cells = vec![0; 4];
        let mut host = Host::new(Arc::new(base));
        host.put([0; 3], "stone")?;
        let (view, _) = Projection::default().refresh(&host.base, &host.stack)?;
        let (mut reverse, mut report) = (vec![], vec![]);
        write_bundle(
            &host.base,
            &host.stack,
            &view,
            &mut reverse,
            &mut report,
            &mut vec![],
        )?;
        assert_eq!(
            serde_json::from_slice::<Value>(&report)?["unsupportedReverseStates"],
            json!(["custom:light[mode=high]"])
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&reverse)?["changes"][0][3],
            "custom:light[mode=high]"
        );
        Ok(())
    }

    #[test]
    fn spreadsheet_labels_are_text_even_after_leading_space() -> Result<()> {
        for label in ["=1", "+2", "  -3", "\t@name", "\u{feff}=1"] {
            let mut cell = Vec::new();
            field(&mut cell, label)?;
            assert_eq!(cell, format!("\"'{label}\"").as_bytes());
        }
        Ok(())
    }

    #[test]
    fn report_counts_final_states_and_orders_steps_by_layer_then_height() -> Result<()> {
        let mut base = Base::blank([-2, 0, -1], [5, 5, 3])?;
        base.data_version = Some(5023);
        let original = Host::normalize("oak_stairs[facing=north]")?;
        base.palette.push(original.clone());
        base.cells = vec![0; 4 * 5 * 5 * 3];
        base.cells[0] = 1;
        let mut host = Host::new(Arc::new(base));
        let phase = "z, \"base\"";
        host.layer(phase, "street")?;
        host.put([-1, 2, -1], "stone")?;
        host.put([-2, 0, -1], "air")?;
        host.put([0, 0, -1], "dirt")?;
        host.put([1, 0, -1], "air")?;
        host.layer("a", "street")?;
        host.put([0, 0, -1], "brick_stairs[facing=south]")?;
        host.layer("off", "alternatives/trees")?;
        host.put([-1, 2, -1], "oak_log")?;
        host.stack.flags_mut(None, Some("alternatives"))?.hidden = true;
        let (view, _) = Projection::default().refresh(&host.base, &host.stack)?;
        let (mut reverse, mut report, mut csv) = (vec![], vec![], vec![]);
        write_bundle(
            &host.base,
            &host.stack,
            &view,
            &mut reverse,
            &mut report,
            &mut csv,
        )?;
        assert_eq!(
            serde_json::from_slice::<Value>(&reverse)?,
            json!({
                "changes":[[-2,0,-1,original],[-1,2,-1,"air"],[0,0,-1,"air"]]
            })
        );
        let report = serde_json::from_slice::<Value>(&report)?;
        assert_eq!(
            report,
            json!({
                "dataVersion":5023,"changed":3,"columns":2,
                "phases":{(phase):2,"a":1},
                "placed":{"air":1,"stone":1,"brick_stairs":1},
                "removed":{"oak_stairs":1,"air":2},
                "bounds":[[-2,0,-1],[0,2,-1]]
            })
        );
        let brick = Host::normalize("brick_stairs[facing=south]")?;
        assert_eq!(
            String::from_utf8(csv)?,
            format!(
                "\u{feff}phase,x,y,z,before,after\r\n\
             \"z, \"\"base\"\"\",-2,0,-1,\"{original}\",air\r\n\
             \"z, \"\"base\"\"\",-1,2,-1,air,stone\r\n\
             a,0,0,-1,air,\"{brick}\"\r\n"
            )
        );
        Ok(())
    }

    #[test]
    fn collision_rolls_back_only_new_files() -> Result<()> {
        let dir = env::temp_dir().join(format!(
            "violet-report-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let plan = dir.join("plan.v2.json");
        let csv = plan.with_extension("steps.csv");
        let report = plan.with_extension("report.json");
        let reverse = plan.with_extension("reverse.json");
        File::create_new(&csv)?.write_all(b"keep")?;
        let host = Host::empty([0; 3], [1; 3])?;
        let export = || export_bundle(&host.base, &host.stack, &Projection::default(), &plan);
        assert!(export().is_err());
        assert_eq!(fs::read(&csv)?, b"keep");
        assert!(!report.try_exists()? && !reverse.try_exists()?);
        fs::remove_file(&csv)?;
        export()?;
        let data = serde_json::from_slice::<Value>(&fs::read(&report)?)?;
        assert_eq!(data["changed"], 0);
        assert!(data["bounds"].is_null());
        assert!(!plan.try_exists()?);
        for path in [csv, report, reverse] {
            fs::remove_file(path)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    }
}
