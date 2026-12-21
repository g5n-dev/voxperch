import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, Request } from "./native";

const request: Request = { source: "ja-JP", target: "zh", audio: "system" };
const config = {
  sourceLocale: request.source,
  targetLang: request.target,
  audioSource: request.audio,
  translateEnabled: true,
  translateEngine: "apple",
};
type Call = { id: number; method: string; text?: string };
let port: typeof import("./native");
let info: Capabilities;
let startError: string | undefined;
const calls: Call[] = [];
const methods = () => calls.map((c) => c.method);
const start = () => port.invokePort("start_capture", { config });
const history = () => port.invokePort("history_recent");

// Each import gets its own session, history, RPC table and event subscriptions.
// Only the in-memory bridge handles commands. Translations wait for explicit replies.
beforeEach(async () => {
  vi.resetModules();
  vi.stubEnv("VITE_PORTABLE", "1");
  vi.stubGlobal("__vpNativeMessage", undefined);
  vi.stubGlobal("Translator", undefined);
  calls.length = 0;
  startError = undefined;
  info = {
    speech: "ready",
    translation: "ready",
    systemAudio: true,
    speechEngine: "test-speech",
    translationEngine: "test-translation",
  };
  vi.stubGlobal("VoxPerchNative", {
    postMessage(json: string) {
      const call: Call = JSON.parse(json);
      calls.push(call);
      if (call.method === "translate") return;
      window.__vpNativeMessage!({
        id: call.id,
        result: call.method === "status" ? { ...info } : true,
        error: call.method === "start" ? startError : undefined,
      });
    },
  });
  port = await import("./native");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

describe("Windows / Android 本机字幕桥", () => {
  it("用户点击麦克风权限入口仅打开设置，返回刷新不会启动字幕或重新申请权限", async () => {
    const { invoke } = await import("./bridge");
    await expect(invoke<void>("open_permission_guide", { kind: "mic" })).resolves.toBeUndefined();
    expect(calls).toEqual([{ id: 1, method: "openPermissionGuide", kind: "mic" }]);
    const changed = vi.fn();
    window.addEventListener(port.refreshEvent, changed, { once: true });
    port.receive({ event: "refresh" });
    expect(changed).toHaveBeenCalledOnce();
    expect(methods()).toEqual(["openPermissionGuide"]);
    expect(await port.invokePort("capture_status")).toMatchObject({ running: false });
  });

  it("系统回环、语音和日历入口明确拒绝，缺少类型也不发送指令", async () => {
    const { invoke } = await import("./bridge");
    for (const kind of ["system", "speech", "calendar", undefined, "other"]) {
      await expect(invoke("open_permission_guide", { kind })).rejects.toContain("仅支持打开麦克风");
    }
    expect(calls).toEqual([]);
  });

  it("保留麦克风启动错误码和运行时提示，拒绝后不会自行打开设置", async () => {
    startError = "mic-access|请允许使用麦克风。";
    await expect(port.invokePort("start_capture", { config: { ...config, audioSource: "mic" } }))
      .rejects.toBe(startError);
    const errors = vi.fn();
    await port.subscribe("error", errors);
    port.receive({ event: "error", text: startError });
    port.receive({ event: "error", text: "无法读取系统声音。" });
    expect(errors.mock.calls).toEqual([
      [{ code: "mic-access", userHint: "请允许使用麦克风。" }],
      [{ code: "native", userHint: "无法读取系统声音。" }],
    ]);
    expect(methods()).toEqual(["status", "start", "stop"]);
  });

  it("仅查询资源不会下载或录音，缺少语音包时保留系统提示", async () => {
    expect(calls).toEqual([]);
    info.speech = "downloadable";
    info.speechHint = "请安装日语语音包";
    expect(await port.status(request)).toEqual(info);
    await expect(start()).rejects.toBe(info.speechHint);
    expect(methods()).toEqual(["status", "status"]);
    expect(await port.invokePort("capture_status")).toMatchObject({ running: false });
  });

  it("系统声音不可用时不自动改用麦克风", async () => {
    info.systemAudio = false;
    await expect(start()).rejects.toContain("请手动选择麦克风");
    expect(methods()).toEqual(["status"]);
  });

  it("翻译包需要手动下载，重新检查确认就绪后才开始", async () => {
    info.translation = "downloadable";
    await expect(start()).rejects.toContain("下载翻译包");
    expect(methods()).toEqual(["status"]);
    await port.prepareTranslation(request, info);
    expect(calls[1]).toMatchObject({ method: "downloadTranslation", ...request });
    info.translation = "ready";
    await start();
    expect(calls.at(-1)).toMatchObject({ method: "start", ...request, translate: true });
    await expect(start()).rejects.toContain("正在运行");
    expect(methods()).toEqual(["status", "downloadTranslation", "status", "start"]);
    await port.invokePort("stop_capture");
  });

  it("WebView 只查询可用性，显式准备后才创建翻译器，停止时释放实例", async () => {
    info.translation = "unavailable";
    const model = { destroy: vi.fn(), translate: vi.fn().mockResolvedValue("早上好") };
    const availability = vi.fn().mockResolvedValue("downloadable");
    const create = vi.fn().mockResolvedValue(model);
    window.Translator = { availability, create };
    const state = await port.status(request);
    expect(state).toMatchObject({ browserTranslation: true, translation: "downloadable" });
    expect(create).not.toHaveBeenCalled();
    await port.prepareTranslation(request, state);
    expect(create).toHaveBeenCalledWith({ sourceLanguage: "ja", targetLanguage: "zh" });
    expect(model.destroy).toHaveBeenCalledTimes(1);
    availability.mockResolvedValue("available");
    await start();
    expect(calls.at(-1)).toMatchObject({ method: "start", translate: false });
    port.receive({ event: "final", text: "おはよう" });
    await Promise.resolve();
    expect(await port.invokePort("history_export_txt")).toBe("おはよう\n早上好");
    await port.invokePort("stop_capture");
    expect(methods()).toEqual(["status", "status", "start", "stop"]);
    expect(model.destroy).toHaveBeenCalledTimes(2);
  });

  it("同语种只转写，部分结果和停止后的消息不写入历史", async () => {
    const states = vi.fn();
    const partial = vi.fn();
    await port.subscribe("capture-changed", states);
    await port.subscribe("subtitle-partial", partial);
    info.translation = "unavailable";
    await port.invokePort("start_capture", { config: { ...config, targetLang: "ja" } });
    expect(calls.at(-1)).toMatchObject({ method: "start", translate: false });
    expect(await port.invokePort("capture_status")).toMatchObject({ running: true, source: "system" });
    port.receive({ event: "partial", text: "途" });
    expect(partial).toHaveBeenCalledWith({ text: "途" });
    expect(await history()).toMatchObject({ total: 0 });
    port.receive({ event: "final", text: "  途中  " });
    port.receive({ event: "stopped" });
    port.receive({ event: "final", text: "終了" });
    expect(states.mock.calls).toEqual([[true], [false]]);
    expect(await port.invokePort("capture_status")).toMatchObject({ running: false, uptimeSecs: 0 });
    expect(await port.invokePort("history_export_txt")).toBe("途中");
    expect(methods()).toEqual(["status", "start"]);
  });

  it("旧会话的迟到译文不回填，当前译文按原句 ID 更新，清空后不再导出", async () => {
    const updated = vi.fn();
    await port.subscribe("subtitle-updated", updated);
    await start();
    port.receive({ event: "final", text: "昨日" });
    const old = calls.at(-1)!;
    expect(old).toMatchObject({ method: "translate", text: "昨日" });
    await port.invokePort("stop_capture");
    await start();
    port.receive({ event: "final", text: "今日" });
    const current = calls.at(-1)!;
    port.receive({ id: current.id, result: "今天" });
    port.receive({ id: old.id, result: "昨天" });
    await Promise.resolve();
    expect(updated.mock.calls).toEqual([[{ id: "2", translatedText: "今天" }]]);
    expect(await port.invokePort("history_export_txt")).toBe("昨日\n\n今日\n今天");
    await port.invokePort("history_clear");
    expect(await history()).toMatchObject({ total: 0, entries: [] });
    expect(await port.invokePort("history_export_txt")).toBe("");
    await port.invokePort("stop_capture");
  });

  it("原生启动失败后释放会话并允许重试", async () => {
    startError = "设备已断开";
    await expect(start()).rejects.toBe(startError);
    expect(methods()).toEqual(["status", "start", "stop"]);
    expect(await port.invokePort("capture_status")).toMatchObject({ running: false });
    startError = undefined;
    await start();
    expect(await port.invokePort("capture_status")).toMatchObject({ running: true });
    await port.invokePort("stop_capture");
  });

  it("60 句突发吞吐只翻译在途首句和最新 4 句，全部原文立即可用，只提示一次", async () => {
    const notice = vi.fn();
    const line = vi.fn();
    await port.subscribe("error", notice);
    await port.subscribe("subtitle-line", line);
    await start();
    for (let n = 1; n <= 60; n++) port.receive({ event: "final", text: "原文" + n });
    const translations = () => calls.filter((c) => c.method === "translate");
    expect(translations()).toHaveLength(1);
    expect(line).toHaveBeenCalledTimes(60);
    const originals = Array.from({ length: 60 }, (_, i) => "原文" + (i + 1));
    expect(await port.invokePort("history_export_txt")).toBe(originals.join("\n\n"));
    expect(notice).toHaveBeenCalledTimes(1);
    expect(notice.mock.calls[0][0]).toMatchObject({ code: "translate-degraded" });
    for (const n of [1, 57, 58, 59, 60]) {
      const current = translations().at(-1)!;
      expect(current.text).toBe("原文" + n);
      port.receive({ id: current.id, result: "译文" + n });
      await Promise.resolve();
    }
    expect(translations()).toHaveLength(5);
    expect(await history()).toMatchObject({ total: 60 });
    expect(notice).toHaveBeenCalledTimes(1);
    await port.invokePort("stop_capture");
  });

  it("停止清空等待中的翻译，迟到的失败回复也不影响新会话", async () => {
    const notice = vi.fn();
    await port.subscribe("error", notice);
    await start();
    port.receive({ event: "final", text: "在途" });
    const old = calls.at(-1)!;
    port.receive({ event: "final", text: "等待" });
    await port.invokePort("stop_capture");
    await start();
    port.receive({ event: "final", text: "新会话" });
    const current = calls.at(-1)!;
    port.receive({ id: old.id, error: "已取消" });
    port.receive({ id: current.id, result: "New session" });
    await Promise.resolve();
    expect(calls.filter((c) => c.method === "translate").map((c) => c.text)).toEqual(["在途", "新会话"]);
    expect(await port.invokePort("history_export_txt")).toBe("在途\n\n等待\n\n新会话\nNew session");
    expect(notice).not.toHaveBeenCalled();
    await port.invokePort("stop_capture");
  });

  it("一次翻译失败不中断队列，原生主动停止后不再派发", async () => {
    const notice = vi.fn();
    await port.subscribe("error", notice);
    await start();
    for (const text of ["A", "B", "C"]) port.receive({ event: "final", text });
    port.receive({ id: calls.at(-1)!.id, error: "翻译超时" });
    await Promise.resolve();
    expect(notice.mock.calls[0][0]).toMatchObject({ code: "translate-degraded" });
    expect(calls.at(-1)?.text).toBe("B");
    port.receive({ event: "stopped" });
    port.receive({ id: calls.at(-1)!.id, result: "乙" });
    await Promise.resolve();
    expect(calls.at(-1)?.text).toBe("B");
    expect(await port.invokePort("history_export_txt")).toBe("A\n\nB\n\nC");
  });

  it("同一时刻的两个启动只允许一次查询和启动", async () => {
    const first = start();
    const second = start();
    await expect(second).rejects.toContain("正在运行");
    await first;
    expect(methods()).toEqual(["status", "start"]);
    await port.invokePort("stop_capture");
  });

  it("等待原生停止时不派发积压翻译，不允许新会话抢先启动", async () => {
    await start();
    port.receive({ event: "final", text: "旧句一" });
    const translating = calls.at(-1)!;
    port.receive({ event: "final", text: "旧句二" });
    let stopId = 0;
    vi.stubGlobal("VoxPerchNative", {
      postMessage(json: string) {
        const rpc = JSON.parse(json);
        calls.push(rpc);
        if (rpc.method === "stop") stopId = rpc.id;
      },
    });
    const stopping = port.invokePort("stop_capture");
    const again = port.invokePort("stop_capture");
    port.receive({ id: translating.id, result: "late reply" });
    await expect(start()).rejects.toContain("正在运行");
    expect(methods()).toEqual(["status", "start", "translate", "stop"]);
    port.receive({ id: stopId, result: true });
    await Promise.all([stopping, again]);
    expect(await port.invokePort("history_export_txt")).toBe("旧句一\n\n旧句二");
  });

  it("原生停止失败后，恢复在途回复和等待中的译文", async () => {
    await start();
    port.receive({ event: "final", text: "A" });
    const first = calls.at(-1)!;
    port.receive({ event: "final", text: "B" });
    const bridge = window.VoxPerchNative;
    vi.stubGlobal("VoxPerchNative", {
      postMessage(json: string) {
        calls.push(JSON.parse(json));
      },
    });
    const stop = port.invokePort("stop_capture");
    const command = calls.at(-1)!;
    port.receive({ id: first.id, result: "甲" });
    await Promise.resolve();
    expect(calls.at(-1)?.method).toBe("stop");
    port.receive({ id: command.id, error: "无法停止" });
    await expect(stop).rejects.toContain("无法停止");
    expect(calls.at(-1)?.text).toBe("B");
    port.receive({ id: calls.at(-1)!.id, result: "乙" });
    await Promise.resolve();
    expect(await port.invokePort("history_export_txt")).toBe("A\n甲\n\nB\n乙");
    vi.stubGlobal("VoxPerchNative", bridge);
    await port.invokePort("stop_capture");
  });

  it("停止时仍在创建的 WebView 翻译器会被销毁，且不会启动旧会话", async () => {
    const model = { destroy: vi.fn(), translate: vi.fn() };
    let resolve!: (value: typeof model) => void;
    const pending = new Promise<typeof model>((finish) => (resolve = finish));
    window.Translator = { availability: vi.fn(), create: vi.fn(() => pending) };
    const stale = port.invokePort("start_capture", {
      config,
      checked: { request, info: { ...info, browserTranslation: true } },
    });
    await port.invokePort("stop_capture");
    await start();
    resolve(model);
    await expect(stale).rejects.toContain("已结束");
    expect(model.destroy).toHaveBeenCalledTimes(1);
    expect(methods()).toEqual(["status", "start"]);
    expect(await port.invokePort("capture_status")).toMatchObject({ running: true });
    await port.invokePort("stop_capture");
  });

  it("检查期间停止并重启，旧检查结果不会启动录音或覆盖新会话", async () => {
    const stale = start();
    const stopping = port.invokePort("stop_capture");
    const current = start();
    await expect(stale).rejects.toContain("已结束");
    await Promise.all([stopping, current]);
    expect(methods()).toEqual(["status", "status", "start"]);
    expect(await port.invokePort("capture_status")).toMatchObject({ running: true });
    await port.invokePort("stop_capture");
  });

  it("启动前的检查与当前语种及音源完全一致时只启动，不外传快照", async () => {
    await port.invokePort("start_capture", { config, checked: { request, info } });
    expect(methods()).toEqual(["start"]);
    expect(calls[0]).not.toHaveProperty("checked");
    expect(calls[0]).not.toHaveProperty("info");
    await port.invokePort("stop_capture");
  });

  it("任一语种或音源发生变化都必须重新查询", async () => {
    const stale: Request[] = [
      { ...request, source: "en-US" },
      { ...request, target: "en" },
      { ...request, audio: "mic" },
    ];
    for (const prior of stale) {
      const checked = { request: prior, info: { ...info, speech: "unavailable" as const } };
      await port.invokePort("start_capture", { config, checked });
      await port.invokePort("stop_capture");
    }
    expect(methods()).toEqual(Array(3).fill(["status", "start", "stop"]).flat());
  });

  it("首句先于启动回复到达时，在会话开始后再推送给字幕与纪要", async () => {
    const order: string[] = [];
    await port.subscribe("capture-changed", () => order.push("ready"));
    await port.subscribe("subtitle-line", () => order.push("line"));
    const ready = port.invokePort("start_capture", {
      config: { ...config, translateEnabled: false },
      checked: { request, info },
    });
    port.receive({ event: "final", text: "首句" });
    await ready;
    expect(order).toEqual(["ready", "line"]);
    expect(await port.invokePort("history_export_txt")).toBe("首句");
    await port.invokePort("stop_capture");
  });
});
