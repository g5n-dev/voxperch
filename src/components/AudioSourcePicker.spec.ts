import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { flushPromises, mount } from "@vue/test-utils";
import { useSettingsStore } from "@/stores/settings";
import { useSessionStore } from "@/stores/session";
import AudioSourcePicker from "./AudioSourcePicker.vue";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

const picker = (running: boolean, busy = false) => mount(AudioSourcePicker, { props: { running, busy } });
const mic = '[data-testid="audio-source-mic"]';
describe("音源切换", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invoke.mockReset().mockResolvedValue(undefined);
  });

  it("默认系统声音且不会主动请求麦克风", () => {
    expect(picker(false).get('[data-testid="audio-source-system"]').attributes("aria-pressed")).toBe("true");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("待机时改变下次开始的音源，无需激活设备", async () => {
    const w = picker(false);
    await w.get(mic).trigger("click");
    expect(useSettingsStore().audioSource).toBe("mic");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("运行中等待后端切换成功才显示新音源", async () => {
    const w = picker(true);
    await w.get(mic).trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("set_audio_source", { source: "mic" });
    expect(w.get(mic).attributes("aria-pressed")).toBe("true");
    expect(w.emitted("busy")).toEqual([[true], [false]]);
  });

  it("运行中切换失败保留原选择，显示具体原因", async () => {
    invoke.mockRejectedValue("audio-no-input-device|未找到麦克风");
    const w = picker(true);
    await w.get(mic).trigger("click");
    await flushPromises();
    expect(useSettingsStore().audioSource).toBe("system");
    expect(useSessionStore().lastError?.userHint).toBe("未找到麦克风");
  });

  it("启动期间禁止切源", async () => {
    const w = picker(true, true);
    await w.get(mic).trigger("click");
    expect(invoke).not.toHaveBeenCalled();
    expect(useSettingsStore().audioSource).toBe("system");
  });
});
