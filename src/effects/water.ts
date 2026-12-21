export const waterModes = { wave: "粒子波浪", ripple: "水波涟漪", orbit: "粒子声场" };
export type WaterMode = keyof typeof waterModes;
export type Motion = "calm" | "dynamic" | "still";
export interface WaterStyle {
  motion?: Motion;
  color: string;
  density: number;
  speed: number;
  height: number;
  reactive: boolean;
  touch?: number;
}
export const defaultWater: WaterStyle = {
  motion: "calm",
  color: "#60ceff",
  density: 62,
  speed: 55,
  height: 56,
  reactive: true,
  touch: 70,
};
export function waterStyle(raw: Partial<WaterStyle> | null | undefined): WaterStyle {
  const value = (key: "density" | "speed" | "height" | "touch") => {
    const n = raw?.[key];
    return typeof n === "number" && Number.isFinite(n)
      ? Math.min(100, Math.max(0, Math.round(n)))
      : defaultWater[key]!;
  };
  return {
    // Existing installations have a numeric speed but no motion preference.
    motion: raw?.motion === "dynamic" || raw?.motion === "still" ? raw.motion : "calm",
    color:
      typeof raw?.color === "string" && /^#[a-f0-9]{6}$/i.test(raw.color) ? raw.color : defaultWater.color,
    touch: value("touch"),
    density: value("density"),
    speed: value("speed"),
    height: value("height"),
    reactive: typeof raw?.reactive === "boolean" ? raw.reactive : defaultWater.reactive,
  };
}

export function motionOf(style: WaterStyle): Motion {
  return !style.speed || style.motion === "still" ? "still" : style.motion === "dynamic" ? "dynamic" : "calm";
}

export function rgb(hex: string) {
  const n = Number.parseInt(hex.slice(1), 16);
  return [n >> 16, (n >> 8) & 255, n & 255] as const;
}

export type Splash = { x: number; z: number; at: number; strength: number };
const maximum = 50000;

// A horizontal 3D lattice seen from a shallow angle. Z increases away from the camera.
// The same projected points work on WebGL and software-only WebViews.
export class WaterSurface {
  readonly vertices = new Float32Array(maximum * 4);
  time = 0;
  envelope = 0;
  private previousBeat = -2;
  private drops: Splash[] = [];
  private nextSide = -1;
  drop(x: number, y: number, aspect: number, strength = 1) {
    const z = (0.42 - y) / (0.38 - 0.46 * (0.42 - y));
    this.drops.push({ x: (x - 0.5) * (1 + 0.46 * z) * aspect * 1.15, z, at: this.time, strength });
    this.drops = this.drops.slice(-4);
  }
  advance(dt: number, style: WaterStyle, level: number, aspect: number) {
    const motion = motionOf(style);
    if (!dt || motion === "still") return;
    const calm = motion === "calm";
    const power = style.reactive ? Math.min(1, Math.sqrt(Math.max(0, level) * 4.5)) : 0;
    this.envelope +=
      (power - this.envelope) * (1 - Math.exp(-dt * (power > this.envelope ? (calm ? 4 : 13) : 2.5)));
    this.time +=
      dt * (0.28 + style.speed * 0.016) * (calm ? 0.31 + this.envelope * 0.012 : 1 + this.envelope * 0.46);
    if (!calm && power > 0.33 && power > this.envelope + 0.055 && this.time - this.previousBeat > 0.68) {
      this.drop(0.5 + this.nextSide * 0.28, 0.53, aspect, 0.7 + power * 0.55);
      this.nextSide *= -1;
      this.previousBeat = this.time;
    }
    this.drops = this.drops.filter((d) => this.time - d.at < 3.4);
  }
  project(mode: WaterMode, style: WaterStyle, width: number, height: number, dpr: number) {
    const ratio = width / height;
    const aspect = Math.max(0.95, ratio) * 1.15;
    const spacing = Math.max(0.0105, (9 - style.density * 0.057) / Math.min(600, height));
    const amplitude =
      (style.height / 100) *
      (style.motion === "dynamic" ? 0.94 + this.envelope * 0.6 : 0.75 + this.envelope * 0.025);
    const t = this.time;
    const swell = mode === "wave";
    const ring = (radius: number, offset: number) => {
      const phase = radius * 18 - t * 3.15 + offset;
      const envelope = (0.7 + 0.3 * Math.cos(radius * 5.7 - t * 1.31 + offset)) / (1 + radius * 1.15);
      return Math.cos(phase) * envelope;
    };
    const spacingX = Math.max(spacing, 0.006 * aspect);
    const drops = this.drops;
    let n = 0;
    for (let j = 0; ; j++) {
      const z = 1.55 - j * spacing * 1.5;
      if (z < -1.13) break;
      const d = 1 + 0.46 * z;
      const perspective = 1 / d;
      const base = 0.42 - 0.38 * z * perspective;
      const span = Math.ceil((0.5 * aspect * d) / spacingX) + 1;
      const fog = Math.min(1, (1.56 - z) * 1.7);
      for (let i = -span; i <= span; i++) {
        const x = i * spacingX;
        const u = 0.5 + x / (aspect * d);
        if (u < -0.012 || u > 1.012) continue;
        let h = 0,
          light = 0;
        if (swell) {
          const phase = 2.95 * x + 2.5 * z - 0.88 * t + 0.56 * Math.sin(z * 3.4 + t * 0.45);
          const crest = Math.sin(phase);
          const chop = Math.sin(1.5 * x - 5.4 * z + t * 0.76 + 0.42 * Math.sin(x * 3 + t * 0.5));
          h = 0.2 * crest + 0.107 * chop + 0.045 * Math.sin(x * 6.9 + z * 3.8 + t * 0.85);
          light = 0.36 + 0.43 * crest + 0.23 * chop + 0.18 * Math.sin(phase * 2 + 0.6);
        } else {
          const r = Math.sqrt((x + 0.27 * aspect) ** 2 + (z + 0.13) ** 2);
          const other = Math.sqrt((x - 0.31 * aspect) ** 2 + (z - 0.32) ** 2);
          const ripple = ring(r, 0) + ring(other, 2.1) * 0.86;
          h = 0.132 * ripple + 0.032 * Math.sin(3 * z + t * 0.6 + x);
          light = 0.28 + 1.3 * ripple + 0.13 * Math.sin(r * 12 - 2 * t);
        }
        for (let k = 0; k < drops.length; k++) {
          const drop = drops[k],
            age = t - drop.at;
          const distance = Math.sqrt((x - drop.x) ** 2 + (z - drop.z) ** 2);
          const front = distance - age * 0.91;
          if (Math.abs(front) > 0.49) continue;
          const wave =
            Math.cos(front * 25) *
            Math.exp(-front * front * 21 - age * 1.3) *
            Math.min(1, age * 9) *
            drop.strength;
          h += wave * 0.115;
          light += wave * 0.8;
        }
        const v = base - amplitude * h * perspective;
        if (v < -0.02 || v > 1.02) continue;
        const grain = 0.5 + 0.5 * Math.sin(i * 123.17 + j * 371.13);
        const strength = Math.max(0.065, Math.min(1.45, light + 0.18 * grain + 0.11 * this.envelope)) * fog;
        const size = (1.15 + 1.72 * strength + 0.32 * grain) * perspective * dpr;
        const a = n * 4;
        this.vertices[a] = 2 * u - 1;
        this.vertices[a + 1] = 1 - 2 * v;
        this.vertices[a + 2] = size;
        this.vertices[a + 3] = strength;
        if (++n === maximum) return n;
      }
    }
    return n;
  }
}
