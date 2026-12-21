import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import SettingsView from "./SettingsView.vue";
import OverlayView from "./OverlayView.vue";

const invoke = vi.fn();
const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (key: string, cb: (event: { payload: unknown }) => void) => {
    if (!listeners.has(key)) listeners.set(key, new Set());
    listeners.get(key)!.add(cb);
    return () => listeners.get(key)?.delete(cb);
  },
}));
function emit(key: string, payload: unknown) {
  listeners.get(key)?.forEach((cb) => cb({ payload }));
}
enableAutoUnmount(afterEach);
let running = false;
let installed = true;
let usesAnalyzer = true;
let authStatus: "notDetermined" | "denied" = "notDetermined";
let available = true;
let failure = "";
const capture = '[data-testid="capture-toggle"]';

beforeEach(() => {
  setActivePinia(createPinia());
  window.localStorage.clear();
  listeners.clear();
  running = false;
  authStatus = "notDetermined";
  installed = available = usesAnalyzer = true;
  failure = "";
  invoke.mockReset().mockImplementation(async (command, args) => {
    switch (command) {
      case "capture_status":
        return { running, uptimeSecs: 10, outputDevice: "Test output" };
      case "asr_status":
        return {
          locale: args.locale,
          localeOnDevice: available,
          usesAnalyzer,
          authStatus,
        };
      case "apple_translation_status":
        return installed ? "installed" : "supported";
      case "prepare_apple_translation":
        installed = true;
        break;
      case "start_capture":
        if (failure) throw failure;
        running = true;
        emit("capture-changed", true);
        return args.config.testOnly ? "test-1" : null;
      case "stop_capture":
        running = false;
        emit("capture-changed", false);
        break;
      case "history_recent":
        return { available: true, entries: [], total: 0 };
      default:
        return {};
    }
  });
});
async function open() {
  const wrapper = mount(SettingsView, { global: { plugins: [createPinia()] } });
  await flushPromises();
  return wrapper;
}

describe("实时字幕控制台", () => {
  it("切换显示模式和字号，保存预览设置", async () => {
    const w = await open();
    expect(w.get('[data-testid="display-mode-bilingual"]').attributes("data-active")).toBe("true");
    expect(w.get('[data-testid="font-size-value"]').text()).toBe("28px");
    await w.get('[data-testid="display-mode-source"]').trigger("click");
    await w.get('[data-testid="font-size-slider"]').setValue("36");
    expect(w.get('[data-testid="display-mode-source"]').attributes("data-active")).toBe("true");
    expect(w.get('[data-testid="font-size-value"]').text()).toBe("36px");
    expect(JSON.parse(localStorage.getItem("settings.json:settings")!)).toMatchObject({
      displayMode: "source",
      fontSize: 36,
    });
  });

  it("电平只刷新按钮和仪表，主界面不随音量重复更新", async () => {
    let renders = 0;
    const w = mount(SettingsView, {
      global: {
        plugins: [createPinia()],
        mixins: [
          {
            updated() {
              if (this.$el?.dataset?.testid === "settings-root") renders++;
            },
          },
        ],
      },
    });
    await flushPromises();
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(w.get(capture).text()).toBe("停止字幕");
    emit("subtitle-line", { id: "level-test", sourceText: "音量测试" });
    emit("audio-level", { level: 0.1 });
    await flushPromises();
    const before = renders;
    const initial = w.get(capture).attributes("style");
    for (let i = 1; i <= 8; i++) {
      emit("audio-level", { level: 0.005 * i });
      await flushPromises();
    }
    expect(w.text()).toContain("-28 dBFS");
    expect(w.get(capture).attributes("style")).not.toBe(initial);
    expect(renders).toBe(before);
    emit("subtitle-line", { id: "level-test2", sourceText: "新字幕" });
    await flushPromises();
    expect(renders).toBeGreaterThan(before);
  });

  it("只有关心原声语言时才枚举列表，重复聚焦合并同一轮资源查询", async () => {
    const w = await open();
    expect(invoke.mock.calls.filter(([k]) => k === "asr_locales")).toHaveLength(0);
    const source = w.get('[data-testid="source-locale"]');
    await source.trigger("pointerenter");
    await source.trigger("focus");
    expect(invoke.mock.calls.filter(([k]) => k === "asr_locales")).toHaveLength(1);
    invoke.mockClear();
    window.dispatchEvent(new Event("focus"));
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(invoke.mock.calls.filter(([k]) => k === "asr_status")).toHaveLength(1);
    expect(invoke.mock.calls.filter(([k]) => k === "apple_translation_status")).toHaveLength(1);
    expect(invoke.mock.calls.filter(([k]) => k === "asr_locales")).toHaveLength(0);
  });

  it("本地秒表随收音启停，五秒校时，停止后不轮询", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "performance"] });
    try {
      const w = await open();
      await w.get(capture).trigger("click");
      await flushPromises();
      invoke.mockClear();
      await vi.advanceTimersByTimeAsync(4000);
      expect(w.get(".stage-status .digits").text()).toBe("00:00:14");
      expect(invoke).not.toHaveBeenCalledWith("capture_status");
      await vi.advanceTimersByTimeAsync(1000);
      expect(invoke.mock.calls.filter(([k]) => k === "capture_status")).toHaveLength(1);
      emit("capture-changed", false);
      await vi.advanceTimersByTimeAsync(10000);
      expect(invoke.mock.calls.filter(([k]) => k === "capture_status")).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });
  it("打开历史时才加载记录", async () => {
    const w = await open();
    expect(invoke).not.toHaveBeenCalledWith("history_recent", { limit: 200 });
    await w.get('[aria-label="字幕历史"]').trigger("click");
    expect(invoke).toHaveBeenCalledWith("history_recent", { limit: 200 });
  });

  it("为当前语言组合准备 Apple 翻译语言包", async () => {
    installed = false;
    const w = await open();
    await w.get('[data-testid="source-locale"]').setValue("ja-JP");
    await w.get('[data-testid="target-lang"]').setValue("en");
    await flushPromises();
    await w.get('[data-testid="apple-translation-prepare"]').trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("prepare_apple_translation", {
      sourceLang: "ja-JP",
      targetLang: "en",
    });
    expect(w.get('[data-testid="apple-translation-status"]').text()).toContain("语言包已就绪");
  });

  it("旧配置迁移、切回系统音源后一次提交全部参数，防止重复启动", async () => {
    localStorage.setItem(
      "settings.json:settings",
      JSON.stringify({ audioSource: "mic", sourceLocale: "ja-JP", asrMode: "system-auto", version: 1 }),
    );
    const w = await open();
    await w.get('[data-testid="audio-source-system"]').trigger("click");
    await Promise.all([w.get(capture).trigger("click"), w.get(capture).trigger("click")]);
    await flushPromises();
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "start_capture")).toEqual([
      [
        "start_capture",
        {
          config: {
            audioSource: "system",
            asrMode: "system-ondevice",
            sourceLocale: "ja-JP",
            translateEnabled: true,
            translateEngine: "apple",
            targetLang: "zh",
          },
        },
      ],
    ]);
    expect(invoke).not.toHaveBeenCalledWith("request_speech_authorization");
    expect(invoke).not.toHaveBeenCalledWith("probe_ollama");
    expect(w.text()).toContain("Test output");
  });

  it("不支持的语言不会开启录音", async () => {
    available = false;
    const w = await open();
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(invoke.mock.calls.some(([cmd]) => cmd === "start_capture")).toBe(false);
    expect(w.get('[role="alert"]').text()).toContain("没有可用的本机识别资源");
  });

  it("启动失败时保留具体原因，可再次启动", async () => {
    failure = "audio-device-start-failed|需要系统音频录制权限";
    const w = await open();
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toContain("需要系统音频录制权限");
    expect(w.get(capture).text()).toBe("开始字幕");
    failure = "";
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(w.get(capture).text()).toBe("停止字幕");
  });

  it("独立窗口能同步运行状态、实时声音、定稿和译文，停止清屏", async () => {
    const w = await open();
    const overlay = mount(OverlayView, { global: { plugins: [createPinia()] } });
    await flushPromises();
    await w.get(capture).trigger("click");
    await flushPromises();
    emit("audio-level", { level: 0.1 });
    emit("subtitle-partial", { text: "Are you" });
    await flushPromises();
    expect(w.text()).toContain("-20 dBFS");
    expect(overlay.text()).toContain("Are you");
    emit("subtitle-line", { id: "abc", sourceText: "Are you ready?" });
    emit("subtitle-updated", { id: "abc", translatedText: "准备好了吗？" });
    await flushPromises();
    for (const view of [w, overlay]) {
      expect(view.text()).toContain("Are you ready?");
      expect(view.text()).toContain("准备好了吗？");
    }
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(overlay.text()).not.toContain("准备好了吗？");
    expect(w.text()).not.toContain("-20 dBFS");
  });

  it("试音只走系统声音，结果保留在主窗并按试音 ID 停止", async () => {
    const w = await open();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await w.get('[data-testid="voice-test"]').trigger("click");
      await flushPromises();
      expect(invoke).toHaveBeenCalledWith("start_capture", {
        config: expect.objectContaining({ testOnly: true, audioSource: "system", translateEngine: "apple" }),
      });
      expect(invoke).toHaveBeenCalledWith("play_test_voice", { testId: "test-1" });
      emit("audio-level", { level: 0.2 });
      emit("subtitle-line", { id: "one", sourceText: "Welcome." });
      emit("subtitle-updated", { id: "one", translatedText: "欢迎。" });
      await vi.advanceTimersByTimeAsync(3100);
      await flushPromises();
      expect(invoke).toHaveBeenCalledWith("stop_capture", { testId: "test-1" });
      expect(w.get('[data-testid="preview"]').text()).toContain("欢迎。");
      expect(w.text()).toContain("试音结果");
      expect(w.get(capture).text()).toBe("开始字幕");
    } finally {
      vi.useRealTimers();
    }
  });

  it("字幕样式与自动隐藏秒数一起保存", async () => {
    const w = await open();
    await w.get('[data-testid="style-toggle"]').trigger("click");
    await w.get('[data-testid="theme-solid"]').trigger("click");
    await w.get('[aria-label="自动隐藏时间"]').setValue("8");
    expect(w.get('[data-testid="overlay-lines"]').classes()).toContain("solid");
    expect(JSON.parse(localStorage.getItem("settings.json:settings")!)).toMatchObject({
      captionStyle: "solid",
      fadeSeconds: 8,
    });
  });
});

describe("macOS 权限引导", () => {
  const source = '[aria-label="切换声音来源"]';
  const settings = '[aria-label="引擎设置"]';
  const button = (kind: string) => `[data-testid="permission-${kind}"]`;
  const guides = () => invoke.mock.calls.filter(([cmd]) => cmd === "open_permission_guide");
  async function follow(w: Awaited<ReturnType<typeof open>>, container: string, kind: string) {
    invoke.mockClear();
    await w.get(container + " " + button(kind)).trigger("click");
    await flushPromises();
    // A guide opens a settings page only. No capture, authorization or calendar write.
    expect(invoke.mock.calls).toEqual([["open_permission_guide", { kind }]]);
  }

  it("声音来源菜单仅显示当前音源的入口，切换不会自动跳转", async () => {
    const w = await open();
    await w.get(source).trigger("click");
    const sheet = w.get(".source-sheet");
    expect(sheet.find(button("mic")).exists()).toBe(false);
    expect(guides()).toEqual([]);
    await follow(w, ".source-sheet", "system");
    invoke.mockClear();
    await sheet.get('[data-testid="audio-source-mic"]').trigger("click");
    await flushPromises();
    expect(sheet.find(button("system")).exists()).toBe(false);
    expect(guides()).toEqual([]);
    await follow(w, ".source-sheet", "mic");
  });

  it.each(["audio-device-start-failed", "audio-tap-create-failed", "system-audio-silent"])(
    "%s 显示系统声音入口，保留原提示并等待用户点击",
    async (code) => {
      const w = await open();
      const userHint = "请检查系统音频录制权限";
      if (code === "audio-device-start-failed") {
        failure = code + "|" + userHint;
        await w.get(capture).trigger("click");
      } else emit("error", { code, userHint });
      await flushPromises();
      expect(w.get(".message").text()).toContain(userHint);
      expect(guides()).toEqual([]);
      await follow(w, ".message", "system");
    },
  );

  it("无关的翻译故障不显示录音权限入口", async () => {
    const w = await open();
    emit("error", { code: "translate-degraded", userHint: "翻译暂时不可用" });
    await flushPromises();
    expect(w.get(".message").find('[data-testid^="permission-"]').exists()).toBe(false);
    expect(guides()).toEqual([]);
  });

  it("麦克风热切换被拒后保持原会话，错误引导打开麦克风页", async () => {
    const w = await open();
    await w.get(capture).trigger("click");
    await flushPromises();
    await w.get(source).trigger("click");
    invoke.mockRejectedValueOnce("mic-access|无法访问麦克风");
    await w.get('[data-testid="audio-source-mic"]').trigger("click");
    await flushPromises();
    expect(w.get(capture).text()).toBe("停止字幕");
    expect(w.get('[data-testid="audio-source-system"]').attributes("aria-pressed")).toBe("true");
    await follow(w, ".message", "mic");
  });

  it("日历被拒后给出引导，返回后只刷新状态，不恢复自动写入", async () => {
    const base = invoke.getMockImplementation()!;
    let authorized = false;
    invoke.mockImplementation(async (command, args) => {
      if (command === "calendar_status") return { authorized, denied: !authorized, hint: "请开启日历" };
      if (command === "authorize_calendar") throw "请开启日历";
      return base(command, args);
    });
    const w = await open();
    await w.get('[aria-label="会议纪要"]').trigger("click");
    await flushPromises();
    const auto = w.findAll('[role="switch"]').find((b) => b.text().includes("自动建日程"))!;
    await auto.trigger("click");
    await w.get(".alert .primary").trigger("click");
    await flushPromises();
    expect(auto.attributes("aria-checked")).toBe("false");
    await follow(w, ".warning", "calendar");
    authorized = true;
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(auto.attributes("aria-checked")).toBe("false");
    expect(w.find(".warning").exists()).toBe(false);
    expect(
      invoke.mock.calls.some(([cmd]) => ["authorize_calendar", "create_calendar_event"].includes(cmd)),
    ).toBe(false);
  });

  it("无法跳到设置时在入口旁给出手动路径", async () => {
    const w = await open();
    await w.get(source).trigger("click");
    invoke.mockRejectedValueOnce("无法打开设置");
    await follow(w, ".source-sheet", "system");
    expect(w.get(".source-sheet").text()).toContain("隐私与安全性");
  });

  it.each([
    ["旧版语音识别", false, "system-ondevice", true],
    ["SpeechAnalyzer", true, "system-ondevice", false],
    ["Whisper", false, "whisper", false],
  ] as const)("引擎设置仅在旧版识别需要权限时提供语音入口（%s）", async (_, analyzer, asrMode, speech) => {
    usesAnalyzer = analyzer;
    authStatus = "denied";
    localStorage.setItem("settings.json:settings", JSON.stringify({ version: 2, asrMode }));
    const w = await open();
    await w.get(settings).trigger("click");
    await flushPromises();
    const engine = w.get(".engine-host");
    expect(engine.find(button("system")).exists()).toBe(true);
    expect(engine.find(button("mic")).exists()).toBe(true);
    expect(engine.find(button("speech")).exists()).toBe(speech);
    expect(guides()).toEqual([]);
    if (speech) await follow(w, ".engine-host", "speech");
  });
});

describe("主窗口与桌面字幕", () => {
  it("展示当前示例，开始后仅保留真实转写", async () => {
    const w = await open();
    expect(w.get(".current").text()).toContain("光点跟着你的声音起伏。");
    await w.get(capture).trigger("click");
    await flushPromises();
    const preview = w.get('[data-testid="preview"]');
    expect(preview.text()).not.toContain("光点");
    emit("subtitle-line", { id: "first", sourceText: "First line" });
    emit("subtitle-line", { id: "second", sourceText: "Current line" });
    emit("subtitle-updated", { id: "first", translatedText: "第一行" });
    await flushPromises();
    expect(preview.text()).toContain("第一行");
    expect(w.get(".current").text()).toBe("Current line");
    await w.get('[title="只看字幕"]').trigger("click");
    expect(w.classes()).toContain("focus");
    expect(w.get(".current").text()).toBe("Current line");
  });
  it("同语种不重复，进入历史页仍可停止收音", async () => {
    const w = await open();
    await w.get('[data-testid="source-locale"]').setValue("zh-CN");
    await flushPromises();
    expect(w.get(".current").text()).toBe("光点跟着你的声音起伏。");
    expect(w.get('[data-testid="display-mode-bilingual"]').attributes("disabled")).toBeDefined();
    await w.get(capture).trigger("click");
    await flushPromises();
    await w.get('[aria-label="字幕历史"]').trigger("click");
    expect(w.find('[data-testid="settings-history"]').exists()).toBe(true);
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("stop_capture");
  });
  it("空格切换收音，展开菜单或按住空格不会重复启动", async () => {
    const w = await open();
    const space = (repeat = false) =>
      window.dispatchEvent(new KeyboardEvent("keydown", { code: "Space", repeat }));
    await w.get('[data-testid="style-toggle"]').trigger("click");
    space();
    await w.trigger("keydown.esc");
    space(true);
    expect(invoke.mock.calls.some(([cmd]) => cmd === "start_capture")).toBe(false);
    space();
    await flushPromises();
    expect(w.get(capture).text()).toBe("停止字幕");
    space();
    await flushPromises();
    expect(w.get(capture).text()).toBe("开始字幕");
  });
});

describe("字幕与纪要联动", () => {
  it("暂停保留字幕，继续后仅停止时整理一次，默认不访问日历写入", async () => {
    const w = await open();
    const click = async (key: string) => {
      await w.get('[data-testid="' + key + '"]').trigger("click");
      await flushPromises();
    };
    await click("capture-toggle");
    const ts = new Date().toISOString();
    emit("subtitle-line", { id: "1", ts, sourceText: "最终决定先开放内部测试。" });
    await click("pause-toggle");
    expect(w.get('[data-testid="preview"]').text()).toContain("内部测试");
    expect(w.get('[data-testid="pause-toggle"]').attributes("title")).toBe("继续字幕");
    expect(window.localStorage.getItem("live.notes.1")).toBeNull();
    await click("pause-toggle");
    emit("subtitle-line", { id: "2", ts, sourceText: "我们确定明天下午三点召开产品评审会。" });
    emit("subtitle-line", { id: "3", ts, sourceText: "小林负责准备交互稿。" });
    await click("capture-toggle");
    const rows = JSON.parse(window.localStorage.getItem("live.notes.1") || "[]");
    expect(rows).toHaveLength(1);
    expect(rows[0].count).toBe(3);
    await click("notes-toggle");
    expect(w.get('[data-testid="notes-panel"]').text()).toContain("小林负责");
    expect((w.get('[aria-label="开始时间"]').element as HTMLInputElement).value).toBe("15:00");
    expect(invoke.mock.calls.map(([c]) => c)).not.toContain("authorize_calendar");
    expect(invoke.mock.calls.map(([c]) => c)).not.toContain("create_calendar_event");
  });
  it("示例可反复体验，预览不会保存或调用写入权限", async () => {
    const w = await open();
    await w.get('[data-testid="notes-toggle"]').trigger("click");
    await flushPromises();
    await w.get('[data-testid="example"]').trigger("click");
    await flushPromises();
    expect(w.text()).toContain("仅预览");
    expect(window.localStorage.getItem("live.notes.1")).toBeNull();
    expect(invoke.mock.calls.map(([c]) => c)).not.toContain("authorize_calendar");
  });
});

describe("交互声场与随听笔记", () => {
  it("演示可标记并回看日程，全程不触发收音、历史或日历授权", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const w = await open();
      await w.get('[data-testid="demo"]').trigger("click");
      expect(w.get(capture).text()).toBe("结束演示");
      await w.get('[data-testid="mark"]').trigger("click");
      await w.get('[aria-label="随听笔记"]').trigger("click");
      expect(w.get(".insights").text()).toContain("内部测试");
      await vi.advanceTimersByTimeAsync(8200);
      await flushPromises();
      expect(w.get(".insights").text()).toContain("产品评审会");
      expect(w.get(".insights").text()).toContain("交互稿");
      await vi.advanceTimersByTimeAsync(5200);
      await flushPromises();
      expect(w.get(capture).text()).toBe("开始字幕");
      await w.get(".result").trigger("click");
      await flushPromises();
      expect(w.get(".marked").text()).toContain("内部测试");
      expect(w.get("article").text()).toContain("仅预览");
      expect(window.localStorage.getItem("live.notes.1")).toBeNull();
      expect(invoke.mock.calls.map(([x]) => x)).not.toEqual(expect.arrayContaining(["start_capture"]));
      expect(
        invoke.mock.calls.some(([c]) =>
          ["create_calendar_event", "authorize_calendar", "history_recent"].includes(c),
        ),
      ).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });
  it("打开笔记后仍能操作声场和标记，关闭时字幕回到中央", async () => {
    const w = await open();
    await w.get('[data-testid="demo"]').trigger("click");
    await w.get('[aria-label="随听笔记"]').trigger("click");
    expect(w.find(".stage.split > .insights").exists()).toBe(true);
    await w.get(".words").trigger("pointerdown");
    await w.get('[data-testid="mark"]').trigger("pointerdown");
    await w.get('[data-testid="mark"]').trigger("click");
    expect(w.get(".insights").text()).toContain("内部测试");
    await w.get('[aria-label="关闭随听笔记"]').trigger("click");
    expect(w.find(".stage.split").exists()).toBe(false);
    await w.get(capture).trigger("click");
  });
  it("真实会话中 M 标记最近一条定稿，译文写入对应纪要", async () => {
    const w = await open();
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(w.get('[data-testid="mark"]').attributes("disabled")).toBeDefined();
    const ts = new Date().toISOString();
    emit("subtitle-line", { id: "11", ts, sourceText: "We decided to ship." });
    await flushPromises();
    window.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyM" }));
    emit("subtitle-updated", { id: "11", translatedText: "我们决定发布。" });
    await flushPromises();
    expect(w.get('[data-testid="mark"]').attributes("aria-pressed")).toBe("true");
    await w.get(capture).trigger("click");
    await flushPromises();
    await w.get('[data-testid="notes-toggle"]').trigger("click");
    await flushPromises();
    expect(w.get(".marked").text()).toContain("我们决定发布。");
  });
});
describe("自定义音频转写", () => {
  it("只在确认后启用，采集只携带临时标识，重新打开恢复本机", async () => {
    const saved = "settings.json:settings";
    const toggle = '[aria-label="引擎设置"]';
    const fallback = invoke.getMockImplementation()!;
    const endpoint = "http://127.0.0.1:8080/v1/audio/transcriptions";
    const model = "whisper-test";
    const id = "approval-only-for-this-launch";
    const key = "not-a-real-key";
    invoke.mockImplementation(async (cmd, args) =>
      cmd === "enable_audio_service" ? { endpoint, model, id } : fallback(cmd, args),
    );
    localStorage.setItem(
      saved,
      JSON.stringify({ version: 2, asrMode: "service", audioKey: key, serviceId: id }),
    );
    const w = await open();
    expect(w.find('[data-testid="voice-test"]').exists()).toBe(true);
    await w.get(toggle).trigger("click");
    await flushPromises();
    await w.get('[data-testid="asr-service"]').trigger("click");
    const url = w.get('[data-testid="audio-endpoint"]');
    const submit = async () => {
      await w.get(".audio-service form").trigger("submit");
      await flushPromises();
    };
    await url.setValue("http://example.com/v1");
    await submit();
    expect(w.get(".audio-service").text()).toContain("HTTPS");
    await url.setValue("http://127.0.0.1:8080/v1");
    await w.get('[data-testid="audio-model"]').setValue(model);
    await w.get('[data-testid="audio-key"]').setValue(key);
    await submit();
    expect(w.get('[data-testid="audio-confirm"]').text()).toContain(endpoint);
    expect(invoke.mock.calls.some(([cmd]) => cmd === "enable_audio_service")).toBe(false);
    await submit();
    expect(invoke).toHaveBeenCalledWith("enable_audio_service", { endpoint, model, key, confirmed: true });
    expect(w.find('[data-testid="voice-test"]').exists()).toBe(false);
    expect(localStorage.getItem(saved)).not.toContain(key);
    expect(localStorage.getItem(saved)).not.toContain(id);
    expect(JSON.parse(localStorage.getItem(saved)!)).toMatchObject({
      audioModel: model,
      audioEndpoint: endpoint,
    });
    await w.get(toggle).trigger("click");
    await w.get(capture).trigger("click");
    await flushPromises();
    const start = invoke.mock.calls.find(([cmd]) => cmd === "start_capture")?.[1]?.config;
    expect(start).toMatchObject({ asrMode: "service", serviceId: id });
    expect(JSON.stringify(start)).not.toContain(key);
    expect(JSON.stringify(start)).not.toContain(endpoint);
    await w.get(capture).trigger("click");
    await flushPromises();
    w.unmount();
    const next = await open();
    expect(next.find('[data-testid="voice-test"]').exists()).toBe(true);
    invoke.mockClear();
    await next.get(capture).trigger("click");
    await flushPromises();
    const local = invoke.mock.calls.find(([cmd]) => cmd === "start_capture")?.[1]?.config;
    expect(local).toMatchObject({ asrMode: "system-ondevice" });
    expect(local).not.toHaveProperty("serviceId");
  });
});

describe("场景预览与字幕外观", () => {
  const change = async (w: Awaited<ReturnType<typeof open>>, id: string) => {
    await w.get('[aria-label="场景背景"]').trigger("click");
    await w.get('[data-testid="scene-' + id + '"]').trigger("click");
  };
  it("固定背景的换句只更换本场景的句子，自动预览在多语言下直接跟随场景", async () => {
    const w = await open();
    const title = () => w.get('[data-testid="scene-title"]').text();
    const text = () => w.get(".current").text();
    const next = () => w.get('[aria-label="换个例句"]').trigger("click");
    await change(w, "coast");
    expect(title()).toBe("海岸晚风");
    expect(text()).toContain("听，海风吹过来了。");
    await change(w, "forest");
    expect(title()).toBe("林间鸟鸣");
    expect(text()).toContain("林子里传来几声鸟鸣。");
    const initial = text();
    await next();
    expect(text()).not.toBe(initial);
    expect(title()).toBe("林间鸟鸣");
    expect(w.get(".scenery img").attributes("src")).toContain("forest.png");
    await next();
    expect(text()).toBe(initial);
    await change(w, "auto");
    expect(title()).toBe("海岸晚风");
    await next();
    expect(w.get(".scenery img").attributes("src")).toContain("city.png");
    expect(text()).toContain("街灯");
    await next();
    expect(title()).toBe("林间鸟鸣");
    await w.get('[data-testid="source-locale"]').setValue("ja-JP");
    await flushPromises();
    expect(text()).toContain("鳥の声");
    expect(w.get(".scenery img").attributes("src")).toContain("forest.png");
    expect(invoke.mock.calls.some(([key]) => key === "start_capture")).toBe(false);
    await w.get(capture).trigger("click");
    await flushPromises();
    expect(text()).not.toContain("鳥の声");
    expect(title()).toBe("实时字幕");
    emit("subtitle-line", { id: "spoken", sourceText: "雪花飘落。" });
    await flushPromises();
    expect(w.get(".scenery img").attributes("src")).toContain("snow.png");
    expect(text()).toContain("雪花飘落");
    await change(w, "forest");
    expect(text()).toContain("雪花飘落");
  });
  it("样式、颜色和字重同步到预览，重载、切换与重置相互独立", async () => {
    const w = await open();
    const css = (name: string) =>
      (w.get(".current").element as HTMLElement).style.getPropertyValue("--sub-" + name);
    await w.get('[data-testid="style-toggle"]').trigger("click");
    expect(css("color")).toBe("#a3ecff");
    await w.get('[data-testid="theme-amber"]').trigger("click");
    expect(css("font")).toContain("Songti");
    await w.get('[data-testid="caption-face"]').setValue("mono");
    await w.get('[data-testid="caption-edge"]').setValue("strong");
    await w.get('[data-testid="caption-weight"]').setValue("regular");
    await w.get('[aria-label="字色薄荷"]').trigger("click");
    expect(css("edge")).toContain("0.105em");
    expect(css("color")).toBe("#8df3d2");
    expect(css("font")).toContain("Menlo");
    expect(css("weight")).toBe("450");
    expect(w.get(".style-demo .caption-text").attributes("style")).toContain("#8df3d2");
    await w.get('[data-testid="theme-lyric"]').trigger("click");
    expect(css("color")).toBe("#ffffff");
    await w.get('[aria-label="自选文字颜色"]').setValue("#123456");
    expect(css("stage")).not.toBe("transparent");
    await w.get('[data-testid="theme-amber"]').trigger("click");
    expect(css("color")).toBe("#8df3d2");
    w.unmount();
    const second = await open();
    expect(second.get(".current").attributes("style")).toContain("#8df3d2");
    await second.get('[data-testid="style-toggle"]').trigger("click");
    await second.get('[aria-label="重置当前样式"]').trigger("click");
    expect(second.get(".current").attributes("style")).toContain("#ffdf98");
    await second.get('[data-testid="theme-lyric"]').trigger("click");
    expect(second.get(".current").attributes("style")).toContain("#123456");
  });
});

it("选择重点词强度并保存自选词，开关切换不改写内容", async () => {
  const w = await open();
  const button = (id: string) => w.get('[data-testid="' + id + '"]');
  const current = () => w.get(".current");
  const original = current().text();
  expect(current().findAll(".caption-keyword")).toHaveLength(1);
  await button("style-toggle").trigger("click");
  await button("effect-off").trigger("click");
  expect(current().text()).toBe(original);
  expect(current().find(".caption-keyword").exists()).toBe(false);
  await button("effect-bold").trigger("click");
  expect(current().get(".caption-keyword").classes()).toContain("emphatic");
  await button("edit-keywords").trigger("click");
  await w.get('[aria-label="自选重点词"]').setValue("风之谷，风之谷、沙丘");
  await w.get(".term-editor").trigger("submit");
  expect(JSON.parse(localStorage.getItem("settings.json:settings")!)).toMatchObject({
    keywordEffect: "bold",
    keywords: ["风之谷", "沙丘"],
  });
  await button("style-toggle").trigger("click");
  await w.get(capture).trigger("click");
  await flushPromises();
  emit("subtitle-line", { id: "movie", sourceText: "本期聊聊风之谷。" });
  await flushPromises();
  expect(current().get(".caption-keyword").text()).toBe("风之谷");
  const raw = "<b>不解析标签</b>。";
  emit("subtitle-updated", { id: "movie", translatedText: raw });
  await flushPromises();
  expect(current().text()).toContain(raw);
  expect(current().find("b").exists()).toBe(false);
  expect(current().find(".original .caption-keyword").exists()).toBe(false);
});
