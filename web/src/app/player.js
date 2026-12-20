// First-person player controller with AABB collision against voxel blocks.
// Pure logic (no DOM) so movement can be unit-tested in Node.

import { isOpaque, WATER } from '../world/blocks.js';

export const PLAYER_HALF_WIDTH = 0.32;
export const PLAYER_HEIGHT = 1.75;
export const EYE_HEIGHT = 1.6;

const GRAVITY = 28;
const JUMP_SPEED = 8.6;
const WALK_SPEED = 4.6;
const SPRINT_SPEED = 7.4;
const FLY_SPEED = 12;
const FLY_SPRINT_SPEED = 24;
const TERMINAL_VELOCITY = 48;
const SWIM_FACTOR = 0.35;

export class Player {
  constructor(options = {}) {
    const { x = 0, y = 60, z = 0, yaw = 0, pitch = 0 } = options;
    this.x = x;
    this.y = y;
    this.z = z;
    this.yaw = yaw;
    this.pitch = pitch;
    this.vx = 0;
    this.vy = 0;
    this.vz = 0;
    this.flying = options.flying ?? true;
    this.onGround = false;
    this.inWater = false;
  }

  get eyeY() {
    return this.y + EYE_HEIGHT;
  }

  get forward() {
    const cp = Math.cos(this.pitch);
    return [-Math.sin(this.yaw) * cp, Math.sin(this.pitch), -Math.cos(this.yaw) * cp];
  }

  look(deltaYaw, deltaPitch) {
    this.yaw += deltaYaw;
    // Keep yaw in a sane range without affecting direction.
    if (this.yaw > Math.PI * 2) this.yaw -= Math.PI * 2;
    if (this.yaw < -Math.PI * 2) this.yaw += Math.PI * 2;
    const limit = Math.PI / 2 - 0.01;
    this.pitch = Math.max(-limit, Math.min(limit, this.pitch + deltaPitch));
  }

  /** Solid test for a world-space AABB. */
  static collides(world, x, y, z) {
    const minX = Math.floor(x - PLAYER_HALF_WIDTH);
    const maxX = Math.floor(x + PLAYER_HALF_WIDTH);
    const minY = Math.floor(y);
    const maxY = Math.floor(y + PLAYER_HEIGHT - 1e-4);
    const minZ = Math.floor(z - PLAYER_HALF_WIDTH);
    const maxZ = Math.floor(z + PLAYER_HALF_WIDTH);
    for (let by = minY; by <= maxY; by++) {
      for (let bz = minZ; bz <= maxZ; bz++) {
        for (let bx = minX; bx <= maxX; bx++) {
          if (isOpaque(world.getBlock(bx, by, bz))) return true;
        }
      }
    }
    return false;
  }

  static isSwimming(world, x, y, z) {
    return world.getBlock(Math.floor(x), Math.floor(y + 0.4), Math.floor(z)) === WATER;
  }

  /**
   * Advance the simulation.
   * @param {number} dt seconds
   * @param {object} world VoxelWorld-like with getBlock()
   * @param {object} input { forward, back, left, right, up, down, sprint, jump }
   */
  update(dt, world, input = {}) {
    const step = Math.min(dt, 0.05); // clamp long frames so physics stays stable
    const cp = Math.cos(this.pitch);
    const fx = -Math.sin(this.yaw) * cp;
    const fz = -Math.cos(this.yaw) * cp;
    // Horizontal forward/right basis from yaw only.
    const hfx = -Math.sin(this.yaw);
    const hfz = -Math.cos(this.yaw);
    const rx = Math.cos(this.yaw);
    const rz = -Math.sin(this.yaw);
    void cp; void fx; void fz;

    let wishX = 0;
    let wishZ = 0;
    if (input.forward) { wishX += hfx; wishZ += hfz; }
    if (input.back) { wishX -= hfx; wishZ -= hfz; }
    if (input.right) { wishX += rx; wishZ += rz; }
    if (input.left) { wishX -= rx; wishZ -= rz; }
    const wishLen = Math.hypot(wishX, wishZ);
    if (wishLen > 1e-4) { wishX /= wishLen; wishZ /= wishLen; }

    const sprinting = !!input.sprint;
    this.inWater = Player.isSwimming(world, this.x, this.y, this.z);

    if (this.flying) {
      const speed = sprinting ? FLY_SPRINT_SPEED : FLY_SPEED;
      this.vx = wishX * speed;
      this.vz = wishZ * speed;
      let vy = 0;
      if (input.up) vy += speed;
      if (input.down) vy -= speed;
      this.vy = vy;
    } else {
      const speed = sprinting ? SPRINT_SPEED : WALK_SPEED;
      const control = this.onGround ? 18 : this.inWater ? 6 : 4;
      // Accelerate toward the wish velocity instead of snapping to it.
      this.vx += (wishX * speed - this.vx) * Math.min(1, control * step);
      this.vz += (wishZ * speed - this.vz) * Math.min(1, control * step);

      const gravity = this.inWater ? GRAVITY * SWIM_FACTOR : GRAVITY;
      this.vy -= gravity * step;
      if (this.inWater && input.up) this.vy = 4.2;
      else if (this.onGround && input.jump) this.vy = JUMP_SPEED;
      if (this.vy < -TERMINAL_VELOCITY) this.vy = -TERMINAL_VELOCITY;
    }

    this.moveWithCollisions(world, this.vx * step, this.vy * step, this.vz * step);
  }

  moveWithCollisions(world, dx, dy, dz) {
    this.onGround = false;

    // X axis
    if (dx !== 0) {
      const nx = this.x + dx;
      if (!Player.collides(world, nx, this.y, this.z)) this.x = nx;
      else this.vx = 0;
    }
    // Z axis
    if (dz !== 0) {
      const nz = this.z + dz;
      if (!Player.collides(world, this.x, this.y, nz)) this.z = nz;
      else this.vz = 0;
    }
    // Y axis
    if (dy !== 0) {
      const ny = this.y + dy;
      if (!Player.collides(world, this.x, ny, this.z)) {
        this.y = ny;
      } else {
        if (dy < 0) {
          this.onGround = true;
          // Snap to the block surface to avoid jitter.
          this.y = Math.floor(this.y) + (Player.collides(world, this.x, Math.floor(this.y), this.z) ? 1 : 0);
        }
        this.vy = 0;
      }
    }
    if (this.y < -8) {
      // Fell out of the world: fall back to the surface if it is loaded.
      const surface = world.surfaceHeight(Math.floor(this.x), Math.floor(this.z));
      this.y = surface > 0 ? surface + 1 : 90;
      this.vy = 0;
    }
  }

  /** Block the player is looking at, within `maxDistance` blocks. */
  pick(world, maxDistance = 6) {
    return world.raycast([this.x, this.eyeY, this.z], this.forward, maxDistance);
  }
}
