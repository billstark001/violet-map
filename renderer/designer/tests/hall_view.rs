//! Opt-in end-to-end acceptance with the original district and client assets.
//! Verify ownership against independently rendered RGB changes, not a second
//! call to the same ray intersection routine.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::SystemTime,
};
use violet_core::atlas::Atlas;

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

#[test]
#[ignore = "requires full VIOLET_DISTRICT_SCENE, VIOLET_CLIENT_JAR and a native GPU"]
fn hall_camera_and_pixel_ownership() -> Result<()> {
    let dir = env::var_os("VIOLET_VIEW_OUTPUT")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join(format!(
            "hall-{}",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir(&dir)?;
    let dir = dir.canonicalize()?;
    println!("images: {}", dir.display());
    let mut child = Command::new(env!("CARGO_BIN_EXE_violet-designer"))
        .arg("--scene")
        .arg(env::var("VIOLET_DISTRICT_SCENE")?)
        .arg("--script")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/district.star"
        ))
        .args(["--params", r#"{"hall_roof":"brick"}"#, "--jar"])
        .arg(env::var("VIOLET_CLIENT_JAR")?)
        .arg("--gpu")
        .arg(env::var("VIOLET_VIEW_GPU").unwrap_or_else(|_| "auto".to_owned()))
        .arg("--serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut read = || -> Result<Value> {
        Ok(serde_json::from_str(
            &output.next().context("early CLI EOF")??,
        )?)
    };
    let init = read()?;
    ensure!(init["ok"] == true, "{init}");
    let mut ask = |cmd: Value| -> Result<Value> {
        writeln!(input, "{cmd}")?;
        let reply = read()?;
        if reply["ok"] != true {
            if reply["error"]
                .as_str()
                .unwrap_or_default()
                .contains("stale frameId")
            {
                return Ok(json!("stale"));
            }
            anyhow::bail!("{cmd}: {reply}");
        }
        Ok(reply["result"].clone())
    };
    let start = ask(
        json!({"op":"camera","set":{"eye":[165,86,374],"target":[191,83,349],"fov":58},"save":"hall"}),
    )?;
    let start_eye = &start["camera"]["eye"];
    let frame = json!({"ambient":0.33});
    let red = ask(json!({"op":"preview","view":{},"frame":frame,"path":dir.join("hall.png")}))?;
    let id = red["frameId"].clone();
    assert!(id.is_u64());
    let target = json!([188, 85, 348]);
    let hit = ask(
        json!({"op":"probe","frameId":id,"pixels":[[445,313]],"blocks":[[194,85,342],target],
        "save":"eave","overlay":{"radius":28,"zoom":8},"path":dir.join("numbered.png")}),
    )?;
    let near = &hit["pixels"][0];
    assert_eq!(near["at"], target);
    assert_eq!(near["layer"], "hall.roof");
    assert_eq!(near["normal"], json!([-1., 0., 0.]));
    // The GPU quantizes section-local vertex coordinates to 16 bits.
    assert!((number(&near["distance"]) - 34.4018744373).abs() < 0.0003);
    assert_eq!(hit["candidates"][0]["at"], target);
    assert_eq!(hit["blocks"][0]["occluded"], true);
    assert_eq!(hit["blocks"][0]["first"]["at"], target);
    assert_eq!(hit["blocks"][0]["coverage"]["visible"], 0);
    let vox = ask(json!({"op":"probe","frameId":id,"mode":"voxel","pixels":[[445,313]]}))?;
    assert_eq!(vox["pixels"][0]["at"], json!([187, 85, 350]));
    let edge = ask(json!({"op":"probe","frameId":id,"pixels":[[445,316]]}))?;
    assert_eq!(edge["pixels"][0]["at"], json!([187, 85, 350]));
    let projected = ask(json!({"op":"probe","frameId":id,"points":[near["point"]]}))?;
    let q = &projected["points"][0]["pixel"];
    let pixel_error = (number(&q[0]) - 445.).hypot(number(&q[1]) - 313.);
    assert!(pixel_error < 1e-8);
    let shifted = ask(json!({"op":"camera","move":{"forward":3.75,"right":-2,"up":0.25}}))?;
    let eye = &shifted["camera"]["eye"];
    assert!((number(&eye[1]) - 86.25).abs() < 1e-10);
    let step = (number(&eye[0]) - 165.).hypot(number(&eye[2]) - 374.);
    assert!((step - 4.25).abs() < 1e-10);
    ask(json!({"op":"camera","move":{"forward":-3.75,"right":2,"up":-0.25}}))?;
    ask(json!({"op":"camera","turn":{"yaw":37.25,"pitch":8.5}}))?;
    let restored = ask(json!({"op":"camera","turn":{"yaw":-37.25,"pitch":-8.5}}))?;
    let mut drift = 0.0f64;
    for key in ["eye", "target"] {
        for i in 0..3 {
            drift = drift.max(
                (number(&restored["camera"][key][i]) - number(&start["camera"][key][i])).abs(),
            );
        }
    }
    assert!(drift < 1e-10);
    // A camera calculation alone never changes the reference image.
    let grid: Vec<_> = (300..325)
        .flat_map(|y| (430..460).map(move |x| [x, y]))
        .collect();
    let probes = ask(json!({"op":"probe","frameId":id,"pixels":grid}))?;
    let orbit = ask(
        json!({"op":"preview","view":{"orbit":{"yaw":45,"pitch":25}},"frame":frame,"path":dir.join("orbit.png")}),
    )?;
    assert!((number(&orbit["targetDistance"]) - number(&start["targetDistance"])).abs() < 1e-10);
    assert_eq!(
        ask(json!({"op":"probe","frameId":id,"pixels":[[445,313]]}))?,
        "stale"
    );
    ask(json!({"op":"begin"}))?;
    let current = ask(
        json!({"op":"preview","view":{"from":"hall"},"frame":frame,"path":dir.join("restored.png")}),
    )?;
    assert_eq!(&current["camera"]["eye"], start_eye);
    let read_png = |p: &str| -> Result<Vec<u8>> { Ok(Atlas::read(&dir.join(p))?.pixels) };
    let left = read_png("hall.png")?;
    assert_eq!(read_png("restored.png")?, left);
    let edit = ask(
        json!({"op":"set","at":{"anchor":"eave"},"layer":"hall.roof",
        "state":"waxed_oxidized_cut_copper_stairs[facing=east,half=bottom]"}),
    )?;
    assert_eq!(edit["changed"], 1);
    assert_eq!(
        ask(json!({"op":"probe","frameId":current["frameId"],"pixels":[[445,313]]}))?,
        "stale"
    );
    ask(json!({"op":"preview","view":{},"frame":frame,"path":dir.join("copper.png")}))?;
    let right = read_png("copper.png")?;
    let mut changed = 0;
    let mut picked = 0;
    let mut agreed = 0;
    for (p, sample) in grid.iter().zip(probes["pixels"].as_array().unwrap()) {
        let i = 4 * (p[0] + 960 * p[1]);
        let diff = left[i..i + 3] != right[i..i + 3];
        let owner = sample["at"] == target;
        changed += usize::from(diff);
        picked += usize::from(owner);
        agreed += usize::from(owner && diff);
    }
    let union = changed + picked - agreed;
    let iou = agreed as f64 / union as f64;
    let metrics = json!({"adapter":red["adapter"],"distance":near["distance"],"at":near["at"],
        "maxPoseError":drift,"reprojectionPixels":pixel_error,"tested":grid.len(),
        "changedPixels":changed,"pickedPixels":picked,"intersection":agreed,"iou":iou});
    println!("{metrics}");
    fs::write(
        dir.join("metrics.json"),
        serde_json::to_vec_pretty(&metrics)?,
    )?;
    ensure!(
        changed > 80 && iou > 0.97,
        "GPU difference disagrees with ownership: {metrics}"
    );
    let diff = ask(
        json!({"op":"preview","view":{},"frame":frame,"compare":true,
        "overlay":{"center":[445,313],"radius":32,"zoom":6,"diff":true,"threshold":0},"path":dir.join("comparison.png")}),
    )?;
    assert_eq!(diff["comparison"]["changed"], 1);
    assert_eq!(diff["overlay"]["diff"]["changedPixels"], changed);
    let focused = ask(
        json!({"op":"preview","view":{"orthoHeight":8,"focus":{"region":{"type":"changes"},
        "direction":{"anchor":"eave","as":"direction"},"coverage":0.35}},"path":dir.join("focused.png")}),
    )?;
    let center = ask(json!({"op":"probe","frameId":focused["frameId"],"pixels":[[479.5,359.5]]}))?;
    assert_eq!(center["pixels"][0]["at"], target);
    assert_eq!(focused["center"]["at"], target);
    let cut = ask(json!({"op":"preview","view":{"from":"hall"},"frame":frame,
        "hide":{"type":"layer","name":"hall.roof"},"path":dir.join("cut.png")}))?;
    let cut_hit =
        ask(json!({"op":"probe","frameId":cut["frameId"],"pixels":[[445,313]],"blocks":[target]}))?;
    assert_ne!(cut_hit["pixels"][0]["at"], target);
    assert_eq!(cut_hit["blocks"][0]["state"], "air");
    assert_eq!(cut_hit["blocks"][0]["hidden"], true);
    // The first move must not shift the second shot's starting camera. Both
    // a comparison and a cutaway must match their individual PNGs exactly.
    let review = ask(json!({"op":"preview","frame":frame,"compare":true,"views":[
        {"view":{"move":{"right":2}},"path":dir.join("review-side.png")},
        {"view":{},"overlay":{"center":[445,313],"radius":32,"zoom":6,"diff":true,"threshold":0},
            "path":dir.join("review-change.png")},
        {"view":{"from":"hall"},"compare":false,"hide":{"type":"layer","name":"hall.roof"},
            "path":dir.join("review-cut.png")}
    ]}))?;
    let views = review["views"].as_array().unwrap();
    assert_eq!(views.len(), 3);
    assert_ne!(&views[0]["camera"]["eye"], start_eye);
    assert_eq!(&views[1]["camera"]["eye"], start_eye);
    assert_eq!(views[1]["comparison"]["changed"], 1);
    assert_eq!(views[2]["cutaway"], true);
    assert_eq!(views[2]["image"], json!(dir.join("review-cut.png")));
    assert!(views[2]["output"].is_null());
    assert_eq!(read_png("review-change.png")?, read_png("comparison.png")?);
    assert_eq!(read_png("review-cut.png")?, read_png("cut.png")?);
    assert_eq!(review["frameId"], views[2]["frameId"]);
    assert_eq!(ask(json!({"op":"status"}))?["frameId"], review["frameId"]);
    assert_eq!(
        ask(json!({"op":"probe","frameId":views[1]["frameId"],"pixels":[[445,313]]}))?,
        "stale"
    );
    let last = ask(json!({"op":"probe","frameId":review["frameId"],"blocks":[target]}))?;
    assert_eq!(last["blocks"][0]["hidden"], true);
    assert!(
        ask(json!({"op":"inspect","at":target}))?["composed"]
            .as_str()
            .unwrap()
            .contains("copper")
    );
    ask(json!({"op":"rollback"}))?;
    ask(
        json!({"op":"preview","view":{"from":"hall"},"frame":frame,"path":dir.join("rollback.png")}),
    )?;
    assert_eq!(read_png("rollback.png")?, left);
    drop(input);
    assert!(child.wait()?.success());
    Ok(())
}
