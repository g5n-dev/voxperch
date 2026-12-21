import { describe, it, expect } from "vitest";
import { defaultWater, waterStyle } from "./water";
import { ParticleField } from "./field";

function project(field: ParticleField, width = 1040, height = 480, density = 65) {
  const buffer = new Float32Array(50000 * 4);
  const n = field.project(buffer, { ...defaultWater, density }, width, height, 2);
  field.affect(buffer, n, width, height);
  return buffer.subarray(0, field.sparks(buffer, n, width, height, 2) * 4);
}
describe("交互声场", () => {
  it.each([
    [320, 640],
    [480, 240],
    [1040, 480],
    [1920, 800],
  ])("透视坐标和拖动不越过缓冲区 %d × %d", (w, h) => {
    const field = new ParticleField();
    field.hover(0.12, 0.4, true);
    field.hover(0.73, 0.9, true);
    field.pulse(0.73, 0.9, 1.4);
    field.advance(0.06, defaultWater, 0.25);
    const low = project(field, w, h, 0),
      high = project(field, w, h, 100);
    expect(high.every(Number.isFinite)).toBe(true);
    expect(high.length).toBeGreaterThan(low.length);
    expect(high.length).toBeLessThan(50000 * 4);
    expect(high.filter((_, i) => i % 4 === 2).every((s) => s > 0)).toBe(true);
  });
  it("密度和窗口宽度变化后复用的角度与新建声场一致", () => {
    const field = new ParticleField();
    for (const [w, h, density] of [
      [1040, 481, 62],
      [390, 572, 0],
      [1440, 880, 100],
      [1040, 481, 62],
    ]) {
      const actual = project(field, w, h, density);
      const expected = project(new ParticleField(), w, h, density);
      expect(actual.length).toBe(expected.length);
      expect(actual.every((value, i) => value === expected[i])).toBe(true);
    }
  });
  it("笔记展开时光环沿分屏方向移向字幕", () => {
    const field = new ParticleField();
    const points = new Float32Array(50000 * 4);
    function center(sx: number, sy: number) {
      const n = field.project(points, defaultWater, 1040, 480, 1, sx, sy);
      let x = 0,
        y = 0;
      for (let i = 0; i < n; i++) {
        x += points[i * 4];
        y += points[i * 4 + 1];
      }
      return [x / n, y / n];
    }
    const [x, y] = center(1, 1);
    expect(center(0.65, 1)[0]).toBeLessThan(x - 0.2);
    expect(center(1, 0.44)[1]).toBeGreaterThan(y + 0.3);
  });
  it("音量只在启用时改变投影，暂停和整理与收音状态不同", () => {
    const quiet = new ParticleField(),
      live = new ParticleField(),
      muted = new ParticleField();
    for (const f of [quiet, live, muted]) f.setPhase("listening");
    for (let i = 0; i < 25; i++) {
      quiet.advance(0.04, defaultWater, 0);
      live.advance(0.04, defaultWater, 0.1);
      muted.advance(0.04, { ...defaultWater, reactive: false }, 0.1);
    }

    const sample = (f: ParticleField) => Array.from(project(f).slice(-400, -320));
    expect(sample(quiet)).toEqual(sample(muted));
    expect(sample(quiet)).not.toEqual(sample(live));
    quiet.setPhase("paused");
    muted.setPhase("thinking");
    quiet.advance(0.06, defaultWater, 0);
    muted.advance(0.06, defaultWater, 0);
    expect(sample(quiet)).not.toEqual(sample(muted));
  });
  it("速度为零时静止，手势强度和标记粒子会衰减", () => {
    const field = new ParticleField(),
      base = project(field);
    field.advance(0.07, { ...defaultWater, speed: 0 }, 0.53);
    expect(project(field).every((v, i) => v === base[i])).toBe(true);
    expect(waterStyle({ touch: 120 }).touch).toBe(100);
    expect(waterStyle({ touch: -2 }).touch).toBe(0);
    field.send(0.28, 0.5, 0.92, 0.06);
    for (let i = 0; i < 8; i++) field.advance(0.05, defaultWater, 0);
    expect(project(field).length).toBeGreaterThan(base.length);
    for (let i = 0; i < 18; i++) field.advance(0.05, defaultWater, 0);
    expect(project(field).length).toBe(base.length);
  });
});

describe("舒缓声场", () => {
  it("旧配置在收音和鼠标悬停时不发生镜头位移，音量仅调节亮度", () => {
    const quiet = new ParticleField(),
      loud = new ParticleField();
    const old = { ...defaultWater, motion: undefined, speed: 55 };
    quiet.setPhase("listening");
    loud.setPhase("listening");
    loud.hover(0.96, 0.02);
    for (let i = 0; i < 90; i++) {
      quiet.advance(1 / 60, defaultWater, 0);
      loud.advance(1 / 60, old, 1);
    }
    const reference = project(quiet),
      actual = project(loud);
    expect(actual.some((v, i) => i % 4 === 3 && v !== reference[i])).toBe(true);
    expect(actual.every((v, i) => i % 4 === 3 || v === reference[i])).toBe(true);
  });

  it("外围粒子缓慢流动，阶段切换时半径和质心稳定", () => {
    const f = new ParticleField();
    const data = new Float32Array(50000 * 4);
    const width = 1040,
      height = 480;
    function snapshot() {
      const count = f.project(data, defaultWater, width, height, 1);
      let x = 0,
        y = 0,
        r2 = 0;
      for (let i = 0; i < count * 4; i += 4) {
        const px = (data[i] * width) / 2,
          py = (data[i + 1] * height) / 2;
        x += px;
        y += py;
        r2 += px * px + py * py;
      }
      return [x / count, y / count, Math.sqrt(r2 / count)];
    }
    const initial = snapshot(),
      before = data.slice();
    for (const phase of ["starting", "listening", "thinking", "complete"] as const) {
      f.setPhase(phase);
      for (let i = 0; i < 120; i++) f.advance(1 / 60, defaultWater, i % 20 < 10 ? 1 : 0);
      const view = snapshot();
      expect(view.every((value, i) => Math.abs(value - initial[i]) < 0.5)).toBe(true);
    }
    expect(data.some((value, i) => i % 4 === 0 && Math.abs(value - before[i]) > 0.001)).toBe(true);
  });

  it("只有按下拖动才会转动，松手很快停止惯性，原动态仍可选择", () => {
    const field = new ParticleField(),
      base = new ParticleField();
    field.hover(0.2, 0.4, true);
    field.hover(0.32, 0.53, true);
    field.leave();
    for (let i = 0; i < 60; i++) for (const f of [field, base]) f.advance(1 / 60, defaultWater, 0);
    const p = project(field),
      neutral = project(base);
    expect(p.some((value, i) => i % 4 === 0 && Math.abs(value - neutral[i]) > 0.02)).toBe(true);
    field.advance(1 / 60, defaultWater, 0);
    const next = project(field);
    expect(p.every((value, i) => i % 4 > 1 || Math.abs(value - next[i]) < 0.0003)).toBe(true);
    const dynamic = { ...defaultWater, motion: "dynamic" as const };
    const out = new Float32Array(neutral.length);
    base.project(out, dynamic, 1040, 480, 2);
    expect(out.some((value, i) => i % 4 === 0 && Math.abs(value - neutral[i]) > 0.02)).toBe(true);
  });
});
