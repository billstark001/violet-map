use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "violet-star-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
    fn write(&self, name: &str, content: &str) -> Result<PathBuf> {
        let path = self.0.join(name);
        fs::write(&path, content)?;
        Ok(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn world() -> Result<Host> {
    Host::empty([-8, 0, -8], [16, 16, 16])
}

#[test]
fn loads_and_rebuilds_without_reusing_world_or_parameter_values() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write(
        "app.star",
        r#"load("wall.star", "wall")
def build():
    layer("west", "courtyard/arcade")
    wall(param("size", 2))
    put(0, 0, 0, "air", only=["glass"])
    if not changed(0, 0, 0) or original(0, 0, 0) != "air":
        fail("wrong base")
    if len(changed_positions()) != param("size", 2):
        fail("changed positions")
"#,
    )?;
    files.write(
        "wall.star",
        r#"def wall(n):
    box((n - 1, 0, 0), [0, 0, 0], "bricks", only=AIR)
"#,
    )?;
    let program = Program::load(&path)?;
    let mut host = world()?;
    program.build(&json!({}), &mut host)?;
    assert_eq!(host.changes().count(), 2);
    assert_eq!(host.stack.layers[0].group, "courtyard/arcade");
    assert_eq!(host.get([0, 0, 0])?, "bricks");
    let mut host = world()?;
    program.build(&json!({"size": 5}), &mut host)?;
    assert_eq!(host.changes().count(), 5);
    assert_eq!(Program::load(&path)?.fingerprint(), program.fingerprint());
    files.write("wall.star", "def wall(n):\n    pass\n")?;
    assert_ne!(Program::load(&path)?.fingerprint(), program.fingerprint());
    Ok(())
}

#[test]
fn reads_and_terrain_operations_observe_prior_brush_edits() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write("main.star", r#"def build():
    layer("ground")
    brush({"op": "fill", "region": {"type": "box", "from": [-1, 0, -1], "to": [1, 0, 1]}, "pattern": "stone"})
    put(1, 4, 1, "short_grass")
    grade(1, 3, 1, "oak_planks", foundation="bricks")
    footing(0, 2, 0, "gravel")
    if get(1, 1, 1) != "bricks" or at(1, 4, 1) != "air" or surface(1, 1, 7) != 3:
        fail("wrong terrain")
"#)?;
    let mut host = world()?;
    run(&path, &json!({}), &mut host)?;
    assert_eq!(host.get([0, 2, 0])?, "gravel");
    assert_eq!(host.get([0, 0, 0])?, "stone");
    Ok(())
}

#[test]
fn rejects_invalid_imports_cycles_and_module_side_effects() -> Result<()> {
    let files = Fixture::new()?;
    files.write("bad.star", "load(\"main.star\", \"build\")\nx = 7\n")?;
    for request in ["../bad.star", "bad.star", "/bad.star", "C:/bad.star"] {
        let source = format!("load({request:?}, \"x\")\ndef build():\n    pass\n");
        let path = files.write("main.star", &source)?;
        assert!(Program::load(&path).is_err());
    }
    let path = files.write("main.star", "x = param('x')\ndef build():\n    pass\n")?;
    assert!(Program::load(&path).is_err());
    Ok(())
}

#[test]
fn script_protection_and_host_budget_are_enforced() -> Result<()> {
    let files = Fixture::new()?;
    let mut host = world()?;
    let path = files.write(
        "main.star",
        "def build():\n    protect('station', [-1, 0, -1], [1, 1, 1])\n    put(0, 0, 0, 'stone')\n",
    )?;
    let err = run(&path, &json!({}), &mut host).unwrap_err();
    assert!(format!("{err:#}").contains("station"));
    let path = files.write(
        "main.star",
        "def build():\n    box([2,0,0], [5,1,2], 'bricks')\n",
    )?;
    let mut host = world()?;
    host.charge(16 << 20)?;
    assert!(run(&path, &json!({}), &mut host).is_err());
    Ok(())
}

#[test]
fn compiles_example() -> Result<()> {
    Program::load(Path::new("examples/district.star"))?;
    Ok(())
}

#[test]
fn embedded_library_combines_masks_selections_fields_and_transform() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write(
        "main.star",
        r#"load("@violet/ops.star", "solid", "pick", "gradient", "repeat")
def build():
    layer("pier")
    foot = (0, 0, 0)
    head = (0, 2, 0)
    cutout = solid((0, 1, 0), (0, 1, 0))
    pier = pick("source", solid(foot, head, cutout), {"blocks": AIR})
    gradient(pier, ["bricks", "stone"], foot, head)
    if brush({"op":"count", "region":pier})["selected"] != 2:
        fail("selection was not frozen")
    layer("arcade")
    report = repeat("pillars", pier, foot, (2,0,0), 2, (2,0,0), turn=90)
    if report["instances"] != 2:
        fail("wrong instance count")
"#,
    )?;
    let mut host = world()?;
    run(&path, &json!({}), &mut host)?;
    assert_eq!(host.changes().count(), 6);
    for x in [0, 2, 4] {
        assert_eq!(host.get([x, 0, 0])?, "bricks");
        assert_eq!(host.get([x, 1, 0])?, "air");
        assert_eq!(host.get([x, 2, 0])?, "stone");
    }
    Ok(())
}

#[test]
fn components_receive_private_json_arguments_and_no_ambient_parameters() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write(
        "main.star",
        r#"load("lib.star", "pillar")
def build():
    spec = {"height": param("n", 2)}
    component("column", pillar, [spec])
    if spec["height"] != 2:
        fail("leaked mutation")
"#,
    )?;
    files.write(
        "lib.star",
        r#"def pillar(spec):
    layer("pier", "court")
    box([0,0,0], [0,spec["height"]-1,0], "stone")
    spec["height"] = 0
"#,
    )?;
    let mut host = world()?;
    run(&path, &json!({}), &mut host)?;
    assert_eq!(host.changes().count(), 2);
    for call in [
        "param('n')",
        "changed_positions()",
        "brush({})",
        "protect('x',[0,0,0],[0,0,0])",
    ] {
        files.write("lib.star", &format!("def pillar(spec):\n    {call}\n"))?;
        let err = run(&path, &json!({}), &mut world()?).unwrap_err();
        assert!(format!("{err:#}").contains("unavailable in a cached component"));
    }
    Ok(())
}

#[test]
fn site_exceptions_never_bypass_the_boundary() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write(
        "main.star",
        r#"def build():
    put(3,0,4,"stone")
    validate_site((0,0), param("radius", 5), [], param("exceptions", []))
"#,
    )?;
    let program = Program::load(&path)?;
    let exception = json!([[[3, 0, 4], [3, 0, 4]]]);
    program.build(&json!({"exceptions":exception}), &mut world()?)?;
    let result = program.build(&json!({"radius":4, "exceptions":exception}), &mut world()?);
    assert!(result.is_err());
    assert!(program.build(&json!({}), &mut world()?).is_err());
    Ok(())
}

#[test]
fn oversized_sources_and_runaway_builds_fail_without_publishing() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write("main.star", &" ".repeat(SOURCE_BYTES as usize + 1))?;
    assert!(Program::load(&path).is_err());
    files.write(
        "main.star",
        "def build():\n    n=0\n    for i in range(9000000):\n        n += 1\n    return n\n",
    )?;
    let err = run(&path, &json!({}), &mut world()?).unwrap_err();
    assert!(format!("{err:#}").contains("tick"), "{err:#}");
    Ok(())
}

#[test]
fn cache_keys_include_module_identity_and_dependencies_on_staged_reads() -> Result<()> {
    let files = Fixture::new()?;
    for (name, state) in [("a", "bricks"), ("b", "stone")] {
        files.write(
            &format!("{name}.star"),
            &format!("def wall():\n    layer('wall')\n    put(0,0,0,'{state}')\n"),
        )?;
    }
    let path = files.write(
        "main.star",
        r#"load("a.star", left="wall")
load("b.star", right="wall")
def detail():
    layer("detail")
    put(0,1,0,get(0,0,0))

def build():
    component("wall", left if param("left", True) else right, [])
    component("detail", detail, [])
"#,
    )?;
    let program = Program::load(&path)?;
    let mut host = world()?;
    program.build(&json!({}), &mut host)?;
    let mut cached = Host::with_cache(host.base.clone(), host.cache());
    program.build(&json!({}), &mut cached)?;
    assert_eq!(cached.hits(), 2);
    assert_eq!(cached.get([0, 1, 0])?, "bricks");
    let mut changed = Host::with_cache(host.base.clone(), host.cache());
    program.build(&json!({"left":false}), &mut changed)?;
    assert_eq!(changed.hits(), 0);
    assert_eq!(changed.get([0, 1, 0])?, "stone");
    Ok(())
}

#[test]
fn deeply_shared_brush_data_does_not_expand_unboundedly() -> Result<()> {
    let files = Fixture::new()?;
    let path = files.write(
        "main.star",
        r#"def build():
    graph = []
    for _ in range(100):
        graph = [graph, graph]
    brush({"op":"fill","region":graph})
"#,
    )?;
    let err = run(&path, &json!({}), &mut world()?).unwrap_err();
    assert!(format!("{err:#}").contains("command nesting"));
    Ok(())
}

#[test]
fn parameter_reads_are_validated_per_build_across_loaded_modules() -> Result<()> {
    let files = Fixture::new()?;
    files.write(
        "options.star",
        r#"def width():
    return param("width", 1)
"#,
    )?;
    let path = files.write(
        "main.star",
        r#"load("options.star", "width")
def build():
    if param("enabled", True):
        if width() != width():
            fail("inconsistent reads")
"#,
    )?;
    let program = Program::load(&path)?;
    program.build(&json!({"width": 2}), &mut world()?)?;
    let err = program
        .build(
            &json!({"enabled":false, "width":2, "widht":3}),
            &mut world()?,
        )
        .unwrap_err();
    let message = format!("{err:#}");
    assert!(message.contains("unused design parameters"));
    assert!(message.contains("width") && message.contains("widht"));
    assert!(!message.contains("enabled"));
    program.build(&json!({"enabled":false}), &mut world()?)?;
    Ok(())
}

#[test]
fn crossing_example_rejects_a_low_beam() -> Result<()> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/crossing.star");
    let program = Program::load(&path)?;
    let mut host = world()?;
    program.build(&json!({}), &mut host)?;
    assert_eq!(host.get([0, 4, 0])?, "oak_log[axis=z]");
    let error = program
        .build(&json!({"clearance":2}), &mut world()?)
        .unwrap_err();
    assert!(format!("{error:#}").contains("insufficient clearance"));
    Ok(())
}

#[test]
fn composed_inspections_see_changes_and_abort_invalid_designs() -> Result<()> {
    let files = Fixture::new()?;
    let entry = files.write(
        "route.star",
        r#"load("@violet/ops.star", "assert_clearance", "assert_walkable", "assert_supported", "door", "state")
def build():
    layer("ground", "site")
    box((-4, 0, -1), (4, 0, 1), "stone")
    start = (-4, 1, 0)
    end = (4, 1, 0)
    if normalize_state("minecraft:oak_log") != "oak_log[axis=y]":
        fail("missing default")
    if state("stone") != "stone":
        fail("unexpected property list")
    door(0, 1, 1, "east")
    if surface(0, 1, 3, ignore=AIR + ["spruce_door"]) != 0:
        fail("ignore list was not applied")
    if assert_walkable(start, end, path=True)["segments"][0]["steps"] != 8:
        fail("wrong path")
    steps = assert_walkable(start, end, max_step=0.5, min_clearance=3, allow_jump=False, width=3)
    if steps["limits"] != {"maxStep":0.5, "minClearance":3, "allowJump":False, "width":3}:
        fail("missing route constraints", steps)
    put(0, 2, 0, "glass")
    if inspect({"op":"corridor", "points":[start,end]})["failures"] != 1:
        fail("inspection missed the beam")
    if not param("obstruct", False):
        put(0, 2, 0, "air")
    assert_clearance([start, end], width=3, flat_ends=True)
    assert_supported()
"#,
    )?;
    let program = Program::load(&entry)?;
    program.build(&json!({}), &mut world()?)?;
    let error = program
        .build(&json!({"obstruct":true}), &mut world()?)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("insufficient clearance"),
        "{error}"
    );
    Ok(())
}
