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

fn stairway(width: usize) -> Fixture {
    let mut site = corridor(&["stone"; 4], width);
    for z in 0..width as i32 {
        site.set([1, 1, z], "oak_stairs[facing=east,half=bottom]");
        site.set([2, 2, z], "oak_stairs[facing=east,half=bottom]");
        site.set([3, 2, z], "stone");
    }
    site
}

#[test]
fn aligned_treads_work_both_ways_and_a_reversed_step_breaks_both() -> Result<()> {
    let mut site = stairway(1);
    let mut opts = Options {
        points: vec![(0, 1., 0), (3, 3., 0)],
        path: true,
        max_step: Some(0.5),
        allow_jump: Some(false),
        ..Default::default()
    };
    for _ in 0..2 {
        let r = inspect(&site, opts.clone())?;
        assert_eq!(r["reachable"], true);
        assert_eq!(r["segments"][0]["steps"], 3);
        opts.points.reverse();
    }
    for bad in [
        "oak_stairs[facing=west]",
        "oak_stairs[facing=north]",
        "oak_stairs[facing=east,half=top]",
        "oak_stairs[facing=east,shape=inner_left]",
        "custom:oak_stairs[facing=east]",
    ] {
        site.set([1, 1, 0], bad);
        let r = inspect(&site, opts.clone())?;
        assert_eq!(r["reachable"], false, "{bad}");
        let issue = &r["segments"][0]["surroundings"]["east"]["blockedBy"];
        assert_eq!(issue["problem"], "max_step");
        assert_eq!(issue["rise"], 1.);
        opts.points.reverse();
        assert_eq!(inspect(&site, opts.clone())?["reachable"], false, "{bad}");
        opts.points.reverse();
    }
    site.set([1, 1, 0], "oak_stairs[facing=east,shape=outer_right]");
    assert_eq!(inspect(&site, opts.clone())?["reachable"], true);
    site.set([1, 1, 0], "stone");
    opts.max_step = None;
    let r = inspect(&site, opts.clone())?;
    assert_eq!(
        r["segments"][0]["surroundings"]["east"]["blockedBy"]["problem"],
        "jump"
    );
    // No jumping still permits a one-block descent with the default maxStep.
    opts.points.reverse();
    assert_eq!(inspect(&site, opts.clone())?["reachable"], true);
    opts.allow_jump = None;
    opts.points.reverse();
    let legacy = inspect(&site, opts)?;
    assert_eq!(legacy["reachable"], true);
    assert!(legacy.get("limits").is_none());
    Ok(())
}

#[test]
fn directional_stairs_under_a_beam_and_half_slab_headroom() -> Result<()> {
    let mut site = Fixture::new([-1, -3, -2], [1, 9, 3]);
    site.set([-1, -2, 0], "stone");
    site.set([-1, -1, -1], "oak_stairs[facing=north]");
    site.set([-1, -1, -2], "stone");
    site.set([-1, 1, 0], "oak_slab[type=top]");
    let mut opts = Options {
        points: vec![(-1, -1., 0), (-1, 0., -2)],
        min_clearance: Some(2.5),
        max_step: Some(0.5),
        ..Default::default()
    };
    assert_eq!(inspect(&site, opts.clone())?["reachable"], true);
    opts.min_clearance = Some(3.);
    let report = inspect(&site, opts.clone())?;
    assert_eq!(report["segments"][0]["reason"], "no_safe_endpoint");
    assert_eq!(
        report["points"][0]["atRequest"]["blockedBy"]["at"],
        json!([-1, 1, 0])
    );
    site.set([-1, 1, 0], "stone");
    opts.min_clearance = Some(2.);
    let report = inspect(&site, opts)?;
    assert_eq!(report["segments"][0]["reason"], "disconnected");
    assert_eq!(
        report["segments"][0]["surroundings"]["north"]["blockedBy"]["problem"],
        "clearance"
    );
    Ok(())
}

#[test]
fn whole_width_follows_the_grade_and_checks_every_lane() -> Result<()> {
    let mut site = stairway(3);
    let opts: Options = serde_json::from_value(json!({
        "points":[[0,1,1],[3,3,1]],"width":3,"minClearance":3,"maxStep":0.5,"allowJump":false
    }))?;
    assert_eq!(inspect(&site, opts.clone())?["reachable"], true);
    site.set([1, 1, 2], "oak_stairs[facing=west]");
    let report = inspect(&site, opts.clone())?;
    let issue = &report["segments"][0]["surroundings"]["east"]["blockedBy"];
    assert_eq!(issue["problem"], "max_step");
    assert_eq!(issue["offset"], 1);
    site.set([1, 1, 2], "oak_stairs[facing=east]");
    site.set([1, 4, 2], "stone");
    let report = inspect(&site, opts.clone())?;
    let issue = &report["segments"][0]["surroundings"]["east"]["blockedBy"];
    assert_eq!(issue["problem"], "clearance");
    assert_eq!(issue["at"], json!([1, 4, 2]));
    assert_eq!(
        inspect(
            &site,
            Options {
                width: Some(1),
                ..opts
            }
        )?["reachable"],
        true
    );
    Ok(())
}

#[test]
fn width_can_choose_a_longer_route_and_even_width_is_symmetric_in_travel() -> Result<()> {
    let mut site = corridor(&["stone"; 9], 6);
    site.set([4, 1, 2], "oak_fence");
    let mut opts = Options {
        points: vec![(1, 1., 1), (7, 1., 1)],
        path: true,
        ..Default::default()
    };
    assert_eq!(inspect(&site, opts.clone())?["segments"][0]["steps"], 6);
    opts.width = Some(3);
    assert_eq!(inspect(&site, opts.clone())?["segments"][0]["steps"], 12);
    opts.width = Some(2);
    for _ in 0..2 {
        assert_eq!(inspect(&site, opts.clone())?["segments"][0]["steps"], 8);
        opts.points.reverse();
    }
    Ok(())
}

#[test]
fn bounded_step_and_clearance_inputs() {
    let site = stairway(1);
    for options in [
        Options {
            max_step: Some(-0.5),
            ..line()
        },
        Options {
            max_step: Some(1.1),
            ..line()
        },
        Options {
            max_step: Some(f64::NAN),
            ..line()
        },
        Options {
            width: Some(0),
            ..line()
        },
        Options {
            min_clearance: Some(1.5),
            ..line()
        },
        Options {
            min_clearance: Some(f64::INFINITY),
            ..line()
        },
    ] {
        assert!(inspect(&site, options).is_err());
    }
}

#[test]
fn width_also_applies_to_zero_length_and_snapped_waypoints() -> Result<()> {
    let site = corridor(&["stone"; 2], 3);
    let mut options = Options {
        points: vec![(0, 1., 0); 2],
        width: Some(3),
        ..Default::default()
    };
    let blocked = inspect(&site, options.clone())?;
    assert_eq!(
        blocked["points"][0]["atRequest"]["blockedBy"]["problem"],
        "width"
    );
    options.radius = 1;
    let snapped = inspect(&site, options)?;
    assert_eq!(snapped["segments"][0]["steps"], 0);
    assert_eq!(snapped["points"][0]["actual"], json!([0, 1, 1]));
    Ok(())
}
