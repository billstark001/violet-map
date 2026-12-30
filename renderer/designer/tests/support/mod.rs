//! A short-lived JSONL process and a read-only fixture without GPU assets.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Scene(PathBuf);
impl Drop for Scene {
    fn drop(&mut self) {
        for file in ["scene.json", "cells.bin"] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

pub fn offline(
    meta: &Value,
    cells: &[u8],
    check: impl FnOnce(&mut dyn FnMut(Value, bool) -> Result<Value>, &Value) -> Result<()>,
) -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!("violet-jsonl-{}-{nonce}", std::process::id()));
    fs::create_dir(&path)?;
    let scene = Scene(path);
    fs::write(scene.0.join("scene.json"), meta.to_string())?;
    fs::write(scene.0.join("cells.bin"), cells)?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_violet-designer"))
        .arg("--scene")
        .arg(&scene.0)
        .arg("--serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut requests = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut read = || -> Result<Value> {
        Ok(serde_json::from_str(
            &replies.next().context("early CLI EOF")??,
        )?)
    };
    let initial = read()?;
    assert_eq!(initial["ok"], true);
    let mut send = |request: Value, ok: bool| -> Result<Value> {
        writeln!(requests, "{request}")?;
        let reply = read()?;
        assert_eq!(reply["ok"], ok, "request {request} got {reply}");
        Ok(reply)
    };
    check(&mut send, &initial)?;
    drop(requests);
    assert!(child.wait()?.success());
    assert_eq!(fs::read(scene.0.join("cells.bin"))?, cells);
    assert_eq!(
        fs::read_to_string(scene.0.join("scene.json"))?,
        meta.to_string()
    );
    Ok(())
}
