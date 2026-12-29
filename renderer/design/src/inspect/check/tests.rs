use super::*;
use crate::{
    Host, Projection,
    inspect::{Inspection, tests::Fixture},
};

fn fixture() -> Fixture {
    Fixture::new([0; 3], [7; 3])
}
fn counts(site: &Fixture) -> Value {
    inspect(site, Options::default()).unwrap()["counts"].take()
}

#[test]
fn options_match_cli_defaults_and_reject_unknown_fields() {
    let opt: Options = serde_json::from_str("{}").unwrap();
    assert_eq!(opt.limit, 40);
    assert!(!opt.strict && !opt.connected);
    for invalid in [r#"{"limit":-1}"#, r#"{"connect":true}"#] {
        assert!(serde_json::from_str::<Options>(invalid).is_err());
    }
}

#[test]
fn metered_issue_samples_respect_the_script_budget() -> Result<()> {
    let run = |limit| -> Result<Value> {
        let mut host = Host::empty([0; 3], [7; 3])?;
        host.put([3, 2, 3], "water")?;
        host.charge(host.budget - 768)?;
        host.inspect(Inspection::Check(Options {
            limit,
            ..Default::default()
        }))
    };
    let report = run(1)?;
    assert_eq!(report["warnings"], 5);
    assert_eq!(report["omitted"], 4);
    assert!(run(0).unwrap_err().to_string().contains("budget"));
    Ok(())
}

#[test]
fn detached_components_require_face_contact() {
    let mut site = fixture();
    site.base([1, 1, 1], "stone");
    site.set([2, 2, 1], "stone");
    site.set([2, 3, 1], "stone");
    site.set([5, 5, 1], "oak_leaves");
    let options = Options {
        connected: true,
        ..Default::default()
    };
    let report = inspect(&site, options).unwrap();
    assert_eq!(report["counts"], json!({"detached_group":1}));
    assert_eq!(
        report["issues"],
        json!([{"severity":"warning","code":"detached_group",
        "at":[2,2,1],"state":"stone","blocks":2}])
    );
    site.set([2, 1, 1], "spruce_planks");
    assert_eq!(inspect(&site, options).unwrap()["counts"], json!({}));
}

#[test]
fn supports_centered_lanterns_on_posts_and_vertical_chains() {
    let mut site = fixture();
    site.set([3, 2, 3], "lantern[hanging=true]");
    for (block, valid) in [
        ("spruce_slab[type=top]", false),
        ("spruce_slab[type=bottom]", true),
        ("iron_chain[axis=x]", false),
        ("iron_chain[axis=y]", true),
        ("spruce_stairs[half=top]", false),
        ("spruce_stairs[half=bottom]", true),
        ("birch_trapdoor[open=true]", false),
        ("birch_trapdoor[open=false]", true),
    ] {
        site.set([3, 3, 3], block);
        assert_eq!(
            counts(&site),
            if valid {
                json!({})
            } else {
                json!({"lantern_support":1})
            },
            "{block}"
        );
    }
    site.set([3, 2, 3], "lantern");
    site.set([3, 1, 3], "birch_fence");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 1, 3], "brick_stairs[half=bottom]");
    assert_eq!(counts(&site), json!({"lantern_support":1}));
}

#[test]
fn unchanged_neighbors_are_rechecked_only_on_affected_faces() {
    let mut site = fixture();
    site.base([3, 1, 3], "stone");
    site.base([3, 2, 3], "gravel");
    site.base([3, 1, 2], "white_carpet");
    site.set([3, 1, 3], "air");
    assert_eq!(counts(&site), json!({"gravity":1}));
    site.set([3, 1, 3], "water");
    assert_eq!(counts(&site)["gravity"], 1);
}

#[test]
fn carpet_and_plant_bedding() {
    let mut site = fixture();
    site.set([3, 2, 3], "red_carpet");
    site.set([3, 2, 4], "poppy");
    assert_eq!(counts(&site), json!({"carpet_support":1,"plant_soil":1}));
    site.set([3, 1, 3], "stone");
    site.set([3, 1, 4], "grass_block");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 4], "rose_bush[half=upper]");
    assert_eq!(counts(&site), json!({"plant_halves":1}));
}

#[test]
fn door_pairs_use_registry_defaults_and_require_floor() {
    let mut site = fixture();
    site.set([3, 2, 3], "oak_door");
    assert_eq!(counts(&site), json!({"door_halves":1,"door_floor":1}));
    site.set([3, 1, 3], "stone");
    site.set([3, 3, 3], "oak_door[half=upper,facing=east]");
    assert_eq!(counts(&site), json!({"door_halves":1}));
    site.set([3, 3, 3], "oak_door[half=upper]");
    site.set([4, 1, 3], "stone");
    site.set([4, 2, 3], "oak_door");
    site.set([4, 3, 3], "oak_door[half=upper]");
    assert_eq!(counts(&site), json!({"paired_door_hinges":1}));
    site.set([4, 2, 3], "oak_door[hinge=right]");
    site.set([4, 3, 3], "oak_door[half=upper,hinge=right]");
    assert_eq!(counts(&site), json!({}));
}

#[test]
fn ladder_backing_and_malformed_facing() {
    let mut site = fixture();
    site.set([3, 2, 3], "ladder[facing=west]");
    site.set([2, 2, 3], "stone");
    assert_eq!(counts(&site), json!({"wall_backing":1}));
    site.set([4, 2, 3], "stone");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 3], "ladder[facing=down]");
    assert_eq!(counts(&site), json!({"invalid_facing":1}));
}

#[test]
fn reciprocal_links_include_the_unedited_side() {
    let mut site = fixture();
    site.base([3, 2, 3], "spruce_fence[east=false]");
    site.set([4, 2, 3], "oak_fence[west=true]");
    assert_eq!(counts(&site), json!({"connection_pair":1}));
    site.set([4, 2, 3], "nether_brick_fence[west=false]");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 4], "brick_wall[east=low]");
    site.set([4, 2, 4], "stone_brick_wall[west=tall]");
    assert_eq!(counts(&site), json!({}));
    site.set([4, 2, 4], "air");
    assert_eq!(counts(&site), json!({"dangling_connection":1}));
}

#[test]
fn fluid_outlets_ignore_existing_openings_and_limit_only_samples() {
    let mut site = fixture();
    site.base([3, 2, 3], "water[level=0]");
    site.base([4, 2, 3], "stone");
    site.base([3, 1, 3], "stone");
    site.set([4, 2, 3], "air");
    site.set([3, 1, 3], "air");
    let report = inspect(
        &site,
        Options {
            limit: 1,
            strict: true,
            connected: false,
        },
    )
    .unwrap();
    assert_eq!(
        report,
        json!({
            "changed":2,"errors":0,"warnings":2,"omitted":1,"counts":{"fluid_outlet":2},
            "issues":[{"severity":"warning","code":"fluid_outlet","at":[3,2,3],"state":"water[level=0]",
                "neighbor":[3,1,3],"neighborState":"air"}]
        })
    );
    let all = inspect(
        &site,
        Options {
            limit: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(all["issues"].as_array().unwrap().len(), 2);
    site.set([4, 2, 3], "stone_bricks");
    site.set([3, 1, 3], "stone_bricks");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 3], "water[level=1]");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 3], "oak_slab[waterlogged=true]");
    assert_eq!(counts(&site), json!({"fluid_outlet":3}));
}

#[test]
fn stairs_present_only_a_full_back_face() {
    let mut site = fixture();
    site.set([2, 2, 2], "oak_fence[east=false]");
    site.set([3, 2, 2], "oak_stairs[facing=west]");
    assert_eq!(counts(&site), json!({"connection_face":1}));
    site.set([3, 2, 2], "oak_stairs[facing=east]");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 2], "oak_stairs[facing=west,shape=outer_left]");
    assert_eq!(counts(&site), json!({}));
    site.set([3, 2, 2], "stone");
    site.set([2, 2, 2], "oak_fence[east=true]");
    assert_eq!(counts(&site), json!({}));
}

#[test]
fn snapshot_boundary_is_not_air() {
    let mut site = Fixture::new([-8, 1, -8], [4, 4, 4]);
    site.set([-6, 1, -6], "torch");
    let report = inspect(&site, Options::default()).unwrap();
    assert_eq!(
        report["issues"],
        json!([{"severity":"warning","code":"outside_snapshot",
        "at":[-6,1,-6],"state":"torch","neighbor":[-6,0,-6],"neighborState":null}])
    );
}

#[test]
fn solid_lights_can_support_a_fixture_without_their_own_support() {
    for kind in ["sea_lantern", "jack_o_lantern"] {
        let mut site = fixture();
        site.set([3, 3, 3], kind);
        site.set([3, 4, 3], "copper_lantern");
        assert_eq!(counts(&site), json!({}));
        site.set([3, 3, 3], "air");
        assert_eq!(counts(&site), json!({"lantern_support":1}));
    }
}

#[test]
fn custom_names_remain_readable_without_vanilla_suffix_inference() -> Result<()> {
    let mut site = fixture();
    for kind in [
        "other:oak_fence",
        "other:brick_wall",
        "other:iron_bars",
        "other:oak_fence_gate",
        "other:oak_door",
        "other:soul_lantern",
    ] {
        let other = Block::new(kind);
        assert_eq!(other.kind, kind);
        assert!(Family::of(kind).is_none());
        assert!(!Family::Wood.connects(Face::East, other));
        site.base([3, 2, 3], kind);
        site.set([4, 2, 3], "minecraft:oak_fence");
        assert_eq!(counts(&site), json!({}), "{kind}");
        assert_eq!(site.get([3, 2, 3])?, kind);
    }
    Ok(())
}

#[test]
fn projection_and_checker_agree_across_section_boundaries() -> Result<()> {
    for (left, right, linked) in [
        ("spruce_fence", "oak_fence", true),
        ("spruce_fence", "nether_brick_fence", false),
        ("spruce_fence", "glass_pane", false),
        ("oak_fence", "iron_bars", false),
        ("iron_bars", "blue_stained_glass_pane", true),
        ("iron_bars", "brick_wall", true),
        ("brick_wall", "stone_brick_wall", true),
        ("brick_wall", "spruce_fence", false),
        ("oak_fence", "oak_fence_gate[facing=north]", true),
        ("oak_fence", "oak_fence_gate[facing=east]", false),
        ("glass_pane", "oak_fence_gate[facing=north]", false),
        ("oak_fence", "spruce_slab[type=double]", true),
        ("iron_bars", "spruce_slab[type=top]", false),
        ("brick_wall", "oak_stairs[facing=west]", true),
        (
            "oak_fence",
            "oak_stairs[facing=west,shape=outer_right]",
            false,
        ),
        ("oak_fence", "azalea_leaves", false),
        ("oak_fence", "sea_lantern", true),
        ("iron_bars", "sea_lantern", true),
        ("glass_pane", "jack_o_lantern", false),
        ("oak_fence", "minecraft:barrier", false),
    ] {
        let mut host = Host::empty([-16, 0, 0], [32, 7, 7])?;
        let (a, b) = ([-1, 2, 3], [0, 2, 3]);
        host.put(a, left)?;
        let (before, _) = Projection::default().refresh(&host.base, &host.stack)?;
        host.put(b, right)?;
        let (projection, dirty) = before.refresh(&host.base, &host.stack)?;
        assert_eq!(dirty, 2);
        let first = Block::new(projection.get(&host.base, a)?);
        let second = Block::new(projection.get(&host.base, b)?);
        assert_eq!(first.linked(Face::East), linked, "{left} vs {right}");
        if Family::of(second.kind).is_some() {
            assert_eq!(second.linked(Face::West), linked, "{left} vs {right}");
        }
        let report =
            Inspection::Check(Options::default()).on_projection(&host.base, &projection)?;
        assert_eq!(report["counts"], json!({}), "{left} vs {right}");
    }
    Ok(())
}

#[test]
fn wall_keeps_post_and_author_height_while_reconnecting() -> Result<()> {
    let mut host = Host::empty([0; 3], [7; 3])?;
    host.put(
        [3, 2, 3],
        "brick_wall[up=false,east=tall,west=low,waterlogged=true]",
    )?;
    host.put([4, 2, 3], "stone")?;
    let (projection, _) = Projection::default().refresh(&host.base, &host.stack)?;
    let block = Block::new(projection.get(&host.base, [3, 2, 3])?);
    assert_eq!(block.property("up"), Some("false"));
    assert!(block.waterlogged());
    assert_eq!(block.property("east"), Some("tall"));
    assert_eq!(block.property("west"), Some("none"));
    Ok(())
}
