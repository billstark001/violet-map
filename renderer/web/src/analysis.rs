//! Thin, batched CPU bindings. GPU initialization is never needed for a bake.
use violet_core::analysis::{Analysis, average_rgba};
use wasm_bindgen::prelude::*;

fn error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

#[wasm_bindgen]
pub fn average_texture(rgba: &[u8]) -> Result<Vec<f64>, JsError> {
    Ok(average_rgba(rgba)
        .map_err(error)?
        .map_or_else(Vec::new, |rgb| rgb.to_vec()))
}

#[wasm_bindgen]
pub struct ColumnAnalysis(Analysis);

#[wasm_bindgen]
impl ColumnAnalysis {
    #[wasm_bindgen(constructor)]
    pub fn new(options: &str, grass: &[u8], foliage: &[u8]) -> Result<Self, JsError> {
        let init = serde_json::from_str(options)?;
        Analysis::new(init, grass, foliage).map(Self).map_err(error)
    }

    pub fn surface(
        &mut self,
        bytes: &[u8],
        cx: i32,
        cz: i32,
        sky: bool,
        rebake: bool,
        bottom: bool,
    ) -> Result<Vec<u8>, JsError> {
        self.0
            .surface(bytes, cx, cz, sky, rebake, bottom)
            .map_err(error)
    }

    pub fn stage(&mut self, bytes: &[u8]) -> Result<Vec<i32>, JsError> {
        self.0.stage(bytes).map(|v| v.to_vec()).map_err(error)
    }

    pub fn walls(
        &mut self,
        bytes: &[u8],
        cx: i32,
        cz: i32,
        bottom: bool,
        requests: &[i16],
    ) -> Result<Vec<u8>, JsError> {
        self.0.walls(bytes, cx, cz, bottom, requests).map_err(error)
    }

    pub fn prepare(&mut self, selected: &[i32], sky: bool) -> Result<(), JsError> {
        self.0.prepare(selected, sky).map_err(error)
    }

    pub fn heights(&self, cx: i32, cz: i32) -> Result<Vec<i32>, JsError> {
        self.0.heights(cx, cz).map_err(error)
    }

    pub fn mesh(&mut self, cx: i32, cz: i32, step: usize) -> Result<Vec<u32>, JsError> {
        self.0.mesh(cx, cz, step).map(|v| v.to_vec()).map_err(error)
    }
}
