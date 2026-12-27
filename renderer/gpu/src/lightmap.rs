//! Java 26.4 lightmap.fsh, evaluated at the 256 level pairs only when
//! environment inputs change. RGB is in the same display space as the atlas.
use std::sync::{LazyLock, Mutex};
use violet_core::scene::CardinalLighting;
use wgpu::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lighting {
    pub ambient: [f32; 3],
    /// Sky tint already multiplied by the current timeline's sky factor.
    pub sky: [f32; 3],
    pub block_tint: [f32; 3],
    pub brightness: f32,
}

impl Lighting {
    // Offscreen images have a fixed time and optional manual light controls.
    pub fn fixed(cardinal: CardinalLighting, ambient: Option<f32>, sky: f32) -> Self {
        static DIMENSIONS: LazyLock<serde_json::Value> = LazyLock::new(|| {
            serde_json::from_str(include_str!("../../data/dimensions.json")).unwrap()
        });
        let dimension = match cardinal {
            CardinalLighting::Default => "minecraft:overworld",
            CardinalLighting::Nether => "minecraft:the_nether",
        };
        let visual = &DIMENSIONS[dimension]["visual"];
        let rgb = |key: &str| {
            let color = visual[key].as_u64().unwrap();
            [16, 8, 0].map(|shift| ((color >> shift) & 255u64) as f32 / 255.)
        };
        let sky_factor = visual["sky_light_factor"].as_f64().unwrap() as f32 * sky;
        Self {
            ambient: ambient.map_or_else(|| rgb("ambient_light_color"), |v| [v; 3]),
            sky: rgb("sky_light_color").map(|c| c * sky_factor),
            block_tint: rgb("block_light_tint"),
            brightness: 0.5,
        }
    }

    fn pixels(self) -> [[u8; 4]; 256] {
        let curve = |x: f32| x / (4. - 3. * x);
        let levels: [f32; 16] = std::array::from_fn(|i| i as f32 / 15.);
        let sky = levels.map(|l| self.sky.map(|c| c * curve(l)));
        let block = levels.map(|l| {
            let white = 0.9 * (2. * l - 1.).powi(2);
            // Constant base factor, without the gameplay torch flicker.
            self.block_tint
                .map(|t| (t + (1. - t) * white) * curve(l) * 1.4)
        });
        std::array::from_fn(|i| {
            let color = [0, 1, 2]
                .map(|k| (self.ambient[k] + sky[i / 16][k] + block[i % 16][k]).clamp(0., 1.));
            let peak = color.into_iter().fold(0f32, f32::max);
            // (1 - (1 - peak)^4) / peak, including the limit at zero.
            let gain = 1. + self.brightness * (1. - peak) * (1. + (1. - peak) * (2. - peak));
            let [r, g, b] = color.map(|x| (255. * x * gain).round() as u8);
            [r, g, b, 255]
        })
    }
}

pub(crate) struct Lightmap {
    pub view: TextureView,
    pub sampler: Sampler,
    previous: Mutex<Option<Lighting>>,
}

impl Lightmap {
    pub fn new(device: &Device) -> Self {
        let image = device.create_texture(&TextureDescriptor {
            label: Some("block x sky lightmap"),
            size: Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Self {
            view: image.create_view(&Default::default()),
            sampler: device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            previous: Mutex::new(None),
        }
    }
    pub fn update(&self, queue: &Queue, next: Lighting) {
        let mut previous = self.previous.lock().unwrap();
        if *previous == Some(next) {
            return;
        }
        let texture = self.view.texture();
        queue.write_texture(
            texture.as_image_copy(),
            bytemuck::cast_slice(&next.pixels()),
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64),
                rows_per_image: None,
            },
            texture.size(),
        );
        *previous = Some(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_color_reference() {
        let mut light = Lighting::fixed(CardinalLighting::Default, None, 1.);
        assert_eq!(light.pixels()[0], [24, 24, 24, 255]);
        assert_eq!(light.pixels()[240], [255; 4]);
        assert_eq!(light.pixels()[15], [255; 4]);
        light.sky = [122., 122., 255.].map(|c| c * 0.24 / 255.);
        assert_eq!(light.pixels()[240], [71, 71, 129, 255]);
        let dusk = light.pixels()[245];
        assert!(dusk[0] > 71 && dusk[2] > 129);
        let nether = Lighting::fixed(CardinalLighting::Nether, None, 1.).pixels();
        assert_eq!(nether[0], [96, 80, 66, 255]);
        assert_eq!(nether[0], nether[240]);
        light.ambient = [0.; 3];
        assert_eq!(light.pixels()[0], [0, 0, 0, 255]);
    }
}
