use super::*;
use crate::inspect::tests::Fixture;

fn terrain() -> Fixture {
    let mut site = Fixture::new([-5, -1, -5], [11, 10, 11]);
    for x in -5..=5 {
        for z in -5..=5 {
            site.base([x, 0, z], "stone");
        }
    }
    site
}

#[test]
fn solid_light_is_a_lower_floor_without_changing_the_selected_deck() -> Result<()> {
    let mut site = terrain();
    site.set([0, 3, 0], "sea_lantern");
    site.set([0, 6, 0], "stone_bricks");
    site.set([1, 6, 0], "stone_bricks");
    let report = inspect(
        &site,
        Options {
            points: vec![(0, 7., 0), (1, 7., 0)],
            layers: true,
            ..Default::default()
        },
    )?;
    assert_eq!(report["failures"], 0);
    let first = &report["samples"][0];
    assert_eq!(first["surface"]["floor"], "stone_bricks");
    assert_eq!(first["layers"][1]["floor"], "sea_lantern");
    assert_eq!(first["layers"][1]["clearance"], 2.);
    assert_eq!(first["layers"][2]["ceiling"], "sea_lantern");
    Ok(())
}

#[test]
fn hidden_obstruction_and_raised_deck() -> Result<()> {
    let mut site = terrain();
    site.set([0, 3, 1], "oak_planks");
    let mut opts = Options {
        points: vec![(-3, 1., 0), (3, 1., 0)],
        height: 3.,
        ..Default::default()
    };
    assert_eq!(inspect(&site, opts.clone())?["failures"], 0);
    opts.width = 3.;
    opts.layers = true;
    let full = inspect(&site, opts.clone())?;
    assert_eq!(full["failures"], 1);
    opts.errors_only = true;
    let errors = inspect(&site, opts)?;
    assert_eq!(errors["columns"], full["columns"]);
    assert_eq!(errors["samples"].as_array().unwrap().len(), 1);
    let row = &errors["samples"][0];
    assert_eq!(row["problem"], "obstruction");
    assert_eq!(row["surface"]["ceiling"], "oak_planks");
    assert_eq!(row["layers"][0]["foot"], 4.);
    assert_eq!(row["layers"][1]["foot"], 1.);
    assert_eq!(row["station"], 3.);
    assert_eq!(row["offset"], 1.);
    Ok(())
}

#[test]
fn slope_and_missing_floor() -> Result<()> {
    let mut site = terrain();
    site.set([0, 1, 0], "oak_slab");
    site.set([1, 1, 0], "stone");
    let mut opts = Options {
        points: vec![(-1, 1., 0), (1, 2., 0)],
        tolerance: 0.,
        ..Default::default()
    };
    let good = inspect(&site, opts.clone())?;
    assert_eq!(good["failures"], 0);
    assert_eq!(good["samples"][1]["expected"], 1.5);
    site.set([0, 1, 0], "water");
    opts.tolerance = 0.5;
    assert_eq!(inspect(&site, opts)?["samples"][1]["problem"], "grade");
    Ok(())
}

#[test]
fn diagonal_and_reverse_visit_identical_floor_positions() -> Result<()> {
    let site = terrain();
    let cells = |a, b| -> Result<_> {
        let (_, samples) = strip(&site, a, b, 3., false)?;
        Ok(samples
            .into_iter()
            .map(|p| (p.x, p.z, (p.target * 1000.).round_ties_even() as i64))
            .collect::<std::collections::BTreeSet<_>>())
    };
    let a = (0, 1., 0);
    for b in [(3, 4., 1), (-1, 1., -5), (-4, 1., 4)] {
        assert_eq!(cells(a, b)?, cells(b, a)?);
    }
    Ok(())
}

#[test]
fn flat_endpoints_on_steep_grade() -> Result<()> {
    let mut site = terrain();
    for x in -2..=2 {
        for z in -2..=2 {
            site.set([x, 2 + x, z], "stone");
        }
    }
    let mut opts = Options {
        points: vec![(-1, 2., 0), (0, 3., 0), (1, 4., 0)],
        width: 3.,
        ..Default::default()
    };
    assert_ne!(inspect(&site, opts.clone())?["failures"], 0);
    opts.flat_ends = true;
    assert_eq!(inspect(&site, opts)?["failures"], 0);
    Ok(())
}

#[test]
fn two_visits_choose_distinct_decks() -> Result<()> {
    let mut site = terrain();
    site.set([0, 4, 0], "stone");
    let options = Options {
        points: vec![(-2, 1., 0), (2, 1., 0), (0, 5., 2), (0, 5., -2)],
        ..Default::default()
    };
    let report = inspect(&site, options)?;
    let visits = report["samples"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["x"] == 0 && r["z"] == 0)
        .map(|r| r["surface"]["foot"].as_f64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(visits, [1., 5.]);
    let tie = inspect(
        &site,
        Options {
            points: vec![(0, 3., 0), (0, 3., 1)],
            tolerance: 2.,
            ..Default::default()
        },
    )?;
    assert_eq!(tie["samples"][0]["surface"]["foot"], 5.);
    Ok(())
}

#[test]
fn outside_and_invalid() -> Result<()> {
    let site = terrain();
    let line = Options {
        points: vec![(-6, 1., 0), (-5, 1., 0)],
        ..Default::default()
    };
    assert_eq!(
        inspect(&site, line.clone())?["samples"][0]["problem"],
        "outside"
    );
    assert_eq!(
        inspect(
            &site,
            Options {
                height: 10.,
                ..line.clone()
            }
        )?["failures"],
        2
    );
    for bad in [
        Options::default(),
        Options {
            width: 0.,
            ..line.clone()
        },
        Options {
            height: -1.,
            ..line.clone()
        },
        Options {
            tolerance: f64::NAN,
            ..line.clone()
        },
        Options {
            width: f64::MAX,
            ..line.clone()
        },
        Options {
            points: vec![(0, 1., 2), (0, 2., 2)],
            ..line
        },
    ] {
        assert!(inspect(&site, bad).is_err());
    }
    assert!(serde_json::from_value::<Options>(json!({"unknown":true})).is_err());
    let opts: Options = serde_json::from_value(
        json!({"points":[[0,1,0],[0,1,2]],"flatEnds":true,"errorsOnly":true}),
    )?;
    assert!(opts.flat_ends && opts.errors_only);
    let result = inspect(&site, opts)?;
    assert_eq!(result["columns"], 3);
    assert_eq!(result["samples"], json!([]));
    Ok(())
}

#[test]
fn large_sweep_checks_budget_before_allocating_band() -> Result<()> {
    let base = crate::Base::blank([0; 3], [2, 4, 2])?;
    let projection = crate::Projection::default();
    let remaining = std::cell::Cell::new(1024);
    let site = crate::inspect::Projected {
        base: &base,
        projection: &projection,
        remaining: Some(&remaining),
    };
    let options = Options {
        points: vec![(-30000, 1., 0), (30000, 1., 0)],
        width: 4.,
        ..Default::default()
    };
    let err = inspect(&site, options).unwrap_err();
    assert!(err.to_string().contains("budget"), "{err}");
    Ok(())
}
