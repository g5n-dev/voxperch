import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import AsrModePicker from "./AsrModePicker.vue";
import { useSettingsStore } from "@/stores/settings";
import { useSessionStore } from "@/stores/session";
import { whisperNames, type WhisperModel } from "@/types";

enableAutoUnmount(afterEach);
const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

const selector = '[data-testid="whisper-model"]';
const apple = '[data-testid="asr-picker-mode-ondevice"]';
const whisper = '[data-testid="asr-picker-mode-whisper"]';
const activate = '[data-testid="whisper-activate"]';
const download = '[data-testid="whisper-download"]';
const load = '[data-testid="whisper-import"]';
const status = "whisper_model_status";
function fixture(...ready: WhisperModel[]) {
  const sizes = [77691713, 147951465, 487601967, 1533763059, 1624555275];
  return {
    ready: ready.includes("base"),
    models: (Object.keys(whisperNames) as WhisperModel[]).map((id, i) => ({
      id,
      size: sizes[i],
      ready: ready.includes(id),
      file: id + ".bin",
    })),
    model: null as WhisperModel | null,
    downloading: false,
    progress: { fraction: 0 },
    error: null as string | null,
  };
}
let info = fixture();
let settings: ReturnType<typeof useSettingsStore>;
beforeEach(() => {
  window.localStorage.clear();
  setActivePinia(createPinia());
  settings = useSettingsStore();
  info = fixture("base", "small");
  invoke.mockReset().mockImplementation(async (cmd) => (cmd === status ? info : null));
});
afterEach(() => vi.useRealTimers());
async function open(locked = false) {
  const w = mount(AsrModePicker, {
    props: { locked },
    slots: { default: '<div class="third-mode">音频服务</div>' },
  });
  await flushPromises();
  return w;
}
const commands = () => invoke.mock.calls.filter(([cmd]) => cmd !== status);

describe("本机语音识别", () => {
  it("展示后端可选型号、大小和安装状态，浏览候选不改变正在使用的识别方式", async () => {
    const w = await open();
    expect(w.get<HTMLInputElement>(apple).element.checked).toBe(true);
    expect(w.findAll("option").map((o) => o.attributes("value"))).toEqual(Object.keys(whisperNames));
    expect(w.get("option[value=base]").text()).toContain("148 MB");
    expect(w.get("option[value=largev3turbo]").text()).toContain("1.62 GB");
    await w.get(selector).setValue("medium");
    expect(w.get(whisper).attributes("disabled")).toBeDefined();
    expect(w.text()).toContain("未安装");
    await w.get(selector).setValue("small");
    expect(w.get(activate).text()).toContain("启用 Small");
    expect(settings.whisperModel).toBe("base");
    expect(settings.asrMode).toBe("system-ondevice");
    expect(commands()).toEqual([]);
  });

  it("单选启用已安装型号，再从 Whisper 切换型号，切回 Apple 保留上次型号", async () => {
    const w = await open();
    await w.get(whisper).setValue();
    await flushPromises();
    expect(settings.asrMode).toBe("whisper");
    expect(w.get(activate).attributes("disabled")).toBeDefined();
    await w.get(selector).setValue("small");
    expect(settings.whisperModel).toBe("base");
    await w.get(activate).trigger("click");
    await flushPromises();
    expect(settings.whisperModel).toBe("small");
    expect(w.text()).toContain("当前使用 Small");
    await w.get(apple).setValue();
    await flushPromises();
    expect(settings.asrMode).toBe("system-ondevice");
    expect(settings.whisperModel).toBe("small");
    expect(commands()).toEqual([
      ["set_asr_mode", { mode: "whisper", model: "base" }],
      ["set_asr_mode", { mode: "whisper", model: "small" }],
      ["set_asr_mode", { mode: "system-ondevice" }],
    ]);
    expect(w.emitted("refresh")).toHaveLength(3);
  });

  it("服务模式不误选本机，切回本机只提交本地设置", async () => {
    settings.enableAudioService({ id: "fixture", endpoint: "https://example.invalid", model: "sample" });
    const w = await open();
    expect(w.get("fieldset").element.lastElementChild?.textContent).toBe("音频服务");
    expect(w.get<HTMLInputElement>(apple).element.checked).toBe(false);
    expect(w.get<HTMLInputElement>(whisper).element.checked).toBe(false);
    await w.get(apple).setValue();
    await flushPromises();
    expect(commands()).toEqual([["set_asr_mode", { mode: "system-ondevice" }]]);
    expect(settings.audioService).toBeUndefined();
  });

  it("兼容只有 Base 的状态，切换失败保留已生效的单选与具体错误", async () => {
    invoke.mockResolvedValue({ ready: true });
    const w = await open();
    expect(w.findAll("option")).toHaveLength(1);
    invoke.mockRejectedValueOnce("model|模型不可用");
    await w.get(whisper).setValue();
    await flushPromises();
    expect(useSessionStore().lastError?.userHint).toBe("模型不可用");
    expect(w.get<HTMLInputElement>(apple).element.checked).toBe(true);
    expect(w.get<HTMLInputElement>(whisper).element.checked).toBe(false);
    expect(settings.asrMode).toBe("system-ondevice");
  });

  it("锁定时不允许切换或安装，不打断运行中的识别", async () => {
    const w = await open(true);
    for (const key of [apple, whisper, activate, load])
      expect(w.get(key).attributes("disabled")).toBeDefined();
    await w.get(selector).setValue("medium");
    expect(w.get(download).attributes("disabled")).toBeDefined();
    await w.get(download).trigger("click");
    expect(commands()).toEqual([]);
  });

  it("仅下载期间轮询，完成后更新可用状态，等待用户明确启用", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const w = await open();
    await vi.advanceTimersByTimeAsync(4000);
    expect(invoke).toHaveBeenCalledTimes(1);
    await w.get(selector).setValue("tiny");
    info = { ...info, downloading: true, model: "tiny", progress: { fraction: 0.45 } };
    await w.get(download).trigger("click");
    await flushPromises();
    expect(w.get('[role="status"]').text()).toContain("45%");
    expect(w.get(selector).attributes("disabled")).toBeDefined();
    info = fixture("base", "tiny");
    await vi.advanceTimersByTimeAsync(800);
    expect(w.get(activate).text()).toContain("启用 Tiny");
    expect(w.emitted("refresh")).toHaveLength(1);
    expect(commands()).toEqual([["whisper_model_download", { model: "tiny" }]]);
    expect(settings.asrMode).toBe("system-ondevice");
    expect(settings.whisperModel).toBe("base");
    invoke.mockClear();
    await vi.advanceTimersByTimeAsync(5000);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("重新打开显示正在下载的实际型号，取消失败可重试，取消后回到候选", async () => {
    info = { ...info, downloading: true, model: "medium", progress: { fraction: 0.37 } };
    const w = await open();
    expect(w.get<HTMLSelectElement>(selector).element.value).toBe("medium");
    invoke.mockRejectedValueOnce("download|取消失败");
    await w.get(download).trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toContain("取消失败");
    info = fixture("base");
    await w.get(download).trigger("click");
    await flushPromises();
    expect(commands()).toEqual([["whisper_model_cancel"], ["whisper_model_cancel"]]);
    expect(w.text()).toContain("已取消下载");
    expect(w.text()).toContain("下载模型");
  });

  it("原生取消消息用普通状态显示，切换候选不遗留别的模型提示", async () => {
    info = { ...info, model: "tiny", error: "已取消模型任务。" };
    const w = await open();
    await w.get(selector).setValue("tiny");
    expect(w.get('[role="status"]').text()).toContain("已取消");
    expect(w.find('[role="alert"]').exists()).toBe(false);
    await w.get(selector).setValue("small");
    expect(w.text()).not.toContain("已取消");
  });

  it("原生对话框取消不改变候选，导入失败可重试，导入成功只定位到文件对应型号", async () => {
    const w = await open();
    await w.get(load).trigger("click");
    await flushPromises();
    expect(w.get<HTMLSelectElement>(selector).element.value).toBe("base");
    invoke.mockRejectedValueOnce("invalid|模型文件不匹配");
    await w.get(load).trigger("click");
    await flushPromises();
    expect(w.text()).toContain("模型文件不匹配");
    info = fixture("base", "largev3turbo");
    invoke.mockResolvedValueOnce("largev3turbo");
    await w.get(load).trigger("click");
    await flushPromises();
    expect(w.get<HTMLSelectElement>(selector).element.value).toBe("largev3turbo");
    expect(w.get(activate).text()).toContain("启用 Large v3 Turbo");
    expect(w.emitted("refresh")).toHaveLength(1);
    expect(settings.whisperModel).toBe("base");
    expect(commands()).toEqual(Array(3).fill(["whisper_model_import"]));
  });

  it("回到应用时发现当前文件缺失时明确提示，保留当前选择并允许切回 Apple", async () => {
    settings.setAsrMode("whisper");
    settings.setWhisperModel("small");
    const w = await open();
    info = { ...fixture("base"), error: "verify|校验失败" };
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(w.get('[data-testid="whisper-missing"]').text()).toContain("Small");
    expect(w.get('[role="alert"]').text()).toContain("校验失败");
    expect(settings.asrMode).toBe("whisper");
    expect(w.get(apple).attributes("disabled")).toBeUndefined();
    expect(w.get(whisper).attributes("disabled")).toBeDefined();
    expect(w.emitted("refresh")).toHaveLength(1);
    expect(commands()).toEqual([]);
  });

  it("状态查询失败可手工重试，较慢的旧查询不能覆盖新结果", async () => {
    invoke.mockRejectedValueOnce("状态查询超时");
    const w = await open();
    expect(w.text()).toContain("状态查询超时");
    let release!: (v: ReturnType<typeof fixture>) => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    );
    await w.get('[data-testid="whisper-retry"]').trigger("click");
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    release(fixture());
    await flushPromises();
    expect(w.find(activate).exists()).toBe(true);
    expect(w.find(download).exists()).toBe(false);
  });
});
