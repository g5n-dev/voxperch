import { TranslationQueue } from "./translationQueue";
import type { AudioSourceKind, SubtitleLine, TargetLang } from "@/types";

export const portable = !!import.meta.env.VITE_PORTABLE;
export const android = portable && /Android/i.test(navigator.userAgent);
export type Availability = "ready" | "downloadable" | "unavailable" | "checking";
export interface Capabilities {
  speech: Availability;
  translation: Availability;
  systemAudio: boolean;
  compact?: boolean;
  speechEngine: string;
  translationEngine: string;
  speechHint?: string;
  translationHint?: string;
  browserTranslation?: boolean;
}
export type Request = { source: string; target: TargetLang; audio: AudioSourceKind };
type Message = {
  id?: number;
  result?: unknown;
  error?: string;
  event?: string;
  text?: string;
  level?: number;
};
type Translator = { translate(text: string): Promise<string>; destroy(): void };
type Pair = { sourceLanguage: string; targetLanguage: string };
declare global {
  interface Window {
    VoxPerchNative?: { postMessage(json: string): void };
    __vpNativeMessage?: (message: Message) => void;
    Translator?: { availability(pair: Pair): Promise<string>; create(pair: Pair): Promise<Translator> };
  }
}

let sequence = 0;
const pending = new Map<number, (reply: Message) => void>();
export function call<T>(method: string, args: object = {}): Promise<T> {
  const id = ++sequence;
  return new Promise((resolve, reject) => {
    const bridge = window.VoxPerchNative;
    if (!bridge) {
      reject("无法连接本机字幕服务，请从应用内打开。");
      return;
    }
    const finish = (reply: Message) => {
      clearTimeout(timer);
      pending.delete(id);
      if (reply.error) reject(reply.error);
      else resolve(reply.result as T);
    };
    const timer = setTimeout(
      () => finish({ error: "本机服务响应超时，请重新检查语言资源。" }),
      method.startsWith("download") || method === "exportTxt" || method === "calendarDraft"
        ? 600000
        : method === "start" || method === "summarizeNotes"
          ? 90000
          : 30000,
    );
    pending.set(id, finish);
    try {
      bridge.postMessage(JSON.stringify({ id, method, ...args }));
    } catch (e) {
      finish({ error: String(e) });
    }
  });
}

function languages({ source, target }: Request): Pair {
  return { sourceLanguage: source.split("-")[0], targetLanguage: target };
}
export async function status(request: Request) {
  const info = await call<Capabilities>("status", request);
  if (
    !android &&
    window.Translator &&
    info.translation !== "ready" &&
    languages(request).sourceLanguage !== request.target
  ) {
    try {
      const available = await window.Translator.availability(languages(request));
      if (
        available === "available" ||
        (["downloadable", "downloading"].includes(available) && info.translation !== "checking")
      ) {
        info.browserTranslation = true;
        info.translationEngine = "系统 WebView 离线翻译";
        info.translation =
          available === "available" ? "ready" : available === "downloading" ? "checking" : "downloadable";
        info.translationHint = undefined;
      }
    } catch {
      /* The native engine still reports its own availability. */
    }
  }
  return info;
}

export async function prepareTranslation(request: Request, info: Capabilities) {
  if (!info.browserTranslation || !window.Translator) return call("downloadTranslation", request);
  const model = await window.Translator.create(languages(request));
  model.destroy();
}

const listeners = new Map<string, Set<(payload: unknown) => void>>();
export async function subscribe<T>(key: string, cb: (p: T) => void) {
  let set = listeners.get(key);
  if (!set) listeners.set(key, (set = new Set()));
  const handler = (p: unknown) => cb(p as T);
  set.add(handler);
  return () => {
    set.delete(handler);
  };
}
function emit(key: string, payload: unknown) {
  listeners.get(key)?.forEach((cb) => cb(payload));
}
export const refreshEvent = "native-resources-changed";

interface Capture {
  request: Request;
  phase: "checking" | "starting" | "running";
  early: SubtitleLine[];
  browser?: Translator;
  queue?: TranslationQueue;
}
let capture: Capture | undefined;
let stopping: Promise<void> | undefined;
let began = 0;
let serial = 0;
const history: SubtitleLine[] = [];

function translationQueue(session: Capture) {
  return new TranslationQueue(
    (text) =>
      session.browser
        ? session.browser.translate(text)
        : call<string>("translate", { ...session.request, text }),
    (row, translatedText) => {
      row.translatedText = translatedText;
      emit("subtitle-updated", { id: row.id, translatedText });
    },
    (userHint) => emit("error", { code: "translate-degraded", userHint }),
  );
}
function reset(session: Capture) {
  if (session !== capture) return;
  capture = undefined;
  session.queue?.close();
  session.browser?.destroy();
  if (session.phase === "running") emit("capture-changed", false);
}
function stopCapture() {
  if (stopping) return stopping;
  const session = capture;
  if (!session) return;
  if (session.phase === "checking") {
    reset(session);
    return;
  }
  // Only reset() discards this session after stop is confirmed.
  session.queue?.pause();
  stopping = call("stop")
    .then(() => reset(session))
    .catch((error) => {
      if (capture === session) session.queue?.resume();
      throw error;
    })
    .finally(() => {
      stopping = undefined;
    });
  return stopping;
}
function publish(session: Capture, row: SubtitleLine) {
  history.unshift(row);
  if (history.length > 500) history.pop();
  emit("subtitle-line", { ...row });
  session.queue?.push(row);
}
export function receive(message: Message) {
  if (message.id !== undefined) {
    pending.get(message.id)?.(message);
    return;
  }
  if (message.event === "refresh") {
    window.dispatchEvent(new Event(refreshEvent));
    return;
  }
  if (message.event === "error") {
    const hint = message.text || "本机服务不可用";
    const mic = hint.startsWith("mic-access|");
    emit("error", {
      code: mic ? "mic-access" : "native",
      userHint: mic ? hint.slice("mic-access|".length) : hint,
    });
    return;
  }
  if (!capture || capture.phase === "checking") return;
  if (message.event === "stopped") {
    reset(capture);
    return;
  }
  if (message.event === "level") emit("audio-level", { level: message.level || 0 });
  if (message.event === "partial") emit("subtitle-partial", { text: message.text || "" });
  if (message.event === "final" && message.text?.trim()) {
    const row = { id: String(++serial), ts: new Date().toISOString(), sourceText: message.text.trim() };
    // A provider may report its first result before the start acknowledgement.
    if (capture.phase === "starting") capture.early.push(row);
    else publish(capture, row);
  }
}
if (portable) window.__vpNativeMessage = receive;

type Config = {
  sourceLocale: string;
  targetLang: TargetLang;
  audioSource: AudioSourceKind;
  translateEnabled: boolean;
  translateEngine: string;
};
export async function invokePort(
  command: string,
  args?: {
    config?: Config;
    limit?: number;
    checked?: { request: Request; info: Capabilities };
    kind?: "mic" | "system" | "speech" | "calendar";
  },
) {
  switch (command) {
    case "open_permission_guide":
      if (args?.kind !== "mic") throw "此设备仅支持打开麦克风权限设置。";
      await call("openPermissionGuide", { kind: "mic" });
      return;
    case "capture_status":
      return {
        running: capture?.phase === "running",
        source: capture?.request.audio,
        uptimeSecs: capture?.phase === "running" ? (Date.now() - began) / 1000 : 0,
        outputDevice: "系统默认输出",
      };
    case "set_target_lang":
      return;
    case "history_recent":
      return {
        available: true,
        entries: history.slice(0, args?.limit ?? 200).reverse(),
        total: history.length,
      };
    case "history_clear":
      history.length = 0;
      return;
    case "history_export_txt":
      return history
        .slice()
        .reverse()
        .map((line) => [line.sourceText, line.translatedText].filter(Boolean).join("\n"))
        .join("\n\n");
    case "stop_capture":
      return stopCapture();
    case "start_capture": {
      if (capture || stopping) throw "字幕正在运行或切换中";
      const config = args!.config!;
      const request = { source: config.sourceLocale, target: config.targetLang, audio: config.audioSource };
      // Reserve a session before the first await, including the capability probe.
      const session: Capture = { request, phase: "checking", early: [] };
      capture = session;
      try {
        const checked = args?.checked;
        const info =
          checked &&
          checked.request.source === request.source &&
          checked.request.target === request.target &&
          checked.request.audio === request.audio
            ? checked.info
            : await status(request);
        if (capture !== session) throw "录音已结束";
        const translate =
          config.translateEnabled &&
          config.translateEngine !== "off" &&
          languages(request).sourceLanguage !== request.target;
        if (request.audio === "system" && !info.systemAudio) throw "设备不支持系统声音，请手动选择麦克风。";
        if (info.speech !== "ready" && info.speech !== "checking")
          throw info.speechHint || "请先安装本机语音包。";
        if (translate && info.translation !== "ready") throw info.translationHint || "请先下载翻译包。";
        if (translate && info.browserTranslation) {
          const browser = await window.Translator!.create(languages(request));
          if (capture !== session) {
            browser.destroy();
            throw "录音已结束";
          }
          session.browser = browser;
        }
        if (translate) session.queue = translationQueue(session);
        session.phase = "starting";
        await call("start", { ...request, translate: translate && !session.browser });
        if (capture !== session || stopping) throw "录音已结束";
        began = Date.now();
        session.phase = "running";
        emit("capture-changed", true);
        for (const row of session.early) publish(session, row);
        session.early.length = 0;
        return null;
      } catch (e) {
        if (capture === session) {
          if (session.phase !== "checking") {
            try {
              await stopCapture();
            } catch {
              // Preserve the original startup error.
            }
          }
          reset(session);
        }
        throw e;
      }
    }
    default:
      throw "当前设备不支持此项操作";
  }
}
