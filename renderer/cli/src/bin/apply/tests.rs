use super::*;
use flate2::{
    Compression,
    bufread::{GzDecoder, ZlibDecoder},
    write::GzEncoder,
};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use valence_nbt::{Compound, List, Value, compound, to_binary};

fn gzip(doc: &Compound) -> Result<Vec<u8>> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    to_binary(doc, &mut enc, "")?;
    Ok(enc.finish()?)
}

fn chunk(x: i32, z: i32) -> Compound {
    compound! {
        "Status"=>"minecraft:full", "DataVersion"=>5023, "xPos"=>x,"zPos"=>z, "yPos"=>-4,
        "isLightOn"=>1i8, "Heightmaps"=>compound!{"WORLD_SURFACE"=>vec![22i64;37]},
        "sections"=>List::Compound(vec![compound!{
            "Y"=>4i8,
            "SkyLight"=>vec![-1i8;2048], "BlockLight"=>vec![1i8;2048],
            "block_states"=>compound!{"palette"=>List::String(vec!["minecraft:air".to_owned()])},
            "biomes"=>compound!{"palette"=>List::String(vec!["minecraft:plains".to_owned()])},
        }]),
        "block_entities"=>List::Compound(vec![compound!{
            "id"=>"minecraft:chest", "x"=>x*16,"y"=>64,"z"=>z*16, "Items"=>List::End,
        }]),
        "fabric:attachments"=>compound!{"sample:keep"=>1234i64,"worldmirror:capture_receipt"=>compound!{"schema"=>2}},
        "unknown"=>List::List(vec![List::Float(vec![1.5,-0.33])])
    }
}

fn region(chunks: &[(usize, Compound)]) -> Result<Vec<u8>> {
    let mut bytes = vec![0u8; 8192];
    for (index, doc) in chunks {
        let start = bytes.len();
        let loc = ((start / 4096) as u32) << 8 | 2;
        bytes[4 * index..4 * index + 4].copy_from_slice(&loc.to_be_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0, 3]);
        to_binary(doc, &mut bytes, "")?;
        let len = (bytes.len() - start - 4) as u32;
        bytes[start..start + 4].copy_from_slice(&len.to_be_bytes());
        bytes.resize(start + 8192, 0);
    }
    Ok(bytes)
}

fn record(bytes: &[u8], idx: usize) -> &[u8] {
    let loc = u32::from_be_bytes(bytes[4 * idx..4 * idx + 4].try_into().unwrap());
    let start = (loc >> 8) as usize * 4096;
    let len = u32::from_be_bytes(bytes[start..start + 4].try_into().unwrap()) as usize;
    &bytes[start + 4..start + 4 + len]
}

fn compressed(bytes: &[u8], idx: usize) -> Result<Compound> {
    let record = record(bytes, idx);
    assert_eq!(record[0], 2);
    Ok(world::decode(ZlibDecoder::new(&record[1..]))?.0)
}

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const PLAYER: &str = "players/data/ffffffff-0000-0002-0000-000300000004.dat";
const MAIN: &str = "dimensions/minecraft/overworld/region/r.-1.-1.mca";
const DIAGONAL: &str = "dimensions/minecraft/overworld/region/r.0.0.mca";
const EXCLUDED: [&str; 6] = [
    "backups/copy.zip",
    "session.lock",
    "worldmirror_meta.json",
    "data/world_mirror.sqlite",
    "data/world_mirror.sqlite-wal",
    "dimensions/minecraft/overworld/data/DistantHorizons.sqlite",
];

impl Fixture {
    fn new() -> Result<Self> {
        // Parallel tests can start in the same clock tick on Windows.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = env::temp_dir().join(format!(
            "violet-apply-{}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        let scratch = Self(root);
        let save = scratch.0.join("input");
        let write = |name: &str, content: &[u8]| -> Result<()> {
            let path = save.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, content)?;
            Ok(())
        };
        let uuid = vec![-1i32, 2, 3, 4];
        write(
            "level.dat",
            &gzip(&compound! {"Data"=>compound!{
                "LevelName"=>"source", "singleplayer_uuid"=>uuid.clone(),"GameType"=>3
            }})?,
        )?;
        write(
            PLAYER,
            &gzip(&compound! {
                "UUID"=>uuid,"playerGameType"=>3, "Dimension"=>"minecraft:overworld",
                "Pos"=>List::Double(vec![0.;3]), "Rotation"=>List::Float(vec![0.;2]), "XpLevel"=>12
            })?,
        )?;
        write(MAIN, &region(&[(1023, chunk(-1, -1))])?)?;
        write(DIAGONAL, &region(&[(0, chunk(0, 0)), (33, chunk(1, 1))])?)?;
        write(
            "dimensions/minecraft/overworld/entities/r.0.0.mca",
            b"entity bytes",
        )?;
        for name in EXCLUDED {
            write(name, b"skip")?;
        }
        Ok(scratch)
    }
    fn opts(&self, plan: serde_json::Value) -> Result<Options> {
        let path = self.0.join("plan.json");
        fs::write(&path, serde_json::to_vec(&plan)?)?;
        Ok(Options {
            save: Some(self.0.join("input")),
            out: Some(self.0.join("output")),
            plan: Some(path),
            name: Some("新城 · North".into()),
            view: Some([101., 80., 231., -14., 12.]),
            dry: false,
        })
    }
}

#[test]
fn chunk_status_must_be_full_in_either_format() -> Result<()> {
    let mut doc = chunk(0, 0);
    doc.insert("DataVersion", 5141);
    doc.remove("Status");
    let edits = section::Column::from([(
        4,
        vec![(
            [1, 64, 1],
            json!({"name":"minecraft:stone","properties":{}}),
        )],
    )]);
    let edit =
        |doc: &mut Compound| section::apply(doc, (0, 0), &edits, &mut region::Stats::default());
    assert!(edit(&mut doc).is_err());
    doc.insert("status", "minecraft:features");
    assert!(edit(&mut doc).is_err());
    doc.insert("Status", "full");
    assert!(edit(&mut doc).is_err());
    doc.remove("Status");
    doc.insert("status", "minecraft:full");
    assert!(edit(&mut doc)?);
    assert!(!doc.contains_key("Status"));
    assert_eq!(doc["status"], Value::String("minecraft:full".into()));
    Ok(())
}

#[test]
fn clone_changes_only_selected_cells_and_invalidates_neighbor_light() -> Result<()> {
    let fixture = Fixture::new()?;
    let save = fixture.0.join("input");
    let out = fixture.0.join("output");
    let original = fs::read(save.join(MAIN))?;
    let player = fs::read(save.join(PLAYER))?;
    let plan =
        json!({"changes":[[-1,70,-1,"stone"],[-1,70,-1,"oak_log[axis=x]"],[-2,70,-1,"stone"]]});
    let result = apply(Options {
        dry: true,
        ..fixture.opts(plan.clone())?
    })?;
    assert_eq!(result["changes"], 2);
    assert_eq!(result["relightColumns"], 2);
    assert!(!out.exists());
    let result = apply(fixture.opts(plan.clone())?)?;
    assert_eq!(result["regions"], 2);
    assert_eq!(result["view"], "positioned local spectator");
    assert_eq!(original, fs::read(save.join(MAIN))?);
    assert_eq!(player, fs::read(save.join(PLAYER))?);
    for name in EXCLUDED {
        assert!(save.join(name).exists());
        assert!(!out.join(name).exists());
    }
    let (level, _) = world::decode(GzDecoder::new(fs::read(out.join("level.dat"))?.as_slice()))?;
    let Value::Compound(level_data) = &level["Data"] else {
        bail!("missing world data")
    };
    assert_eq!(
        level_data["LevelName"],
        Value::String("新城 · North".into())
    );
    let (p, _) = world::decode(GzDecoder::new(fs::read(out.join(PLAYER))?.as_slice()))?;
    assert_eq!(p["Pos"], Value::List(List::Double(vec![101., 80., 231.])));
    assert_eq!(p["Rotation"], Value::List(List::Float(vec![-14., 12.])));
    assert_eq!(p["XpLevel"], Value::Int(12));

    let changed = fs::read(out.join(MAIN))?;
    let nbt = compressed(&changed, 1023)?;
    assert!(!nbt.contains_key("Heightmaps"));
    assert!(!nbt.contains_key("isLightOn"));
    assert_eq!(nbt["block_entities"], chunk(-1, -1)["block_entities"]);
    assert_eq!(nbt["unknown"], chunk(-1, -1)["unknown"]);
    assert_eq!(
        nbt["fabric:attachments"],
        Value::Compound(compound! {"sample:keep"=>1234i64})
    );
    let col = violet_core::mca::decode_payload(&record(&changed, 1023)[1..])?;
    let section = &col.sections[&4];
    assert!(section.sky.is_empty() && section.block.is_empty());
    assert_eq!(col.surface(-64, 320)[255], 71);
    assert_eq!(section.states[2]["properties"]["axis"], "x");
    let diagonal = fs::read(out.join(DIAGONAL))?;
    let neighbor = compressed(&diagonal, 0)?;
    assert!(!neighbor.contains_key("isLightOn"));
    assert_eq!(neighbor["Heightmaps"], chunk(0, 0)["Heightmaps"]);
    assert_eq!(
        record(&diagonal, 33),
        record(&fs::read(save.join(DIAGONAL))?, 33)
    );
    assert_eq!(
        fs::read(out.join("dimensions/minecraft/overworld/entities/r.0.0.mca"))?,
        b"entity bytes"
    );
    assert!(apply(fixture.opts(plan)?).is_err(), "existing destination");
    Ok(())
}

#[test]
fn invalid_or_protected_edit_never_publishes_output() -> Result<()> {
    let fixture = Fixture::new()?;
    let out = fixture.0.join("output");
    let save = fixture.0.join("input").canonicalize()?;
    assert!(world::target(&save, &save.join("nested")).is_err());
    assert!(world::target(&save, &save).is_err());
    for (x, y, z) in [(-16, 64, -16), (-17, 69, -1), (-1, 63, -1)] {
        assert!(apply(fixture.opts(json!({"changes":[[x,y,z,"stone"]]}))?).is_err());
        assert!(!out.exists());
    }
    Ok(())
}

#[test]
fn never_move_a_non_spectator_or_unmatched_player() -> Result<()> {
    let fixture = Fixture::new()?;
    let save = fixture.0.join("input");
    for (mode, uuid) in [(0, vec![-1, 2, 3, 4]), (3, vec![-1, 2, 3, 5])] {
        let bytes = gzip(&compound! {
            "UUID"=>uuid, "playerGameType"=>mode, "Dimension"=>"minecraft:overworld",
            "Pos"=>List::Double(vec![0.;3]),"Rotation"=>List::Float(vec![0.;2]),
        })?;
        fs::write(save.join(PLAYER), &bytes)?;
        let mut replacements = Replacements::new();
        let status = world::metadata(
            &save,
            "test",
            Some([0., 50., 100., 0., 0.]),
            &mut replacements,
        )?;
        assert!(status.starts_with("unchanged:"));
        assert!(!replacements.contains_key(Path::new(PLAYER)));
        assert_eq!(fs::read(save.join(PLAYER))?, bytes);
    }
    Ok(())
}
