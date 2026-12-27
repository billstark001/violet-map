use super::*;

#[test]
fn height_candidates_preserve_stable_order() {
    for guess in 0usize..=32 {
        for words in 0..=65 {
            let mut reference: Vec<usize> = (1..=16)
                .filter(|width| 256usize.div_ceil(64 / width) == words)
                .collect();
            reference.sort_by_key(|width| width.abs_diff(guess));
            assert!(height_widths(guess, words).eq(reference));
        }
    }
}

#[test]
fn packed_indices_and_light_use_java_order() {
    let indices = unpack::<14>(&[(13 << 55) | 3 | (15 << 60), 22 | (11 << 5)], 5);
    assert_eq!(
        (indices[0], indices[11], indices[12], indices[13]),
        (3, 13, 22, 11)
    );
    assert_eq!(nibble(&[0xac], 0), 12);
    assert_eq!(nibble(&[0xac], 1), 10);
    assert_eq!(nibble(&[], 0), 0);
}

#[test]
fn legacy_and_compact_palettes_and_truncated_nbt() {
    for (kind, entries) in [
        (8, &b"\x00\x03air\x00\x05stone"[..]),
        (
            10,
            &b"\x08\x00\x04Name\x00\x03air\x00\x08\x00\x04Name\x00\x05stone\x00"[..],
        ),
        (
            10,
            &b"\x08\x00\x00\x00\x03air\x00\x08\x00\x02id\x00\x05stone\x00"[..],
        ),
    ] {
        let mut bytes = b"\x0a\0\0\x09\0\x08sections\x0a\0\0\0\x01\x01\0\x01Y\xff\x0a\0\x0cblock_states\x09\0\x07palette".to_vec();
        bytes.extend([kind, 0, 0, 0, 2]);
        bytes.extend_from_slice(entries);
        let mut missing = bytes.clone();
        missing.extend([0, 0, 0]);
        assert!(nbt::parse(&missing).is_err());
        bytes.extend_from_slice(b"\x0c\x00\x04data\x00\x00\x01\x00");
        bytes.resize(bytes.len() + 256 * 8, 0);
        bytes.extend([0, 0, 0]);
        let col = nbt::parse(&bytes).unwrap();
        let states = &col.sections[&-1].states;
        assert!(is_air(&states[0]));
        assert_eq!(states[1], json!({"name":"minecraft:stone","properties":{}}));
        for end in 0..bytes.len() {
            assert!(nbt::parse(&bytes[..end]).is_err());
        }
    }
}

#[test]
fn selection_preserves_air_biome_lighting_and_entity_bounds() {
    let mut selection = Selection {
        origin: [-16, -16, 0],
        size: [16; 3],
        cells: vec![0; 4096 * 4],
        palette: vec![air()],
        indices: HashMap::new(),
        biomes: vec![json!("minecraft:plains")],
        missing: vec![],
        objects: vec![],
        entities: vec![],
        version: 0,
    };
    let mut col = Column {
        x: Some(-1),
        z: Some(0),
        version: Some(5023),
        entities: vec![
            json!({"position":[-0.01,-1,1]}),
            json!({"position":[0,-1,0]}),
        ],
        ..Default::default()
    };
    col.sections.insert(
        -1,
        Section {
            states: vec![air(), json!({"name":"minecraft:stone","properties":{}})],
            blocks: vec![1],
            biomes: vec![json!("minecraft:river"), json!("minecraft:swamp")],
            biome_ids: vec![1],
            block: vec![0x21],
            ..Default::default()
        },
    );
    selection.add(col).unwrap();
    assert_eq!(&selection.cells[..8], &[1, 0, 1, 1, 0, 0, 1, 0xf2]);
    assert_eq!(&selection.cells[16..20], &[0, 0, 2, 0xf0]);
    assert_eq!(
        selection.biomes,
        [
            json!("minecraft:plains"),
            json!("minecraft:swamp"),
            json!("minecraft:river")
        ]
    );
    assert_eq!(selection.entities.len(), 1);
    assert_eq!(selection.missing, [json!([-1, 0, true, false])]);
}

#[test]
fn reject_bad_selection_before_reading_files() {
    for (origin, size) in [
        ([1, 0, 0], [16; 3]),
        ([0; 3], [0; 3]),
        ([0; 3], [16, 17, 16]),
        ([i32::MAX - 15, 0, 0], [16; 3]),
    ] {
        assert!(read(Path::new("."), origin, size).is_err());
    }
}

#[test]
#[ignore = "requires VIOLET_MCA_TEST_SAVE and a matching TypeScript or --prepare fixture"]
fn compare_local_fixture() -> Result<()> {
    let save = std::env::var("VIOLET_MCA_TEST_SAVE")?;
    let path = std::env::var("VIOLET_MCA_TEST_FIXTURE")
        .unwrap_or_else(|_| "../results/fixtures/real".into());
    let dir = Path::new(&path);
    let mut expected: Value = serde_json::from_slice(&std::fs::read(dir.join("scene.json"))?)?;
    let (mut doc, cells) = read(
        Path::new(&save),
        serde_json::from_value(expected["origin"].clone())?,
        serde_json::from_value(expected["size"].clone())?,
    )?;
    let bytes = std::fs::read(dir.join("cells.bin"))?;
    assert_eq!(bytes.len(), cells.len());
    assert_eq!(
        bytes.iter().zip(&cells).position(|(l, r)| l != r),
        None,
        "first differing cell byte"
    );
    // Raw compact palettes omit default properties. Prepared snapshots and
    // streamed columns expand them when binding the client registry.
    if doc["worldDataVersion"].as_i64().is_some_and(|v| v >= 5023) {
        for source in [&mut doc, &mut expected] {
            for state in source["palette"].as_array_mut().unwrap() {
                crate::resources::fill_defaults(state)?;
            }
        }
    }
    // Pass both sides through the same JSON parser before comparing positions.
    let serialized: Value = serde_json::from_slice(&serde_json::to_vec(&doc)?)?;
    for (field, value) in serialized.as_object().unwrap() {
        assert_eq!(value, &expected[field], "mismatch in {field}");
    }
    Ok(())
}

#[test]
#[ignore = "requires VIOLET_MCA_TEST_SAVE and a matching TypeScript or --prepare fixture"]
fn stream_matches_fixture_interior_and_halos() -> Result<()> {
    let save = std::path::PathBuf::from(std::env::var("VIOLET_MCA_TEST_SAVE")?);
    let modern = save.join("dimensions/minecraft/overworld");
    let world = if modern.join("region").is_dir() {
        modern
    } else {
        save
    };
    let dir = std::path::PathBuf::from(
        std::env::var("VIOLET_MCA_TEST_FIXTURE")
            .unwrap_or_else(|_| "../results/fixtures/real".into()),
    );
    let mut doc: Value = serde_json::from_slice(&std::fs::read(dir.join("scene.json"))?)?;
    let cells = std::fs::read(dir.join("cells.bin"))?;
    let [x, y, z]: [i32; 3] = serde_json::from_value(doc["origin"].clone())?;
    let [w, h, d]: [i32; 3] = serde_json::from_value(doc["size"].clone())?;
    doc["atlasIndex"] = doc["atlas"].take();
    let palette = doc["palette"].take();
    let biome_names = doc["biomeNames"].take();
    let missing = doc["missingLight"].take();
    let mut terrain = Regions::new(world.join("region"));
    let mut entities = Regions::new(world.join("entities"));
    let mut stream = crate::stream::Stream::new(doc, &[], &[])?;
    let mut keys = Vec::new();
    for cx in x / 16..(x + w) / 16 {
        for cz in z / 16..(z + d) / 16 {
            let key = format!("fixture|overworld|{cx},{cz}");
            let raw = terrain
                .chunk(cx, cz)?
                .context("missing terrain")?
                .decode()?;
            let side = entities
                .chunk(cx, cz)?
                .map(|c| c.decode())
                .transpose()?
                .unwrap_or_default();
            stream.put(&key, [cx, cz], true, Default::default(), &raw, &side)?;
            keys.push((key, cx, cz));
        }
    }
    let names = stream.biome_names().to_vec();
    for (key, cx, cz) in keys {
        let scene = stream.prepare(&key)?.context("missing column")?;
        for wz in (cz * 16 - 1).max(z)..(cz * 16 + 17).min(z + d) {
            for wx in (cx * 16 - 1).max(x)..(cx * 16 + 17).min(x + w) {
                let mask = missing
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|entry| entry[0] == wx.div_euclid(16) && entry[1] == wz.div_euclid(16))
                    .map_or(255, |e| {
                        (if e[2] == true { 0 } else { 240 }) | (if e[3] == true { 0 } else { 15 })
                    });
                for wy in y..y + h {
                    let p = [wx, wy, wz];
                    let n = 4 * ((wx - x) + w * ((wz - z) + d * (wy - y))) as usize;
                    let expected = &palette[u16::from_le_bytes([cells[n], cells[n + 1]]) as usize];
                    let state = &scene.states[scene.block(p)];
                    assert_eq!(state.name, expected["name"], "{p:?}");
                    assert_eq!(state.properties, expected["properties"], "{p:?}");
                    assert_eq!(
                        names[scene.biome_id(p) as usize],
                        biome_names[cells[n + 2] as usize],
                        "{p:?}"
                    );
                    let [sky, block] = scene.light(p);
                    assert_eq!(((sky << 4) | block) & mask, cells[n + 3] & mask, "{p:?}");
                }
            }
        }
    }
    Ok(())
}

fn biome_column(count: usize, data: &[u64], compounds: bool) -> Vec<u8> {
    let mut bytes =
        b"\x0a\0\0\x09\0\x08sections\x0a\0\0\0\x01\x01\0\x01Y\xff\x0a\0\x06biomes\x0c\0\x04data"
            .to_vec();
    bytes.extend((data.len() as i32).to_be_bytes());
    for word in data {
        bytes.extend(word.to_be_bytes());
    }
    bytes.extend(b"\x09\0\x07palette");
    bytes.push(if compounds { 10 } else { 8 });
    bytes.extend((count as i32).to_be_bytes());
    for i in 0..count {
        if compounds {
            bytes.extend(b"\x08\0\x02id");
        }
        let name = format!("biome_{i}");
        bytes.extend((name.len() as u16).to_be_bytes());
        bytes.extend(name.as_bytes());
        if compounds {
            bytes.push(0);
        }
    }
    bytes.extend([0, 0, 0]);
    bytes
}

#[test]
fn full_biome_grid_and_published_quarts_agree_in_both_readers() -> Result<()> {
    for count in [2usize, 3, 5, 17, 64] {
        let width = bits(count, 1);
        let per = 64 / width;
        let mut full = vec![0u64; 4096usize.div_ceil(per)];
        let mut compact = vec![0u64; 64usize.div_ceil(per)];
        for i in 0..64 {
            let (x, z, y) = (i % 4, i / 4 % 4, i / 16);
            let voxel = (y * 4 + 2) * 256 + (z * 4 + 2) * 16 + x * 4 + 2;
            let val = ((x + 3 * y + 5 * z + 1) % count) as u64;
            full[voxel / per] |= val << (voxel % per * width);
            compact[i / per] |= val << (i % per * width);
        }
        for read in [nbt::parse, nbt::parse_stream] {
            let raw = read(&biome_column(count, &full, true))?;
            let filtered = read(&biome_column(count, &compact, false))?;
            let a = &raw.sections[&-1];
            let b = &filtered.sections[&-1];
            assert_eq!(a.biomes, b.biomes);
            assert_eq!(a.biome_ids, compact);
            assert_eq!(a.biome_ids, b.biome_ids);
        }
    }
    Ok(())
}

#[test]
fn malformed_biome_grid_is_rejected_before_sampling() {
    assert!(nbt::parse(&biome_column(1, &[], false)).is_ok());
    for (count, words) in [(1, 1), (2, 2), (64, 409), (64, 411), (65, 456)] {
        assert!(nbt::parse(&biome_column(count, &vec![0; words], false)).is_err());
    }
    for len in [2, 128] {
        let mut words = vec![0; len];
        words[0] = 3; // Out of range, even though voxel zero is never sampled.
        assert!(nbt::parse(&biome_column(3, &words, true)).is_err());
    }
}
