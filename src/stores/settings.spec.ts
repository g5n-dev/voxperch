import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

import { DEFAULT_SETTINGS } from "@/types";
import { useSettingsStore } from "@/stores/settings";

/**
 * T05 settings store 语义测试：displayMode 三档 / fontSize 钳制 /
 * 快照合并回退（脏数据防护）。
 * init 走 localStorage 降级路径（vitest 无 Tauri IPC）。
 */

describe("settings store (T05)", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    window.localStorage.clear();
    vi.restoreAllMocks();
  });

  it("默认显示模式 bilingual（PRD US-4 默认双语）", () => {
    const settings = useSettingsStore();
    expect(settings.displayMode).toBe("bilingual");
    expect(DEFAULT_SETTINGS.displayMode).toBe("bilingual");
  });

  it("setDisplayMode 三档切换", () => {
    const settings = useSettingsStore();
    settings.setDisplayMode("source");
    expect(settings.displayMode).toBe("source");
    settings.setDisplayMode("translation");
    expect(settings.displayMode).toBe("translation");
    settings.setDisplayMode("bilingual");
    expect(settings.displayMode).toBe("bilingual");
  });

  it("setFontSize 更新设置（组件滑块输入路径）", () => {
    const settings = useSettingsStore();
    settings.setFontSize(36);
    expect(settings.fontSize).toBe(36);
  });

  it("init 从 localStorage 恢复持久化设置（降级路径）", async () => {
    const settings = useSettingsStore();
    settings.setDisplayMode("translation");
    settings.setFontSize(34);
    await settings.init(); // 触发 persist 已由 watch 完成；init 读回
    const raw = window.localStorage.getItem("settings.json:settings");
    expect(raw).toBeTruthy();
    const parsed = JSON.parse(raw!);
    expect(parsed.displayMode).toBe("translation");
    expect(parsed.fontSize).toBe(34);
  });

  it("脏快照非法值回退默认（displayMode 未知 / fontSize NaN）", async () => {
    window.localStorage.setItem(
      "settings.json:settings",
      JSON.stringify({ ...DEFAULT_SETTINGS, displayMode: "weird", fontSize: 999 }),
    );
    const settings = useSettingsStore();
    await settings.init();
    expect(settings.displayMode).toBe("bilingual");
    expect(settings.fontSize).toBe(48); // 999 钳到上限
  });

  it("fontSize 下限钳制 16", async () => {
    window.localStorage.setItem(
      "settings.json:settings",
      JSON.stringify({ ...DEFAULT_SETTINGS, fontSize: 4 }),
    );
    const settings = useSettingsStore();
    await settings.init();
    expect(settings.fontSize).toBe(16);
  });

  it.each([
    [{ translateEngine: "embedded" }, "apple"],
    [{ translateEngine: "embedded", version: 1 }, "embedded"],
    [{ translateEngine: "ollama" }, "ollama"],
  ])("恢复翻译引擎 %o → %s", async (stored, expected) => {
    window.localStorage.setItem("settings.json:settings", JSON.stringify(stored));
    const settings = useSettingsStore();
    await settings.init();
    expect(settings.translateEngine).toBe(expected);
  });
});
