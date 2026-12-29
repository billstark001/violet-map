use super::*;
use crate::inspect::tests::Fixture;

fn corridor(floors: &[&str], width: usize) -> Fixture {
    let mut site = Fixture::new([0; 3], [floors.len(), 7, width]);
    for (x, material) in floors.iter().enumerate() {
        for z in 0..width {
            site.base([x as i32, 0, z as i32], material);
        }
    }
    site
}

fn line() -> Options {
    Options {
        points: vec![(0, 1., 0), (2, 1., 0)],
        ..Default::default()
    }
}

#[test]
fn collision_uses_registered_lanterns_and_exact_property_names() {
    assert_eq!(profile("lantern"), OBSTACLE);
    assert_eq!(profile("minecraft:soul_lantern[hanging=true]"), OBSTACLE);
    assert_eq!(profile("sea_lantern"), FULL);
    assert_eq!(profile("jack_o_lantern"), FULL);
    assert_eq!(profile("custom:oak_door"), FULL);
    assert_eq!(profile("iron_door[not_open=true]"), OBSTACLE);
}

#[test]
fn shortest_cardinal_detour_and_shared_waypoints() -> Result<()> {
    let mut site = corridor(&["stone"; 5], 3);
    site.set([2, 1, 1], "cobblestone_wall");
    let report = inspect(
        &site,
        Options {
            points: vec![(0, 1., 1), (4, 1., 1), (4, 1., 0)],
            path: true,
            ..Default::default()
        },
    )?;
    assert_eq!(report["reachable"], true);
    let first = &report["segments"][0];
    let second = &report["segments"][1];
    assert_eq!(first["steps"], 6);
    assert_eq!(second["steps"], 1);
    let path = first["path"].as_array().unwrap();
    assert_eq!(path.len(), 7);
    assert!(!path.contains(&json!([2, 1, 1])));
    assert_eq!(path[6], second["path"][0]);
    // Two detours have equal length. The queue breaks ties by XYZ.
    assert!(path.contains(&json!([2, 1, 0])));
    Ok(())
}

#[test]
fn unwalkable_floor_and_disconnected_diagnostics() -> Result<()> {
    for bad in [
        "air",
        "lava",
        "water[level=0]",
        "fire",
        "powder_snow",
        "magma_block",
        "campfire",
        "cactus",
        "oak_fence",
        "cobblestone_wall",
        "glass_pane",
        "iron_bars",
        "oak_slab[type=bottom,waterlogged=true]",
    ] {
        let site = corridor(&["stone", bad, "stone"], 1);
        let report = inspect(&site, line())?;
        let leg = &report["segments"][0];
        assert_eq!(leg["reachable"], false, "{bad}");
        assert_eq!(leg["reason"], "disconnected");
        assert_eq!(leg["nearestReachable"], json!([0, 1, 0]));
        assert_eq!(leg["visited"], 1);
        assert_eq!(leg["surroundings"]["east"]["below"], bad);
        assert!(leg["surroundings"]["west"]["below"].is_null());
    }
    Ok(())
}

#[test]
fn doors_and_two_blocks_of_clearance() -> Result<()> {
    let mut site = corridor(&["stone"; 3], 1);
    for (material, passage) in [
        ("oak_door[open=false]", true),
        ("copper_door", true),
        ("iron_door[open=false]", false),
        ("iron_door[open=true]", true),
        ("oak_fence_gate[open=false]", false),
        ("oak_fence_gate[open=true]", true),
        ("oak_fence", false),
        ("water", false),
        ("torch", true),
        ("stone", false),
    ] {
        for y in [1, 2] {
            site.set([1, y, 0], material);
        }
        assert_eq!(inspect(&site, line())?["reachable"], passage, "{material}");
    }
    site.set([1, 1, 0], "air");
    assert_eq!(inspect(&site, line())?["reachable"], false);
    Ok(())
}

#[test]
fn half_slabs_top_slabs_stairs_and_jump_headroom() -> Result<()> {
    let mut site = corridor(
        &[
            "stone",
            "oak_slab[type=bottom]",
            "oak_slab[type=top]",
            "stone",
            "stone",
        ],
        1,
    );
    site.set([3, 1, 0], "oak_stairs[half=bottom,facing=east]");
    site.set([4, 1, 0], "stone");
    let mut options = Options {
        points: vec![(0, 1., 0), (4, 2., 0)],
        path: true,
        ..Default::default()
    };
    let report = inspect(&site, options.clone())?;
    assert_eq!(
        report["segments"][0]["path"],
        json!([[0, 1, 0], [1, 0.5, 0], [2, 1, 0], [3, 2, 0], [4, 2, 0]])
    );
    let same = inspect(
        &site,
        Options {
            points: vec![(1, 0.5, 0), (1, 0., 0)],
            ..Default::default()
        },
    )?;
    assert_eq!(same["reachable"], true);
    assert_eq!(same["points"][1]["actual"], json!([1, 0.5, 0]));
    site.set([2, 3, 0], "stone");
    assert_eq!(inspect(&site, options.clone())?["reachable"], false);
    options.points.reverse();
    assert_eq!(inspect(&site, options)?["reachable"], false);
    Ok(())
}

#[test]
fn jump_limit_height_bounds_and_missing_endpoint() -> Result<()> {
    let mut site = corridor(&["stone"; 3], 1);
    site.set([1, 1, 0], "stone");
    assert_eq!(inspect(&site, line())?["reachable"], true);
    assert_eq!(
        inspect(
            &site,
            Options {
                max_y: Some(1),
                ..line()
            }
        )?["reachable"],
        false
    );
    site.set([1, 2, 0], "stone");
    assert_eq!(inspect(&site, line())?["reachable"], false);
    let report = inspect(
        &site,
        Options {
            points: vec![(1, 1., 0), (2, 1., 0)],
            ..line()
        },
    )?;
    assert_eq!(report["segments"][0]["reason"], "no_safe_endpoint");
    assert_eq!(report["points"][0]["atRequest"]["feet"], "stone");
    let shifted = inspect(
        &site,
        Options {
            points: vec![(0, 1., 0), (1, 1., 0), (-1, 1., -1)],
            radius: 1,
            ..line()
        },
    )?;
    assert_eq!(shifted["segments"][0]["reachable"], true);
    assert_eq!(shifted["points"][1]["actual"], json!([0, 1, 0]));
    assert_eq!(shifted["segments"][0]["steps"], 0);
    assert!(shifted["points"][2]["actual"].is_null());
    Ok(())
}

#[test]
fn negative_coordinates_and_read_only_overlay() -> Result<()> {
    let mut site = Fixture::new([-1, 0, 0], [3, 4, 1]);
    site.base([-1, 0, 0], "stone");
    site.base([1, 0, 0], "stone");
    let options = Options {
        points: vec![coordinate("-1,1,0")?, coordinate("1,1,0")?],
        ..line()
    };
    assert_eq!(inspect(&site, options.clone())?["reachable"], false);
    site.set([0, 0, 0], "minecraft:stone");
    let result = inspect(&site, options)?;
    assert_eq!(result["reachable"], true);
    assert_eq!(result["segments"][0]["steps"], 2);
    assert_eq!(site.original([0, 0, 0])?, "air");
    assert_eq!(site.changes()?, [[0, 0, 0]]);
    let mut site = Fixture::new([-1, -1, 0], [2, 4, 1]);
    site.set([-1, -1, 0], "oak_slab");
    site.set([0, -1, 0], "stone");
    let report = inspect(
        &site,
        Options {
            points: vec![coordinate("-1,-0.5,0")?, (0, 0., 0)],
            ..line()
        },
    )?;
    assert_eq!(report["reachable"], true);
    assert_eq!(report["points"][0]["actual"], json!([-1, -0.5, 0]));
    Ok(())
}

#[test]
fn option_ranges_and_half_block_coordinates() -> Result<()> {
    let site = corridor(&["stone"; 3], 1);
    for value in [
        "0,0", "0,0,0,1", "0,NaN,0", "1,1.25,0", "0.5,1,0", "0,1,3.5",
    ] {
        assert!(coordinate(value).is_err(), "{value}");
    }
    for opts in [
        Options::default(),
        Options {
            radius: -1,
            ..line()
        },
        Options {
            radius: 5,
            ..line()
        },
        Options {
            min_y: Some(3),
            max_y: Some(2),
            ..line()
        },
        Options {
            points: vec![(0, 0.125, 0); 2],
            ..line()
        },
    ] {
        assert!(inspect(&site, opts).is_err());
    }
    assert!(serde_json::from_value::<Options>(json!({"extra":1})).is_err());
    let opts: Options =
        serde_json::from_value(json!({"points":[[0,1,0],[2,1,0]],"minY":0,"maxY":3,"radius":4}))?;
    let out = inspect(&site, opts)?;
    assert_eq!(out["footCellY"], json!([0, 3]));
    assert!(out["segments"][0].get("path").is_none());
    Ok(())
}
