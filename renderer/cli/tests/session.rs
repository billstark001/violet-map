//! Run with cargo test --release --test session -- --ignored
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Lines, Write},
    process::{Child, ChildStdout, Command, Stdio},
};

struct Cli {
    process: Child,
    replies: Lines<BufReader<ChildStdout>>,
}

impl Cli {
    fn start() -> Result<Self> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_violet-renderer"));
        command
            .arg("--save")
            .arg(env::var_os("VIOLET_MCA_TEST_SAVE").context("provide VIOLET_MCA_TEST_SAVE")?)
            .arg("--jar")
            .arg(env::var_os("VIOLET_TEST_CLIENT_JAR").context("provide VIOLET_TEST_CLIENT_JAR")?)
            .args([
                "--region",
                "bench/sample-building.json",
                "--resident-limit",
                "2",
            ]);
        Self::spawn(command)
    }

    fn spawn(mut command: Command) -> Result<Self> {
        let mut process = command
            .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
            .arg("--gpu")
            .arg(env::var_os("VIOLET_TEST_GPU").unwrap_or_else(|| "intel".into()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let replies = BufReader::new(process.stdout.take().unwrap()).lines();
        Ok(Self { process, replies })
    }

    fn read(&mut self) -> Result<Value> {
        let line = self.replies.next().context("renderer closed stdout")??;
        Ok(serde_json::from_str(&line)?)
    }

    fn send(&mut self, request: &Value) -> Result<Value> {
        let input = self.process.stdin.as_mut().unwrap();
        writeln!(input, "{request}")?;
        input.flush()?;
        self.read()
    }

    fn ok(&mut self, request: Value) -> Result<Value> {
        let reply = self.send(&request)?;
        ensure!(
            reply["error"].is_null(),
            "{request} failed with {}",
            reply["error"]
        );
        if let Some(mode) = request["mode"].as_str()
            && !matches!(mode, "list" | "unload")
        {
            assert_eq!(reply["mode"], mode);
            assert_eq!(reply["id"], request["id"].as_str().unwrap_or("initial"));
            if mode == "switch" {
                assert_eq!(reply["dirty"], 0);
                assert_eq!(reply["stats"]["residentHit"], true);
                assert_eq!(reply["stats"]["loadMs"], 0);
                assert_eq!(reply["stats"]["bindMs"], 0);
            }
        }
        Ok(reply)
    }

    fn reject(&mut self, request: Value, active: &str, reason: &str) -> Result<()> {
        let reply = self.send(&request)?;
        let message = reply["error"]
            .as_str()
            .context("expected a request error")?;
        ensure!(
            message.contains(reason),
            "unexpected error for {request}: {message}"
        );
        assert_eq!(reply["id"], active);
        assert!(reply["output"].is_null());
        Ok(())
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        // Do not leave a device and resident scenes behind after an assertion fails.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn image(frame: &Value) -> Result<&str> {
    frame["output"]
        .as_str()
        .filter(|s| s.starts_with("data:image/png;base64,iVBOR"))
        .context("missing PNG data URL")
}

fn scene<'a>(list: &'a Value, id: &str) -> Result<&'a Value> {
    list["scenes"]
        .as_array()
        .context("missing scene list")?
        .iter()
        .find(|item| item["id"] == id)
        .with_context(|| format!("scene {id} missing from list"))
}

#[test]
#[ignore = "requires a GPU, no save or client assets"]
fn custom_sunlight_reuses_camera_frames_and_refreshes_after_edits() -> Result<()> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_violet-renderer"));
    command.args([
        "--synthetic",
        "--sun",
        "98,66",
        "--shadow-size",
        "512",
        "--shadow-filter",
        "soft",
        "--shader",
        "shaders/aerial.wgsl",
    ]);
    let mut cli = Cli::spawn(command)?;
    let startup = cli.read()?;
    let first = &startup["first"];
    let shadow = &first["draws"]["shadow"];
    assert_eq!(shadow["size"], 512);
    assert_eq!(shadow["cached"], false);
    assert!(shadow["triangles"].as_u64().unwrap() > 0);
    let rotated = cli.ok(json!({"mode":"view", "angle":0.2,"encode":false}))?;
    assert_eq!(
        rotated["draws"]["shadow"],
        json!({"size":512,"cached":true,"triangles":0})
    );
    let edit =
        cli.ok(json!({"mode":"fill","from":[28,14,60],"to":[35,17,60],"state":"minecraft:air"}))?;
    assert_eq!(edit["draws"]["shadow"]["cached"], false);
    ensure!(
        image(&edit)? != image(first)?,
        "edit did not affect the visible image"
    );
    let rebuilt = cli.ok(json!({"mode":"full"}))?;
    assert_eq!(rebuilt["draws"]["shadow"]["cached"], false);
    ensure!(
        image(&edit)? == image(&rebuilt)?,
        "rebuild changed the image"
    );
    let undo = cli.ok(json!({"mode":"undo"}))?;
    ensure!(
        image(&undo)? == image(first)?,
        "undo did not restore the image"
    );
    ensure!(cli.process.wait()?.success(), "renderer failed on shutdown");
    Ok(())
}

#[test]
#[ignore = "requires a GPU, no save or client assets"]
fn resident_brush_round_trip() -> Result<()> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_violet-renderer"));
    command.arg("--synthetic");
    let mut cli = Cli::spawn(command)?;
    let first = cli.read()?;
    let original = image(&first["first"])?;
    let palette = cli.ok(json!({"mode":"palette","name":"test:glass"}))?;
    assert_eq!(
        palette["states"],
        json!([{"index":2,"name":"test:glass","properties":{}}])
    );
    let batch = json!({"mode":"batch","edits":[
        {"mode":"fill","from":[28,14,60],"to":[35,17,60],"state":"minecraft:air"},
        {"mode":"sphere","center":[31,16,60],"radius":1,"state":{"name":"test:glass","properties":{}}}
    ]});
    let painted = cli.ok(batch)?;
    assert_eq!(painted["edit"]["undo"], 1);
    let changed = image(&painted)?;
    assert_ne!(changed, original);
    assert_eq!(image(&cli.ok(json!({"mode":"full"}))?)?, changed);
    cli.reject(
        json!({"mode":"fill","from":[28,14,60],"to":[31,17,64],"state":2}),
        "initial",
        "outside scene",
    )?;
    cli.reject(
        json!({"mode":"sphere","center":[31,16,60],"radius":1,"state":"test:missing"}),
        "initial",
        "no matching",
    )?;
    let undo = cli.ok(json!({"mode":"undo"}))?;
    assert_eq!(image(&undo)?, original);
    assert_eq!(undo["edit"]["redo"], 1);
    assert_eq!(image(&cli.ok(json!({"mode":"redo"}))?)?, changed);
    let fill =
        cli.ok(json!({"mode":"fill","from":[28,14,60],"to":[35,17,60],"state":1,"encode":false}))?;
    assert!(fill["output"].is_null());
    assert_eq!(fill["edit"]["undo"], 2);
    let sphere = cli.ok(json!({"mode":"sphere","center":[31,16,60],"radius":1,"state":0}))?;
    assert_eq!(sphere["edit"]["changed"], 7);
    assert_eq!(image(&sphere)?, image(&cli.ok(json!({"mode":"full"}))?)?);
    ensure!(cli.process.wait()?.success(), "renderer failed on shutdown");
    Ok(())
}

#[test]
#[ignore = "requires a GPU, VIOLET_MCA_TEST_SAVE and VIOLET_TEST_CLIENT_JAR for the sample building"]
fn resident_session_round_trip() -> Result<()> {
    let mut cli = Cli::start()?;
    let first = cli.read()?;
    assert_eq!(first["id"], "initial");
    assert_eq!(first["stats"]["source"]["cache"]["packHit"], false);
    let original = image(&first["first"])?;
    let list = cli.ok(json!({"mode":"list"}))?;
    assert_eq!(list["active"], "initial");
    assert_eq!(list["limit"], 2);
    assert_eq!(scene(&list, "initial")?["edited"], false);
    assert_eq!(scene(&list, "initial")?["origin"], json!([-96, 48, 48]));

    let patch = cli.ok(json!({"mode":"patch"}))?;
    let edited = image(&patch)?;
    ensure!(
        edited != original,
        "the test patch must change the visible image"
    );
    // Use a state discovered in this save. A named brush and set by index
    // should be interchangeable at the location just cleared by the patch.
    let materials = cli.ok(json!({"mode":"palette"}))?;
    let state = materials["states"]
        .as_array()
        .context("missing palette")?
        .iter()
        .find(|s| s["properties"].as_object().is_some_and(|p| !p.is_empty()))
        .context("expected a state with properties")?;
    let named = cli.ok(json!({
        "mode":"fill", "from":[-51,92,93], "to":[-51,92,93],
        "state":{"name":state["name"],"properties":state["properties"]}, "encode":false
    }))?;
    assert_eq!(named["edit"]["changed"], 1);
    let same =
        cli.ok(json!({"mode":"set","changes":[[-51,92,93,state["index"]]],"encode":false}))?;
    assert_eq!(same["edit"]["changed"], 0);
    assert_eq!(same["dirty"], 0);
    assert_eq!(image(&cli.ok(json!({"mode":"undo"}))?)?, edited);
    let load = json!({"mode":"load","id":"hall","region":"bench/sample-hall.json","encode":false});
    let hall = cli.ok(load.clone())?;
    cli.reject(json!({"mode":"undo"}), "hall", "nothing to undo")?;
    assert_eq!(hall["stats"]["residentHit"], false);
    assert_eq!(hall["dirty"], hall["stats"]["sections"]);
    assert_eq!(hall["stats"]["gpu"], first["stats"]["gpu"]);
    let cache = &hall["stats"]["source"]["cache"];
    assert_eq!(cache["packHit"], true);
    for key in [
        "blockstateHits",
        "modelHits",
        "textureHits",
        "bakedModelHits",
    ] {
        assert!(cache[key].as_u64().is_some_and(|n| n > 0), "{key}");
    }
    let list = cli.ok(json!({"mode":"list"}))?;
    assert_eq!(list["active"], "hall");
    assert_eq!(scene(&list, "initial")?["edited"], true);
    assert_eq!(scene(&list, "hall")?["edited"], false);
    assert_eq!(scene(&list, "hall")?["origin"], json!([-480, 48, 208]));
    assert_eq!(
        scene(&list, "hall")?["sceneGpuBytes"],
        hall["stats"]["sceneGpuBytes"]
    );
    cli.reject(json!({"mode":"unload","id":"initial"}), "hall", "discard")?;
    cli.reject(
        json!({"mode":"unload","id":"hall","discard":true}),
        "hall",
        "active",
    )?;
    cli.reject(
        json!({"mode":"load","id":"third","region":"bench/sample-building.json"}),
        "hall",
        "limit",
    )?;

    // Only compare PNGs of the first selection. The hall can exhibit tiny
    // hardware-dependent differences even on consecutive identical frames.
    let back = json!({"mode":"switch","id":"initial"});
    ensure!(
        image(&cli.ok(back.clone())?)? == edited,
        "switch lost the edit"
    );
    assert_eq!(image(&cli.ok(json!({"mode":"undo"}))?)?, original);
    assert_eq!(image(&cli.ok(json!({"mode":"redo"}))?)?, edited);
    ensure!(
        image(&cli.ok(json!({"mode":"patch"}))?)? == original,
        "undo failed"
    );
    let bad_camera = json!({"eye":[0,0,0],"target":[0,0,0]});
    cli.reject(
        json!({"mode":"switch","id":"hall","camera":bad_camera}),
        "initial",
        "eye/target",
    )?;
    cli.reject(
        json!({"mode":"patch","camera":bad_camera}),
        "initial",
        "eye/target",
    )?;
    let view = json!({"mode":"view"});
    ensure!(
        image(&cli.ok(view.clone())?)? == original,
        "bad request changed the active image"
    );

    cli.ok(json!({"mode":"switch","id":"hall","encode":false}))?;
    ensure!(
        image(&cli.ok(back)?)? == original,
        "switch restored stale geometry"
    );
    let remaining = cli.ok(json!({"mode":"unload","id":"hall"}))?;
    assert_eq!(remaining["active"], "initial");
    assert_eq!(remaining["scenes"].as_array().unwrap().len(), 1);
    cli.reject(json!({"mode":"switch","id":"hall"}), "initial", "unknown")?;
    cli.reject(
        json!({"mode":"load","id":"initial","region":"bench/sample-building.json"}),
        "initial",
        "already",
    )?;
    let mut invalid = load.clone();
    invalid["camera"] = bad_camera;
    cli.reject(invalid, "initial", "eye/target")?;
    assert_eq!(cli.ok(json!({"mode":"list"}))?, remaining);
    ensure!(
        image(&cli.ok(view)?)? == original,
        "failed load replaced the active image"
    );

    cli.ok(json!({"mode":"patch","encode":false}))?;
    cli.ok(load)?;
    let remaining = cli.ok(json!({"mode":"unload","id":"initial","discard":true}))?;
    assert_eq!(remaining["active"], "hall");
    assert_eq!(remaining["scenes"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["scenes"][0]["id"], "hall");
    ensure!(cli.process.wait()?.success(), "renderer failed on shutdown");
    Ok(())
}
