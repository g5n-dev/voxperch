import { afterEach, expect, it, vi } from "vitest";
import { createPinia } from "pinia";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";

enableAutoUnmount(afterEach);
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

it.each(["Windows", "Android"])("%s 引擎设置只提供麦克风入口，主动点击只打开设置", async (platform) => {
  vi.resetModules();
  vi.stubEnv("VITE_PORTABLE", "1");
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(platform);
  window.localStorage.clear();
  window.localStorage.setItem(
    "settings.json:settings",
    JSON.stringify({
      version: 2,
      sceneMode: "forest",
      sourceLocale: "zh-CN",
      captionStyle: "amber",
      captionLettering: { amber: { color: "#8df3d2" } },
      audioSource: "system",
    }),
  );
  vi.stubGlobal("__vpNativeMessage", undefined);
  const calls: { id: number; method: string; kind?: string }[] = [];
  vi.stubGlobal("VoxPerchNative", {
    postMessage(text: string) {
      const request = JSON.parse(text);
      calls.push(request);
      const info = {
        speech: "ready",
        translation: "ready",
        systemAudio: platform === "Windows",
        speechEngine: "ASR",
        translationEngine: "MT",
      };
      window.__vpNativeMessage!({ id: request.id, result: request.method === "status" ? info : true });
    },
  });
  const { default: SettingsView } = await import("./SettingsView.vue");
  const w = mount(SettingsView, { global: { plugins: [createPinia()] } });
  await flushPromises();
  expect(w.get(".current").text()).toBe("林子里传来几声鸟鸣。");
  expect(w.get(".current").classes()).toContain("style-amber");
  expect(w.get(".current").attributes("style")).toContain("#8df3d2");
  expect(w.get(".source-summary").text()).toContain(platform === "Android" ? "麦克风" : "系统声音");
  await w.get('[aria-label="引擎设置"]').trigger("click");
  await flushPromises();
  const engine = w.get(".engine-host");
  expect(engine.find('[data-testid="permission-system"]').exists()).toBe(false);
  expect(engine.find('[data-testid="permission-speech"]').exists()).toBe(false);
  expect(calls.some(({ method }) => method !== "status")).toBe(false);
  calls.length = 0;
  await engine.get('[data-testid="permission-mic"]').trigger("click");
  await flushPromises();
  expect(calls).toEqual([{ id: expect.any(Number), method: "openPermissionGuide", kind: "mic" }]);
});
