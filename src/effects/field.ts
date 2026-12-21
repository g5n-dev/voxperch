import type { WaterStyle } from "./water";

export type FieldPhase = "idle" | "starting" | "listening" | "paused" | "thinking" | "complete";
const tau = 2 * Math.PI;
const clamp = (x: number, a: number, b: number) => Math.max(a, Math.min(b, x));
const ease = (a: number, b: number, t: number, rate: number) => b + (a - b) * Math.exp(-t * rate);
const fract = (n: number) => n - Math.floor(n);
type Front = { x: number; y: number; age: number; power: number; min2: number; max2: number };
const pulseBand = 0.23;

/** Perspective projection of a corrugated torus. Each spoke samples the recent
 * microphone envelope at a different propagation delay. All buffers are reused. */
export class ParticleField {
  private time = 0;
  private pointer = { x: 0.5, y: 0.5, active: false, held: false };
  private dx = 0;
  private dy = 0;
  private spin = 0;
  private calm = true;
  private tilt = 0;
  private strength = 0;
  private speed = 1;
  private turns = 0;
  private phase: FieldPhase = "idle";
  private listening = 0;
  private gathering = 0;
  private glow = 0;
  private envelope = 0;
  private fronts: Front[] = [];
  private trail?: { x: number; y: number; toX: number; toY: number; age: number };
  send(x: number, y: number, toX: number, toY: number) {
    this.trail = { x, y, toX, toY, age: 0 };
  }
  clearEffects() {
    this.fronts = [];
    this.trail = undefined;
    this.leave();
    this.strength = 0;
    this.dx = 0;
    this.dy = 0;
    this.tilt = 0;
    this.spin = 0;
  }
  private samples = new Float32Array(64);
  private head = 0;
  private tick = 0;
  // sin/cos of the row angles depend on density alone. Reuse them across
  // spokes and frames, including after a resize or a change of colour.
  private rowAngles = new Float64Array(0);
  private angles(rows: number) {
    if (this.rowAngles.length !== rows * 2) {
      this.rowAngles = new Float64Array(rows * 2);
      for (let k = 0; k < rows; k++) {
        const phase = (2 * (k / (rows - 1)) - 1) * 2.45;
        this.rowAngles[2 * k] = Math.cos(phase);
        this.rowAngles[2 * k + 1] = Math.sin(phase);
      }
    }
    return this.rowAngles;
  }

  private dust = new Float32Array(1400 * 4);
  constructor() {
    let seed = 1755;
    for (let i = 0; i < this.dust.length; i++) {
      seed = (1664525 * seed + 1013904223) >>> 0;
      this.dust[i] = seed / 4294967296;
    }
  }
  hover(x: number, y: number, held = false) {
    const p = this.pointer;
    if (held && p.held) {
      const delta = clamp(x - p.x, -0.12, 0.12);
      this.turns += delta * (this.calm ? 2.4 : 3.6);
      this.spin = this.calm ? clamp(delta * 9, -0.6, 0.6) : clamp(this.spin * 0.36 + delta * 24, -2.6, 2.6);
      this.tilt = clamp(this.tilt + (y - p.y) * (this.calm ? 0.9 : 1.8), -0.48, 0.48);
    }
    p.x = x;
    p.y = y;
    p.active = true;
    p.held = held;
  }
  leave() {
    this.pointer.active = this.pointer.held = false;
  }
  pulse(x = 0.5, y = 0.5, power = 1) {
    this.fronts.push({ x, y, power, age: 0, min2: 0, max2: pulseBand ** 2 });
    if (this.fronts.length > 4) this.fronts.shift();
  }
  setPhase(phase: FieldPhase, pulse = false) {
    if (this.phase === phase) return;
    this.phase = phase;
    if (pulse && (phase === "listening" || phase === "complete")) this.pulse(0.5, 0.5, 1.15);
  }
  advance(dt: number, options: WaterStyle, level: number) {
    const calm = options.motion !== "dynamic";
    this.calm = calm;
    const t = clamp(dt, 0, 0.08);
    if (!t || !options.speed || options.motion === "still") return;
    const p = this.pointer;
    const force = (options.touch ?? 70) / 70;
    const target = options.reactive ? clamp(Math.sqrt(Math.max(0, level) * 5.5), 0, 1) : 0;
    this.envelope = ease(this.envelope, target, t, calm ? 3.6 : target > this.envelope ? 25 : 5);
    this.tick += t;
    while (this.tick >= 1 / 36) {
      this.tick -= 1 / 36;
      this.head = (this.head + 1) % 64;
      this.samples[this.head] = this.envelope;
    }
    const lens = calm ? (p.held ? 0.5 : 0) : p.held ? 1.55 : 1;
    this.strength = ease(this.strength, p.active ? lens * force : 0, t, calm ? 15 : 9);
    this.dx = ease(this.dx, p.active ? (p.x - 0.5) * force : 0, t, 6);
    this.dy = ease(this.dy, p.active ? (p.y - 0.5) * force : 0, t, 6);
    this.listening = ease(this.listening, this.phase === "listening" ? 1 : 0, t, 5);
    this.gathering = ease(
      this.gathering,
      this.phase === "thinking" || this.phase === "starting" ? 1 : 0,
      t,
      4.5,
    );
    this.glow = ease(this.glow, this.phase === "complete" ? 1 : 0, t, 6);
    this.speed = ease(this.speed, this.phase === "paused" ? 0.08 : 1, t, 5);
    if (this.trail) {
      this.trail.age += t;
      if (this.trail.age > 1.06) this.trail = undefined;
    }
    if (!p.held) {
      this.spin *= Math.exp(-(calm ? 18 : 3.4) * t);
      this.turns += this.spin * t;
      if (!calm) this.tilt *= Math.exp(-2.1 * t);
    }
    const rate = calm ? 0.18 : 1 + 0.8 * this.gathering + 0.12 * this.envelope;
    this.time += t * this.speed * (0.22 + options.speed * 0.014) * rate;
    for (const front of this.fronts) {
      front.age += t;
      const radius = front.age * 1.04;
      front.min2 = Math.max(0, radius - pulseBand) ** 2;
      front.max2 = (radius + pulseBand) ** 2;
    }
    while (this.fronts.length && this.fronts[0].age > 1.55) this.fronts.shift();
  }
  project(out: Float32Array, style: WaterStyle, w: number, h: number, dpr: number, spanX = 1, spanY = 1) {
    if (!(w > 0 && h > 0)) return 0;
    const time = this.time;
    // Anchor the camera and the main weave. In calm mode motion is confined
    // to the outer strands and their light; only dragging changes the view.
    const calm = style.motion !== "dynamic";
    const shapeTime = calm ? 0 : time;
    const columns = Math.round((w < 570 ? 226 : 342) + style.density * (w < 570 ? 1.42 : 2.28));
    const rows = 16 + Math.round(style.density * 0.32);
    const angles = this.angles(rows);
    const tilt = this.tilt + (calm ? 0 : 0.04 * Math.sin(time * 0.47) + 0.19 * this.dy);
    const roll = calm ? -0.04 : 0.065 * Math.sin(time * 0.32) - 0.065 + this.dx * 0.15;
    const spin = this.turns + (calm ? 0 : 0.24 * this.dx);
    const squash = 0.425 + tilt * 0.17;
    const rotCos = Math.cos(roll),
      rotSin = Math.sin(roll);
    const glow = calm ? this.glow * 0.2 : this.glow,
      gather = calm ? 0 : this.gathering;
    const amplitude = style.height * 0.01;
    const wave = amplitude * (1 - 0.6 * gather);
    const spread = (0.09 + 0.15 * wave) * (1 - 0.44 * gather);
    const rx = Math.min(w * spanX * 0.36, h * spanY * 0.83) * (w * spanX < 570 ? 1.06 : 1);
    const ry = Math.min(h * spanY * 0.325, w * spanX * 0.312);
    const xScale = (rx / w) * 2;
    const yScale = (ry / h) * 2;
    const shiftX = spanX - 1 + (calm ? 0 : 0.044 * this.dx);
    const shiftY = spanY - 1 + (calm ? 0 : 0.06 * this.dy);
    const orbit = calm ? 1.028 : 0.985 + 0.027 * Math.sin(time * 0.84) - 0.17 * gather + 0.04 * glow;
    let n = 0;
    // Faint dust on separate depth planes, drifting independently of the surface.
    const motes = Math.min(1400, Math.round(w * h * 0.0021));
    for (let i = 0; i < motes && n + 4 <= out.length; i++) {
      const j = i * 4,
        dist = this.dust[j + 2],
        spark = this.dust[j + 3];
      const x = calm
        ? this.dust[j]
        : fract(this.dust[j] + time * 0.003 * (0.28 + dist) + this.dx * dist * 0.03);
      const y = calm
        ? this.dust[j + 1]
        : fract(this.dust[j + 1] + time * 0.002 * (0.14 + spark) + this.dy * dist * 0.04);
      out[n++] = x * 2 - 1;
      out[n++] = 1 - 2 * y;
      out[n++] = (0.55 + dist * 1.84) * dpr;
      out[n++] = calm
        ? 0.04 + 0.09 * dist
        : (0.14 + 0.24 * dist * dist) * (0.75 + 0.25 * Math.sin(spark * 21 + time * 0.97));
    }
    // Project each spoke once per angle. Rows trace two translucent, counter-wound ribbons.
    for (let j = 0; j < columns; j++) {
      const a = (j / columns) * tau;
      const sa = Math.sin(a),
        ca = Math.cos(a);
      const longitude = a + spin;
      const near = sa * 0.5 + 0.5;
      const depth = sa * Math.sqrt(1 - squash * squash);
      const delay = (1 - ca) * 9,
        index = Math.floor(delay);
      const loud =
        this.samples[(this.head - index + 64) % 64] * (1 - delay + index) +
        this.samples[(this.head - index + 63) % 64] * (delay - index);
      const surge = this.listening * (calm ? this.envelope * 0.22 : loud);
      const braid = longitude * 3 - shapeTime * 0.66 + 0.6 * Math.sin(longitude * 2 + shapeTime * 0.46);
      const cosBraid = Math.cos(braid),
        sinBraid = Math.sin(braid);
      const undulate = Math.sin(longitude * 4 + shapeTime * 0.73);
      const warp = 0.118 * Math.sin(longitude * 2 - shapeTime * 0.48) + 0.055 * undulate;
      const heave = (0.17 * Math.sin(braid) + 0.095 * Math.cos(longitude * 2 + shapeTime * 0.57)) * wave;
      const pulse = Math.pow(0.5 + 0.5 * Math.cos(2 * longitude - time * 1.34), 9);
      const wind = 0.02 * Math.sin(7 * longitude + time * 1.6);
      const vibration = calm
        ? 0
        : surge *
          (0.08 + 0.18 * Math.sin(longitude * 9 - time * 4) + 0.07 * Math.sin(longitude * 21 + time * 2));
      const edge = 0.05 * wave * Math.sin(longitude * 5 - time * 0.77);
      const shimmer = calm
        ? 0.61 + 0.13 * Math.sin(longitude * 3 + time * 0.72) + 0.22 * pulse + this.gathering * 0.05
        : 0.67 + 0.19 * Math.sin(longitude * 3 + time * 0.72) + 0.42 * pulse;
      for (let k = 0; k < rows; k++) {
        if (n + 4 > out.length) return n / 4;
        const f = k / (rows - 1);
        const v = 2 * f - 1;
        const seed = ((j * 601 + k * 2111) % 1400) * 4;
        const r1 = this.dust[seed],
          r2 = this.dust[seed + 1],
          r3 = this.dust[seed + 2];
        const dust = k % 7 === 1;
        const cosRow = angles[k * 2],
          sinRow = angles[k * 2 + 1];
        const band = cosBraid * cosRow - sinBraid * sinRow;
        const filament = sinBraid * cosRow + cosBraid * sinRow;
        const jitter = dust ? 0.22 : 0.006;
        const radius =
          orbit +
          v * spread +
          band * (0.08 + wave * 0.057) +
          warp * wave +
          edge * v +
          vibration * (0.76 + 0.16 * v) +
          (r1 - 0.5) * jitter;
        const z = depth * radius - 0.095 * filament;
        const lens = 1 / (1 - z * 0.175);
        const lx = ca * radius + (r2 - 0.5) * jitter * 0.38;
        const ly =
          sa * radius +
          heave +
          filament * (0.18 + 0.1 * wave) +
          wind +
          (r2 - 0.5) * jitter * 1.7 +
          tilt * 0.37 * band;
        const x = (lx * rotCos - ly * rotSin * 0.53) * lens;
        const y = (ly * rotCos + lx * rotSin * 1.5) * lens - 0.17;
        const strand = k === 0 || k === rows - 1 || k === Math.floor(rows * 0.47);
        const lum =
          (strand ? 1.04 : 0.26 + 0.42 * r3 + 0.15 * band) * shimmer * (0.66 + 0.38 * near) +
          surge * 0.36 +
          glow * 0.12;
        out[n++] = x * xScale + shiftX;
        out[n++] = -y * yScale - shiftY;
        out[n++] = (strand ? 2.58 : dust ? 1.64 + 2.36 * r2 : 1.33 + r1 * 1.08) * dpr * lens;
        out[n++] = (f < 0.28 || f > 0.87 ? -1 : 1) * (dust ? lum * 0.83 : lum * 1.14);
      }
    }
    return n / 4;
  }
  // Sparks follow a raised, curved path from the selected line into the notes counter.
  sparks(out: Float32Array, n: number, w: number, h: number, dpr: number) {
    const trail = this.trail;
    if (!trail || !w || !h) return n;
    for (let i = 0; i < 170 && n * 4 + 4 <= out.length; i++) {
      const seed = this.dust[i * 4],
        spread = this.dust[i * 4 + 1];
      const f = clamp((trail.age - 0.28 * seed) / 0.74, 0, 1);
      if (f <= 0 || f >= 1) continue;
      const a = f * f * (3 - 2 * f),
        rise = Math.sin(Math.PI * a);
      const swing = Math.sin(spread * tau + a * 11);
      const x = trail.x + (trail.toX - trail.x) * a + (rise * (0.12 + swing * 0.038) * h) / w;
      const y = trail.y + (trail.toY - trail.y) * a - rise * (0.115 + Math.cos(spread * tau) * 0.035);
      const at = n * 4;
      out[at] = 2 * x - 1;
      out[at + 1] = 1 - 2 * y;
      out[at + 2] = (1.24 + seed * 1.7) * dpr;
      out[at + 3] = Math.min(1, rise * 6) * (0.5 + this.dust[i * 4 + 2]);
      n++;
    }
    return n;
  }
  /** Pointer lens and travelling fronts work on every shape, in screen space
   * after projection. Distances are corrected for the actual viewport ratio. */
  affect(buffer: Float32Array, count: number, w: number, h: number) {
    if (!count || !h || !w || (this.strength < 0.003 && !this.fronts.length)) return;
    const aspect = w / h,
      p = this.pointer;
    for (let i = 0; i < count * 4; i += 4) {
      const u = buffer[i] * 0.5 + 0.5,
        v = 0.5 - buffer[i + 1] * 0.5;
      let dx = 0,
        dy = 0,
        light = 0;
      if (this.strength > 0.003) {
        const x = u - p.x,
          y = v - p.y;
        const r2 = x * x * aspect * aspect + y * y;
        if (r2 < 0.115) {
          const lens = Math.exp(-r2 * 43) * this.strength;
          dx = x * lens * 0.39 - (y * lens * 0.23) / aspect;
          dy = y * lens * 0.39 + x * lens * 0.23 * aspect;
          light += lens * 0.83;
        }
      }
      for (let k = 0; k < this.fronts.length; k++) {
        const f = this.fronts[k],
          x = u - f.x,
          y = v - f.y;
        const squared = x * x * aspect * aspect + y * y;
        if (squared < f.min2 || squared > f.max2) continue;
        const d = Math.sqrt(squared),
          front = d - f.age * 1.04;
        const power = f.power * Math.exp(-front * front * 84 - f.age * 1.65);
        const val = (power * Math.cos(front * 31) * 0.059) / (0.038 + d);
        dx += x * val;
        dy += y * val;
        light += power * 0.93;
      }
      if (light === 0) continue;
      buffer[i] += dx * 2;
      buffer[i + 1] -= dy * 2;
      buffer[i + 2] *= 1 + Math.min(1.4, light * 0.7);
      buffer[i + 3] *= 1 + Math.min(2, light * 1.6);
    }
  }
}
