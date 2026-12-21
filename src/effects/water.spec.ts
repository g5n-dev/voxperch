import { beforeEach, it, expect } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { WaterSurface, waterStyle, defaultWater } from "./water";
import { useSettingsStore } from "@/stores/settings";
beforeEach(() => {
  setActivePinia(createPinia());
  localStorage.clear();
});
it("动态配置会恢复，异常值回到有效区间", async () => {
  const state = useSettingsStore();
  await state.init();
  state.setSceneMode("ripple");
  state.setWaterStyle({ ...defaultWater, color: "#ff9988", density: 78, speed: 0, reactive: false });
  setActivePinia(createPinia());
  const loaded = useSettingsStore();
  await loaded.init();
  expect(loaded.state.sceneMode).toBe("ripple");
  expect(loaded.state.water).toEqual(state.state.water);
  expect(waterStyle({ speed: -1, density: 300, height: Infinity, color: "red" })).toEqual({
    ...defaultWater,
    speed: 0,
    density: 100,
  });
});
it("视口和粒子密度变化时，投影坐标有效", () => {
  const surface = new WaterSurface();
  for (const [w, h] of [
    [350, 480],
    [960, 400],
    [1920, 780],
  ]) {
    const count = surface.project("wave", { ...defaultWater, density: 0 }, w, h, 1);
    const high = surface.project("ripple", { ...defaultWater, density: 100 }, w, h, 2);
    expect(high).toBeGreaterThan(count);
    expect(high * 4).toBeLessThanOrEqual(surface.vertices.length);
    expect(surface.vertices.subarray(0, high * 4).every(Number.isFinite)).toBe(true);
  }
});
it("音量响应可关闭，波纹随时间扩散", () => {
  const a = new WaterSurface(),
    b = new WaterSurface();
  for (let i = 0; i < 8; i++) {
    a.advance(0.035, defaultWater, 0.08, 2);
    b.advance(0.035, { ...defaultWater, reactive: false }, 0.08, 2);
  }
  expect(a.envelope).toBeGreaterThan(0.3);
  expect(b.envelope).toEqual(0);
  expect(a.time).toBeGreaterThan(b.time);
  b.project("ripple", defaultWater, 390, 600, 1);
  const initial = b.vertices.slice();
  b.drop(0.2, 0.6, 1);
  b.advance(0.05, defaultWater, 0, 1);
  b.project("ripple", defaultWater, 390, 600, 1);
  expect(b.vertices.some((n, i) => n !== initial[i])).toBe(true);
});

it("旧设置保留速度但改用舒缓档，原动态和静止档都能保存", async () => {
  const state = useSettingsStore();
  localStorage.setItem("settings.json:settings", JSON.stringify({ water: { speed: 55, height: 66 } }));
  await state.init();
  expect(state.state.water).toMatchObject({ motion: "calm", speed: 55, height: 66 });
  for (const motion of ["dynamic", "still"] as const) {
    state.setWaterStyle({ ...state.state.water, motion });
    expect(JSON.parse(localStorage.getItem("settings.json:settings")!).water).toMatchObject({
      motion,
      speed: 55,
    });
  }
});

it("显式静止或旧版速度零时水面不随音量推进", () => {
  const surface = new WaterSurface();
  surface.advance(0.05, { ...defaultWater, motion: "still" }, 1, 2);
  surface.advance(0.05, { ...defaultWater, speed: 0 }, 1, 2);
  expect(surface.time).toBe(0);
  expect(surface.envelope).toBe(0);
});
