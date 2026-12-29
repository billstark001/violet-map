use crate::*;
use serde_json::json;
fn scene() -> Result<Arc<Base>> {
    Ok(Arc::new(Base::blank([-16, 0, -16], [64, 32, 64])?))
}
fn add(base: &Arc<Base>, book: &mut Book, layer: &str, at: Point, state: &str) -> Result<usize> {
    let mut design = book.current().clone();
    let mut host = Host::edit(base.clone(), &design.stack, Default::default());
    host.layer(layer, "district/port")?;
    host.put(at, state)?;
    design.stack = host.stack;
    book.publish(design, layer)
}

#[test]
fn group_tag_lock_order_clear_and_inherit() -> Result<()> {
    let b = scene()?;
    let mut book = Book::new(&b);
    let p = [-2, 3, 1];
    add(&b, &mut book, "pier", p, "stone")?;
    add(&b, &mut book, "window", p, "air")?;
    let mut stack = book.current().stack.clone();
    stack
        .flags_mut(None, Some("district"))?
        .tags
        .insert("old".into());
    assert_eq!(stack.selected(None, None, Some("old"))?.layers.len(), 2);
    let (empty, _) = Projection::default().refresh(&b, &stack)?;
    assert!(empty.is_empty());
    stack.flags_mut(Some("window"), None)?.hidden = true;
    let (solid, n) = empty.refresh(&b, &stack)?;
    assert_eq!(n, 1);
    assert_eq!(solid.get(&b, p)?, "stone");
    assert_eq!(empty.diff(&b, &solid)?, vec![(p, "air")]);
    stack.flags_mut(None, Some("district"))?.locked = true;
    assert!(stack.inherit(&b, "pier", p).is_err());
    assert!(stack.move_layer("window", None, Some(0)).is_err());
    stack.flags_mut(None, Some("district"))?.locked = false;
    stack.flags_mut(Some("window"), None)?.hidden = false;
    stack.move_layer("window", Some("temporary"), Some(0))?;
    assert_eq!(solid.refresh(&b, &stack)?.0.get(&b, p)?, "stone");
    stack.move_layer("window", None, Some(1))?;
    stack.inherit(&b, "window", p)?;
    assert_eq!(solid.refresh(&b, &stack)?.0.get(&b, p)?, "stone");
    Ok(())
}

#[test]
fn default_properties_and_boundary_connections_are_stable() -> Result<()> {
    let mut base = Base::blank([0; 3], [3, 1, 1])?;
    base.palette
        .push(snapshot_state(&json!({"name":"oak_log"}))?);
    base.cells = vec![0; 12];
    base.cells[4] = 1;
    let mut host = Host::new(Arc::new(base));
    host.put([1, 0, 0], "minecraft:oak_log")?;
    assert!(!host.changed([1, 0, 0])?);
    assert_eq!(host.changes().count(), 0);
    host.put([0, 0, 0], "brick_wall[west=tall]")?;
    host.put([2, 0, 0], "copper_bars[east=true]")?;
    let (view, _) = Projection::default().refresh(&host.base, &host.stack)?;
    assert_eq!(view.len(), 2);
    let wall = view.get(&host.base, [0, 0, 0])?;
    assert!(wall.contains("west=tall") && wall.contains("east=low"));
    let bars = view.get(&host.base, [2, 0, 0])?;
    assert!(bars.contains("west=true") && bars.contains("east=true"));
    host.put([1, 0, 0], "oak_log[axis=z]")?;
    assert!(host.changed([1, 0, 0])?);
    assert_eq!(host.changes().count(), 3);
    Ok(())
}

#[test]
fn a_boundary_change_reconnects_both_sides_and_reverts_to_the_snapshot() -> Result<()> {
    let b = scene()?;
    let mut book = Book::new(&b);
    add(&b, &mut book, "rim", [-1, 1, 1], "oak_fence")?;
    let (before, _) = Projection::default().refresh(&b, &book.current().stack)?;
    add(&b, &mut book, "post", [0, 1, 1], "stone")?;
    let (after, dirty) = before.refresh(&b, &book.current().stack)?;
    assert_eq!(dirty, 2);
    assert!(after.get(&b, [-1, 1, 1])?.contains("east=true"));
    assert_eq!(after.diff(&b, &before)?.len(), 2);
    book.undo()?;
    let (restored, _) = after.refresh(&b, &book.current().stack)?;
    assert!(restored.diff(&b, &before)?.is_empty());
    let mut json = vec![];
    restored.export(&b, &after, &mut json)?;
    let undo: Value = serde_json::from_slice(&json)?;
    assert_eq!(undo["changes"][1], json!([0, 1, 1, "air"]));
    Ok(())
}

#[test]
fn transactions_and_redo_across_save_load() -> Result<()> {
    let b = scene()?;
    let mut book = Book::new(&b);
    let rev = add(&b, &mut book, "pier", [0, 2, 1], "stone")?;
    book.begin()?;
    add(&b, &mut book, "pier", [1, 2, 1], "glass")?;
    assert!(book.save(Vec::new()).is_err());
    assert!(book.switch("main").is_err());
    book.rollback()?;
    assert_eq!(book.head(), rev);
    book.begin()?;
    add(&b, &mut book, "upper", [1, 2, 1], "sand")?;
    add(&b, &mut book, "upper", [2, 2, 1], "glass")?;
    let end = book.commit("facade")?;
    assert_eq!(end, rev + 1);
    book.undo()?;
    let mut bytes = Vec::new();
    book.save(&mut bytes)?;
    assert!(Book::read(&Base::blank([1, 0, 0], [64, 32, 64])?, bytes.as_slice()).is_err());
    let mut loaded = Book::read(&b, bytes.as_slice())?;
    assert_eq!(loaded.history(), book.history());
    loaded.redo()?;
    assert_eq!(loaded.current(), book.revision(end)?);
    let shared = |id| {
        loaded.revision(id).unwrap().stack.layers[0]
            .cells
            .values()
            .next()
            .unwrap()
    };
    assert!(Arc::ptr_eq(shared(rev), shared(end)));
    loaded.undo()?;
    add(&b, &mut loaded, "pier", [17, 2, 1], "glass")?;
    assert!(loaded.redo().is_err());
    Ok(())
}

#[test]
fn branch_merge_disjoint_cells_then_reject_spatial_conflicts() -> Result<()> {
    let b = scene()?;
    let mut book = Book::new(&b);
    add(&b, &mut book, "pier", [0, 2, 1], "stone")?;
    book.branch("east")?;
    add(&b, &mut book, "pier", [1, 2, 1], "stone")?;
    book.switch("main")?;
    let prior = add(&b, &mut book, "pier", [-1, 2, 1], "stone")?;
    assert!(
        book.merge_checked("east", &b, |_| anyhow::bail!("interaction"))
            .is_err()
    );
    assert_eq!(book.head(), prior);
    book.merge("east", &b)?;
    assert_eq!(book.current().stack.raw(&b).len(), 3);
    assert_eq!(
        book.history()["revisions"][book.head()]["parents"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    book.undo()?;
    assert_eq!(book.head(), prior);
    book.redo()?;
    book.branch("north")?;
    add(&b, &mut book, "pier", [0, 2, 1], "glass")?;
    book.switch("main")?;
    let start = add(&b, &mut book, "wharf", [0, 2, 1], "gold_block")?;
    assert!(book.merge("north", &b).is_err());
    assert_eq!(book.head(), start);
    Ok(())
}

#[test]
fn merge_rejects_removal_vs_edit_and_locked_group_insertions() -> Result<()> {
    let b = scene()?;
    let mut book = Book::new(&b);
    add(&b, &mut book, "pier", [0, 2, 1], "stone")?;
    book.branch("remove")?;
    let mut d = book.current().clone();
    d.stack.layers.clear();
    book.publish(d, "remove")?;
    book.switch("main")?;
    add(&b, &mut book, "pier", [4, 2, 1], "glass")?;
    assert!(book.merge("remove", &b).is_err());
    book.branch("extra")?;
    add(&b, &mut book, "annex", [5, 2, 1], "bricks")?;
    book.switch("main")?;
    let mut d = book.current().clone();
    d.stack.flags_mut(None, Some("district"))?.locked = true;
    book.publish(d, "lock")?;
    assert!(book.merge("extra", &b).is_err());
    Ok(())
}

#[test]
fn component_replay_honours_reserves_and_external_reads() -> Result<()> {
    let b = scene()?;
    let build = |cache, below: &str| -> Result<Host> {
        let mut h = Host::with_cache(b.clone(), cache);
        h.layer("floor", "")?;
        h.put([1, 2, 1], below)?;
        if h.component_begin("step", "v1")? {
            h.layer("above", "")?;
            let state = h.get([1, 2, 1])?.to_string();
            h.put([1, 3, 1], &state)?;
            assert_eq!(h.get([1, 3, 1])?, state);
            h.component_end()?;
        }
        Ok(h)
    };
    let h = build(Default::default(), "stone")?;
    assert_eq!(build(h.cache(), "stone")?.hits(), 1);
    let other = build(h.cache(), "bricks")?;
    assert_eq!(other.hits(), 0);
    assert_eq!(other.get([1, 3, 1])?, "bricks");
    let mut replay = Host::with_cache(b, h.cache());
    replay.put([1, 2, 1], "stone")?;
    replay.protect("keep", [1, 3, 1], [1, 3, 1])?;
    assert!(replay.component_begin("step", "v1").is_err());
    Ok(())
}
