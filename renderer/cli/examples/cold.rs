//! Fresh-process first-frame measurements. The host's OS and GPU caches
//! remain warm. Overlapping source, GPU initialization and load timings are
//! reported separately and must not be added together.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Cursor, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const HELP: &str = "cold --exe FILE --save DIR --jar CLIENT.jar --region FILE [--scene DIR] [--gpu NAME] [--runs 7] --out FILE";

fn measure(command: &mut Command) -> Result<(f64, Value)> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let (tx, rx) = mpsc::channel();
    let start = Instant::now();
    let mut child = command.spawn().context("starting renderer")?;
    let stdout = child.stdout.take().context("missing renderer stdout")?;
    thread::spawn(move || {
        let read = || -> Result<_> {
            let mut line = Vec::new();
            BufReader::new(stdout.take(64 * 1024 * 1024)).read_until(b'\n', &mut line)?;
            ensure!(
                line.last() == Some(&b'\n'),
                "incomplete or oversized first response"
            );
            let value: Value = serde_json::from_slice(&line)?;
            // Include the full data URL and JSON parsing. Exclude teardown,
            // data URL decoding, pixel validation and report writing.
            Ok((start.elapsed().as_secs_f64() * 1000., value))
        };
        let _ = tx.send(read());
    });
    let response = rx
        .recv_timeout(Duration::from_secs(60))
        .context("waiting for first frame")
        .and_then(|r| r);
    drop(child.stdin.take());
    if response.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return response;
    }
    let stop = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "renderer exited with {status}");
            return response;
        }
        if stop.elapsed() >= Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("renderer did not exit after stdin closed");
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn validate(reply: &mut Value, requested: &str, mode: &str) -> Result<Vec<u8>> {
    let stats = &reply["stats"];
    let name = stats["gpu"].as_str().context("missing GPU name")?;
    let matched = match requested {
        "auto" => true,
        "intel" => stats["vendor"] == 0x8086,
        "nvidia" => stats["vendor"] == 0x10de,
        _ => name.to_lowercase().contains(requested),
    };
    ensure!(matched, "expected {requested}, got {name}");
    ensure!(
        stats["source"].is_object() == (mode != "snapshot"),
        "unexpected renderer source for {mode}"
    );
    ensure!(
        reply["first"]["mode"] == "full" && reply["first"]["times"]["total"].is_number(),
        "invalid first frame"
    );
    let data = reply["first"]["output"]
        .as_str()
        .and_then(|s| s.strip_prefix("data:image/png;base64,"))
        .context("expected PNG data URL")?;
    let bytes = STANDARD.decode(data)?;
    let mut png = png::Decoder::new(Cursor::new(&bytes)).read_info()?;
    let (w, h) = png.info().size();
    ensure!(
        stats["width"] == w && stats["height"] == h,
        "image dimensions differ from stats"
    );
    let size = png
        .output_buffer_size()
        .filter(|n| *n <= 64 * 1024 * 1024)
        .context("invalid image size")?;
    let frame = png.next_frame(&mut vec![0; size])?;
    ensure!(
        frame.color_type == png::ColorType::Rgba && frame.bit_depth == png::BitDepth::Eight,
        "expected RGBA8 image"
    );
    png.finish()?;
    reply["first"]
        .as_object_mut()
        .context("expected first frame")?
        .shift_remove("output");
    Ok(bytes)
}

fn summary(samples: &[Value], mode: &str) -> Value {
    let mut groups = BTreeMap::<String, Vec<f64>>::new();
    for row in samples.iter().filter(|s| s["mode"] == mode) {
        groups
            .entry("wall".into())
            .or_default()
            .push(row["wall"].as_f64().unwrap());
        for (prefix, values) in [
            ("first.times.", &row["first"]["times"]),
            ("stats.", &row["stats"]),
            ("stats.init.", &row["stats"]["init"]),
            ("stats.source.", &row["stats"]["source"]),
        ] {
            if let Some(items) = values.as_object() {
                for (key, value) in items {
                    if (prefix == "first.times." || key.ends_with("Ms"))
                        && let Some(ms) = value.as_f64()
                    {
                        groups.entry(format!("{prefix}{key}")).or_default().push(ms);
                    }
                }
            }
        }
    }
    let mut result = json!({});
    for (key, mut values) in groups {
        values.sort_by(f64::total_cmp);
        let n = values.len();
        let p50 = (values[(n - 1) / 2] + values[n / 2]) * 0.5;
        result[key] = json!({"p50":p50,"range":[values[0],values[n-1]]});
    }
    result
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mut flags = BTreeMap::new();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            "--exe" | "--save" | "--jar" | "--region" | "--scene" | "--gpu" | "--runs"
            | "--out" => {}
            _ => bail!("unknown option {flag}\n{HELP}"),
        }
        let value = args
            .next()
            .with_context(|| format!("missing argument after {flag}"))?;
        ensure!(
            flags.insert(flag, value).is_none(),
            "duplicate argument\n{HELP}"
        );
    }
    for flag in ["--exe", "--save", "--jar", "--region", "--out"] {
        ensure!(flags.contains_key(flag), "missing {flag}\n{HELP}");
    }
    let gpu = flags
        .get("--gpu")
        .map_or("auto", String::as_str)
        .to_lowercase();
    let runs = flags
        .get("--runs")
        .map_or("7", String::as_str)
        .parse::<usize>()?;
    ensure!(runs > 0, "--runs must be positive");
    let out = Path::new(&flags["--out"]);
    let mut modes = vec!["raw", "relight"];
    if flags.contains_key("--scene") {
        modes.push("snapshot");
    }
    let mut samples = Vec::new();
    let mut images = BTreeMap::new();
    let mut adapter = None;
    for round in 0..runs {
        for offset in 0..modes.len() {
            let mode = modes[(round + offset) % modes.len()];
            let mut child = Command::new(&flags["--exe"]);
            child.arg("--gpu").arg(&gpu);
            if mode == "snapshot" {
                child.arg("--scene").arg(&flags["--scene"]);
            } else {
                for flag in ["--save", "--jar", "--region"] {
                    child.arg(flag).arg(&flags[flag]);
                }
                if mode == "relight" {
                    child.arg("--relight");
                }
            }
            let (wall, mut reply) =
                measure(&mut child).with_context(|| format!("{mode} round {}", round + 1))?;
            let png = validate(&mut reply, &gpu, mode)
                .with_context(|| format!("{mode} round {}", round + 1))?;
            let stats = &reply["stats"];
            let current = json!([
                stats["gpu"],
                stats["vendor"],
                stats["device"],
                stats["backend"]
            ]);
            ensure!(
                *adapter.get_or_insert_with(|| current.clone()) == current,
                "adapter changed across launches"
            );
            // The snapshot must produce the same encoded file as the stored-light raw input.
            let key = if mode == "snapshot" { "raw" } else { mode };
            let size = png.len();
            if let Some(expected) = images.get(key) {
                ensure!(
                    expected == &png,
                    "PNG differs from first {key} in {mode} round {}",
                    round + 1
                );
            } else {
                images.insert(key, png);
            }
            eprintln!(
                "round {} {mode} {:.3} ms on {}",
                round + 1,
                wall,
                stats["gpu"]
            );
            samples.push(json!({"round":round+1,"mode":mode,"wall":wall,"pngBytes":size,"first":reply["first"],"stats":stats}));
        }
    }
    let mut summaries = json!({});
    for mode in modes {
        summaries[mode] = summary(&samples, mode);
        println!("{mode} wall (ms) {}", summaries[mode]["wall"]);
    }
    let report = json!({
        "gpu":gpu,"runs":runs,"unit":"ms",
        "measurement":"Fresh process through first complete PNG data URL parsed as JSON. No cache eviction.",
        "identicalPngWithinModes":true,
        "snapshotMatchesRaw":flags.contains_key("--scene").then_some(true),
        "summary":summaries,"samples":samples
    });
    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(out, serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
