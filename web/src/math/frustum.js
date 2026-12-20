// View-frustum extraction (Gribb/Hartmann) and AABB tests.

export class Frustum {
  constructor() {
    // 6 planes, each stored as [a, b, c, d] with the inside half-space a*x+b*y+c*z+d >= 0.
    this.planes = new Float64Array(24);
  }

  /** Build the six planes from a combined view-projection matrix (column-major). */
  fromViewProjection(m) {
    const p = this.planes;
    const rows = [
      [m[0], m[4], m[8], m[12]], // row 0
      [m[1], m[5], m[9], m[13]], // row 1
      [m[2], m[6], m[10], m[14]], // row 2
      [m[3], m[7], m[11], m[15]], // row 3
    ];
    const set = (i, a, b, c, d) => {
      const len = Math.hypot(a, b, c) || 1;
      p[i * 4] = a / len;
      p[i * 4 + 1] = b / len;
      p[i * 4 + 2] = c / len;
      p[i * 4 + 3] = d / len;
    };
    const add = (r, s) => [r[0] + s[0], r[1] + s[1], r[2] + s[2], r[3] + s[3]];
    const sub = (r, s) => [r[0] - s[0], r[1] - s[1], r[2] - s[2], r[3] - s[3]];
    let i = 0;
    for (const plane of [add(rows[3], rows[0]), sub(rows[3], rows[0]), add(rows[3], rows[1]), sub(rows[3], rows[1]), add(rows[3], rows[2]), sub(rows[3], rows[2])]) {
      set(i++, plane[0], plane[1], plane[2], plane[3]);
    }
    this.rows = rows;
    return this;
  }

  /** Conservative AABB test: false only when the box is fully outside a plane. */
  intersectsAabb(minX, minY, minZ, maxX, maxY, maxZ) {
    const p = this.planes;
    for (let i = 0; i < 6; i++) {
      const a = p[i * 4], b = p[i * 4 + 1], c = p[i * 4 + 2], d = p[i * 4 + 3];
      // The point of the box furthest along the plane normal.
      const px = a >= 0 ? maxX : minX;
      const py = b >= 0 ? maxY : minY;
      const pz = c >= 0 ? maxZ : minZ;
      if (a * px + b * py + c * pz + d < 0) return false;
    }
    return true;
  }

  containsPoint(x, y, z) {
    const p = this.planes;
    for (let i = 0; i < 6; i++) {
      if (p[i * 4] * x + p[i * 4 + 1] * y + p[i * 4 + 2] * z + p[i * 4 + 3] < 0) return false;
    }
    return true;
  }
}
