use super::*;
use std::collections::BTreeMap;

pub(super) struct Fixture {
    origin: Point,
    size: [usize; 3],
    base: BTreeMap<Point, String>,
    changes: BTreeMap<Point, String>,
}

impl Fixture {
    pub(super) fn new(origin: Point, size: [usize; 3]) -> Self {
        Self {
            origin,
            size,
            base: BTreeMap::new(),
            changes: BTreeMap::new(),
        }
    }
    pub(super) fn set(&mut self, p: Point, state: &str) {
        self.changes.insert(p, state.to_owned());
    }
    pub(super) fn base(&mut self, p: Point, state: &str) {
        self.base.insert(p, state.to_owned());
    }
}

impl Site for Fixture {
    fn origin(&self) -> Point {
        self.origin
    }
    fn size(&self) -> [usize; 3] {
        self.size
    }
    fn original(&self, p: Point) -> Result<&str> {
        anyhow::ensure!(self.contains(p), "outside selection {p:?}");
        Ok(self.base.get(&p).map_or("air", String::as_str))
    }
    fn get(&self, p: Point) -> Result<&str> {
        let original = self.original(p)?;
        Ok(self.changes.get(&p).map_or(original, String::as_str))
    }
    fn changes(&self) -> Result<Vec<Point>> {
        Ok(self.changes.keys().copied().collect())
    }
}

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "violet-grid-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn write(&self, name: &str, json: Value) -> Result<PathBuf> {
        let file = self.0.join(name);
        fs::write(&file, serde_json::to_vec(&json)?)?;
        Ok(file)
    }

    fn open(&self) -> Result<Input> {
        Input::open(&self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn volume(dir: &Scratch, format: &str) -> Result<PathBuf> {
    dir.write(
        "world.json",
        json!({
            "format":format,"origin":[-5,-13,42],"size":[2,4,2],
            "palette":["minecraft:air","stone","oak_slab"],"signs":[{"pos":[0,0,0]}]
        }),
    )?;
    let file = dir.0.join("blocks.bin");
    let mut b = vec![0u8; 16];
    b[..4].copy_from_slice(&[1, 1, 1, 2]);
    if format == "u16le" {
        b = b.into_iter().flat_map(|v| [v, 0]).collect();
    }
    fs::write(&file, b)?;
    Ok(file)
}

#[test]
fn read_only_volume_overlay_and_index_validation() -> Result<()> {
    let a = Scratch::new()?;
    let b = Scratch::new()?;
    volume(&b, "u8")?;
    let query: Inspection =
        serde_json::from_value(json!({"op":"corridor","points":[[-5,-12,42],[-4,-12,42]]}))?;
    for format in ["u8", "u16le"] {
        let file = volume(&a, format)?;
        let original = fs::read(&file)?;
        let input = a.open()?;
        assert!(input.get([-4, -13, 43])?.contains("type=bottom"));
        assert!(input.get([-6, -13, 43]).is_err());
        assert_eq!(input.verify(&b.open()?)?["equal"], true);
        assert_eq!(query.run(&input)?["failures"], 0);
        let plan = a.write("edit.json", json!({"changes":[[-4,-11,42,"stone"]]}))?;
        let input = input.with_plan(&plan)?;
        assert_eq!(query.run(&input)?["failures"], 1);
        assert_eq!(fs::read(&file)?, original);
        let invalid = a.write("blocked.json", json!({"changes":[[-5,-13,42,"air"]]}))?;
        assert!(a.open()?.with_plan(&invalid).is_err());
        let n = original.len();
        for size in [n - 1, n, n + 1] {
            fs::write(&file, vec![255; size])?;
            assert!(
                a.open()
                    .and_then(|x| x.original([-5, -13, 42]).map(str::to_owned))
                    .is_err()
            );
        }
    }
    Ok(())
}

fn snapshot(dir: &Path, reverse: bool, entity: bool, cells: &[usize]) -> Result<()> {
    let mut palette = vec![
        json!({"name":"minecraft:air"}),
        json!({"name":"minecraft:stone"}),
    ];
    if reverse {
        palette.reverse();
    }
    let mut raw = vec![0; 24 * 4];
    for (i, item) in raw.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        item[0] = u8::from(reverse ^ cells.contains(&i));
        item[3] = if reverse { 0xf0 } else { 0 };
    }
    fs::write(
        dir.join("scene.json"),
        serde_json::to_vec(&json!({
            "origin":[-2,64,3],"size":[4,2,3],"worldDataVersion":5023,"palette":palette,
            "blockEntities":if entity {json!([{"position":[0,64,4]}])} else {json!([])}
        }))?,
    )?;
    fs::write(dir.join("cells.bin"), raw)?;
    Ok(())
}

#[test]
fn snapshot_requires_entity_positions_and_validates_supplied_version() -> Result<()> {
    let a = Scratch::new()?;
    let b = Scratch::new()?;
    snapshot(&a.0, false, false, &[])?;
    snapshot(&b.0, false, false, &[])?;
    let mut doc: Value = serde_json::from_slice(&fs::read(a.0.join("scene.json"))?)?;
    doc.as_object_mut().unwrap().remove("blockEntities");
    a.write("scene.json", doc.clone())?;
    assert!(a.open().is_err());
    assert!(Base::read(&a.0).is_err());
    doc["blockEntities"] = json!([]);
    for bad in [json!("5023"), json!(0.5), Value::Null] {
        doc["worldDataVersion"] = bad;
        a.write("scene.json", doc.clone())?;
        assert!(a.open().is_err());
        assert!(Base::read(&a.0).is_err());
    }
    doc.as_object_mut().unwrap().remove("worldDataVersion");
    a.write("scene.json", doc.clone())?;
    let unversioned = a.open()?;
    assert_eq!(Base::read(&a.0)?.data_version, None);
    assert!(unversioned.verify(&b.open()?).is_err());
    b.write("scene.json", doc)?;
    assert_eq!(unversioned.verify(&b.open()?)?["equal"], true);
    let mut bad: Value = serde_json::from_slice(&fs::read(a.0.join("scene.json"))?)?;
    bad["palette"][0]["properties"] = json!(["invalid"]);
    a.write("scene.json", bad)?;
    assert!(a.open().is_err());
    assert!(Base::read(&a.0).is_err());
    Ok(())
}

#[test]
fn restoring_a_protected_cell_does_not_mask_an_illegal_write() -> Result<()> {
    let dir = Scratch::new()?;
    volume(&dir, "u8")?;
    let plan = dir.write(
        "restore.json",
        json!({"changes":[[-5,-13,42,"air"],[-5,-13,42,"stone"]]}),
    )?;
    let error = dir.open()?.with_plan(&plan).err().unwrap();
    assert!(error.to_string().contains("protected block entity"));
    let valid = dir.write(
        "noop.json",
        json!({"changes":[[-5,-13,42,"stone"],[-4,-13,42,"air"],[-4,-13,42,"stone"]]}),
    )?;
    assert!(dir.open()?.with_plan(&valid)?.changes()?.is_empty());
    Ok(())
}

#[test]
fn verify_is_palette_and_lighting_independent_but_detects_extras_and_entities() -> Result<()> {
    let a = Scratch::new()?;
    let b = Scratch::new()?;
    snapshot(&a.0, false, true, &[])?;
    snapshot(&b.0, true, true, &[23])?;
    // A snapshot wins when both layouts exist.
    volume(&a, "u16le")?;
    let plan = a.write(
        "plan.json",
        json!({"changes":[[1,65,5,"minecraft:stone"],[-2,64,3,"oak_log"],[-2,64,3,"air"]]}),
    )?;
    let before = a.open()?.with_plan(&plan)?;
    let r = before.verify(&b.open()?)?;
    assert_eq!(r["equal"], true);
    assert_eq!(r["changes"], 1);
    snapshot(&b.0, true, true, &[0, 23])?;
    let r = before.verify(&b.open()?)?;
    assert_eq!(r["mismatches"], 1);
    assert_eq!(r["examples"][0]["at"], json!([-2, 64, 3]));
    snapshot(&b.0, true, false, &[23])?;
    let r = before.verify(&b.open()?)?;
    assert_eq!(r["equal"], false);
    assert_eq!(r["blockEntityPositionsMatch"], false);
    assert_eq!(r["mismatches"], 0);
    for edit in [
        json!([0, 64, 4, "stone"]),
        json!([2, 64, 3, "stone"]),
        json!([1, 64, 3, "oak_log[axis=x,axis=y]"]),
        json!([1, 64, 3, "lantern[hanging=1]"]),
        json!([1, 64, 3, "oak_log[axis=y"]),
    ] {
        let bad = a.write("bad.json", json!({"changes":[edit]}))?;
        assert!(a.open()?.with_plan(&bad).is_err());
    }
    Ok(())
}

#[test]
fn page_boundaries_and_empty_overlay_outside_the_overworld() -> Result<()> {
    let a = Scratch::new()?;
    let b = Scratch::new()?;
    let mut palette = vec!["stone"; 257];
    palette[0] = "air";
    a.write(
        "world.json",
        json!({"origin":[-123,1200,-45],"size":[8201,1,1],"palette":palette}),
    )?;
    b.write(
        "world.json",
        json!({"origin":[-123,1200,-45],"size":[8201,1,1],"palette":["air","stone"],"format":"u8"}),
    )?;
    let mut wide = vec![0; 8201 * 2];
    let mut narrow = vec![0; 8201];
    for i in [4095, 4096, 8191, 8192, 8200] {
        wide[i * 2 + 1] = 1;
        narrow[i] = 1;
    }
    fs::write(a.0.join("blocks.bin"), wide)?;
    fs::write(b.0.join("blocks.bin"), narrow)?;
    let plan = a.write("plan.json", json!({"changes":[]}))?;
    let before = a.open()?.with_plan(&plan)?;
    assert_eq!(before.get([3973, 1200, -45])?, "stone");
    assert_eq!(before.verify(&b.open()?)?["equal"], true);
    Ok(())
}

#[test]
fn projection_matches_registered_defaults_and_region_guards() -> Result<()> {
    let mut host = Host::empty([-2, 64, 3], [4, 2, 3])?;
    host.protect("reserve", [-2, 64, 3], [-1, 65, 4])?;
    for x in [-3, -2, -1, 2] {
        assert!(host.put([x, 64, 4], "stone").is_err());
    }
    assert_eq!(host.changes().count(), 0);
    assert_eq!(Host::normalize("stone")?, "stone");
    assert_eq!(
        Host::normalize("crimson_stairs")?,
        "crimson_stairs[facing=north,half=bottom,shape=straight,waterlogged=false]"
    );
    host.put([0, 65, 4], "spruce_fence")?;
    host.put([-1, 65, 5], "stone")?;
    host.put([0, 65, 5], "stone")?;
    let view = Projection::default().refresh(&host.base, &host.stack)?.0;
    assert!(view.get(&host.base, [0, 65, 4])?.contains("south=true"));
    Ok(())
}
