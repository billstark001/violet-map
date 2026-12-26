# Depth-binned transparency

[Back to README](../README.md)

The web viewer uses the shared wgpu depth-binned order-independent transparency (OIT) pipeline. Terrain `translucent` and `specialTranslucent`, depth-tested overlay walls, curves, images and alpha-blended GLB materials participate in the same per-pixel transmittance function. There is no sorted-transparency mode, toggle or legacy fallback. Unsupported GPU capabilities fail initialization with an explicit error.

## Algorithm

This WGSL pipeline follows the depth-bin approach introduced after Minecraft 26.3's wavelet implementation in [26.4 Snapshot 1](https://www.minecraft.net/en-us/article/minecraft-26-4-snapshot-1). The earlier [transmittance-first explanation](https://osor.io/OIT) describes separating transmittance generation from surface shading.

1. Render background, opaque and cutout geometry into a color target with a sampled depth texture. Explicitly marked sky objects retain their background blending.
2. Render translucent geometry against opaque depth. MAX blending or storage-buffer atomics record each pixel's minimum/maximum linear view depth and nearest fully opaque translucent surface. The projection inverse handles perspective and orthographic cameras.
3. Convert alpha to optical thickness, `-log(max(1-alpha, 1e-6))`. Add a ramp into sixteen cumulative depth samples in four RGBA16F attachments. Surfaces behind a fully opaque fragment are rejected.
4. Shade transparent surfaces using the interpolated thickness in front of them, correcting for each fragment's own contribution. Accumulate premultiplied color and alpha. The first two transparency phases consume only the alpha channel.
5. Derive total coverage from the last depth sample, normalize accumulated color to that coverage and composite over the background.
6. Draw explicitly depth-disabled annotations in their established order. Terrain area masks remain a separate ordered operation applied by the terrain shaders.

Colors are blended in display space. The native renderer, standalone viewer and map compile the same 16-bin integral with their material-specific vertex and fragment code. The map builds one frustum-filtered list per frame and reuses it for all transparency phases. With no translucent geometry it skips those phases and the composite reads opaque color directly.

This is approximate OIT. Nearby surfaces within finite depth bins can mix colors, and half-float sums can vary slightly with submission order. Attachment memory is independent of layer count, but transparent overdraw still costs time. Opaque LOD and offline top-map representations retain their existing limitations.

## Requirements and memory

The browser must provide WebGPU on a secure origin, storage buffers in the vertex and fragment stages, depth sampling, four render attachments and 32 color bytes per sample. A device offering `float32-blendable` uses RGBA32F MAX blending. Otherwise, three atomic words per pixel store window-depth extrema. Window depth stays monotonic across negative view depths in the top orthographic camera. Both paths reconstruct linear depth with the inverse projection. Unsupported configurations surface an initialization error. Device loss recreates the canvas and reschedules the current world.

| Buffer                                     | Format               | Bytes/pixel |
| ------------------------------------------ | -------------------- | ----------: |
| Opaque color and depth                     | RGBA8 + Depth32Float |           8 |
| Linear bounds and opaque transparent depth | RGBA32F or three u32 |    16 or 12 |
| Sixteen cumulative depth samples           | 4 × RGBA16F          |          32 |
| Weighted color/alpha                       | RGBA16F              |           8 |
| Total                                      |                      |    64 or 60 |

Targets retain aspect ratio and are capped at 3,145,728 pixels. This costs up to 192 MiB with MAX blending or 180 MiB with atomics, excluding mesh buffers, images, masks, the canvas and driver overhead. Larger canvases receive an upscaled composite with foreground annotations at the destination resolution.

## Rendering acceptance

After `pnpm build`, run `pnpm test:transparency`. An isolated production build writes screenshots and `results.json` to `LOCAL_render_acceptance/transparency/`. Ordinary production builds exclude fixtures. `pnpm test:overlays` uses this renderer for API-delivered images, GLB, masks, walls and curves. CI runs both.

The synthetic world exercises the production Rust column renderer and streamed GPU handles across four chunks. Tests compare pixels from perspective and orthographic projections after reversing the batch and triangle order. They cover intersecting translucent surfaces, thin layers, cutouts, occlusion, GLB materials, negative orthographic view depth, daylight, moon texture sheets, visibility, top-map replacement and target resizing.

The test destroys a real WebGPU device, reopens the display with the atomic path forced and checks the resulting colors. It also exercises startup without `navigator.gpu`. The production frontend test independently destroys the map device and checks automatic canvas replacement. The [browser benchmark](../renderer/bench/display.md) compares the production display on two physical GPUs.
