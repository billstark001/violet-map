//! Asset-free stability test for the native transparency passes.
#![cfg(not(target_arch = "wasm32"))]

use anyhow::{Result, ensure};
use violet_core::{
    camera::Camera,
    sample,
    world::{SectionMesh, Vertex},
};
use violet_gpu::{
    culling::Cull,
    gpu::{ContextGpu, Gpu, HEIGHT, WIDTH},
    lightmap::Lighting,
};

// Each section contributes a pair of panes with gradients in both alpha
// and tint. Use many overlapping draws to exercise the additive blend unit.
fn panes(offset: usize) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    for (layer, z) in [8.5625, 8.4375].into_iter().enumerate() {
        for a in 0..4 {
            for b in 0..4 {
                for [x, y] in [[a, b], [a, b + 1], [a + 1, b + 1], [a + 1, b]] {
                    mesh.glass.vertices.push(Vertex {
                        position: [x as f32 * 4., y as f32 * 4., z]
                            .map(|v| ((v + 1.) * 65535. / 18.).round() as u16),
                        texture: 0,
                        color: [
                            32 + x as u8 * 48,
                            64 + y as u8 * 42,
                            32 + ((layer + offset) % 8) as u8 * 30,
                            32 + ((x + y + layer) % 4) as u8 * 33,
                        ],
                        uv: [0.5, 0.5],
                        light: [255; 2],
                        flags: [0; 2],
                    });
                }
            }
        }
    }
    mesh
}

#[test]
#[ignore = "requires a GPU"]
fn overlapping_translucent_faces_are_repeatable() -> Result<()> {
    let adapter = std::env::var("VIOLET_TEST_GPU").unwrap_or_else(|_| "intel".into());
    let backend = if cfg!(target_os = "macos") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    };
    let context = pollster::block_on(ContextGpu::open(&adapter, backend))?;
    // Borrow the sample's sprite table. Only the synthetic glass mesh is uploaded.
    let mut scene = sample::world();
    scene.atlas.pixels.fill(255);
    scene.size = [128, 128, 256];
    scene
        .cells
        .resize(scene.size.iter().product(), scene.cells[0]);
    let mut gpu = Gpu::new(context, &scene)?;
    let matrices = Camera {
        eye: [51., 74., 147.],
        target: [64., 64., 10.],
        up: None,
        fov: Some(60.),
        ortho_height: None,
    }
    .matrices(f64::from(WIDTH) / f64::from(HEIGHT))?;
    let light = Lighting::fixed(scene.cardinal, Some(0.33), 1.);
    let render = |gpu: &Gpu| -> Result<Vec<u8>> {
        let (frame, _) = gpu.submit(&matrices, light, 0, Cull::None)?;
        gpu.pixels(frame)
    };
    let sections = 0..scene.sections();
    let back: Vec<_> = sections
        .clone()
        .filter(|&id| scene.origin_of(id)[2] == 0)
        .collect();
    let meshes = back.iter().map(|_| panes(0)).collect();
    gpu.replace_batch(back, meshes)?;
    let single = render(&gpu)?;
    gpu.replace_batch(sections.clone().collect(), sections.map(panes).collect())?;
    let reference = render(&gpu)?;
    assert_eq!(reference.len(), (WIDTH * HEIGHT * 4) as usize);
    let center = (HEIGHT / 2 * WIDTH + WIDTH / 2) as usize * 4;
    assert_ne!(reference[center..center + 4], reference[..4]);
    assert_ne!(reference[center..center + 4], single[center..center + 4]);
    for iteration in 1..=32 {
        let next = render(&gpu)?;
        ensure!(next.len() == reference.len(), "incomplete readback");
        if let Some(i) = next.iter().zip(&reference).position(|(a, b)| a != b) {
            let pixel = i as u32 / 4;
            anyhow::bail!(
                "frame {iteration}, pixel ({}, {}) channel {} changed from {} to {}",
                pixel % WIDTH,
                pixel / WIDTH,
                i % 4,
                reference[i],
                next[i]
            );
        }
    }
    Ok(())
}
