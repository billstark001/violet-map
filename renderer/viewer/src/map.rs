//! Streaming display entry point. Keep ownership of all GPU resources on
//! the canvas thread. Column parsing and meshing run in independent workers.
use super::error;
use anyhow::{Result, ensure};
use violet_core::atlas::Atlas;
use violet_gpu::map::{MapFrame, MapGpu, MapMesh};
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
        // wasm-bindgen's Uint32Array.set widens 16-bit indices during the
        // copy into Wasm memory, without an intermediate JS allocation.
        #[wasm_bindgen(unchecked_param_type = "Uint16Array | Uint32Array")] indices: &[u32],
        texture: Option<u32>,
    ) -> Result<(), JsError> {
        let mut flags = [0u8; 2];
        let mut transparent = false;
        match layer {
            "opaque" | "specialOpaque" => {}
            "cutout" | "specialCutout" => flags[1] = 1,
            "translucent" | "specialTranslucent" => transparent = true,
            "opaqueTiled" => flags[0] = 1,
            "lod" | "lod8" => flags = [2, 8],
            "lod2" => flags = [2, 2],
            "lod4" => flags = [2, 4],
            "top" => flags[0] = 3,
            _ => return Err(JsError::new("unknown render layer")),
        }
        let mesh = MapMesh {
            positions,
            colors,
            lights,
            uvs: uvs.as_deref(),
            rects: rects.as_deref(),
            animations: animations.as_deref(),
            indices,
            flags,
        };
        self.gpu
            .put(id, [x, y, z], transparent, mesh, texture)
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
    // The JS wrapper must release its borrow before the next upload/draw.
    pub fn wait(&self) -> js_sys::Promise {
        let fence = self.gpu.wait();
        wasm_bindgen_futures::future_to_promise(async move {
            fence.await.map_err(error)?;
            Ok(JsValue::UNDEFINED)
        })
    }
    pub fn draw(
        &mut self,
        projection: &[f32],
        view: &[f32],
        params: &[f32],
    ) -> Result<String, JsError> {
        if projection.len() != 16 || view.len() != 16 || params.len() != 36 {
            return Err(JsError::new("invalid map frame"));
        }
        let frame = MapFrame {
            projection: projection.try_into().unwrap(),
            view: view.try_into().unwrap(),
            camera: params[0..3].try_into().unwrap(),
            time: params[3],
            tick: params[4] as u32,
            lighting: violet_gpu::lightmap::Lighting {
                brightness: params[5],
                ambient: params[12..15].try_into().unwrap(),
                sky: params[28..31].try_into().unwrap(),
                block_tint: params[32..35].try_into().unwrap(),
            },
            fog: params[8..12].try_into().unwrap(),
            environment: [params[6], params[7], params[35], params[15]],
            debug_sources: params[31] != 0.,
            sky: params[16..20].try_into().unwrap(),
            horizon: params[20..24].try_into().unwrap(),
            clear: params[24..28].try_into().unwrap(),
        };
        let stats = self.gpu.render(&frame).map_err(error)?;
        serde_json::to_string(&stats).map_err(|e| JsError::new(&e.to_string()))
    }
}
