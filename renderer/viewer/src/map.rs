//! Streaming display entry point. Keep ownership of all GPU resources on
//! the canvas thread. Column parsing and meshing run in independent workers.
use super::error;
use anyhow::{Result, ensure};
use violet_core::atlas::Atlas;
use violet_gpu::map::{MapFrame, MapGpu, MapVertex};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

#[wasm_bindgen]
pub struct MapRenderer {
    pub(crate) gpu: MapGpu,
}

fn atlas(width: u32, height: u32, pixels: Vec<u8>, table: &[f32]) -> Result<Atlas> {
    ensure!(
        width > 0
            && height > 0
            && width <= 8192
            && height <= 8192
            && pixels.len() == (width * height * 4) as usize,
        "invalid atlas size"
    );
    ensure!(
        !table.is_empty() && table.len().is_multiple_of(4),
        "invalid animation table"
    );
    Ok(Atlas {
        width,
        height,
        pixels,
        table: table.as_chunks::<4>().0.to_vec(),
    })
}

#[wasm_bindgen]
impl MapRenderer {
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        canvas: HtmlCanvasElement,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        table: Vec<f32>,
        mipmaps: bool,
        high: bool,
        atomic: bool,
    ) -> Result<Self, JsError> {
        let atlas = atlas(width, height, pixels, &table).map_err(error)?;
        let (w, h) = (canvas.width(), canvas.height());
        let gpu = MapGpu::new(canvas, w, h, &atlas, mipmaps, high, atomic)
            .await
            .map_err(error)?;
        Ok(Self { gpu })
    }
    pub fn set_atlas(
        &mut self,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        table: &[f32],
    ) -> Result<(), JsError> {
        let data = atlas(width, height, pixels, table).map_err(error)?;
        self.gpu.atlas(&data).map_err(error)
    }
    pub fn info(&self) -> String {
        // wgpu's PCI IDs are zero on the web. Expose only the fields the
        // browser actually returns, including a redacted adapter if necessary.
        let details =
            self.gpu.device().as_webgpu().and_then(|device| {
                js_sys::Reflect::get(device.as_ref(), &"adapterInfo".into()).ok()
            });
        let fields = ["vendor", "architecture", "description"]
            .into_iter()
            .filter_map(|key| {
                js_sys::Reflect::get(details.as_ref()?, &key.into())
                    .ok()?
                    .as_string()
                    .filter(|s| !s.is_empty())
            })
            .collect::<Vec<_>>();
        format!("WebGPU {}", fields.join(" ")).trim().to_owned()
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), JsError> {
        self.gpu.resize(width, height).map_err(error)
    }
    pub fn texture(
        &mut self,
        id: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), JsError> {
        self.gpu.texture(id, width, height, rgba).map_err(error)
    }
    pub fn remove_texture(&mut self, id: u32) {
        self.gpu.remove_texture(id);
    }
    pub fn celestial(
        &mut self,
        moon: bool,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), JsError> {
        self.gpu.sky.set(moon, width, height, rgba).map_err(error)
    }

    /// Interleave once on upload. No references into worker-owned buffers
    /// survive this call, so their backing memory can be released immediately.
    #[allow(clippy::too_many_arguments)]
    pub fn upload(
        &mut self,
        id: u32,
        layer: &str,
        x: f32,
        y: f32,
        z: f32,
        positions: &[u16],
        colors: &[u8],
        lights: &[u8],
        uvs: Option<Vec<u16>>,
        rects: Option<Vec<u16>>,
        animations: Option<Vec<u16>>,
        indices: &[u32],
        texture: Option<u32>,
    ) -> Result<(), JsError> {
        let mut flags = [0u8; 2];
        let mut transparent = false;
        match layer {
            "opaque" | "specialOpaque" => {}
            "cutout" | "specialCutout" => flags[1] = 1,
            "translucent" | "specialTranslucent" => transparent = true,
            "opaqueTiled" => flags[0] = 1,
            "lod" => flags[0] = 2,
            "top" => flags[0] = 3,
            _ => return Err(JsError::new("unknown render layer")),
        }
        let n = positions.len() / 3;
        if n == 0
            || positions.len() != n * 3
            || colors.len() != n * 3
            || lights.len() != n * 2
            || uvs.as_ref().is_some_and(|a| a.len() != n * 2)
            || rects.as_ref().is_some_and(|a| a.len() != n * 4)
            || animations.as_ref().is_some_and(|a| a.len() != n)
            || texture.is_some() != (flags[0] == 3)
        {
            return Err(JsError::new("inconsistent mesh attributes"));
        }
        let vertices = (0..n)
            .map(|i| MapVertex {
                position: positions[i * 3..i * 3 + 3].try_into().unwrap(),
                animation: animations.as_ref().map_or(0, |a| a[i]),
                uv: uvs.as_ref().map_or([0; 2], |a| [a[i * 2], a[i * 2 + 1]]),
                rect: rects
                    .as_ref()
                    .map_or([0; 4], |a| a[i * 4..i * 4 + 4].try_into().unwrap()),
                color: [colors[3 * i], colors[3 * i + 1], colors[3 * i + 2], 255],
                light: [lights[2 * i], lights[2 * i + 1]],
                flags,
            })
            .collect::<Vec<_>>();
        self.gpu
            .put(id, [x, y, z], transparent, &vertices, indices, texture)
            .map_err(error)
    }
    pub fn visible(&mut self, id: u32, value: bool) {
        self.gpu.visible(id, value);
    }
    pub fn remove(&mut self, id: u32) {
        self.gpu.remove(id);
    }
    pub fn lost(&self) -> bool {
        self.gpu.lost()
    }
    pub async fn wait(&self) -> Result<(), JsError> {
        self.gpu.wait().await.map_err(error)
    }
    pub fn draw(
        &mut self,
        projection: &[f32],
        view: &[f32],
        params: &[f32],
    ) -> Result<String, JsError> {
        if projection.len() != 16 || view.len() != 16 || params.len() != 28 {
            return Err(JsError::new("invalid map frame"));
        }
        let frame = MapFrame {
            projection: projection.try_into().unwrap(),
            view: view.try_into().unwrap(),
            camera: params[0..3].try_into().unwrap(),
            time: params[3],
            lighting: params[4..8].try_into().unwrap(),
            fog: params[8..12].try_into().unwrap(),
            environment: params[12..16].try_into().unwrap(),
            sky: params[16..20].try_into().unwrap(),
            horizon: params[20..24].try_into().unwrap(),
            clear: params[24..28].try_into().unwrap(),
        };
        let stats = self.gpu.render(&frame).map_err(error)?;
        serde_json::to_string(&stats).map_err(|e| JsError::new(&e.to_string()))
    }
}
