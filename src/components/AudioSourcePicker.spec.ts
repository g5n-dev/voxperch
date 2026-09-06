import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

import { DEFAULT_SETTINGS, type AudioSourceKind } from "@/types";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { invoke } from "@tauri-apps/api/core";

/** AudioSourcePicker.pick 的语义测试（镜像其逻辑：store 更新 + 条件 invoke） */
async function pickSemantics(kind: AudioSourceKind): Promise<void> {
  const settings = useSettingsStore();
  const session = useSessionStore();
  if (settings.audioSource === kind) return;
  settings.setAudioSource(kind);
  if (session.state === "running" || session.state === "starting") {
    try {
      await invoke("set_audio_source", { source: kind });
    } catch {
      session.onError({
        code: "audio-source-switch-failed",
        userHint: "切换音频源失败",
      });
    }
  }
}

describe("audio source picking semantics", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it("默认音频源为 system", () => {
    expect(DEFAULT_SETTINGS.audioSource).toBe<AudioSourceKind>("system");
  });

  it("setAudioSource 更新设置", () => {
    const settings = useSettingsStore();
    expect(settings.audioSource).toBe("system");
    settings.setAudioSource("mic");
    expect(settings.audioSource).toBe("mic");
  });

  it("session 非运行态：切源不触发 invoke（下次启动生效）", async () => {
    const session = useSessionStore();
    session.setState("idle");
    await pickSemantics("mic");
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("session running 态：切源触发 set_audio_source", async () => {
    const session = useSessionStore();
    session.setState("running");
    await pickSemantics("mic");
    expect(invokeMock).toHaveBeenCalledWith("set_audio_source", { source: "mic" });
  });

  it("invoke 失败进入 error 态并携带错误码", async () => {
    const session = useSessionStore();
    session.setState("running");
    invokeMock.mockRejectedValue(new Error("boom"));
    await pickSemantics("mic");
    expect(session.state).toBe("error");
    expect(session.lastError?.code).toBe("audio-source-switch-failed");
  });
});
