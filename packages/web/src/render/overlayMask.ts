import { OVERLAY_RENDER_LIMITS } from './overlayLimits';
import { areaMaskLayout, type MaskLayout } from './overlays';
import type { Display } from './display';

/** Geometry is retained by the device. Recompose only after an admission,
 * order or layout change. The mask is independent of terrain tile heights. */
export class OverlayMask {
  private signature = '';
  layout: MaskLayout | null = null;
  constructor(private readonly gpu: Pick<Display['gpu'], 'overlay_mask' | 'overlay_limit'>) {}
  invalidate() {
    this.signature = '';
  }
  update(bounds: { min: [number, number]; max: [number, number] } | null, worldPerPixel: number) {
    if (!bounds) {
      this.dispose();
      return;
    }
    const limit = Math.min(OVERLAY_RENDER_LIMITS.maskPixels, this.gpu.overlay_limit());
    const layout = areaMaskLayout(bounds, worldPerPixel, limit);
    const signature = [...layout.origin, ...layout.size, layout.width, layout.height].join(',');
    if (this.signature !== signature) {
      this.gpu.overlay_mask(layout.width, layout.height, new Float32Array([...layout.origin, ...layout.size]));
      this.signature = signature;
    }
    this.layout = layout;
  }
  get bytes() {
    return this.layout ? this.layout.width * this.layout.height * 4 : 0;
  }
  dispose() {
    if (this.layout) this.gpu.overlay_mask(0, 0, new Float32Array(4));
    this.layout = null;
    this.invalidate();
  }
}
