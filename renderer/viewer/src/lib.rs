//! Interactive preview. The user interface owns the canvas and file picker,
//! while parsing, editing, camera transforms and rendering stay in Rust.
#![cfg(target_arch = "wasm32")]

use glam::DVec3;
use serde_json::{Value, json};
use std::io::Cursor;
use violet_core::{
    atlas::Atlas,
    brushes::{History, palette},
    light::Lighting,
    sample,
    scene::Scene,
};
use violet_gpu::{
    culling::Cull,
    gpu::{ContextGpu, Gpu, HEIGHT, WIDTH},
};
use wasm_bindgen::prelude::*;

fn error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

#[wasm_bindgen]
pub struct Viewer {
    gpu: Gpu,
    scene: Scene,
    history: History,
    blocks: usize,
}

fn upload(gpu: &mut Gpu, scene: &Scene, ids: impl Iterator<Item = usize>) {
    for id in ids {
        let mesh = scene.mesh(id);
        gpu.reserve_quads(std::slice::from_ref(&mesh));
        gpu.replace(id, mesh);
    }
}

impl Viewer {
    fn install(&mut self, scene: Scene) -> Result<(), JsError> {
        // Reject an invalid snapshot before replacing the scene and undo stack.
        scene
            .camera
            .matrices(f64::from(WIDTH) / f64::from(HEIGHT))
            .map_err(error)?;
        let mut gpu = self.gpu.for_scene(&scene).map_err(error)?;
        upload(&mut gpu, &scene, 0..scene.sections());
        self.blocks = scene.blocks();
        self.gpu = gpu;
        self.scene = scene;
        self.history = History::default();
        Ok(())
    }
}

#[wasm_bindgen]
impl Viewer {
    pub async fn create(canvas: web_sys::HtmlCanvasElement) -> Result<Viewer, JsError> {
        canvas.set_width(WIDTH);
        canvas.set_height(HEIGHT);
        let context = ContextGpu::browser(canvas).await.map_err(error)?;
        let scene = sample::world();
        let mut gpu = Gpu::new(context, &scene).map_err(error)?;
        upload(&mut gpu, &scene, 0..scene.sections());
        let blocks = scene.blocks();
        Ok(Self {
            gpu,
            scene,
            history: History::default(),
            blocks,
        })
    }

    pub fn sample(&mut self) -> Result<(), JsError> {
        self.install(sample::world())
    }

    pub fn load(&mut self, doc: &str, bytes: &[u8], png: &[u8]) -> Result<(), JsError> {
        let doc: Value = serde_json::from_str(doc)?;
        let atlas = Atlas::decode(Cursor::new(png)).map_err(error)?;
        let scene = Scene::build(&doc, bytes, atlas, Lighting::World).map_err(error)?;
        self.install(scene)
    }

    pub fn command(&mut self, input: &str) -> Result<String, JsError> {
        let input: Value = serde_json::from_str(input)?;
        if input["mode"] == "palette" {
            return Ok(json!({"states":palette(&self.scene,input["name"].as_str())}).to_string());
        }
        let edit = self.history.apply(&mut self.scene, input).map_err(error)?;
        if !edit.dirty.is_empty() {
            upload(&mut self.gpu, &self.scene, edit.dirty.into_iter());
            self.blocks = self.scene.blocks();
        }
        Ok(serde_json::to_string(&edit.report)?)
    }

    pub fn draw(
        &self,
        yaw: f64,
        pitch: f64,
        zoom: f64,
        ambient: f32,
        sky: f32,
        tick: u32,
    ) -> Result<String, JsError> {
        if !zoom.is_finite()
            || zoom <= 0.
            || !(0.0..=1.).contains(&ambient)
            || !(0.0..=1.).contains(&sky)
        {
            return Err(JsError::new("invalid zoom or lighting"));
        }
        let mut camera = self.scene.camera.rotated(yaw + 0.6);
        let target = DVec3::from(camera.target);
        let d = DVec3::from(camera.eye) - target;
        let r = d.length() / zoom;
        let phi = (d.y.atan2(d.x.hypot(d.z)) + pitch).clamp(-1.565, 1.565);
        let az = d.x.atan2(d.z);
        camera.eye = (target
            + DVec3::new(az.sin() * phi.cos(), phi.sin(), az.cos() * phi.cos()) * r)
            .to_array();
        if let Some(h) = camera.ortho_height.as_mut() {
            *h /= zoom;
        }
        let matrices = camera
            .matrices(f64::from(WIDTH) / f64::from(HEIGHT))
            .map_err(error)?;
        let stats = self
            .gpu
            .present(&matrices, [ambient, sky, tick as f32, 0.], Cull::Frustum)
            .map_err(error)?;
        Ok(
            json!({"triangles":stats.triangles,"batches":stats.batches,"blocks":self.blocks,
            "origin":self.scene.origin,"size":self.scene.size})
            .to_string(),
        )
    }
}
