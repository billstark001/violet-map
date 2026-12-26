use super::*;
fn world() -> Host {
    Host::empty([-16, 0, -16], [33, 32, 33]).unwrap()
}
fn count(h: &mut Host, r: Value) -> usize {
    h.brush(json!({"op":"count","region":r})).unwrap()["selected"]
        .as_u64()
        .unwrap() as usize
}
#[test]
fn bounded_primitives_include_boundary_and_handle_point_sizes() {
    let mut h = world();
    for (shape, n) in [
        (json!({"type":"box","from":[1,2,1],"to":[-1,0,-1]}), 27),
        (json!({"type":"sphere","center":[0,2,0],"radius":1}), 7),
        (
            json!({"type":"ellipsoid","center":[0,2,0],"radii":[1,0,1]}),
            5,
        ),
        (
            json!({"type":"cylinder","center":[0,0,0],"radius":1,"height":3}),
            15,
        ),
        (
            json!({"type":"pyramid","center":[0,0,0],"radius":2,"height":3}),
            35,
        ),
        (
            json!({"type":"cone","center":[0,0,0],"radius":2,"height":3}),
            19,
        ),
        (
            json!({"type":"polygon","vertices":[[0,0],[0,2],[2,0]],"y":[3,2]}),
            12,
        ),
        (
            json!({"type":"polygon","vertices":[[0,0],[2,0],[2,2],[1,2],[1,3],[0,3]],"y":[2,2]}),
            11,
        ),
        (
            json!({"type":"line","from":[-1,2,1],"to":[1,2,1],"radius":1}),
            17,
        ),
        (
            json!({"type":"path","points":[[-2,1,0],[0,1,0],[0,1,2]]}),
            5,
        ),
        (
            json!({"type":"spline","points":[[-2,1,0],[0,1,0],[2,1,0]]}),
            5,
        ),
        (
            json!({"type":"bezier","points":[[-2,1,0],[-1,1,0],[1,1,0],[2,1,0]]}),
            5,
        ),
    ] {
        assert_eq!(count(&mut h, shape.clone()), n, "{shape}");
    }
}

#[test]
fn morph_and_boolean_composition() -> Result<()> {
    let mut h = world();
    h.brush(
        json!({"op":"select","name":"seed","region":{"type":"points","points":[[0,4,0],[0,4,0]]}}),
    )?;
    let expanded = json!({"type":"dilate","region":"seed","radius":1});
    assert_eq!(count(&mut h, expanded.clone()), 7);
    assert_eq!(
        count(&mut h, json!({"type":"erode","region":expanded,"radius":1})),
        1
    );
    assert_eq!(
        count(
            &mut h,
            json!({"type":"difference","regions":[expanded,"seed"]})
        ),
        6
    );
    let neighbor = json!({"type":"shift","region":"seed","offset":[1,0,0]});
    assert_eq!(
        count(&mut h, json!({"type":"union","regions":[neighbor,"seed"]})),
        2
    );
    assert_eq!(
        count(
            &mut h,
            json!({"type":"intersect","regions":[neighbor,"seed"]})
        ),
        0
    );
    let cube = json!({"type":"box","from":[1,2,1],"to":[-1,0,-1]});
    assert_eq!(
        count(&mut h, json!({"type":"shell","region":cube,"thickness":1})),
        26
    );
    let walls = h.brush(json!({"op":"walls","region":cube,"pattern":"stone"}))?;
    assert_eq!(walls["changed"], 24);
    h.brush(json!({"op":"fill","region":cube,"pattern":"andesite"}))?;
    h.brush(json!({"op":"hollow","region":cube}))?;
    assert_eq!(h.get([0, 1, 0])?, "air");
    assert_eq!(h.get([0, 0, 0])?, "andesite");
    Ok(())
}

#[test]
fn queries_resolve_visible_layer_footprints() -> Result<()> {
    let mut h = world();
    h.layer("roof", "town/hall")?;
    h.put([0, 2, 0], "stone")?;
    h.stack.layers[0].flags.tags.insert("surface".into());
    h.layer("deck", "town")?;
    h.put([0, 1, 0], "spruce_planks")?;
    assert_eq!(count(&mut h, json!({"type":"layer","name":"deck"})), 1);
    assert_eq!(count(&mut h, json!({"type":"tag","name":"surface"})), 1);
    assert_eq!(count(&mut h, json!({"type":"group","name":"town"})), 2);
    h.stack.groups.get_mut("town/hall").unwrap().hidden = true;
    assert_eq!(count(&mut h, json!({"type":"group","name":"town"})), 1);
    Ok(())
}

#[test]
fn masks_read_pre_edit_state_and_region_flood_is_finite() -> Result<()> {
    // Protected blocks must be part of the snapshot. Seeding the selection
    // with put() would itself create a write inside the protected region.
    let mut base = crate::Base::blank([-1, 0, -1], [10, 4, 4])?;
    base.palette.push("bricks".into());
    base.cells = vec![0; 10 * 4 * 4 * 4];
    base.cells[4 * (1 + 10 * (1 + 4 * 2))] = 1;
    let mut h = Host::new(Arc::new(base));
    h.protect("do not modify", [0, 2, 0], [0, 2, 0])?;
    let edit=h.brush(json!({"op":"replace","from":[0,2,0],"to":[7,2,0],"pattern":"bricks",
        "mask":{"all":[{"original":true,"blocks":["air"]},{"offset":[-1,0,0],"blocks":["minecraft:bricks"]}]}}))?;
    assert_eq!(edit["written"], 1);
    assert_eq!(h.get([1, 2, 0])?, "bricks");
    assert_eq!(h.get([2, 2, 0])?, "air");
    h.put([2, 2, 1], "bricks")?;
    let flood = json!({"type":"flood","seed":[0,2,0],"from":[0,2,0],"to":[3,2,1]});
    assert_eq!(count(&mut h, flood), 2);
    assert!(h.protect("too late", [1, 2, 0], [1, 2, 0]).is_err());
    let edit=h.brush(json!({"op":"replace","from":[0,2,0],"to":[7,2,1],
        "pattern":"glass","mask":{"not":{"protected":true},"surface":true,"any":[{"blocks":["b*"]}]}}))?;
    assert_eq!(edit["changed"], 2);
    assert_eq!(h.get([0, 2, 0])?, "bricks");
    Ok(())
}

#[test]
fn procedural_patterns_stable_across_subdivision() -> Result<()> {
    for pattern in [
        json!({"type":"weighted","weights":[2,1],"states":["cobblestone","gravel"],"seed":133}),
        json!({"type":"checker","size":2,"states":["gold_block","dirt"]}),
        json!({"type":"field","states":["dirt","stone","air"],"field":{"type":"noise","scale":4,"seed":44}}),
    ] {
        let mut h = world();
        let mut separate = world();
        h.brush(json!({"op":"fill","from":[-8,1,-8],"to":[7,1,7],"pattern":pattern}))?;
        for x in -8..8 {
            separate.brush(json!({"op":"fill","from":[x,1,7],"to":[x,1,-8],"pattern":pattern}))?;
        }
        assert_eq!(h.grid, separate.grid);
    }
    Ok(())
}

#[test]
fn gradients_and_fields_can_drive_masks_and_materials() -> Result<()> {
    let mut h = world();
    let gradient = json!({"type":"linear","from":[0,0,0],"to":[0,4,0]});
    let radial = json!({"type":"radial","center":[0,0,0],"radius":2});
    let mixed = json!({"type":"multiply","a":gradient,"b":{"type":"invert","field":radial}});
    let samples =
        h.brush(json!({"op":"sample","field":mixed,"points":[[0,0,0],[0,1,0],[0,2,0],[0,10,0]]}))?;
    assert_eq!(samples["values"], json!([0.0, 0.125, 0.5, 1.0]));
    h.brush(json!({"op":"fill","from":[0,0,0],"to":[0,4,0],"mask":{"field":gradient,"range":[0.25,1.0]},"pattern":{"type":"field","states":["stone","dirt"],"field":gradient}}))?;
    assert_eq!(h.get([0, 0, 0])?, "air");
    assert_eq!(h.get([0, 1, 0])?, "stone");
    assert_eq!(h.get([0, 4, 0])?, "dirt");
    Ok(())
}

#[test]
fn clipboard_rotation_mask_and_grid_array() -> Result<()> {
    let mut h = world();
    h.put([0, 0, 0], "oak_log[axis=x]")?;
    h.put([1, 0, 0], "oak_stairs[facing=north,half=top]")?;
    h.brush(json!({"op":"copy","from":[0,0,0],"to":[2,0,0],"skip_air":true}))?;
    h.brush(json!({"op":"paste","to":[0,1,0],"rotate":90}))?;
    assert!(h.get([0, 1, 0])?.contains("axis=z"));
    assert!(h.get([0, 1, 1])?.contains("facing=east"));
    h.brush(json!({"op":"replace","from":[0,1,0],"to":[0,1,1],"mask":{"blocks":["*_stairs"]},"pattern":"spruce_stairs[half=bottom]","preserve_properties":true}))?;
    assert!(h.get([0, 1, 1])?.starts_with("spruce_stairs"));
    assert!(h.get([0, 1, 1])?.contains("half=bottom"));
    assert!(h.get([0, 1, 1])?.contains("facing=east"));
    let result=h.brush(json!({"op":"clone","to":[2,2,2],"distribution":{"type":"grid","size":[3,2,1],"spacing":[4,3,0]}}))?;
    assert_eq!(result["written"], 12);
    assert!(h.get([11, 5, 2])?.starts_with("oak_stairs"));
    h.brush(json!({"op":"clone","to":[0,8,0],"turn":90,"distribution":{"type":"radial","radius":8,"count":4}}))?;
    assert!(h.get([8, 8, 1])?.contains("facing=east"));
    Ok(())
}

#[test]
fn moving_copies_overlapping_regions_before_clearing() -> Result<()> {
    let mut h = world();
    h.put([0, 2, 0], "brick_stairs[facing=west]")?;
    h.put([1, 2, 0], "bricks")?;
    h.brush(json!({"op":"move","from":[0,2,0],"to":[1,2,0],"offset":[1,0,0]}))?;
    assert_eq!(h.get([0, 2, 0])?, "air");
    assert_eq!(h.get([1, 2, 0])?, "brick_stairs[facing=west]");
    assert_eq!(h.get([2, 2, 0])?, "bricks");
    h.brush(json!({"op":"stack","from":[1,2,0],"to":[2,2,0],"step":[0,1,0],"count":4}))?;
    assert_eq!(h.get([2, 6, 0])?, "bricks");
    h.brush(json!({"op":"cut","from":[1,6,0],"to":[2,6,0]}))?;
    assert_eq!(h.get([2, 6, 0])?, "air");
    h.brush(json!({"op":"paste","to":[0,8,0],"mirror":"x"}))?;
    assert!(h.get([0, 8, 0])?.contains("facing=east"));
    assert_eq!(h.get([-1, 8, 0])?, "bricks");
    Ok(())
}

#[test]
fn terrain_smoothing_flatten_and_cover() -> Result<()> {
    let mut h = world();
    h.brush(json!({"op":"fill","from":[-1,0,-1],"to":[1,2,1],"pattern":"stone"}))?;
    h.put([0, 3, 0], "stone")?;
    h.put([0, 4, 0], "stone")?;
    h.brush(json!({"op":"smooth","from":[-1,0,-1],"to":[1,5,1]}))?;
    assert_eq!(h.get([0, 3, 0])?, "air");
    h.brush(json!({"op":"flatten","from":[-1,0,-1],"to":[1,5,1],"y":4}))?;
    h.brush(json!({"op":"naturalize","from":[-1,0,-1],"to":[1,5,1],"depth":2}))?;
    h.brush(json!({"op":"overlay","from":[-1,0,-1],"to":[1,5,1],"pattern":"short_grass"}))?;
    for (y, block) in [
        "stone",
        "stone",
        "dirt",
        "dirt",
        "grass_block",
        "short_grass",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(material::name(h.get([0, y as i32, 0])?), block);
    }
    Ok(())
}

#[test]
fn invalid_or_unbounded_requests_do_not_leak_edits() -> Result<()> {
    let mut h = world();
    h.protect("building", [2, 1, 0], [2, 1, 0])?;
    for spec in [
        json!({"op":"fill","from":[0,1,0],"to":[2,1,0],"pattern":"stone"}),
        json!({"op":"fill","from":[0,1,0],"to":[1,1,0],"pattern":"stone","maks":{"blocks":["air"]}}),
        json!({"op":"replace","from":[0,1,0],"to":[1,1,0],"pattern":"stone"}),
        json!({"op":"sphere","center":[0,2,0],"radius":2147483647,"pattern":"stone"}),
        json!({"op":"sphere","center":[0,2,0],"radius":-1,"pattern":"stone"}),
        json!({"op":"count","region":"missing"}),
        json!({"op":"select","region":{"type":"flood","seed":[1,1,1],"from":[0,0,0],"to":[0,0,0]},"name":"x"}),
        json!({"op":"line","from":[0,0,0],"to":[3,0,0],"pattern":{"type":"checker","size":0,"states":["air"]}}),
    ] {
        assert!(h.brush(spec.clone()).is_err(), "{spec}");
        assert!(h.grid.is_empty());
    }
    let mut h = Host::empty([0, 0, 0], [256, 256, 256])?;
    assert!(
        h.brush(json!({"op":"fill","from":[0,0,0],"to":[255,255,255],"pattern":"stone"}))
            .is_err()
    );
    Ok(())
}

#[test]
fn path_can_sweep_a_section_and_orient_clones() -> Result<()> {
    let mut h = world();
    let r = h.brush(json!({"op":"extrude","path":[[-3,0,0],[3,0,0]],
        "region":{"type":"box","from":[-3,0,0],"to":[-3,0,2]},"pattern":"stone_bricks"}))?;
    assert_eq!(r["written"], 21);
    h.put([0, 5, 0], "brick_stairs[facing=north]")?;
    h.brush(json!({"op":"copy","from":[0,5,0],"to":[0,5,0]}))?;
    let r = h.brush(json!({"op":"clone","to":[-3,1,0],"distribution":{
        "type":"path","spacing":3,"offsets":[[0,0,0],[6,0,0],[6,0,3]],"align":true}}))?;
    assert_eq!(r["instances"], 4);
    assert!(h.get([0, 1, 0])?.contains("facing=east"));
    assert!(h.get([3, 1, 0])?.contains("facing=south"));
    assert!(h.get([3, 1, 3])?.contains("facing=south"));
    assert!(
        h.brush(json!({"op":"clone","to":[-3,1,0],"distribution":{
        "type":"path","spacing":1,"curve":"bezier","offsets":[[0,0,0],[1,1,1]]}}))
            .is_err()
    );
    Ok(())
}

#[test]
fn read_only_brushes_use_effective_states_and_do_not_touch_layers() -> Result<()> {
    let mut h = world();
    h.put([0, 2, 0], "spruce_stairs")?;
    h.put([1, 2, 0], "spruce_stairs[half=bottom,facing=north]")?;
    h.put([2, 2, 0], "spruce_stairs[facing=east]")?;
    let before = h.grid.clone();
    let flood = json!({"type":"flood","from":[0,2,0],"to":[2,2,0],"seed":[0,2,0]});
    for (spec, key, expected) in [
        (json!({"op":"count","region":flood}), "selected", json!(2)),
        (
            json!({"op":"select","name":"north","from":[0,2,0],"to":[2,2,0],"mask":{
                "blocks":["*_stairs"],"properties":{"facing":"n*","half":"bottom"}
            }}),
            "selected",
            json!(2),
        ),
        (json!({"op":"copy","region":"north"}), "copied", json!(2)),
        (
            json!({"op":"sample","points":[[0,2,0]],"field":{"type":"radial","radius":1,"center":[0,2,0]}}),
            "values",
            json!([1.0]),
        ),
    ] {
        assert!(read_only(&spec));
        assert_eq!(h.brush(spec)?[key], expected);
        assert_eq!(h.grid, before);
    }
    assert!(!read_only(&json!({"op":"cut"})));
    let no_matches = h.brush(json!({"op":"count","region":"north","mask":{"any":[]}}))?;
    assert_eq!(no_matches["selected"], 0);
    Ok(())
}
