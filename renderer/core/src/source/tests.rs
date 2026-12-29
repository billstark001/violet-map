use super::*;
use crate::{light::Lighting, scene::Scene};

#[test]
fn plan_preview_interns_new_states_and_preserves_biomes_and_light() -> Result<()> {
    let stone = json!({"name":"minecraft:stone","properties":{}});
    let log = json!({"name":"minecraft:oak_log","properties":{"axis":"z"}});
    let mut doc = json!({"palette":[mca::air(),stone], "blockEntities":[]});
    // In this 3 x 2 x 2 selection, X runs fastest, followed by Z and then Y.
    // Give each cell different biome and packed sky/block light bytes.
    let mut cells: Vec<u8> = (0..12u8).flat_map(|n| [0, 0, n, 0xf0 | n]).collect();
    cells[0] = 1;
    let mut expected = cells.clone();
    for (index, state) in [(0, 0), (1, 1), (3, 2), (11, 2)] {
        expected[index * 4] = state;
    }
    overlay(
        &mut doc,
        &mut cells,
        [-7, 64, 20],
        [3, 2, 2],
        vec![
            ([-7, 64, 20], mca::air()),
            ([-6, 64, 20], stone.clone()),
            ([-7, 64, 21], log.clone()),
            ([-5, 65, 21], log.clone()),
        ],
    )?;
    assert_eq!(cells, expected);
    assert_eq!(doc["planBlocks"], 4);
    assert_eq!(doc["palette"], json!([mca::air(), stone, log]));
    Ok(())
}

#[test]
fn plan_preview_rejects_protected_blocks_and_positions_beyond_every_face() {
    let mut doc = json!({
        "palette":[mca::air()],
        "blockEntities":[{"id":"minecraft:chest","position":[-1,66,12]}]
    });
    let mut cells = vec![0; 4 * 3 * 3 * 3];
    let mut reject = |pos| {
        overlay(
            &mut doc,
            &mut cells,
            [-2, 65, 11],
            [3, 3, 3],
            vec![(pos, mca::air())],
        )
        .unwrap_err()
        .to_string()
    };
    assert!(reject([-1, 66, 12]).contains("block entity"));
    for pos in [
        [-3, 66, 12],
        [1, 66, 12],
        [-1, 64, 12],
        [-1, 68, 12],
        [-1, 66, 10],
        [-1, 66, 14],
    ] {
        assert!(reject(pos).contains("outside selection"), "{pos:?}");
    }
    assert!(doc.get("planBlocks").is_none());
}

#[test]
fn plan_requires_a_real_save_and_cannot_be_silently_ignored_by_tower() {
    let mut input = Input {
        plan: Some("proposal.json".into()),
        ..Input::default()
    };
    assert!(input.requested());
    assert!(input.map().unwrap_err().to_string().contains("--save"));
    input.tower = true;
    assert!(input.map().unwrap_err().to_string().contains("--plan"));
}

#[test]
fn entries_evict_on_budget_and_skip_oversized_values() {
    let mut table = Entries::<u8, u8, 10>::default();
    table.insert(1, 1, 5);
    table.insert(2, 2, 6);
    table.insert(3, 3, 12);
    assert_eq!(table.items, HashMap::from([(2, 2)]));
}

#[test]
fn changing_a_directory_layer_invalidates_models_and_assets() -> Result<()> {
    let tmp = std::env::temp_dir().join(format!(
        "violet-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&tmp)?;
    let dir = tmp.join("assets/minecraft");
    fs::create_dir_all(dir.join("blockstates"))?;
    fs::create_dir_all(dir.join("models/block"))?;
    fs::write(
        tmp.join("version.json"),
        br#"{"id":"test","world_version":1}"#,
    )?;
    fs::write(
        dir.join("blockstates/bricks.json"),
        br#"{"variants":{"":{"model":"block/bricks"}}}"#,
    )?;
    let path = dir.join("models/block/bricks.json");
    fs::write(&path, br#"{"elements":[]}"#)?;
    let input = Input {
        tower: true,
        jar: Some(tmp.clone()),
        ..Input::default()
    };
    let mut cache = Cache::default();
    for (expected_hit, expected_count) in [(false, 0), (true, 0), (false, 1)] {
        let snap = input.read_cached(&[], &mut cache)?;
        assert_eq!(snap.stats["cache"]["packHit"], expected_hit);
        let scene = Scene::build_cached(
            &snap.doc,
            &snap.bytes,
            snap.atlas,
            Lighting::Stored,
            &mut cache,
        )?;
        assert_eq!(cache.models.hits > 0, expected_hit);
        let count = scene.states[1].variants[0].quads.len();
        assert_eq!(count, expected_count);
        if expected_hit {
            let block = json!({"elements":[{
                "from":[0,0,0], "to":[16,16,16],
                "faces":{"up":{"texture":"block/new"}}
            }]});
            fs::write(&path, serde_json::to_vec(&block)?)?;
        }
    }
    fs::remove_dir_all(tmp)?;
    Ok(())
}

#[test]
#[ignore = "requires local Java client and matching sample save"]
fn adjacent_selections_match_independent_loads() -> Result<()> {
    let mut input = Input {
        save: Some(std::env::var("VIOLET_MCA_TEST_SAVE")?.into()),
        jar: Some(std::env::var("VIOLET_TEST_CLIENT_JAR")?.into()),
        ..Input::default()
    };
    let mut cache = Cache::default();
    let mut last_atlas = Value::Null;
    for (i, x) in [-96, -64, -96].into_iter().enumerate() {
        input.region_inline = Some(json!({"origin":[x,48,48],"size":[32,64,64]}));
        let warm = input.read_cached(&[], &mut cache)?;
        let actual = Scene::build_cached(
            &warm.doc,
            &warm.bytes,
            warm.atlas,
            Lighting::Stored,
            &mut cache,
        )?;
        let stats = cache.stats();
        eprintln!("x={x} {stats}");
        assert_eq!(stats["packHit"], i > 0);
        for k in [
            "blockstateHits",
            "modelHits",
            "textureHits",
            "bakedModelHits",
        ] {
            assert_eq!(stats[k].as_u64().unwrap() > 0, i > 0, "{k}");
        }
        if i == 2 {
            for k in [
                "blockstateMisses",
                "modelMisses",
                "textureMisses",
                "bakedModelMisses",
            ] {
                assert_eq!(stats[k], 0, "{k}");
            }
        }
        assert_ne!(last_atlas, warm.doc["atlas"]);
        last_atlas = warm.doc["atlas"].clone();
        let cold = input.read(&[])?;
        ensure!(
            warm.doc == cold.doc && warm.bytes == cold.bytes,
            "snapshot data differs"
        );
        let expected = Scene::build(&cold.doc, &cold.bytes, cold.atlas, Lighting::Stored)?;
        ensure!(
            actual.atlas.pixels == expected.atlas.pixels
                && actual.atlas.table == expected.atlas.table,
            "atlas mismatch"
        );
        assert_eq!(actual.states.len(), expected.states.len());
        for (a, b) in actual.states.iter().zip(&expected.states) {
            assert_eq!(a.variants, b.variants, "{}", a.name);
        }
        assert_eq!(actual.instances.len(), expected.instances.len());
        for (a, b) in actual.instances.iter().zip(&expected.instances) {
            assert_eq!(a.quads, b.quads);
        }
    }
    Ok(())
}
