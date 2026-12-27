//! Geometry and instance handles are scoped to one MapRenderer. The browser
//! only decodes the embedded image formats, in GLB image-index order.
use super::{error, map::MapRenderer};
use js_sys::{Array, Uint8Array};
use serde_json::{Value, json};
use violet_gpu::overlay::Image;
use wasm_bindgen::prelude::*;

fn feature(input: &str) -> Result<Value, JsError> {
    Ok(serde_json::from_str(input)?)
}

#[wasm_bindgen]
impl MapRenderer {
    pub fn overlay_visible(&mut self, enabled: bool) {
        self.gpu.overlays.visible(enabled)
    }
    pub fn overlay_limit(&self) -> u32 {
        self.gpu.overlays.max_texture()
    }
    pub fn overlay_memory(&self) -> String {
        let (textures, geometries) = self.gpu.overlays.counts();
        json!({"textures":textures,"geometries":geometries}).to_string()
    }
    pub fn overlay_frame(&mut self, top: bool, params: &[f32]) -> Result<(), JsError> {
        let frame = params
            .try_into()
            .map_err(|_| JsError::new("invalid overlay lighting"))?;
        self.gpu.overlays.set_frame(top, frame);
        Ok(())
    }
    pub fn overlay_mask(&mut self, width: u32, height: u32, bounds: &[f32]) -> Result<(), JsError> {
        let rect = bounds
            .try_into()
            .map_err(|_| JsError::new("invalid overlay bounds"))?;
        self.gpu
            .overlays
            .update_mask(width, height, rect)
            .map_err(error)
    }
    pub fn overlay_upload(&mut self, glb: &[u8], images: Array) -> Result<String, JsError> {
        let mut decoded = Vec::new();
        let mut total = 0u64;
        for image in images.iter() {
            let entry = image
                .dyn_into::<Array>()
                .map_err(|_| JsError::new("invalid image"))?;
            let width = entry.get(0).as_f64().unwrap_or(0.) as u32;
            let height = entry.get(1).as_f64().unwrap_or(0.) as u32;
            let pixels = entry
                .get(2)
                .dyn_into::<Uint8Array>()
                .map_err(|_| JsError::new("expected RGBA bytes"))?;
            total += u64::from(pixels.length());
            if total > 128 * 1024 * 1024 {
                return Err(JsError::new("overlay media budget exceeded"));
            }
            decoded.push(Image {
                width,
                height,
                rgba: pixels.to_vec(),
            });
        }
        let (id, bytes) = self.gpu.overlays.upload(glb, decoded).map_err(error)?;
        Ok(json!({"id":id,"bytes":bytes}).to_string())
    }
    pub fn overlay_release(&mut self, id: u32) {
        self.gpu.overlays.release(id)
    }
    pub fn overlay_instance(
        &mut self,
        asset: u32,
        order: u32,
        input: &str,
    ) -> Result<u32, JsError> {
        self.gpu
            .overlays
            .instance(asset, order, &feature(input)?)
            .map_err(error)
    }
    pub fn overlay_area(
        &mut self,
        order: u32,
        input: &str,
        fill: &[f32],
        triangles: &[u32],
        wall: &[f32],
        indices: &[u32],
    ) -> Result<u32, JsError> {
        self.gpu
            .overlays
            .area(order, &feature(input)?, fill, triangles, wall, indices)
            .map_err(error)
    }
    pub fn overlay_curve(
        &mut self,
        order: u32,
        input: &str,
        points: &[f32],
    ) -> Result<u32, JsError> {
        self.gpu
            .overlays
            .curve(order, &feature(input)?, points)
            .map_err(error)
    }
    pub fn overlay_remove(&mut self, id: u32) {
        self.gpu.overlays.remove(id)
    }
    pub fn overlay_order(&mut self, id: u32, order: u32) {
        self.gpu.overlays.order(id, order)
    }
}
