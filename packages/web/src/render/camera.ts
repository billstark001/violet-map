/** Controller coordinates remain double precision. Translation stays separate
 * from the GPU view matrix so a small mesh survives large world coordinates. */
interface Point {
  x: number;
  y: number;
  z: number;
}

export class Vector3 {
  constructor(
    public x = 0,
    public y = 0,
    public z = 0,
  ) {}
  set(x: number, y: number, z: number) {
    this.x = x;
    this.y = y;
    this.z = z;
    return this;
  }
  clone() {
    return new Vector3(this.x, this.y, this.z);
  }
  lengthSq() {
    return this.x * this.x + this.y * this.y + this.z * this.z;
  }
  length() {
    return Math.sqrt(this.lengthSq());
  }
  distanceTo(p: Point) {
    return Math.hypot(this.x - p.x, this.y - p.y, this.z - p.z);
  }
  multiplyScalar(s: number) {
    return this.set(this.x * s, this.y * s, this.z * s);
  }
  setLength(n: number) {
    return this.multiplyScalar(n / (this.length() || 1));
  }
  normalize() {
    return this.setLength(1);
  }
  addScaledVector(v: Point, s: number) {
    return this.set(this.x + v.x * s, this.y + v.y * s, this.z + v.z * s);
  }
  add(v: Point) {
    return this.addScaledVector(v, 1);
  }
  sub(v: Point) {
    return this.addScaledVector(v, -1);
  }
}

export type ActiveCamera = PerspectiveCamera | OrthographicCamera;

abstract class Camera {
  readonly position = new Vector3();
  // Fly controls use yaw about world Y followed by pitch about local X.
  readonly rotation = new Vector3();
  zoom = 1;
  constructor(
    public near: number,
    public far: number,
  ) {}
  abstract projection(): number[];
  lookAt(...target: [Point] | [number, number, number]) {
    const [x, y, z] = target.length === 1 ? [target[0].x, target[0].y, target[0].z] : target;
    const dx = x - this.position.x,
      dy = y - this.position.y,
      dz = z - this.position.z;
    const h = Math.hypot(dx, dz);
    this.rotation.set(Math.atan2(dy, h), h ? Math.atan2(-dx, -dz) : 0, 0);
  }
  direction() {
    const { x, y } = this.rotation;
    return { x: -Math.sin(y) * Math.cos(x), y: Math.sin(x), z: -Math.cos(y) * Math.cos(x) };
  }
  view() {
    const { x, y } = this.rotation,
      sx = Math.sin(x),
      cx = Math.cos(x),
      sy = Math.sin(y),
      cy = Math.cos(y);
    return [cy, sy * sx, sy * cx, 0, 0, cx, -sx, 0, -sy, cy * sx, cy * cx, 0, 0, 0, 0, 1];
  }
  /** Subtract a representable eye on the GPU. Keep sub-block movement in
   * the small residual, even at the edge of a 60-million-block world. */
  relativeView() {
    const m = this.view(),
      { x, y, z } = this.position;
    for (let i = 0; i < 3; i++)
      m[i + 12] = m[i] * (Math.fround(x) - x) + m[4 + i] * (Math.fround(y) - y) + m[8 + i] * (Math.fround(z) - z);
    return m;
  }
  /** Column major, right handed, WebGPU depth range [0,1]. */
  viewProjection() {
    const m = this.view(),
      p = this.projection(),
      { x, y, z } = this.position;
    for (let i = 0; i < 3; i++) m[i + 12] = -(m[i] * x + m[i + 4] * y + m[i + 8] * z);
    for (let j = 0; j < 16; j += 4) {
      m[j] = p[0] * m[j] + p[12] * m[j + 3];
      m[j + 1] = p[5] * m[j + 1] + p[13] * m[j + 3];
      const depth = m[j + 2];
      m[j + 2] = p[10] * depth + p[14] * m[j + 3];
      m[j + 3] = p[11] * depth + p[15] * m[j + 3];
    }
    return m;
  }
  intersects(min: readonly number[], max: readonly number[], m = this.viewProjection()) {
    // Test each plane's positive vertex. The WebGPU near plane is z >= 0.
    for (let i = 0; i < 6; i++) {
      const axis = i >> 1,
        sign = i % 2 ? -1 : 1;
      let distance = 0;
      for (let j = 0; j < 4; j++) {
        const c = (i === 4 ? 0 : m[j * 4 + 3]) + sign * m[j * 4 + axis];
        distance += c * (j === 3 ? 1 : c > 0 ? max[j] : min[j]);
      }
      if (distance < 0) return false;
    }
    return true;
  }
}

export class PerspectiveCamera extends Camera {
  constructor(
    public fov = 50,
    public aspect = 1,
    near = 0.1,
    far = 2000,
  ) {
    super(near, far);
  }
  projection() {
    const y = this.zoom / Math.tan((this.fov * Math.PI) / 360),
      z = this.far / (this.near - this.far);
    return [y / this.aspect, 0, 0, 0, 0, y, 0, 0, 0, 0, z, -1, 0, 0, this.near * z, 0];
  }
}

export class OrthographicCamera extends Camera {
  constructor(
    public left = -1,
    public right = 1,
    public top = 1,
    public bottom = -1,
    near = 0.1,
    far = 2000,
  ) {
    super(near, far);
  }
  projection() {
    const x = this.zoom / (this.right - this.left),
      y = this.zoom / (this.top - this.bottom),
      z = 1 / (this.near - this.far);
    return [
      2 * x,
      0,
      0,
      0,
      0,
      2 * y,
      0,
      0,
      0,
      0,
      z,
      0,
      -x * (this.right + this.left),
      -y * (this.top + this.bottom),
      z * this.near,
      1,
    ];
  }
}
