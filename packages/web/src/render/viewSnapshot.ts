import { PerspectiveCamera, type ActiveCamera } from './camera';
import type { ViewState } from '../view/state';
import { normalizeTopClipRange, type TopClipRange } from '../view/worldGeometry';

export function captureView(camera: ActiveCamera, topView: boolean, clip: TopClipRange): ViewState {
  const direction = camera.direction();
  return {
    position: { x: camera.position.x, y: camera.position.y, z: camera.position.z },
    direction: { x: direction.x, y: direction.y, z: direction.z },
    projection:
      camera instanceof PerspectiveCamera
        ? {
            kind: 'perspective',
            fovYRadians: (camera.fov * Math.PI) / 180,
            aspect: camera.aspect,
            zoom: camera.zoom,
            near: camera.near,
          }
        : {
            kind: 'orthographic',
            left: camera.left,
            right: camera.right,
            top: camera.top,
            bottom: camera.bottom,
            zoom: camera.zoom,
            near: camera.near,
          },
    mode: topView ? 'top' : 'perspective',
    clip: normalizeTopClipRange(clip, null),
  };
}
