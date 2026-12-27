//! The asset-free regression sample from the initial benchmark. Normal
//! previews use --scene and take both materials and geometry from the pack.
use crate::{atlas::Atlas, scene::Scene};
use serde_json::json;

pub fn tower() -> (serde_json::Value, Vec<u8>) {
    let mut bytes = vec![0u8; 64 * 64 * 48 * 4];
    for (i, cell) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        cell[3] = 0xf0;
        let (x, y, z) = (i % 64, i / 4096, i / 64 % 64);
        if !(3..=60).contains(&x) || !(3..=60).contains(&z) {
            continue;
        }
        let end = x == 3 || x == 60;
        let wall = end || z == 3 || z == 60;
        let edge = if end { z } else { x };
        if y.is_multiple_of(6)
            || y == 47
            || x.is_multiple_of(8) && z.is_multiple_of(8)
            || wall && (matches!(y % 6, 1 | 5) || edge.is_multiple_of(6))
        {
            cell[0] = 1;
        } else if wall {
            cell[0] = 2;
        }
    }
    let mut doc = json!({
        "origin":[0,0,0],"size":[64,48,64],
        "palette":[{"name":"minecraft:air","properties":{}},{"name":"minecraft:bricks","properties":{}},{"name":"minecraft:light_blue_stained_glass","properties":{}}],
        "biomeNames":["minecraft:plains"],"entities":[],"blockEntities":[],"missingLight":[],
        "camera":{"eye":[32.+110.*0.6_f64.sin(),67.,32.+110.*0.6_f64.cos()],"target":[32,22,32],"fov":45},
        "patch":[[42,28,60,0]],"brush":[],
        "biomes":[{"grass":[1,1,1],"foliage":[1,1,1],"water":[1,1,1]}]
    });
    for x in 28..36 {
        for y in 14..18 {
            doc["brush"]
                .as_array_mut()
                .unwrap()
                .push(json!([x, y, 60, 0]));
        }
    }
    (doc, bytes)
}

pub fn world() -> Scene {
    let (mut doc, bytes) = tower();
    let mut faces = json!({});
    for d in ["up", "down", "north", "south", "east", "west"] {
        faces[d] = json!({"texture":"#all","cullface":d});
    }
    for (i, name) in ["test:brick", "test:glass"].iter().enumerate() {
        doc["palette"][i + 1]["name"] = json!(name);
        doc["blockInfo"][name] = json!({"occludes":i==0,"layer":if i==0{"opaque"}else{"translucent"},"filter":if i==0{15}else{0},"tint":"none","cullSameBlock":true});
        doc["bundle"]["blockstates"][name] = json!({"variants":{"":{"model":name}}});
        doc["bundle"]["models"][name] = json!({"textures":{"all":name},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":faces}]});
        doc["atlas"][name] =
            json!({"u0":i as f32/2.+0.05,"v0":0.05,"u1":i as f32/2.+0.45,"v1":0.95});
        doc["textureHasAlpha"][name] = json!(i == 1);
    }
    let atlas = Atlas {
        width: 2,
        height: 1,
        pixels: vec![204, 183, 151, 255, 43, 130, 168, 150],
        table: vec![],
    };
    Scene::build(&doc, &bytes, atlas, crate::light::Lighting::Stored)
        .expect("invalid regression sample")
}

/// One palette for close, distant and vertical sampling tests. The host
/// models deliberately use the same texture in both wet and dry states.
#[cfg(test)]
pub(crate) fn liquids() -> Scene {
    let mut doc = json!({
        "origin":[0,0,0], "size":[32,16,16],
        "camera":{"eye":[0,2,5],"target":[0,0,0]},
        "biomes":[{"grass":[0,1,0],"foliage":[0,1,0],"water":[0,0,1]}],
        "blockInfo":{
            "minecraft:water":{"fluid":{"texture":"test:water","flowTexture":"test:flow",
                "overlayTexture":"test:overlay","tint":"water"}},
            "test:other":{"fluid":{"texture":"test:water","tint":"none"}}
        },
        "palette":[
            {"name":"minecraft:air"},
            {"name":"minecraft:water","properties":{"level":"0"}},
            {"name":"minecraft:light","properties":{"level":"7","waterlogged":"true"}},
            {"name":"minecraft:bubble_column","properties":{"drag":"false"}},
            {"name":"minecraft:stone_slab","properties":{"type":"bottom","waterlogged":"true"}},
            {"name":"minecraft:stone_slab","properties":{"type":"top","waterlogged":"true"}},
            {"name":"minecraft:stone_slab","properties":{"type":"bottom","waterlogged":"false"}},
            {"name":"minecraft:glass"},
            {"name":"test:other"},
            {"name":"minecraft:seagrass"},
            {"name":"minecraft:water","properties":{"level":"5"}},
            {"name":"minecraft:stone_stairs","properties":{"waterlogged":"true"}},
            {"name":"minecraft:cobweb"},
            {"name":"minecraft:bamboo_sapling"}
        ],
        "bundle":{
            "blockstates":{"minecraft:stone_stairs":{"variants":{"":{"model":"test:step"}}},
            "minecraft:stone_slab":{"variants":{
                "type=top":{"model":"test:top"},"type=bottom":{"model":"test:bottom"}
            }}},
            "models":{"test:empty":{"textures":{"particle":"test:block"}}}
        }
    });
    for name in [
        "minecraft:light",
        "minecraft:bubble_column",
        "minecraft:seagrass",
        "minecraft:glass",
        "minecraft:cobweb",
        "minecraft:bamboo_sapling",
    ] {
        doc["bundle"]["blockstates"][name] = json!({"variants":{"":{"model":"test:empty"}}});
    }
    let mut faces = json!({});
    for dir in ["up", "down", "north", "south", "east", "west"] {
        faces[dir] = json!({"texture":"test:block"});
    }
    for (name, y) in [("test:bottom", 0), ("test:top", 8)] {
        doc["bundle"]["models"][name] =
            json!({"elements":[{"from":[0,y,0],"to":[16,y+8,16],"faces":faces}]});
    }
    for name in ["test:block", "test:water", "test:flow", "test:overlay"] {
        doc["atlas"][name] = json!({"u0":0,"v0":0,"u1":1,"v1":1});
    }
    doc["bundle"]["models"]["test:step"] = json!({"elements":[
        {"from":[0,0,0],"to":[16,8,16],"faces":faces},
        {"from":[0,8,0],"to":[16,16,8],"faces":faces}
    ]});
    let atlas = Atlas {
        width: 1,
        height: 1,
        pixels: vec![255; 4],
        table: vec![],
    };
    Scene::build(
        &doc,
        &[0, 0, 0, 240].repeat(8192),
        atlas,
        crate::light::Lighting::Stored,
    )
    .unwrap()
}
