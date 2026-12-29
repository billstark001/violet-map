use super::*;
use flate2::read::GzDecoder;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
use valence_nbt::Value as Tag;

struct Fixture {
    root: PathBuf,
    input: PathBuf,
    out: PathBuf,
    doc: Value,
    cells: Vec<u8>,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = env::temp_dir().join(format!(
            "violet-volume-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&root)?;
        let input = root.join("volume");
        let out = root.join("new world");
        fs::create_dir(&input)?;
        let doc = json!({
            "origin":[-1,16,-513], "size":[3,3,2], "padding":0, "spawn":[-1,17,-513],
            "format":"u8", "name":"跨区块", "biome":"forest", "seed":-88,
            "palette":["air","stone","oak_log[axis=x]","birch_sign","oak_wall_sign[facing=south]","minecraft:stone"],
            "signs":[{"pos":[1,1,0],"text":["試験","north"]},{"pos":[2,1,1],"text":["line 1","","","4"]}]
        });
        let cells = vec![1, 2, 1, 5, 1, 1, 0, 3, 2, 0, 0, 4, 0, 0, 0, 0, 0, 0];
        Ok(Self {
            root,
            input,
            out,
            doc,
            cells,
        })
    }

    fn write(&self) -> Result<()> {
        fs::write(
            self.input.join("world.json"),
            serde_json::to_vec(&self.doc)?,
        )?;
        fs::write(self.input.join("blocks.bin"), &self.cells)?;
        Ok(())
    }

    fn run(&self, action: Action) -> Result<Value> {
        run(self.input.clone(), None, action)
    }

    fn publish(&self) -> Result<Value> {
        self.write()?;
        self.run(Action::Export(self.out.clone()))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn negative_origin_splits_regions_and_roundtrips_both_sign_types() -> Result<()> {
    let f = Fixture::new()?;
    f.write()?;
    let dry = f.run(Action::DryRun)?;
    assert_eq!(dry["chunkBoundsExclusive"], json!([-1, -33, 1, -31]));
    assert_eq!(dry["regionFiles"], 4);
    assert!(!f.out.exists());
    let report = f.publish()?;
    assert_eq!(report["readback"]["compared"], 4 * 16 * 16 * 384);
    assert_eq!(report["readback"]["nonAir"], 6 * 80 + 9);
    assert_eq!(report["readback"]["signs"], 2);
    let (doc, _) = violet_core::mca::read(&f.out, [0, 16, -528], [16, 16, 32])?;
    let objects = doc["blockEntities"].as_array().unwrap();
    let positions: Vec<_> = objects.iter().map(|o| o["position"].clone()).collect();
    assert_eq!(json!(positions), json!([[0, 17, -513], [1, 17, -512]]));
    let read = f.run(Action::Verify(f.out.clone()))?;
    assert_eq!(read["readback"], report["readback"]);
    Ok(())
}

#[test]
fn default_u16le_accepts_high_ids_and_configurable_metadata() -> Result<()> {
    let mut f = Fixture::new()?;
    f.doc.as_object_mut().unwrap().remove("format");
    f.doc["foundation"] = json!("void");
    f.doc["padding"] = json!(1);
    f.doc["gameMode"] = json!("adventure");
    f.doc["time"] = json!(17500);
    f.doc["difficulty"] = json!("normal");
    f.doc["rules"] = json!({"allowCommands":false,"advanceTime":true});
    let pal = f.doc["palette"].as_array_mut().unwrap();
    pal.resize(256, json!("stone"));
    pal.push(json!("minecraft:diamond_block"));
    f.cells = f
        .cells
        .iter()
        .flat_map(|&v| u16::from(v).to_le_bytes())
        .collect();
    f.cells[0..2].copy_from_slice(&256u16.to_le_bytes());
    f.write()?;
    let report = run(
        f.input.clone(),
        Some("A new world".into()),
        Action::Export(f.out.clone()),
    )?;
    assert_eq!(report["chunks"], 16);
    assert_eq!(report["readback"]["nonAir"], 9);
    let (doc, _) = save::decode(GzDecoder::new(fs::File::open(f.out.join("level.dat"))?))?;
    let Tag::Compound(data) = &doc["Data"] else {
        bail!("missing level data")
    };
    assert_eq!(data["GameType"], Tag::Int(2));
    assert_eq!(data["Time"], Tag::Long(17500));
    assert_eq!(data["allowCommands"], Tag::Byte(0));
    assert_eq!(data["LevelName"], Tag::String("A new world".into()));
    let (doc, cells) = violet_core::mca::read(&f.out, [-16, 16, -528], [16, 16, 16])?;
    let i = 4 * (15 * 16 + 15);
    let index = u16::from_le_bytes([cells[i], cells[i + 1]]) as usize;
    assert_eq!(doc["palette"][index]["name"], "minecraft:diamond_block");
    Ok(())
}

#[test]
fn rejects_bad_files_before_publication() -> Result<()> {
    let mut f = Fixture::new()?;
    let original = f.doc.clone();
    for (key, value) in [
        ("size", json!([3, -1, 2])),
        ("origin", json!([0, 319, 0])),
        ("spawn", json!([0, 17, -513])),
        ("padding", json!(-1)),
        ("format", json!("u32be")),
        ("palette", json!(["stone", "air"])),
        ("biome", json!("invalid")),
        ("rules", json!({"randomTickSpeed":-1})),
        ("signs", json!([{"pos":[0,1,0],"text":["missing"]}])),
        ("signs", json!([{"pos":[1,-1,0],"text":["below"]}])),
        ("signs", json!([original["signs"][0], original["signs"][0]])),
    ] {
        f.doc = original.clone();
        f.doc[key] = value;
        assert!(f.publish().is_err(), "{key}");
        assert!(!f.out.exists());
    }
    f.doc = original;
    f.cells[8] = 0;
    assert!(f.publish().unwrap_err().to_string().contains("backing"));
    f.cells[8] = 99;
    assert!(
        f.publish()
            .unwrap_err()
            .to_string()
            .contains("palette index")
    );
    f.cells.pop();
    assert!(
        f.publish()
            .unwrap_err()
            .to_string()
            .contains("wrong blocks.bin size")
    );
    assert!(!f.out.exists());
    Ok(())
}

#[test]
fn verification_finds_sign_text_metadata_and_block_mismatches_without_writing() -> Result<()> {
    let mut f = Fixture::new()?;
    f.publish()?;
    let before = fs::read(f.out.join("level.dat"))?;
    let original = f.doc.clone();
    f.doc["signs"][0]["text"] = json!(["different"]);
    f.write()?;
    let err = f.run(Action::Verify(f.out.clone())).unwrap_err();
    assert!(format!("{err:#}").contains("text mismatch"));
    f.doc = original.clone();
    f.doc["seed"] = json!(89);
    f.write()?;
    let err = f.run(Action::Verify(f.out.clone())).unwrap_err();
    assert!(err.to_string().contains("world_gen_settings"));
    f.doc = original;
    f.cells[0] = 2;
    f.write()?;
    let err = f.run(Action::Verify(f.out.clone())).unwrap_err();
    assert!(err.to_string().contains("-1,16,-513"));
    assert_eq!(fs::read(f.out.join("level.dat"))?, before);
    Ok(())
}

#[test]
fn rejects_existing_and_overlapping_paths_and_races() -> Result<()> {
    let f = Fixture::new()?;
    f.write()?;
    assert!(f.run(Action::Export(f.input.join("inside"))).is_err());
    fs::create_dir(&f.out)?;
    let original = f.out.join("level.dat");
    fs::write(&original, b"untouched")?;
    assert!(f.publish().is_err());
    assert_eq!(fs::read(original)?, b"untouched");
    let race = f.root.join("another");
    let result = save::stage(&race, "volume", |stage| {
        fs::write(stage.join("level.dat"), b"new")?;
        fs::create_dir(&race)?;
        fs::write(race.join("level.dat"), b"existing")?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(race.join("level.dat"))?, b"existing");
    Ok(())
}

#[test]
fn audit_accepts_raw_u8_with_no_spawn_and_reports_boundary() -> Result<()> {
    let mut f = Fixture::new()?;
    f.doc = json!({
        "size":[2,3,1], "origin":[-13,1,-20], "format":"u8",
        "palette":["air","stone","water[level=0]","cave_air","void_air","lava"]
    });
    f.cells = vec![1, 4, 2, 3, 1, 5];
    f.write()?;
    assert_eq!(audit::read(&f.input, false)?["grounded"], 4);
    let dry = audit::read(&f.input, true)?;
    assert_eq!(dry["floating"], 1);
    assert_eq!(dry["groups"][0]["worldMax"], json!([-13, 3, -20]));
    assert_eq!(
        dry["groups"][0]["nearestGroundedBelow"]["toWorld"],
        json!([-13, 1, -20])
    );
    assert_eq!(dry["groups"][0]["touchesBoundary"], true);
    assert_eq!(dry["totals"], json!({"stone":1}));
    Ok(())
}
