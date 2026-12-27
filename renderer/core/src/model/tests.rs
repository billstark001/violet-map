use super::*;

fn atlas() -> HashMap<String, u32> {
    HashMap::from([
        ("minecraft:block/stone".into(), 7),
        ("test:skin".into(), 11),
        (MISSING.into(), 99),
    ])
}

fn slab() -> Value {
    json!({
        "elements": [{
            "from": [0, 0, 0], "to": [8, 16, 16],
            "faces": {"up": {"texture": "block/stone", "cullface": "up"}}
        }]
    })
}

#[test]
fn shared_geometry_rebinds_changed_and_missing_sprite_ids() {
    let bundle = json!({"models":{"minecraft:slab":slab()}});
    let mut shared = Cache::default();
    let mut textures = atlas();
    for (idx, expected) in [(None, 99), (Some(18), 18), (Some(4), 4), (None, 99)] {
        textures.remove("minecraft:block/stone");
        if let Some(n) = idx {
            textures.insert("minecraft:block/stone".into(), n);
        }
        let mut baker = Baker::new(&bundle, &textures).with_cache(&mut shared);
        let quad = baker.model_rotated("slab", 90, 0, true).remove(0);
        assert_eq!(quad.texture, expected);
        assert_eq!(
            quad,
            Baker::new(&bundle, &textures).model_rotated("slab", 90, 0, true)[0]
        );
    }
    assert_eq!((shared.hits, shared.misses), (3, 1));
}

#[test]
fn variant_order_weights_and_cache() {
    let bundle = json!({
        "blockstates": {"test:block": {"variants": {
            "facing=east,lit=true": [
                {"model": "block/slab", "weight": 3},
                null, {"model": null},
                {"model": "minecraft:block/slab", "weight": -2, "y": 90},
                {"model": "block/slab", "weight": 0, "y": -270}
            ],
            "": {"model": "block/slab"}
        }}},
        "models": {"minecraft:block/slab": slab()}
    });
    let textures = atlas();
    let mut baker = Baker::new(&bundle, &textures);
    let state = json!({"name":"test:block", "properties":{"lit":"true", "facing":"east"}});
    let mut choices = baker.bake(&state);
    assert_eq!(
        choices.iter().map(|v| v.weight).collect::<Vec<_>>(),
        [3, 1, 1]
    );
    assert_eq!(choices[0].quads, baker.model("block/slab"));
    assert_ne!(choices[0].quads, choices[1].quads);
    assert_eq!(choices[1].quads, choices[2].quads);
    assert_eq!(
        choices[1].quads,
        baker.model_rotated("block/slab", 450, 0, false)
    );
    assert_eq!(baker.models.len(), 2);
    choices[0].quads.clear();
    let reordered = json!({"properties":{"facing":"east","lit":"true"},"name":"test:block"});
    assert_eq!(baker.bake(&reordered)[0].quads[0].texture, 7);
    assert_eq!(baker.states.len(), 1);
    assert_eq!(
        baker
            .bake(&json!({"name":"test:block","properties":{}}))
            .len(),
        1
    );
}

#[test]
fn multipart_conditions_and_malformed_entries() {
    let bundle = json!({
        "blockstates": {"test:block": {"multipart": [
            null, {"when": {"OR":"invalid"}, "apply":{"model":"slab"}},
            {"apply": {"model":null}}, {"apply":{"model":"slab"}},
            {"when": {"AND": [{"lit":true}, {"OR":[{"n":2}, {"facing":"east|north"}]}]},
             "apply":[{"model":"slab", "x":90, "y":90}, {"model":"slab", "x":-90}]}
        ]}},
        "models":{"minecraft:slab":slab()}
    });
    let textures = atlas();
    let mut baker = Baker::new(&bundle, &textures);
    let mut state = json!({"name":"test:block","properties":{"lit":"true","facing":"north"}});
    let variants = baker.bake(&state);
    assert_eq!(variants.len(), 1);
    let quads = &variants[0].quads;
    assert_eq!(quads.iter().map(|q| q.face).collect::<Vec<_>>(), [1, 5, 3]);
    assert!(quads.iter().all(|q| q.cull == Some(q.face)));
    state["properties"]["lit"] = json!("false");
    assert_eq!(baker.bake(&state)[0].quads.len(), 1);
}

#[test]
fn inherited_entity_texture_variables_and_face_metadata() {
    let bundle = json!({"models": {
        "test:entity": {
            "parent":"block/base", "texture_size":[0,16],
            "textures":{"constructor":"#toString", "toString":{"sprite":"test:skin"}}
        },
        "minecraft:block/base": {
            "textures":{"constructor":"block/stone", "__proto__":"block/stone"},
            "ambientocclusion":false, "texture_size":[64,32],
            "elements":[{
                "from":[-8,0,0], "to":[8,32,16], "shade":false,
                "faces":{
                    "up":{"texture":"#constructor","tintindex":2,"uv":[2,4,10,24],"rotation":90},
                    "north":{"texture":"__proto__"}, "south":{"texture":"#hasOwnProperty"}
                }
            }]
        }
    }});
    let textures = atlas();
    let quads = Baker::new(&bundle, &textures).model("test:entity");
    assert_eq!(
        quads.iter().map(|q| q.texture).collect::<Vec<_>>(),
        [11, 7, 99]
    );
    assert_eq!(quads[0].positions[0], [-0.5, 2.0, 0.0]);
    assert_eq!(quads[0].uvs, [[10., 4.], [10., 24.], [2., 24.], [2., 4.]]);
    assert_eq!(quads[0].tint, 2);
    assert_eq!(quads[1].tint, -1);
    assert!(
        quads
            .iter()
            .all(|q| q.uv_scale == [64., 32.] && !q.ao && !q.shade && q.cull.is_none())
    );
}

#[test]
fn uv_lock_matches_rotated_corners_on_half_width_faces() {
    let bundle = json!({"models":{"minecraft:slab":slab()}});
    let textures = atlas();
    let mut baker = Baker::new(&bundle, &textures);
    let plain = baker.model_rotated("slab", 90, 0, false);
    let locked = baker.model_rotated("slab", 90, 0, true);
    assert_eq!(plain[0].positions, locked[0].positions);
    assert_eq!(plain[0].uvs, [[0., 0.], [8., 0.], [8., 16.], [0., 16.]]);
    assert_eq!(locked[0].uvs, [[16., 0.], [16., 8.], [0., 8.], [0., 0.]]);
}

#[test]
fn element_rotations_rescale_and_invalid_faces() {
    let mut bundle = json!({"models":{"test:m":{"elements":[{
        "from":[0,0,0],"to":[16,16,16],
        "rotation":{"origin":[8,8,8],"axis":"x","angle":90,"rescale":true},
        "faces":{"north":{"texture":"block/stone"}, "invalid":{"texture":"block/stone"}, "east":null}
    }]}}});
    let textures = atlas();
    let quads = Baker::new(&bundle, &textures).model("test:m");
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].face, 1);
    assert!(
        quads[0]
            .positions
            .iter()
            .flatten()
            .all(|n| n.is_finite() && n.abs() < 2.0)
    );
    let element = &mut bundle["models"]["test:m"]["elements"][0];
    element["rotation"]["axis"] = json!("y");
    element["rotation"]["angle"] = json!(45);
    let rotated = Baker::new(&bundle, &textures).model("test:m");
    assert!((rotated[0].positions[0][2] + 0.5).abs() < 1e-6);
}

#[test]
fn missing_empty_unmatched_and_cyclic_resources() {
    let bundle = json!({
        "blockstates":{
            "test:empty":{"variants":{"":[]}},
            "test:unmatched":{"variants":{"facing=west":{"model":"slab"}}}
        },
        "models":{
            "test:a":{"parent":"test:b", "textures":{"a":"#b","b":"#a"}},
            "test:b":{"parent":"test:a", "elements":[{
                "from":[0,0,0], "to":[16,16,16], "faces":{"north":{"texture":"#a"}}
            }]},
            "test:empty":{"parent":"test:b","elements":[]},
            "test:builtin":{"parent":"builtin/entity"}
        }
    });
    let textures = atlas();
    let mut baker = Baker::new(&bundle, &textures);
    let state = |name| json!({"name":name,"properties":{}});
    assert!(baker.bake(&state("test:empty")).is_empty());
    assert!(baker.bake(&state("test:unmatched"))[0].quads.is_empty());
    assert!(baker.model("test:empty").is_empty());
    assert!(baker.model("test:builtin").is_empty());
    assert_eq!(baker.model("test:a")[0].texture, 99);
    let missing = &baker.bake(&state("test:missing"))[0].quads;
    assert_eq!(missing.len(), 6);
    for (i, quad) in missing.iter().enumerate() {
        assert_eq!(quad.face, i);
        assert_eq!(quad.cull, Some(i));
        assert_eq!(quad.texture, 99);
    }
    assert_eq!(baker.model("test:absent"), *missing);
}

#[test]
fn element_light_and_shade_override_survive_model_rotation() {
    let mut model = slab();
    let element = &mut model["elements"][0];
    element["shade_direction_override"] = json!("north");
    element["light_emission"] = json!(9);
    let bundle = json!({"models":{"minecraft:slab":model}});
    let q = Baker::new(&bundle, &atlas())
        .model_rotated("slab", 90, 0, false)
        .remove(0);
    assert_eq!(q.shade_direction, Some(2));
    assert_eq!(q.light_emission, 9);
    assert_eq!(q.color, [255; 3]);
}
