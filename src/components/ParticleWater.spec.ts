import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { enableAutoUnmount, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import ParticleWater from "./ParticleWater.vue";
import WaterSettings from "./WaterSettings.vue";
import { ParticleField } from "@/effects/field";
import { defaultWater, type WaterStyle } from "@/effects/water";

const { paint, dispose } = vi.hoisted(() => ({ paint: vi.fn(), dispose: vi.fn() }));
vi.mock("@/effects/points", () => ({ pointRenderer: () => ({ paint, dispose }) }));
enableAutoUnmount(afterEach);
const frames = new Map<number, FrameRequestCallback>();
let reduced: EventTarget & { matches: boolean };
let hidden = false;
let resize: () => void;
beforeEach(() => {
  frames.clear();
  let id = 0;
  hidden = false;
  reduced = Object.assign(new EventTarget(), { matches: false });
  paint.mockClear();
  dispose.mockClear();
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(1040);
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(480);
  vi.spyOn(ParticleField.prototype, "project").mockReturnValue(0);
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++id, cb);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  vi.stubGlobal("matchMedia", () => reduced);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(cb: () => void) {
        resize = cb;
      }
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
function tick(time: number) {
  const scheduled = Array.from(frames.values());
  frames.clear();
  for (const cb of scheduled) cb(time);
}
function open(styleOptions: WaterStyle = defaultWater) {
  return mount(ParticleWater, {
    props: { mode: "orbit", styleOptions, phase: "idle" },
    global: { plugins: [createPinia()] },
  });
}

describe("粒子背景绘制调度", () => {
  it.each([60, 90, 120, 144])("%s Hz 合成刷新信号每秒绘制 60 次，保留帧间相位", (hz) => {
    open();
    for (let i = 0; i < hz * 2; i++) {
      tick((i * 1000) / hz + (i % 2) * 0.3);
      expect(frames.size).toBe(1);
    }
    expect(paint).toHaveBeenCalledTimes(120);
  });

  it("重复测量、切换阶段与调节颜色不重置时钟，不重复申请下一帧", async () => {
    const field = vi.spyOn(ParticleField.prototype, "advance");
    const w = open();
    tick(0);
    resize();
    resize();
    await w.setProps({ phase: "listening", styleOptions: { ...defaultWater, color: "#ffffff" } });
    expect(frames.size).toBe(1);
    tick(8);
    expect(paint).toHaveBeenCalledOnce();
    tick(16.67);
    expect(field.mock.calls.at(-1)?.[0]).toBeCloseTo(1 / 60);
    tick(800);
    expect(field.mock.calls.at(-1)?.[0]).toBeLessThanOrEqual(0.05);
    w.unmount();
    expect(frames.size).toBe(0);
    expect(dispose).toHaveBeenCalledOnce();
  });

  it("页面隐藏不绘制，恢复显示不追赶旧时间；系统减少动态和用户静止只绘制静态帧", async () => {
    const field = vi.spyOn(ParticleField.prototype, "advance");
    const w = open();
    tick(0);
    hidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    resize();
    expect(frames.size).toBe(0);
    expect(paint).toHaveBeenCalledOnce();
    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    tick(50000);
    expect(field.mock.calls.at(-1)?.[0]).toBe(0);
    reduced.matches = true;
    reduced.dispatchEvent(new Event("change"));
    expect(frames.size).toBe(0);
    const count = paint.mock.calls.length;
    await w.setProps({ impulse: 1, phase: "listening", demoLevel: 1 });
    tick(50017);
    expect(paint).toHaveBeenCalledTimes(count);
    reduced.matches = false;
    reduced.dispatchEvent(new Event("change"));
    expect(frames.size).toBe(1);
    await w.setProps({ styleOptions: { ...defaultWater, motion: "still" } });
    expect(frames.size).toBe(0);
    await w.setProps({ styleOptions: { ...defaultWater, speed: 0 } });
    expect(frames.size).toBe(0);
  });

  it("静止不覆盖已调速度，旧设置的零速度可以通过舒缓按钮恢复", async () => {
    const w = mount(WaterSettings, { props: { modelValue: { ...defaultWater, speed: 72 } } });
    await w.get('[data-testid="motion-still"]').trigger("click");
    expect(w.emitted("update:modelValue")?.[0][0]).toMatchObject({ speed: 72, motion: "still" });
    await w.setProps({ modelValue: { ...defaultWater, speed: 0 } });
    expect(w.get('[data-testid="motion-still"]').attributes("aria-pressed")).toBe("true");
    await w.get('[data-testid="motion-calm"]').trigger("click");
    expect(w.emitted("update:modelValue")?.[1][0]).toMatchObject({
      speed: defaultWater.speed,
      motion: "calm",
    });
    await w.get('[data-testid="motion-dynamic"]').trigger("click");
    expect(w.emitted("update:modelValue")?.[2][0]).toMatchObject({ motion: "dynamic" });
  });
});
