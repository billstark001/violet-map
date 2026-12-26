//! The first visit to B and subsequent visits to resident scenes are different
//! workloads. Start a new renderer for every A -> B load and keep it alive for
//! four round trips. Run the independent B reference only after measurement.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Cursor, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const HELP: &str = "switch --exe FILE --save DIR --jar CLIENT.jar --region A.json --other B.json --gpu NAME [--runs 7] [--backend vulkan|dx12|metal] [--relight] [--fresh] [--system-vulkan] --out FILE";
const PAIRS: usize = 4;
const MAX_FRAME: u64 = 64 * 1024 * 1024;
type Flags = BTreeMap<String, String>;

fn command(options: &Flags, region: &str) -> Command {
    let mut cmd = Command::new(&options["--exe"]);
    for name in ["--save", "--jar", "--gpu", "--backend"] {
        if let Some(value) = options.get(name) {
            cmd.arg(name).arg(value);
        }
    }
    cmd.arg("--region").arg(region);
    for flag in ["--relight", "--system-vulkan"] {
        if options.contains_key(flag) {
            cmd.arg(flag);
        }
    }
    if options.contains_key("--fresh") {
        cmd.arg("--no-resource-cache");
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    cmd
}

struct Session {
    child: Child,
    replies: mpsc::Receiver<Result<(Instant, Value)>>,
}

impl Session {
    fn start(mut command: Command) -> Result<(Self, Instant)> {
        let (tx, replies) = mpsc::sync_channel(1);
        let start = Instant::now();
        let mut child = command.spawn().context("starting renderer")?;
        let stdout = child.stdout.take().context("missing renderer stdout")?;
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            let mut next = || -> Result<_> {
                line.clear();
                reader
                    .by_ref()
                    .take(MAX_FRAME)
                    .read_until(b'\n', &mut line)?;
                ensure!(
                    line.last() == Some(&b'\n'),
                    "renderer exited or exceeded the frame limit"
                );
                let json: Value = serde_json::from_slice(&line)?;
                // End timing in the reader, before validation and cross-thread delivery.
                Ok((Instant::now(), json))
            };
            loop {
                let reply = next();
                let failed = reply.is_err();
                if tx.send(reply).is_err() || failed {
                    break;
                }
            }
        });
        Ok((Self { child, replies }, start))
    }

    fn send(&mut self, request: Value) -> Result<Instant> {
        let mut line = serde_json::to_vec(&request)?;
        line.push(b'\n');
        let input = self
            .child
            .stdin
            .as_mut()
            .context("missing renderer stdin")?;
        let sent = Instant::now();
        input.write_all(&line)?;
        input.flush()?;
        Ok(sent)
    }

    fn receive(&self, start: Instant) -> Result<(f64, Value)> {
        let (end, reply) = self
            .replies
            .recv_timeout(Duration::from_secs(60))
            .context("waiting for renderer")??;
        if let Some(message) = reply.get("error") {
            bail!("renderer rejected request: {message}");
        }
        let elapsed = end
            .checked_duration_since(start)
            .context("unrequested renderer output")?;
        Ok((elapsed.as_secs_f64() * 1000., reply))
    }

    fn finish(mut self) -> Result<()> {
        drop(self.child.stdin.take());
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "renderer exited with {status}");
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "renderer did not exit after EOF"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // A timeout, image mismatch or malformed JSON must not leak a GPU process.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Default)]
struct Checks {
    adapter: Option<Value>,
    images: BTreeMap<&'static str, Vec<Vec<u8>>>,
}

fn decode(output: &Value) -> Result<Vec<u8>> {
    let data = output
        .as_str()
        .and_then(|s| s.strip_prefix("data:image/png;base64,"))
        .context("missing encoded PNG")?;
    Ok(STANDARD.decode(data)?)
}

fn rgba(bytes: &[u8], stats: &Value) -> Result<Vec<u8>> {
    let mut png = png::Decoder::new(Cursor::new(bytes)).read_info()?;
    let (w, h) = png.info().size();
    ensure!(
        stats["width"] == w && stats["height"] == h,
        "image dimensions differ from stats"
    );
    let size = png
        .output_buffer_size()
        .filter(|n| *n <= MAX_FRAME as usize)
        .context("invalid PNG size")?;
    let mut data = vec![0; size];
    let info = png.next_frame(&mut data)?;
    ensure!(
        info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
        "expected RGBA8"
    );
    png.finish()?;
    Ok(data)
}

impl Checks {
    fn verify_gpu(&mut self, opts: &Flags, stats: &Value, launch: bool) -> Result<()> {
        let fields = ["gpu", "vendor", "device", "backend"];
        if launch {
            let name = stats["gpu"].as_str().context("missing GPU name")?;
            let backend = stats["backend"].as_str().context("missing backend")?;
            let requested = opts["--gpu"].to_lowercase();
            let matches = match requested.as_str() {
                "auto" => true,
                "intel" => stats["vendor"] == 0x8086,
                "nvidia" => stats["vendor"] == 0x10de,
                _ => name.to_lowercase().contains(&requested),
            };
            ensure!(matches, "expected {requested}, got {name}");
            if let Some(expected) = opts.get("--backend") {
                ensure!(
                    backend.eq_ignore_ascii_case(expected),
                    "expected {expected}, got {backend}"
                );
            }
            if self.adapter.is_none() {
                self.adapter = Some(
                    json!({"gpu":name,"vendor":stats["vendor"],"device":stats["device"],"backend":backend}),
                );
            }
        }
        let reference = self.adapter.as_ref().context("no device at launch")?;
        for key in fields {
            if launch || stats.get(key).is_some() {
                ensure!(stats[key] == reference[key], "adapter field {key} changed");
            }
        }
        Ok(())
    }

    fn verify_png(
        &mut self,
        scene: &'static str,
        output: &Value,
        stats: &Value,
    ) -> Result<(usize, usize)> {
        let bytes = decode(output)?;
        let len = bytes.len();
        let images = self.images.entry(scene).or_default();
        if let Some(i) = images.iter().position(|x| x == &bytes) {
            return Ok((len, i));
        }
        let pixels = rgba(&bytes, stats)?;
        if let Some(first) = images.first() {
            let original = rgba(first, stats)?;
            let diff = pixels
                .iter()
                .zip(original)
                .map(|(l, r)| l.abs_diff(r))
                .max()
                .unwrap_or_default();
            ensure!(
                diff <= 1 && images.len() < 16,
                "scene {scene} unstable, max channel delta {diff}"
            );
        }
        let index = images.len();
        images.push(bytes);
        Ok((len, index))
    }

    // Never accept a tolerance on its own. A new process rendering only this
    // scene must reproduce every distinct PNG byte for byte without switching.
    fn verify_redraws(&mut self, opts: &Flags, scene: &str, region: &str) -> Result<usize> {
        let mut unseen = self.images[scene].clone();
        if unseen.len() == 1 {
            return Ok(0);
        }
        let (mut renderer, start) = Session::start(command(opts, region))?;
        let (_, first) = renderer.receive(start)?;
        self.verify_gpu(opts, &first["stats"], true)?;
        let first = decode(&first["first"]["output"])?;
        unseen.retain(|png| *png != first);
        let mut n = 0;
        while !unseen.is_empty() && n < 64 {
            let sent = renderer.send(json!({"mode":"view"}))?;
            let (_, frame) = renderer.receive(sent)?;
            let bytes = decode(&frame["output"])?;
            unseen.retain(|png| *png != bytes);
            n += 1;
        }
        renderer.finish()?;
        ensure!(
            unseen.is_empty(),
            "scene {scene} has a PNG not reproducible in standalone redraws"
        );
        Ok(n)
    }

    fn sample(
        &mut self,
        opts: &Flags,
        reply: (f64, Value),
        mode: &str,
        round: usize,
        pair: usize,
    ) -> Result<Value> {
        let (wall, mut response) = reply;
        let launch = matches!(mode, "initial" | "standaloneB");
        let scene = if matches!(mode, "initial" | "switchA") {
            "A"
        } else {
            "B"
        };
        let stats = response
            .as_object_mut()
            .context("expected JSON object")?
            .shift_remove("stats")
            .context("missing stats")?;
        ensure!(stats.is_object(), "invalid stats");
        self.verify_gpu(opts, &stats, launch)?;
        let mut frame = if launch {
            ensure!(
                response["first"]["mode"] == "full",
                "invalid launch response"
            );
            response["first"].take()
        } else {
            let id = if scene == "A" { "initial" } else { "b" };
            ensure!(
                response["id"] == id,
                "expected scene {id}, received {}",
                response["id"]
            );
            if pair != 0 {
                ensure!(response["dirty"] == 0, "switch to {id} rebuilt sections");
            }
            response
        };
        ensure!(frame["times"]["total"].is_number(), "missing frame timings");
        let output = frame
            .as_object_mut()
            .context("expected frame object")?
            .shift_remove("output")
            .context("missing output")?;
        let (size, variant) = self.verify_png(scene, &output, &stats)?;
        Ok(
            json!({"round":round,"pair":pair,"mode":mode,"scene":scene,"wall":wall,"pngBytes":size,"variant":variant,"frame":frame,"stats":stats}),
        )
    }
}

fn run_round(
    opts: &Flags,
    checks: &mut Checks,
    samples: &mut Vec<Value>,
    round: usize,
) -> Result<()> {
    let (mut renderer, start) = Session::start(command(opts, &opts["--region"]))?;
    let first = checks.sample(opts, renderer.receive(start)?, "initial", round, 0)?;
    let sent = renderer.send(json!({"mode":"load","id":"b","region":opts["--other"]}))?;
    let load = checks.sample(opts, renderer.receive(sent)?, "load", round, 0)?;
    eprintln!(
        "round {round} launch A {} ms, load B {} ms",
        first["wall"], load["wall"]
    );
    samples.extend([first, load]);
    for pair in 1..=PAIRS {
        for (id, mode) in [("initial", "switchA"), ("b", "switchB")] {
            let sent = renderer.send(json!({"mode":"switch","id":id}))?;
            let sample = checks
                .sample(opts, renderer.receive(sent)?, mode, round, pair)
                .with_context(|| format!("{mode} pair {pair}"))?;
            samples.push(sample);
        }
    }
    renderer.finish()
}

fn summarize(samples: &[Value], mode: &str) -> Value {
    let mut groups = BTreeMap::<String, Vec<f64>>::new();
    for row in samples
        .iter()
        .filter(|row| row["mode"] == mode || (mode == "switch" && row["pair"] != 0))
    {
        groups
            .entry("wall".into())
            .or_default()
            .push(row["wall"].as_f64().unwrap());
        for (prefix, values) in [
            ("frame.times.", &row["frame"]["times"]),
            ("stats.", &row["stats"]),
            ("stats.init.", &row["stats"]["init"]),
            ("stats.source.", &row["stats"]["source"]),
        ] {
            if let Some(items) = values.as_object() {
                for (key, value) in items {
                    if (prefix == "frame.times." || key.ends_with("Ms"))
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
        let p95 = values[(95 * n).div_ceil(100) - 1];
        result[key] = json!({"n":n,"p50":p50,"p95":p95,"range":[values[0],values[n-1]]});
    }
    result
}

fn main() -> Result<()> {
    let mut opts = Flags::new();
    let mut args = env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = match flag.as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            "--relight" | "--fresh" | "--system-vulkan" => String::new(),
            "--exe" | "--save" | "--jar" | "--region" | "--other" | "--gpu" | "--backend"
            | "--runs" | "--out" => args
                .next()
                .with_context(|| format!("missing argument after {flag}"))?,
            _ => bail!("unknown option {flag}\n{HELP}"),
        };
        ensure!(
            opts.insert(flag, value).is_none(),
            "duplicate argument\n{HELP}"
        );
    }
    for flag in [
        "--exe", "--save", "--jar", "--region", "--other", "--gpu", "--out",
    ] {
        ensure!(opts.contains_key(flag), "missing {flag}\n{HELP}");
    }
    let runs = opts
        .get("--runs")
        .map_or("7", String::as_str)
        .parse::<usize>()?;
    ensure!(runs > 0, "--runs must be positive");
    let mut checks = Checks::default();
    let mut samples = Vec::new();
    for round in 1..=runs {
        run_round(&opts, &mut checks, &mut samples, round)
            .with_context(|| format!("round {round}"))?;
    }
    // The measured B frames have already been checked against one another.
    // Validate their common bytes against a renderer which has only loaded B.
    let (reference, start) = Session::start(command(&opts, &opts["--other"]))?;
    let standalone = checks
        .sample(&opts, reference.receive(start)?, "standaloneB", 0, 0)
        .context("independent launch of B")?;
    reference.finish()?;
    let redraws_a = checks.verify_redraws(&opts, "A", &opts["--region"])?;
    let redraws_b = checks.verify_redraws(&opts, "B", &opts["--other"])?;
    let mut summary = json!({});
    for mode in ["initial", "load", "switchA", "switchB", "switch"] {
        summary[mode] = summarize(&samples, mode);
        println!("{mode} wall (ms) {}", summary[mode]["wall"]);
    }
    let report = json!({
        "requestedGpu":opts["--gpu"],"adapter":checks.adapter,"runs":runs,"unit":"ms",
        "relight":opts.contains_key("--relight"),"fresh":opts.contains_key("--fresh"),
        "pairsPerRun":PAIRS,
        "measurement":"Process launch or stdin write through complete PNG data URL parsed as JSON. OS and driver caches retained.",
        "validation":{"pngMatchesStandalone":true,"variantsA":checks.images["A"].len(),"variantsB":checks.images["B"].len(),"extraRedrawsA":redraws_a,"extraRedrawsB":redraws_b,"switchDirtyZero":true,"distinctImages":checks.images["A"]!=checks.images["B"]},
        "standaloneB":standalone,"summary":summary,"samples":samples
    });
    let out = Path::new(&opts["--out"]);
    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(out, serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
