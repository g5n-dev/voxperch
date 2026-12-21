import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import TranslateEnginePicker from "./TranslateEnginePicker.vue";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";

enableAutoUnmount(afterEach);
const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

const setCommands = () => invokeMock.mock.calls.filter(([cmd]) => cmd === "set_translate_engine");
const local = '[data-testid="translate-engine-ollama"]';
const model = '[data-testid="ollama-model"]';
const cloud = '[data-testid="translate-engine-cloud"]';
const cloudInput = '[data-testid="cloud-model"]';
const confirm = '[data-testid="cloud-confirm-bar"]';
const probe = '[data-testid="probe-cloud"]';

let installed: string[];
let configured: boolean;
beforeEach(() => {
  setActivePinia(createPinia());
  installed = ["qwen2.5:3b", "team/Model-2.5:7b"];
  configured = true;
  invokeMock.mockReset().mockImplementation(async (command) => {
    if (command === "cloud_config")
      return { apiBase: "https://example.test", model: "gpt-4o-mini", keyConfigured: configured };
    if (command === "probe_cloud") return { available: true, sample: "你好" };
    if (command === "ollama_models") return installed;
    if (command === "translation_status") return { modelExists: true };
  });
});

async function picker() {
  const w = mount(TranslateEnginePicker);
  await flushPromises();
  return w;
}

describe("翻译引擎列表", () => {
  it("默认使用 Apple，只读取清单和配置，不自动测试云服务或更换模型", async () => {
    const w = await picker();
    expect(w.get<HTMLInputElement>('[data-testid="translate-engine-apple"]').element.checked).toBe(true);
    expect(w.get<HTMLSelectElement>(model).element.value).toBe("qwen2.5:3b");
    expect(invokeMock.mock.calls.map(([cmd]) => cmd)).toEqual(["ollama_models", "cloud_config", "translation_status"]);
  });

  it("关闭翻译同步关闭翻译开关，重新选择时恢复并刷新状态", async () => {
    const settings = useSettingsStore();
    settings.setTranslateEnabled(true);
    const w = await picker();
    await w.get('[data-testid="translate-engine-off"]').setValue();
    await flushPromises();
    expect(settings.translateEngine).toBe("off");
    expect(settings.translateEnabled).toBe(false);
    expect(invokeMock).toHaveBeenCalledWith("set_translation_enabled", { enabled: false });
    await w.get(local).setValue();
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("set_translation_enabled", { enabled: true });
    expect(settings.translateEnabled).toBe(true);
    expect(invokeMock.mock.calls.at(-1)).toEqual(["translation_status"]);
  });

  it("切换失败显示错误，单选项恢复到已生效的引擎", async () => {
    const w = await picker();
    invokeMock.mockRejectedValueOnce("busy|正在试音");
    await w.get('[data-testid="translate-engine-off"]').setValue();
    await flushPromises();
    expect(useSessionStore().lastError).toMatchObject({
      code: "translate-engine-set-failed",
      userHint: "正在试音",
    });
    expect(w.get<HTMLInputElement>('[data-testid="translate-engine-apple"]').element.checked).toBe(true);
    expect(w.get<HTMLInputElement>('[data-testid="translate-engine-off"]').element.checked).toBe(false);
  });
});

describe("Ollama 本机翻译", () => {
  it("只使用本机已有模型，激活时传入选择，激活后改选即时切换", async () => {
    const w = await picker();
    const settings = useSettingsStore();
    await w.get(model).setValue(installed[1]);
    expect(setCommands()).toEqual([]);
    await w.get(local).setValue();
    await flushPromises();
    expect(settings.translateEngine).toBe("ollama");
    expect(settings.ollamaModel).toBe(installed[1]);
    await w.get(model).setValue(installed[0]);
    await flushPromises();
    expect(settings.ollamaModel).toBe(installed[0]);
    expect(setCommands()).toEqual([
      ["set_translate_engine", { engine: "ollama", model: installed[1] }],
      ["set_translate_engine", { engine: "ollama", model: installed[0] }],
    ]);
  });

  it("优先使用已保存的偏好，刷新后模型缺失不自动改成其他模型", async () => {
    const settings = useSettingsStore();
    settings.setOllamaModel(installed[1]);
    const w = await picker();
    expect(w.get<HTMLSelectElement>(model).element.value).toBe(installed[1]);
    installed = ["qwen2.5:3b"];
    await w.get('[data-testid="ollama-refresh"]').trigger("click");
    await flushPromises();
    expect(w.text()).toContain("未找到 team/Model-2.5:7b");
    expect(w.get<HTMLInputElement>(local).element.disabled).toBe(true);
    expect(settings.ollamaModel).toBe("team/Model-2.5:7b");
    expect(setCommands()).toEqual([]);
  });

  it("未安装默认模型时仍可以选择其他已安装模型", async () => {
    installed = ["other:latest"];
    const w = await picker();
    expect(w.get<HTMLInputElement>(local).element.disabled).toBe(true);
    await w.get(model).setValue("other:latest");
    await w.get(local).setValue();
    await flushPromises();
    expect(useSettingsStore().ollamaModel).toBe("other:latest");
  });

  it("没有模型与服务不可用分别提示，可重试且不会触发下载", async () => {
    installed = [];
    const w = await picker();
    expect(w.text()).toContain("暂无本机模型");
    expect(w.find(model).exists()).toBe(false);
    invokeMock.mockRejectedValueOnce("unreachable");
    await w.get('[data-testid="ollama-refresh"]').trigger("click");
    await flushPromises();
    expect(w.text()).toContain("启动服务后刷新");
    installed = ["qwen2.5:3b"];
    await w.get('[data-testid="ollama-refresh"]').trigger("click");
    await flushPromises();
    expect(w.get<HTMLInputElement>(local).element.disabled).toBe(false);
    expect(invokeMock.mock.calls.every(([cmd]) => ["translation_status", "cloud_config", "ollama_models"].includes(cmd))).toBe(true);
  });

  it("本机模型切换失败保留旧模型与原有偏好", async () => {
    const settings = useSettingsStore();
    settings.setTranslateEngine("ollama");
    const w = await picker();
    invokeMock.mockRejectedValueOnce("not-installed|模型已移除");
    await w.get(model).setValue(installed[1]);
    await flushPromises();
    expect(w.get<HTMLSelectElement>(model).element.value).toBe(installed[0]);
    expect(settings.ollamaModel).toBe(installed[0]);
    expect(useSessionStore().lastError?.userHint).toBe("模型已移除");
  });
});

describe("云端字幕文本翻译", () => {
  it("只有确认开启才会切换，重复点击单选项不代替确认", async () => {
    const w = await picker();
    await w.get(cloud).trigger("click");
    await w.get(cloud).trigger("click");
    expect(w.get(confirm).text()).toContain("https://example.test");
    expect(w.get(confirm).text()).toContain("音频留在本机");
    expect(w.get(confirm).text()).toContain("gpt-4o-mini");
    expect(useSettingsStore().translateEngine).toBe("apple");
    expect(setCommands()).toEqual([]);
    await w.get(".accept-cloud").trigger("click");
    await flushPromises();
    expect(setCommands()).toEqual([["set_translate_engine", { engine: "cloud", model: "gpt-4o-mini" }]]);
    expect(useSettingsStore().translateEngine).toBe("cloud");
    expect(w.find(confirm).exists()).toBe(false);
  });

  it("编辑模型会撤销旧确认，取消不改变引擎，也不修改地址或凭据", async () => {
    const w = await picker();
    await w.get(cloud).trigger("click");
    await w.get(cloudInput).setValue("provider/chat:8b");
    expect(w.find(confirm).exists()).toBe(false);
    await w.get(cloud).trigger("click");
    expect(w.get(confirm).text()).toContain("provider/chat:8b");
    await w.get(confirm).get("button").trigger("click");
    expect(w.find(confirm).exists()).toBe(false);
    expect(setCommands()).toEqual([]);
    expect(useSettingsStore().cloudModel).toBe("gpt-4o-mini");
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "cloud_config")).toEqual([["cloud_config"]]);
  });

  it("已使用云翻译时更换模型也需确认，成功后保存新模型", async () => {
    const settings = useSettingsStore();
    settings.setTranslateEngine("cloud");
    settings.setCloudModel("custom-v1");
    const w = await picker();
    expect(w.get<HTMLInputElement>(cloudInput).element.value).toBe("custom-v1");
    await w.get(cloudInput).setValue("  provider/next_v2  ");
    await w.get('[data-testid="apply-cloud-model"]').trigger("click");
    expect(setCommands()).toEqual([]);
    await w.get(".accept-cloud").trigger("click");
    await flushPromises();
    expect(setCommands()).toEqual([["set_translate_engine", { engine: "cloud", model: "provider/next_v2" }]]);
    expect(settings.cloudModel).toBe("provider/next_v2");
  });

  it("未配置密钥时禁止启用、探测或更新模型", async () => {
    configured = false;
    const w = await picker();
    expect(w.get<HTMLInputElement>(cloud).element.disabled).toBe(true);
    expect(w.find(probe).exists()).toBe(false);
    expect(w.find(cloudInput).exists()).toBe(false);
    expect(setCommands()).toEqual([]);
  });

  it("拒绝 URL、空白、超长和异常路径，不允许验证或启用", async () => {
    const w = await picker();
    for (const value of [" ", "https://example.test", "a b", "a".repeat(129), "../../foo", "model:"]) {
      await w.get(cloudInput).setValue(value);
      expect(w.get<HTMLInputElement>(cloud).element.disabled).toBe(true);
      expect(w.get<HTMLButtonElement>(probe).element.disabled).toBe(true);
      expect(w.get(cloudInput).attributes("aria-invalid")).toBe("true");
    }
  });

  it("测试连接只传草稿模型名称，保留当前引擎、偏好和会话状态", async () => {
    const w = await picker();
    await w.get(cloudInput).setValue("new-model");
    await w.get(probe).trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("probe_cloud", { model: "new-model" });
    expect(w.get('[role="status"]').text()).toContain("连接成功");
    expect(useSessionStore().lastError).toBeNull();
    expect(useSettingsStore().translateEngine).toBe("apple");
    expect(useSettingsStore().cloudModel).toBe("gpt-4o-mini");
    expect(setCommands()).toEqual([]);
  });
});
