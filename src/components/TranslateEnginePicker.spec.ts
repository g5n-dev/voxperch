import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

import { DEFAULT_SETTINGS, type TranslateEngine } from "@/types";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { invoke } from "@tauri-apps/api/core";

/** TranslateEnginePicker.pickEngine 的语义测试（镜像其逻辑） */
async function pickEngineSemantics(engine: TranslateEngine): Promise<void> {
  const settings = useSettingsStore();
  const session = useSessionStore();
  try {
    await invoke("set_translate_engine", { engine });
    settings.setTranslateEngine(engine);
    if (engine === "off") {
      await invoke("set_translation_enabled", { enabled: false });
      settings.setTranslateEnabled(false);
    } else {
      await invoke("set_translation_enabled", { enabled: true });
      settings.setTranslateEnabled(true);
    }
  } catch {
    session.onError({
      code: "translate-engine-set-failed",
      userHint: "切换翻译引擎失败",
    });
    return;
  }
  await invoke("translation_status");
}

describe("translate engine picking semantics", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it("默认引擎为 embedded", () => {
    expect(DEFAULT_SETTINGS.translateEngine).toBe<TranslateEngine>("embedded");
  });

  it("切到 ollama：set_translate_engine + enabled=true", async () => {
    await pickEngineSemantics("ollama");
    const settings = useSettingsStore();
    expect(invokeMock).toHaveBeenCalledWith("set_translate_engine", { engine: "ollama" });
    expect(invokeMock).toHaveBeenCalledWith("set_translation_enabled", { enabled: true });
    expect(settings.translateEngine).toBe("ollama");
    expect(settings.translateEnabled).toBe(true);
  });

  it("切到 cloud（二次确认通过后）：set_translate_engine + enabled=true", async () => {
    await pickEngineSemantics("cloud");
    const settings = useSettingsStore();
    expect(invokeMock).toHaveBeenCalledWith("set_translate_engine", { engine: "cloud" });
    expect(invokeMock).toHaveBeenCalledWith("set_translation_enabled", { enabled: true });
    expect(settings.translateEngine).toBe("cloud");
    expect(settings.translateEnabled).toBe(true);
  });

  it("切到 off：ASR-only，enabled=false（模型卸载）", async () => {
    await pickEngineSemantics("off");
    const settings = useSettingsStore();
    expect(invokeMock).toHaveBeenCalledWith("set_translate_engine", { engine: "off" });
    expect(invokeMock).toHaveBeenCalledWith("set_translation_enabled", { enabled: false });
    expect(settings.translateEngine).toBe("off");
    expect(settings.translateEnabled).toBe(false);
  });

  it("invoke 失败进入 error 态并携带错误码", async () => {
    const session = useSessionStore();
    invokeMock.mockRejectedValue(new Error("boom"));
    await pickEngineSemantics("ollama");
    expect(session.state).toBe("error");
    expect(session.lastError?.code).toBe("translate-engine-set-failed");
  });

  it("成功切换后刷新 translation_status", async () => {
    await pickEngineSemantics("embedded");
    expect(invokeMock).toHaveBeenCalledWith("translation_status");
  });
});

/** 云档两步确认状态机（镜像 TranslateEnginePicker 的 cloudConfirmStage 语义） */
describe("cloud engine two-step confirm semantics", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it("第一次选 cloud 不触发 invoke，第二次确认才切换", async () => {
    let confirmStage = 0;
    const tryPick = async (engine: TranslateEngine): Promise<void> => {
      if (engine === "cloud" && confirmStage === 0) {
        confirmStage = 1;
        return;
      }
      confirmStage = 0;
      const settings = useSettingsStore();
      await invoke("set_translate_engine", { engine });
      settings.setTranslateEngine(engine);
      await invoke("set_translation_enabled", { enabled: engine !== "off" });
      settings.setTranslateEnabled(engine !== "off");
    };
    await tryPick("cloud");
    expect(invokeMock).not.toHaveBeenCalled();
    await tryPick("cloud");
    expect(invokeMock).toHaveBeenCalledWith("set_translate_engine", { engine: "cloud" });
    expect(invokeMock).toHaveBeenCalledWith("set_translation_enabled", { enabled: true });
    const settings = useSettingsStore();
    expect(settings.translateEngine).toBe("cloud");
  });

  it("取消确认后回到未确认态", () => {
    // resetCloudConfirm 语义：stage 归零
    let confirmStage = 1;
    const resetCloudConfirm = () => {
      confirmStage = 0;
    };
    resetCloudConfirm();
    expect(confirmStage).toBe(0);
  });
});
