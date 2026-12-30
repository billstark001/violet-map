use super::*;
use crate::mca::Section;
use flate2::{
    Compression,
    write::{GzEncoder, ZlibEncoder},
};
use std::io::Write;

const CENTER: &str = "world|overworld|-1,0";

fn init() -> Value {
    json!({
        "blockInfo":{
            "minecraft:stone":{"layer":"opaque","occludes":true,"filter":15},
            "test:lamp":{"emit":11},
            "test:grass":{"tint":"grass"}
        },
        "bundle":{
            "models":{"test:marker":{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"test:blue"}}}]}},
            "renderers":{"blockEntities":{"test:marker":{"model":"test:marker","variants":{"kind=2":{"texture":"test:red"}}}}}
        },
        "atlasIndex":{"__missing__":{},"test:blue":{},"test:red":{}},
        "biomes":{"test:forest":{"temperature":1.0,"downfall":1.0,"effects":{"foliage_color":255,"water_color":65280}}}
    })
}

fn col(name: &str) -> Column {
    let mut out = Column::default();
    out.sections.insert(
        -1,
        Section {
            states: vec![json!({"name":name,"properties":{}})],
            ..Default::default()
        },
    );
    out
}

#[test]
fn raw_gzip_zlib_and_optional_sidecar() -> Result<()> {
    // Intentionally omit DataVersion, x/z, all light and biome tags.
    let raw=b"\x0a\0\0\x09\0\x08sections\x0a\0\0\0\x01\x01\0\x01Y\xff\x0a\0\x0cblock_states\x09\0\x07palette\x0a\0\0\0\x01\x08\0\x04Name\0\x05stone\0\0\0\0";
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(raw)?;
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
    zlib.write_all(raw)?;
    let mut stream = Stream::new(init(), &[], &[])?;
    for payload in [raw.to_vec(), gz.finish()?, zlib.finish()?] {
        let report = stream.put(
            CENTER,
            [-1, 0],
            true,
            CardinalLighting::Default,
            &payload,
            b"invalid",
        )?;
        assert_eq!(report["surfaceY"], 0);
        assert_eq!(report["biome"], "minecraft:plains");
        assert_eq!(stream.len(), 1);
        assert_eq!(stream.bounds(CENTER), Some((-1, 0, -1, -1, true)));
        let scene = stream.prepare(CENTER)?.unwrap();
        assert_eq!(scene.block([-16, -16, 0]), 1);
        assert_eq!(scene.states.len(), 2);
        assert!(!scene.section_has_sky(-1));
        assert!(scene.section_nonempty(-1));
    }
    assert!(
        stream
            .put(
                CENTER,
                [-1, 0],
                true,
                CardinalLighting::Default,
                &raw[..raw.len() - 1],
                &[]
            )
            .is_err()
    );
    assert!(
        stream
            .put(
                CENTER,
                [-1, 0],
                true,
                CardinalLighting::Default,
                b"\x0a\0\0\0",
                &[]
            )
            .is_err()
    );
    assert_eq!(stream.prepare(CENTER)?.unwrap().block([-16, -16, 0]), 1);
    Ok(())
}

#[test]
fn second_row_permeability_includes_diagonal_columns_and_resets_on_drop() -> Result<()> {
    let mut stream = Stream::new(init(), &[], &[])?;
    stream.put_column(CENTER, -1, 0, true, col("minecraft:air"), false)?;
    let east = "world|overworld|0,0";
    stream.put_column(east, 0, 0, true, col("minecraft:stone"), false)?;
    let lod = stream.prepare_lod(CENTER)?.unwrap();
    assert!(lod.ao_edges.is_empty());
    assert_eq!(lod.block([0, -8, 0]), 1);
    let edges = &stream.prepare(CENTER)?.unwrap().ao_edges[8];
    assert!(edges[3][1..17].iter().all(|&v| v));
    assert!(!edges[3][0] && !edges[3][17]);
    stream.put_column(
        "world|overworld|0,-1",
        0,
        -1,
        true,
        col("minecraft:stone"),
        false,
    )?;
    let edges = &stream.prepare(CENTER)?.unwrap().ao_edges[8];
    assert!(edges[3][0] && edges[0][17]);
    stream.drop_column(east);
    let edges = &stream.prepare(CENTER)?.unwrap().ao_edges[8];
    assert!(edges[3][0] && edges[0][17]);
    assert!(edges[3][1..17].iter().all(|&v| !v));
    Ok(())
}

#[test]
fn fallback_light_and_uniform_sections_match_explicit_arrays() -> Result<()> {
    let mut stream = Stream::new(init(), &[], &[])?;
    for explicit in [false, true] {
        let mut column = col("minecraft:stone");
        let floor = column.sections.get_mut(&-1).unwrap();
        floor.biomes = vec![json!("test:forest")];
        if explicit {
            floor.blocks = vec![0; 256];
            floor.biome_ids = vec![0];
            floor.sky = vec![0; 2048];
        }
        // Stored light in another section means no column-wide rebake.
        column.sections.insert(
            0,
            Section {
                states: vec![crate::mca::air()],
                sky: vec![255; 2048],
                ..Default::default()
            },
        );
        stream.put_column(CENTER, -1, 0, true, column, false)?;
        let scene = stream.prepare_lod(CENTER)?.unwrap();
        assert!(!scene.section_has_sky(-1));
        assert!(scene.section_has_sky(0));
        for y in -16..16 {
            let pos = [-12, y, 7];
            assert_eq!(scene.light(pos), [if y < 0 { 0 } else { 15 }, 0]);
            assert_eq!(scene.block(pos), usize::from(y < 0));
            assert_eq!(
                scene.cells[scene.index(pos).unwrap()].biome,
                u8::from(y < 0)
            );
        }
    }
    Ok(())
}

#[test]
fn negative_coordinates_neighbors_replacements_and_drop() -> Result<()> {
    let mut stream = Stream::new(init(), &[], &[])?;
    stream.put_column(CENTER, -1, 0, true, col("minecraft:stone"), false)?;
    let east = "world|overworld|0,0";
    let other = "world|nether|0,0";
    stream.put_column(other, 0, 0, false, col("minecraft:stone"), false)?;
    let scene = stream.prepare(CENTER)?.unwrap();
    assert_eq!(scene.origin, [-17, -17, -1]);
    assert_eq!(scene.size, [18, 18, 18]);
    assert_eq!(scene.block([0, -1, 0]), 0);
    assert_eq!(scene.light([-16, -17, 0]), [0, 0]);
    assert_eq!(scene.light([-16, 0, 0]), [15, 0]);
    let initial = crate::mesher::mesh(scene, [-16, -16, 0])
        .opaque
        .vertices
        .len();
    stream.put_column(east, 0, 0, true, col("minecraft:stone"), false)?;
    let scene = stream.prepare(CENTER)?.unwrap();
    assert_eq!(scene.block([0, -1, 0]), 1);
    assert!(
        crate::mesher::mesh(scene, [-16, -16, 0])
            .opaque
            .vertices
            .len()
            < initial
    );
    stream.put_column(
        "world|overworld|-2,-1",
        -2,
        -1,
        true,
        col("test:lamp"),
        false,
    )?;
    assert_eq!(
        stream.prepare(CENTER)?.unwrap().light([-17, -1, -1]),
        [15, 11]
    );
    stream.drop_column(east);
    let scene = stream.prepare(CENTER)?.unwrap();
    assert_eq!(scene.block([0, -1, 0]), 0);
    assert_eq!(scene.light([0, -1, 0]), [15, 0]);
    stream.drop_column(CENTER);
    assert!(stream.prepare(CENTER)?.is_none());
    Ok(())
}

#[test]
fn raw_and_filtered_generation_status_only_affect_the_camera_grid() -> Result<()> {
    let mut stream = Stream::new(init(), &[], &[])?;
    for (status, expected) in [
        ("empty", Some(false)),
        ("minecraft:structure_starts", Some(false)),
        ("structure_references", Some(false)),
        ("minecraft:noise_biomes", Some(false)),
        ("minecraft:biomes", Some(true)),
        ("terrain", Some(true)),
        ("noise", Some(true)),
        ("surface", Some(true)),
        ("carvers", Some(true)),
        ("features", Some(true)),
        ("initialize_light", Some(true)),
        ("light", Some(true)),
        ("spawn", Some(true)),
        ("minecraft:full", Some(true)),
        ("test:empty", None),
        ("minecraft:future", None),
    ] {
        let mut raw = b"\x08\0\x06Status".to_vec();
        raw.extend((status.len() as u16).to_be_bytes());
        raw.extend(status.as_bytes());
        let mut filtered = Vec::new();
        if let Some(generated) = expected {
            filtered.extend(b"\x01\0\x15VioletBiomesGenerated");
            filtered.push(u8::from(generated));
        }
        for tag in [raw, filtered] {
            let mut bytes = b"\x0a\0\0".to_vec();
            bytes.extend(tag);
            bytes.extend(b"\x09\0\x08sections\x0a\0\0\0\x01\x01\0\x01Y\xff\x0a\0\x06biomes\x09\0\x07palette\x08\0\0\0\x01\0\x0btest:forest\0\0\0");
            let report = stream.put(
                CENTER,
                [-1, 0],
                false,
                CardinalLighting::Default,
                &bytes,
                &[],
            )?;
            let climate = &report["climate"];
            assert_eq!(climate["biomesGenerated"].as_bool(), expected);
            if expected == Some(false) {
                assert_eq!(climate["samples"], " ".repeat(64));
                assert_eq!(climate["palette"], json!([]));
            } else {
                assert_eq!(climate["samples"], "");
                assert_eq!(climate["palette"], json!(["test:forest"]));
            }
            assert_eq!(report["biome"], "test:forest");
        }
    }
    Ok(())
}

#[test]
fn a_uniform_palette_never_erases_missing_sections_or_water() -> Result<()> {
    let mut doc = init();
    doc["blockInfo"]["minecraft:water"] = json!({
        "fluid":{"texture":"test:blue","layer":"translucent","tint":"water"}
    });
    let mut stream = Stream::new(doc, &[], &[])?;
    for generated in [false, true] {
        let mut column = col("minecraft:bubble_column");
        column.biomes_generated = Some(generated);
        column.sections.get_mut(&-1).unwrap().biomes = vec![json!("test:forest")];
        column.sections.insert(1, Section::default());
        let report = stream.put_column(CENTER, -1, 0, true, column, false)?;
        let climate = &report["climate"];
        let first = if generated { "!" } else { " " };
        assert_eq!(climate["samples"], first.repeat(64) + &" ".repeat(128));
        assert_eq!(climate["minY"], -16);
        assert!(!climate["water"].as_str().unwrap().is_empty());
    }
    Ok(())
}

#[test]
fn biome_sampling_and_channel_separation() -> Result<()> {
    let mut grass = vec![0; 256 * 256 * 4];
    grass[..4].copy_from_slice(&[255, 0, 0, 255]);
    let mut stream = Stream::new(init(), &grass, &[])?;
    let mut c = col("test:grass");
    let s = c.sections.get_mut(&-1).unwrap();
    s.biomes = vec![json!("minecraft:plains"), json!("test:forest")];
    s.biome_ids = vec![1u64 << 58];
    s.block = vec![0x35; 2048];
    let report = stream.put_column(CENTER, -1, 0, true, c, false)?;
    assert_eq!(report["biome"], "test:forest");
    let climate = &report["climate"];
    assert_eq!(climate["minY"], -16);
    assert_eq!(
        climate["palette"],
        json!(["minecraft:plains", "test:forest"])
    );
    let samples = climate["samples"].as_str().unwrap().as_bytes();
    assert_eq!(samples.len(), 64);
    assert_eq!(samples[58], 34);
    assert_eq!(samples[42], 33);
    assert_eq!(climate["water"], "");
    let scene = stream.prepare(CENTER)?.unwrap();
    let pos = [-8, -1, 8];
    assert_eq!(scene.tint(1, pos), [1., 0., 0.]);
    assert_eq!(scene.water_tint(pos), [0., 1., 0.]);
    assert_eq!(scene.foliage_tint(pos), [0., 0., 1.]);
    assert_eq!(scene.light(pos), [15, 5]);
    assert_eq!(scene.light([-7, -1, 8]), [15, 3]);
    assert_eq!(scene.biome_id([-8, -5, 8]), 0);
    let mut replacement = col("test:lamp");
    replacement.sections.get_mut(&-1).unwrap().sky = vec![0x66; 2048];
    stream.put_column(CENTER, -1, 0, true, replacement, false)?;
    let scene = stream.prepare(CENTER)?.unwrap();
    assert_eq!(scene.light(pos), [6, 11]);
    assert_eq!(scene.block(pos), 2);
    Ok(())
}

#[test]
fn no_sky_applies_to_saved_light_gaps_and_unloaded_neighbors() -> Result<()> {
    let mut stream = Stream::new(init(), &[], &[])?;
    let mut column = col("test:lamp");
    column.sections.get_mut(&-1).unwrap().sky = vec![255; 2048];
    column.sections.insert(
        1,
        Section {
            states: vec![mca::air()],
            ..Default::default()
        },
    );
    stream.put_column(CENTER, -1, 0, false, column, false)?;
    let scene = stream.prepare(CENTER)?.unwrap();
    assert_eq!(scene.light([-5, -1, 5]), [0, 11]);
    assert!(scene.cells.iter().all(|cell| cell.light < 16));
    Ok(())
}

#[test]
fn submerged_camera_uses_the_host_fluid_without_a_water_block() -> Result<()> {
    let mut doc = init();
    doc["blockInfo"]["minecraft:water"] = json!({
        "fluid":{"texture":"test:blue","layer":"translucent","tint":"water"}
    });
    let mut stream = Stream::new(doc, &[], &[])?;
    let report = stream.put_column(CENTER, -1, 0, true, col("minecraft:bubble_column"), false)?;
    let water = report["climate"]["water"].as_str().unwrap();
    assert_eq!(
        water.encode_utf16().collect::<Vec<_>>(),
        [32, 8 * 4096, 4096 + 32]
    );
    let previous = stream.prepare(CENTER)?.unwrap().cells.clone();
    stream.report_climate = false;
    let mut compact =
        stream.put_column(CENTER, -1, 0, true, col("minecraft:bubble_column"), false)?;
    assert!(compact.get("climate").is_none());
    compact["climate"] = report["climate"].clone();
    assert_eq!(compact, report);
    assert_eq!(stream.prepare(CENTER)?.unwrap().cells, previous);
    Ok(())
}

#[test]
fn outside_models_keep_scalar_nbt_and_use_current_atlas() -> Result<()> {
    let mut stream = Stream::new(init(), &[], &[])?;
    let bytes=b"\x0a\0\0\x09\0\x08sections\x0a\0\0\0\x01\x01\0\x01Y\0\0\x09\0\x0eblock_entities\x0a\0\0\0\x01\x08\0\x02id\0\x0btest:marker\x03\0\x01x\xff\xff\xff\xff\x03\0\x01y\0\0\0\x20\x03\0\x01z\0\0\0\0\x01\0\x04kind\x02\0\0";
    stream.put(CENTER, [-1, 0], false, CardinalLighting::Nether, bytes, &[])?;
    assert_eq!(stream.bounds(CENTER), Some((-1, 0, 0, 2, false)));
    let scene = stream.prepare(CENTER)?.unwrap();
    assert_eq!(scene.cardinal, CardinalLighting::Nether);
    assert!(!scene.section_nonempty(0));
    assert!(scene.section_nonempty(2));
    assert_eq!(scene.instances.len(), 1);
    assert_eq!(scene.instances[0].quads[0].texture, 2);
    assert_eq!(
        crate::mesher::mesh(scene, [-16, 32, 0])
            .opaque
            .vertices
            .len(),
        4
    );
    stream.put_column(
        "world|overworld|0,0",
        0,
        0,
        true,
        col("minecraft:air"),
        false,
    )?;
    assert_eq!(stream.prepare(CENTER)?.unwrap().instances.len(), 1);
    Ok(())
}

#[test]
fn broken_model_is_a_mesh_error_not_a_terrain_error() -> Result<()> {
    let mut doc = init();
    doc["bundle"]["blockstates"]["minecraft:stone"] =
        json!({"variants":{"":{"model":"test:marker"}}});
    doc["bundle"]["models"]["test:marker"]["elements"][0]["from"] = Value::Null;
    let mut stream = Stream::new(doc, &[], &[])?;
    stream.put_column(CENTER, -1, 0, true, col("minecraft:stone"), false)?;
    assert_eq!(stream.len(), 1);
    assert!(stream.prepare(CENTER).is_err());
    stream.put_column(CENTER, -1, 0, true, col("minecraft:air"), false)?;
    assert!(stream.prepare(CENTER)?.is_some());
    Ok(())
}

#[test]
fn conduit_uses_water_and_frame_across_all_four_columns() -> Result<()> {
    let mut doc = init();
    doc["bundle"] = crate::resources::builtin()?;
    for skin in ["base", "cage", "closed_eye", "open_eye"] {
        doc["atlasIndex"][format!("minecraft:entity/conduit/{skin}")] = json!({});
    }
    doc["blockInfo"]["minecraft:water"] = json!({"fluid":{"texture":"test:blue"}});
    let mut stream = Stream::new(doc, &[], &[])?;
    let pos = [-1, -8, 15];
    let closed = stream.ids["minecraft:entity/conduit/closed_eye"];
    let open = stream.ids["minecraft:entity/conduit/open_eye"];
    let ring: Vec<_> = crate::model::Conduit::frame(pos).collect();
    assert_eq!(ring.len(), 42);
    for (blocks, wet, eye) in [
        (15, true, None),
        (16, true, Some(closed)),
        (41, true, Some(closed)),
        (42, true, Some(open)),
        (42, false, None),
    ] {
        for cx in -1..=0 {
            for cz in 0..=1 {
                let key = format!("world|overworld|{cx},{cz}");
                let mut column = col("minecraft:water");
                let s = column.sections.get_mut(&-1).unwrap();
                s.states.extend([
                    json!({"name":"minecraft:conduit","properties":{"waterlogged":"true"}}),
                    json!({"name":"minecraft:prismarine","properties":{}}),
                    crate::mca::air(),
                ]);
                s.blocks.resize(256, 0);
                let mut place = |[x, y, z]: [i32; 3], slot: u64| {
                    if x.div_euclid(16) == cx && z.div_euclid(16) == cz {
                        s.blocks[((y & 15) * 16 + (z & 15)) as usize] |= slot << ((x & 15) * 4);
                    }
                };
                place(pos, 1);
                for &p in &ring[..blocks] {
                    place(p, 2);
                }
                if !wet {
                    place([0, -8, 16], 3);
                }
                stream.put_column(&key, cx, cz, true, column, false)?;
            }
        }
        let scene = stream.prepare(CENTER)?.unwrap();
        let count = scene.frame_counts[&pos];
        assert_eq!(count, if wet { blocks } else { 0 });
        let frame = scene.states[scene.block(pos)].conduit.as_ref().unwrap();
        assert_eq!(
            frame.pose(count).map(|v| v.quads.last().unwrap().texture),
            eye
        );
    }
    Ok(())
}
