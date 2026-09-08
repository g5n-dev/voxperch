import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

const listenMock = vi.fn().mockResolvedValue(() => {});

// T04: AsrModePicker onMounted 会 listen whisper-model-progress 事件
vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: unknown[]) => listenMock(...args),
}));

import { mount } from "@vue/test-utils";

import SettingsView from "@/views/SettingsView.vue";

/**
 * T05 SettingsView 完整面板冒烟：显示模式三档/字号/历史区块挂载渲染。
 * （invoke 全 mock——Rust 侧行为由 Rust 单测覆盖）
 */
describe("SettingsView T05 sections", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    invokeMock.mockResolvedValue({ available: true, entries: [], total: 0 });
    window.localStorage.clear();
  });

  it("渲染显示区块：三档按钮 + 字号滑块", async () => {
    const w = mount(SettingsView);
    await new Promise((r) => setTimeout(r, 0));
    expect(w.find('[data-testid="display-mode-source"]').exists()).toBe(true);
    expect(w.find('[data-testid="display-mode-translation"]').exists()).toBe(true);
    expect(w.find('[data-testid="display-mode-bilingual"]').exists()).toBe(true);
    expect(w.find('[data-testid="display-mode-bilingual"]').attributes("data-active")).toBe("true");
    expect(w.find('[data-testid="font-size-slider"]').exists()).toBe(true);
    expect(w.find('[data-testid="font-size-value"]').text()).toContain("28px");
  });

  it("切换显示模式即时更新 active 态 + 持久化", async () => {
    const w = mount(SettingsView);
    await new Promise((r) => setTimeout(r, 0));
    await w.find('[data-testid="display-mode-source"]').trigger("click");
    expect(w.find('[data-testid="display-mode-source"]').attributes("data-active")).toBe("true");
    expect(w.find('[data-testid="display-mode-bilingual"]').attributes("data-active")).toBe("false");
    const raw = window.localStorage.getItem("settings.json:settings");
    expect(raw && JSON.parse(raw).displayMode).toBe("source");
  });

  it("字号滑块变更即时更新显示值", async () => {
    const w = mount(SettingsView);
    await new Promise((r) => setTimeout(r, 0));
    const slider = w.find('[data-testid="font-size-slider"]');
    await slider.setValue("36");
    expect(w.find('[data-testid="font-size-value"]').text()).toContain("36px");
  });

  it("历史区块挂载（HistoryPanel 拉取 history_recent）", async () => {
    mount(SettingsView);
    await new Promise((r) => setTimeout(r, 0));
    expect(invokeMock).toHaveBeenCalledWith("history_recent", { limit: 200 });
  });
});
