//! End-to-end inspection contract with no client resources or GPU.
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct Grid(PathBuf);
impl Drop for Grid {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn check_walk_corridor_and_verify_share_a_read_only_overlay() -> Result<()> {
    let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let grid = Grid(std::env::temp_dir().join(format!("inspect-{}-{id}", std::process::id())));
    fs::create_dir(&grid.0)?;
    let meta = json!({"origin":[-1,-2,1],"size":[3,5,1],"palette":["air","stone","oak_slab"],"format":"u8"});
    let mut blocks = [0; 15];
    blocks[..3].copy_from_slice(&[1, 2, 1]);
    fs::write(grid.0.join("world.json"), meta.to_string())?;
    fs::write(grid.0.join("blocks.bin"), blocks)?;
    fs::write(grid.0.join("plan.json"), r#"{"changes":[[0,0,1,"stone"]]}"#)?;
    fs::write(grid.0.join("empty.json"), r#"{"changes":[]}"#)?;
    let exec = |args: &[&str], expect: i32| -> Result<Value> {
        let result = Command::new(env!("CARGO_BIN_EXE_violet-inspect"))
            .args(args)
            .current_dir(&grid.0)
            .output()?;
        assert_eq!(
            result.status.code(),
            Some(expect),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&result.stderr)
        );
        if expect == 2 {
            assert!(!result.stderr.is_empty());
            Ok(Value::Null)
        } else {
            Ok(serde_json::from_slice(&result.stdout)?)
        }
    };
    let route = exec(
        &[
            "walk",
            "--volume",
            ".",
            "--point=-1,-1,1",
            "--point",
            "0,-1.5,1",
            "--point",
            "1,-1,1",
            "--path",
        ],
        0,
    )?;
    assert_eq!(route["segments"][0]["path"][1], json!([0, -1.5, 1]));
    let strict = exec(
        &[
            "walk",
            ".",
            "--point=-1,-1,1",
            "--point=1,-1,1",
            "--max-step=0.5",
            "--min-clearance",
            "3",
            "--no-jump",
            "--width",
            "1",
        ],
        0,
    )?;
    assert_eq!(strict["limits"]["allowJump"], false);
    assert_eq!(strict["limits"]["maxStep"], 0.5);
    assert_eq!(strict["limits"]["minClearance"], 3.);
    exec(
        &[
            "walk",
            ".",
            "--point=-1,-1,1",
            "--point=1,-1,1",
            "--max-step=0",
        ],
        1,
    )?;
    exec(
        &[
            "walk",
            ".",
            "--point=-1,-1,1",
            "--point=1,-1,1",
            "--width=0",
        ],
        2,
    )?;
    let section = exec(
        &[
            "corridor",
            ".",
            "--point",
            "-1,-1,1",
            "--point",
            "1,-1,1",
            "--layers",
            "--errors-only",
            "--plan",
            "plan.json",
        ],
        1,
    )?;
    assert_eq!(section["samples"].as_array().unwrap().len(), 1);
    assert_eq!(section["samples"][0]["problem"], "obstruction");
    let report = exec(
        &[
            "check",
            ".",
            "--plan=plan.json",
            "--limit",
            "0",
            "--connected",
        ],
        0,
    )?;
    assert_eq!(report["changed"], 1);
    exec(
        &[
            "check",
            ".",
            "--plan",
            "plan.json",
            "--connected",
            "--strict",
        ],
        1,
    )?;
    exec(&["check", ".", "--limit", "-1"], 2)?;
    exec(&["walk", ".", "--point", "-1,-1.2,1"], 2)?;
    exec(&["corridor", ".", "--strict"], 2)?;
    let verify = exec(&["verify", ".", ".", "--plan", "plan.json"], 1)?;
    assert_eq!(verify["mismatches"], 1);
    exec(
        &[
            "verify",
            "--before",
            ".",
            "--after",
            ".",
            "--plan",
            "empty.json",
        ],
        0,
    )?;
    let queries = json!({
        "lintel":{"op":"structure","from":[-1,0,1],"to":[1,0,1],"limit":1},
        "steps":{"op":"walk","points":[[-1,-1,1],[0,-1.5,1],[1,-1,1]]},
        "head":{"op":"corridor","points":[[-1,-1,1],[1,-1,1]],"errorsOnly":true,"layers":true,"tolerance":0.5}
    });
    fs::write(grid.0.join("checks.json"), queries.to_string())?;
    let batch = exec(
        &[
            "batch",
            ".",
            "--plan",
            "plan.json",
            "--queries",
            "checks.json",
        ],
        1,
    )?;
    assert_eq!(batch["head"], section);
    assert_eq!(batch["lintel"]["checked"], 3);
    assert_eq!(batch["lintel"]["failures"], 2);
    assert_eq!(batch["lintel"]["omitted"], 1);
    assert_eq!(batch["lintel"]["issues"][0]["at"], json!([-1, 0, 1]));
    assert_eq!(batch["steps"]["reachable"], false);
    assert_eq!(fs::read(grid.0.join("blocks.bin"))?, blocks);
    Ok(())
}
