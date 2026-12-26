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
        let mut process = Command::new(env!("CARGO_BIN_EXE_violet-renderer"))
            .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
            .arg("--save")
            .arg(env::var_os("VIOLET_MCA_TEST_SAVE").context("provide VIOLET_MCA_TEST_SAVE")?)
            .arg("--jar")
            .arg(env::var_os("VIOLET_TEST_CLIENT_JAR").context("provide VIOLET_TEST_CLIENT_JAR")?)
            .args([
                "--region",
                "bench/surv.json",
                "--resident-limit",
                "2",
                "--gpu",
            ])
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
#[ignore = "requires a GPU, VIOLET_MCA_TEST_SAVE and VIOLET_TEST_CLIENT_JAR for Surv"]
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
    let load = json!({"mode":"load","id":"hall","region":"bench/surv-hall.json","encode":false});
    let hall = cli.ok(load.clone())?;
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
        json!({"mode":"load","id":"third","region":"bench/surv.json"}),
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
        json!({"mode":"load","id":"initial","region":"bench/surv.json"}),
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
