use anyhow::{Context, Result};
use serde_json::json;
use std::{env, path::PathBuf, sync::Arc};
use violet_design::{Base, Book, Design, Host, Projection, state_text};
use violet_designer::script::Program;

fn example(name: &str) -> Result<Program> {
    Program::load(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name),
    )
}

#[test]
fn orchard_clones_and_nested_groups_work_without_a_world() -> Result<()> {
    let mut host = Host::empty([0; 3], [48, 32, 48])?;
    let orchard = example("orchard.star")?;
    assert!(orchard.build(&json!({"peak": 200}), &mut host).is_err());
    assert!(host.stack.layers.is_empty());
    orchard.build(&json!({}), &mut host)?;
    let base = &host.base;
    let (trees, _) = Projection::default().refresh(base, &host.stack)?;
    for x in [9, 23, 37] {
        for z in [9, 23, 37] {
            let mut trunk = 0;
            for y in 4..16 {
                if trees.get(base, [x, y, z])?.starts_with("oak_log[") {
                    trunk += 1;
                }
            }
            let expected = match (x == 23, z == 23) {
                (true, true) => 9,
                (false, false) => 5,
                _ => 7,
            };
            assert_eq!(trunk, expected);
        }
    }
    host.stack.flags_mut(Some("trees"), None)?.hidden = true;
    let (soil, _) = trees.refresh(base, &host.stack)?;
    assert_eq!(soil.len(), 48 * 48 * 4);
    assert_eq!(soil.get(base, [23, 4, 23])?, "air");
    host.stack.flags_mut(Some("trees"), None)?.hidden = false;
    host.stack.flags_mut(None, Some("garden"))?.hidden = true;
    let (blank, _) = soil.refresh(base, &host.stack)?;
    assert!(blank.is_empty());
    host.stack.flags_mut(None, Some("garden"))?.hidden = false;
    let (restored, _) = blank.refresh(base, &host.stack)?;
    assert!(trees.diff(base, &restored)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires VIOLET_WUPA_DIR with the original snapshot and Python plan.json"]
fn wupa_matches_python_and_regenerates_inside_transactions() -> Result<()> {
    let dir = PathBuf::from(env::var_os("VIOLET_WUPA_DIR").context("missing VIOLET_WUPA_DIR")?);
    let base = Arc::new(Base::read(&dir.join("original"))?);
    let program = example("wupa.star")?;
    let mut host = Host::new(base.clone());
    program.build(&json!({}), &mut host)?;
    assert_eq!(host.stack.reserves.len(), 4);
    assert_eq!(host.stack.layers.len(), 51);
    assert_eq!(host.stack.groups.len(), 20);
    assert_eq!(host.components(), 19);
    let (original, _) = Projection::default().refresh(&base, &host.stack)?;
    let expected = violet_core::plan::read(&dir.join("plan.json"))?;
    assert_eq!(expected.len(), 29_790);
    assert_eq!(original.len(), expected.len());
    for (point, state) in expected {
        assert_eq!(
            original.get(&base, point)?,
            state_text(&state)?,
            "at {point:?}"
        );
    }

    let cache = host.cache();
    let mut book = Book::new(&base);
    let start = book.publish(
        Design {
            stack: host.stack,
            script: Some(program.fingerprint().into()),
            ..Design::default()
        },
        "district",
    )?;
    for (key, value, count) in [
        ("hall_roof", json!("brick"), 181),
        ("clock_roof", json!("spruce"), 145),
        ("lodge_roof", json!("waxed_oxidized_cut_copper"), 231),
        ("market_colour", json!("blue"), 132),
        ("shop_floors", json!(1), 765),
        ("tree_height", json!(7), 2166),
    ] {
        book.begin()?;
        let mut design = book.current().clone();
        design.params.insert(key.into(), value);
        let params = json!(design.params);
        let mut fresh = Host::with_cache(base.clone(), cache.clone());
        program.build(&params, &mut fresh)?;
        // One directly edited component, and at most one downstream reader.
        assert!(fresh.hits() >= 17, "{key} invalidated unrelated components");
        design.stack = design.stack.regenerate(fresh.stack)?;
        book.publish(design, key)?;
        let (preview, dirty) = original.refresh(&base, &book.current().stack)?;
        assert!(
            dirty < original.sections(),
            "{key} invalidated the entire district"
        );
        let mut uncached = Host::new(base.clone());
        program.build(&params, &mut uncached)?;
        let (rebuilt, _) = Projection::default().refresh(&base, &uncached.stack)?;
        assert!(preview.diff(&base, &rebuilt)?.is_empty(), "{key}");
        assert_eq!(preview.diff(&base, &original)?.len(), count, "{key}");
        book.rollback()?;
        assert_eq!(book.head(), start);
        let (reverted, _) = preview.refresh(&base, &book.current().stack)?;
        assert!(reverted.diff(&base, &original)?.is_empty(), "{key}");
    }
    let mut locked = book.current().stack.clone();
    locked.flags_mut(None, Some("district/civic"))?.locked = true;
    let mut fresh = Host::with_cache(base.clone(), cache);
    program.build(&json!({"hall_roof":"brick"}), &mut fresh)?;
    assert!(locked.regenerate(fresh.stack.clone()).is_err());

    // Hand-fitted trim on one stair must survive the roof repaint. Removing
    // the override reveals the newly generated roof, not the old copper one.
    let point = [194, 85, 342];
    let mut edit = Host::edit(base.clone(), &book.current().stack, Default::default());
    edit.layer("hall.roof", "district/civic/hall")?;
    edit.put(point, "dark_oak_stairs[facing=south]")?;
    let (manual, _) = edit.into_edits();
    let mut painted = manual.regenerate(fresh.stack)?;
    let (trim, _) = original.refresh(&base, &painted)?;
    assert!(trim.get(&base, point)?.starts_with("dark_oak_stairs["));
    painted.inherit(&base, "hall.roof", point)?;
    let (brick, _) = trim.refresh(&base, &painted)?;
    assert!(brick.get(&base, point)?.starts_with("brick_stairs["));
    assert_eq!(brick.diff(&base, &trim)?.len(), 1);
    Ok(())
}
