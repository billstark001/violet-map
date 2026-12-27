//! Separate entry points keep snapshot editing out of the map bundle.
#![cfg(target_arch = "wasm32")]

#[cfg(feature = "map")]
mod map;
#[cfg(feature = "map")]
mod overlay;
#[cfg(not(feature = "map"))]
mod standalone;

fn error(e: anyhow::Error) -> wasm_bindgen::JsError {
    wasm_bindgen::JsError::new(&format!("{e:#}"))
}
