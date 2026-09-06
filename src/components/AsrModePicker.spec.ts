import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

import { DEFAULT_SETTINGS, type AsrMode } from "@/types";
import { useSettingsStore } from "@/stores/settings";
import { useSessionStore } from "@/stores/session";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

/** AsrModePicker.pickLocale 的语义测试（镜像其逻辑） */
async function pickLocaleSemantics(locale: string, current: string): Promise<void> {
  if (locale === current) return;
  try {
    await invokeMock("set_asr_language", { locale });
  } catch {
    const session = useSessionStore();
    session.onError({ code: "asr-locale-set-failed", userHint: "切换语言失败" });
  }
}

describe("asr mode picker semantics", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it("默认识别模式 system-auto（types 与 Rust AsrMode 对齐）", () => {
    expect(DEFAULT_SETTINGS.asrMode).toBe<AsrMode>("system-auto");
  });

  it("setAsrMode 更新设置", () => {
    const settings = useSettingsStore();
    expect(settings.asrMode).toBe("system-auto");
    settings.setAsrMode("system-ondevice");
    expect(settings.asrMode).toBe("system-ondevice");
  });

  it("pickLocale 触发 set_asr_language（语言不同）", async () => {
    await pickLocaleSemantics("en-US", "zh-CN");
    expect(invokeMock).toHaveBeenCalledWith("set_asr_language", { locale: "en-US" });
  });

  it("pickLocale 同语言不触发 invoke", async () => {
    await pickLocaleSemantics("zh-CN", "zh-CN");
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("set_asr_language 失败进入 error 态", async () => {
    invokeMock.mockRejectedValue(new Error("boom"));
    await pickLocaleSemantics("ja-JP", "zh-CN");
    const session = useSessionStore();
    expect(session.state).toBe("error");
    expect(session.lastError?.code).toBe("asr-locale-set-failed");
  });
});
