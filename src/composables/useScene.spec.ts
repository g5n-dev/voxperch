import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, nextTick, ref } from "vue";
import { mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { useSettingsStore } from "@/stores/settings";
import type { SubtitleLine } from "@/types";
import { useScene } from "./useScene";

let unmount: (() => void) | undefined;
beforeEach(() => {
  vi.useFakeTimers({ now: Date.UTC(2026, 0, 1), toFake: ["Date", "setTimeout", "clearTimeout"] });
  // 只保留换景计时，隔离 jsdom 延迟触发的 storage 事件。
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {});
});
afterEach(() => {
  unmount?.();
  unmount = undefined;
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function open() {
  const pinia = createPinia();
  const settings = useSettingsStore(pinia);
  settings.setSceneMode("auto");
  const final = ref<SubtitleLine>();
  const running = ref(true);
  const wrapper = mount(defineComponent({
    setup: () => useScene(final, running),
    render: () => null,
  }), { global: { plugins: [pinia] } });
  unmount = () => wrapper.unmount();

  async function line(id: string, sourceText: string, translatedText?: string) {
    final.value = { id, ts: new Date().toISOString(), sourceText, translatedText };
    await nextTick();
  }
  return { scene: () => wrapper.vm.scene, settings, final, running, line };
}

describe("自动场景切换", () => {
  it("无关内容保持海岸，定稿回填的明确译文可立即触发首次切换", async () => {
    const { line, scene, final } = open();
    await line("a", "Here we are.");
    expect(scene()).toBe("coast");
    final.value!.translatedText = "我们到了森林。";
    await nextTick();
    expect(scene()).toBe("forest");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("最近三句中至少两条不同字幕指向同一弱线索，原文和译文只算一次", async () => {
    const { line, scene } = open();
    await line("a", "Coffee, please.");
    await line("a", "Coffee, please.", "请给我一杯咖啡。");
    expect(scene()).toBe("coast");
    await line("b", "今天很安静。");
    expect(scene()).toBe("coast");
    await line("c", "我正在看书。");
    expect(scene()).toBe("room");
  });

  it("三句之外的弱线索不会累积到当前场景", async () => {
    const { line, scene } = open();
    await line("a", "听见鸟鸣。");
    await line("b", "你好。");
    await line("c", "早上好。");
    await line("d", "树叶在摇动。");
    expect(scene()).toBe("coast");
    await line("e", "附近有苔藓。");
    expect(scene()).toBe("forest");
  });

  it("四秒内的多个请求只保留最新目标，冻结从上次实际换景起计算", async () => {
    const { scene, line } = open();
    await line("a", "走进城市。");
    expect(scene()).toBe("city");
    vi.advanceTimersByTime(1000);
    await line("b", "天上下起了雨。");
    vi.advanceTimersByTime(2000);
    await line("c", "雪花飘落。");
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(999);
    expect(scene()).toBe("city");
    vi.advanceTimersByTime(1);
    expect(scene()).toBe("snow");
    await line("d", "田野里。");
    vi.advanceTimersByTime(3999);
    expect(scene()).toBe("snow");
    vi.advanceTimersByTime(1);
    expect(scene()).toBe("field");
  });

  it("回到正在显示的场景时取消候选，避免闪过过时画面", async () => {
    const { scene, line } = open();
    await line("a", "沙漠。");
    await line("b", "山峰。");
    expect(vi.getTimerCount()).toBe(1);
    await line("c", "眼前是沙丘。");
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(5000);
    expect(scene()).toBe("desert");
  });

  it("停止时立即清除延迟，待机预览不会被覆盖", async () => {
    const { scene, line, running } = open();
    await line("a", "森林。");
    await line("b", "城市。");
    expect(vi.getTimerCount()).toBe(1);
    running.value = false;
    expect(vi.getTimerCount()).toBe(0);
    await line("preview", "看海。");
    expect(scene()).toBe("coast");
    vi.advanceTimersByTime(5000);
    expect(scene()).toBe("coast");
  });

  it("迅速重启时，上一轮的弱线索和冻结时间不影响新字幕", async () => {
    const { scene, line, running, final } = open();
    await line("a", "森林。");
    await line("b", "想喝一杯咖啡。");
    running.value = false;
    final.value = undefined;
    await nextTick();
    vi.advanceTimersByTime(100);
    running.value = true;
    await line("c", "我在看书。");
    expect(scene()).toBe("forest");
    expect(vi.getTimerCount()).toBe(0);
    await line("d", "满天繁星。");
    expect(scene()).toBe("night");
  });

  it("切至固定或纯色背景后，定时器、新句和译文都不能覆盖用户选择", async () => {
    const { scene, line, settings } = open();
    await line("a", "高山。");
    await line("b", "沙漠。");
    expect(vi.getTimerCount()).toBe(1);
    settings.setSceneMode("rain");

    expect(vi.getTimerCount()).toBe(0);
    await line("c", "The forest.");
    vi.advanceTimersByTime(6000);
    expect(scene()).toBe("rain");
    settings.setSceneMode("plain");
    await line("c", "The forest.", "森林。");
    expect(scene()).toBe("plain");
    settings.setSceneMode("auto");
    await nextTick();
    expect(scene()).toBe("forest");
  });

  it("组件卸载时释放尚未执行的换景定时器", async () => {
    const { line } = open();
    await line("a", "星空。");
    await line("b", "雪地。");
    expect(vi.getTimerCount()).toBe(1);
    unmount!();
    unmount = undefined;
    expect(vi.getTimerCount()).toBe(0);
  });
});
