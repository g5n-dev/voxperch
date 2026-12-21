import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { useSettingsStore } from "@/stores/settings";
import OverlayView from "./OverlayView.vue";

const invoke = vi.fn();
const ignoreCursor = vi.fn();
const startDragging = vi.fn();
const handlers = new Map<string, (event: { payload: unknown }) => void>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ setIgnoreCursorEvents: ignoreCursor, startDragging }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, cb: (event: { payload: unknown }) => void) => {
    handlers.set(name, cb);
    return () => handlers.delete(name);
  },
}));

async function emit(name: string, payload: unknown) {
  handlers.get(name)!({ payload });
  await flushPromises();
}

async function open(running = true) {
  invoke.mockImplementation(async (command: string) => {
    if (command === "capture_status") return { running, overlayVisible: running };
  });
  const pinia = createPinia();
  const view = mount(OverlayView, { global: { plugins: [pinia] } });
  await vi.dynamicImportSettled();
  await flushPromises();
  return { view, settings: useSettingsStore(pinia) };
}

enableAutoUnmount(afterEach);
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  vi.clearAllMocks();
  handlers.clear();
  window.localStorage.clear();
});
afterEach(() => vi.useRealTimers());

describe("悬浮字幕", () => {
  it("等待语音时完全透明，电平和错误都不会弹出卡片", async () => {
    const { view } = await open();
    expect(handlers.has("audio-level")).toBe(false);
    await emit("error", { code: "asr-error", userHint: "无法识别" });
    expect(view.text()).toBe("");
    expect(view.find('[data-testid="overlay-card"]').exists()).toBe(false);
    expect(ignoreCursor).toHaveBeenLastCalledWith(true);
  });

  it("默认五秒后淡出并允许点击穿透，新字幕恢复交互", async () => {
    const { view } = await open();
    await emit("subtitle-partial", { text: "I can hear" });
    expect(view.get('[data-testid="overlay-partial"]').text()).toBe("I can hear");
    expect(ignoreCursor).toHaveBeenLastCalledWith(false);
    await vi.advanceTimersByTimeAsync(4100);
    await emit("subtitle-line", { id: "a", sourceText: "I can hear you." });
    await vi.advanceTimersByTimeAsync(1000);
    await emit("subtitle-updated", { id: "a", translatedText: "我听得见。" });
    await vi.advanceTimersByTimeAsync(4999);
    expect(handlers.has("audio-level")).toBe(false);
    expect(view.text()).toContain("我听得见。");
    await vi.advanceTimersByTimeAsync(1);
    expect(view.text()).toBe("");
    expect(ignoreCursor).toHaveBeenLastCalledWith(true);
    await emit("subtitle-partial", { text: "How about you?" });
    expect(view.text()).toBe("How about you?");
    expect(ignoreCursor).toHaveBeenLastCalledWith(false);
  });

  it("常显模式不会超时，改回限时后沿用最后一次字幕更新时间", async () => {
    const { view, settings } = await open();
    settings.setFadeSeconds(0);
    await emit("subtitle-partial", { text: "Hello!" });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(view.text()).toBe("Hello!");
    settings.setFadeSeconds(3);
    await flushPromises();
    expect(view.text()).toBe("");
    expect(ignoreCursor).toHaveBeenLastCalledWith(true);
    await emit("subtitle-partial", { text: "Hi!" });
    await vi.advanceTimersByTimeAsync(3000);
    expect(view.text()).toBe("");
  });

  it("仅译文模式不会因临时原文出现空卡片", async () => {
    const { view, settings } = await open();
    settings.setDisplayMode("translation");
    await emit("subtitle-partial", { text: "Hello!" });
    expect(view.find('[data-testid="overlay-lines"]').exists()).toBe(false);
    expect(ignoreCursor).toHaveBeenLastCalledWith(true);
    await emit("subtitle-line", { id: "a", sourceText: "Hello!", translatedText: "你好！" });
    expect(view.text()).toBe("你好！");
    await vi.advanceTimersByTimeAsync(4900);
    await emit("subtitle-partial", { text: "Hidden partial" });
    await vi.advanceTimersByTimeAsync(100);
    expect(view.text()).toBe("");
    settings.setDisplayMode("source");
    await flushPromises();
    expect(view.text()).toBe("");
  });

  it("仅主动打开待机悬浮窗时预览，开始和停止均不残留示例", async () => {
    const { view } = await open(false);
    expect(view.text()).toBe("");
    await emit("overlay-visibility", true);
    const sample = view.get('[data-testid="overlay-lines"]').text();
    expect(sample.length).toBeGreaterThan(0);
    await vi.advanceTimersByTimeAsync(8000);
    expect(view.text()).toBe(sample);
    await emit("capture-changed", true);
    expect(view.text()).toBe("");
    await emit("subtitle-partial", { text: "Hello!" });
    await emit("capture-changed", false);
    expect(view.text()).toBe("");
    expect(ignoreCursor).toHaveBeenLastCalledWith(true);
    await emit("overlay-visibility", false);
    await emit("overlay-visibility", true);
    expect(view.text()).toBe(sample);
  });

  it("正文和手柄允许左键拖动，点击操作按钮不会拖走窗口", async () => {
    const { view } = await open();
    await emit("subtitle-partial", { text: "Hello!" });
    await view.get('[data-testid="overlay-lines"]').trigger("mousedown", { button: 0 });
    await view.get('[aria-label="拖动悬浮窗"]').trigger("mousedown", { button: 0 });
    await view.get('[data-testid="overlay-lines"]').trigger("mousedown", { button: 2 });
    const settings = view.get('[aria-label="打开控制台"]');
    await settings.trigger("mousedown", { button: 0 });
    await settings.trigger("click");
    await view.get('[aria-label="隐藏悬浮窗"]').trigger("click");
    expect(startDragging).toHaveBeenCalledTimes(2);
    expect(invoke).toHaveBeenCalledWith("open_settings");
    expect(invoke).toHaveBeenCalledWith("hide_overlay");
  });
});

it("冰蓝样式默认启用，悬浮工具栏调整字号且不超出范围", async () => {
  const { view, settings } = await open();
  await emit("subtitle-line", { id: "test", sourceText: "The sea" });
  expect(view.get('[data-testid="overlay-lines"]').classes()).toContain("ice");
  const plus = view.get('[aria-label="放大字号"]');
  const minus = view.get('[aria-label="缩小字号"]');
  await plus.trigger("click");
  expect(settings.fontSize).toBe(30);
  settings.setFontSize(47);
  await plus.trigger("click");
  expect(settings.fontSize).toBe(48);
  expect(plus.attributes("disabled")).toBeDefined();
  settings.setFontSize(17);
  await minus.trigger("click");
  expect(settings.fontSize).toBe(16);
  expect(minus.attributes("disabled")).toBeDefined();
});

it("悬浮字幕对中间结果和定稿使用相同的样式参数", async () => {
  const { view, settings } = await open();
  await emit("subtitle-partial", { text: "林子里" });
  settings.setCaptionStyle("amber");
  settings.updateLettering({ color: "#98ceff", weight: "bold" });
  await flushPromises();
  const card = () => view.get('[data-testid="overlay-lines"]');
  expect(card().attributes("style")).toContain("#98ceff");
  expect(card().text()).toBe("林子里");
  await emit("subtitle-line", { id: "final", sourceText: "林子里传来几声鸟鸣。" });
  await emit("subtitle-updated", { id: "final", translatedText: "Birdsong in the woods." });
  expect(card().attributes("style")).toContain("#98ceff");
  expect(card().text()).toContain("Birdsong");
});

it("悬浮字幕仅强调主字幕，保留原文和翻译完整文本", async () => {
  const { view, settings } = await open();
  settings.setKeywords(["阿拉基斯", "Arrakis"]);
  await emit("subtitle-partial", { text: "Arrakis is" });
  expect(view.get(".caption-keyword").text()).toBe("Arrakis");
  await emit("subtitle-line", { id: "novel", sourceText: "Arrakis is a planet." });
  await emit("subtitle-updated", { id: "novel", translatedText: "阿拉基斯是一颗行星。" });
  expect(view.findAll(".caption-keyword")).toHaveLength(1);
  expect(view.get(".caption-keyword").text()).toBe("阿拉基斯");
  expect(view.get(".original").text()).toBe("Arrakis is a planet.");
  expect(view.get(".translated-line").text()).toBe("阿拉基斯是一颗行星。");
  settings.setKeywordEffect("off");
  await flushPromises();
  expect(view.find(".caption-keyword").exists()).toBe(false);
});
