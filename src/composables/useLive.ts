import { computed, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@/ports/bridge";
import { punctuate } from "./captionPunctuation";
import { subscribeSubtitleStream } from "./useSubtitleStream";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import { useSubtitlesStore } from "@/stores/subtitles";

import type { SubtitleLine } from "@/types";

/** The controller owns recording. Optional consumers observe events without driving the stream. */
interface TranscriptObserver {
  changed(active: boolean): void;
  line(row: SubtitleLine): void;
  translated(id: string, text: string): void;
}

interface CaptureStatus {
  running: boolean;
  source: "system" | "mic";
  uptimeSecs: number;
  outputDevice?: string;
  audioService?: { host: string; model: string };
  overlayVisible: boolean;
  shortcutReady: boolean;
}

/** Both WebViews have their own Pinia. Subscribe before querying the initial snapshot. */
export function useLive(controller = false, flow?: TranscriptObserver) {
  const settings = useSettingsStore();
  const session = useSessionStore();
  const subs = useSubtitlesStore();
  const ready = ref(false);
  const running = ref(false);
  const overlay = ref(false);
  const shortcut = ref(false);
  const output = ref("");
  const activeService = ref<CaptureStatus["audioService"]>();
  const elapsed = ref(0);
  const signal = ref(false);
  const forDisplay = (text: string, final: boolean) =>
    settings.sourceLocale.startsWith("zh") ? punctuate(text, final) : text;
  const latest = computed(() => subs.visibleLines.at(-1));
  const mode = computed(() =>
    !settings.translateEnabled ||
    settings.translateEngine === "off" ||
    settings.sourceLocale.split("-")[0] === settings.targetLang
      ? "source"
      : settings.displayMode,
  );
  let unlisten: Array<() => void> = [];
  let disposed = false;
  let revision = 0;
  let noticeTimer: ReturnType<typeof setTimeout>;
  let signalTimer: ReturnType<typeof setTimeout>;
  let staleTimer: ReturnType<typeof setTimeout>;
  let clock: ReturnType<typeof setInterval> | undefined;
  let origin = 0;
  let lastCheck = 0;
  let newestQuery = 0;
  let refreshing = false;

  // The timer is local. Keep the native snapshot as a correction for sleep,
  // source changes and missed events without asking Core Audio on every tick.
  function tick() {
    const now = performance.now();
    elapsed.value = Math.max(0, Math.floor((now - origin) / 1000));
    if (now - lastCheck >= 5000 && !refreshing) void refresh();
  }
  function levelChanged({ level }: { level: number }) {
    if (!running.value || disposed) return;
    subs.onLevel(level);
    clearTimeout(staleTimer);
    if (level > 0) staleTimer = setTimeout(() => subs.onLevel(0), 350);
    if (level > 0.001) {
      signal.value = true;
      clearTimeout(signalTimer);
      signalTimer = setTimeout(() => {
        signal.value = false;
      }, 1600);
    }
  }

  function change(active: boolean) {
    if (disposed) return;
    revision++;
    if (active !== running.value) {
      flow?.changed(active);
      if (!active) activeService.value = undefined;
      subs.clear();
      signal.value = false;
      elapsed.value = 0;
      clearInterval(clock);
      clearTimeout(staleTimer);
      clearTimeout(signalTimer);
      if (active) {
        session.dismissError();
        origin = lastCheck = performance.now();
        if (controller) clock = setInterval(tick, 1000);
      }
    }
    running.value = active;
    session.setState(active ? "running" : "idle");
  }

  async function refresh() {
    if (disposed) return;
    const before = revision;
    const query = ++newestQuery;
    refreshing = true;
    lastCheck = performance.now();
    try {
      const status = await invoke<CaptureStatus>("capture_status");
      if (disposed || revision !== before || query !== newestQuery || !status) return;
      activeService.value = status.running ? status.audioService : undefined;
      output.value = status.outputDevice || "默认输出设备";
      shortcut.value = !!status.shortcutReady;
      overlay.value = !!status.overlayVisible;
      if (running.value !== !!status.running) change(!!status.running);
      if (status.running && status.source && status.source !== settings.audioSource && controller) {
        settings.setAudioSource(status.source);
      }
      if (status.running) {
        const uptime = Math.max(0, status.uptimeSecs || 0);
        origin = performance.now() - uptime * 1000;
        elapsed.value = Math.floor(uptime);
      }
    } catch {
      if (!disposed && controller && query === newestQuery && before === revision)
        session.onError({ code: "capture-status", userHint: "无法读取音频状态，请重新打开应用。" });
    } finally {
      if (query === newestQuery) refreshing = false;
    }
  }

  onMounted(async () => {
    await settings.init();
    if (disposed) return;
    try {
      unlisten = await subscribeSubtitleStream({
        onCapture: change,
        onOverlay: (visible) => {
          revision++;
          overlay.value = visible;
        },
        onLevel: controller ? levelChanged : undefined,
        onPartial: (p) => {
          if (running.value) subs.onPartial(forDisplay(p.text, false));
        },
        onLine: (line) => {
          if (running.value) {
            subs.onFinal({ ...line, sourceText: forDisplay(line.sourceText, true) });
            flow?.line(line);
          }
        },
        onUpdated: (u) => {
          subs.onTranslated(u.id, u.translatedText);
          flow?.translated(u.id, u.translatedText);
        },
        onError: (error) => {
          session.onError(error);
          if (session.transientNotice) {
            clearTimeout(noticeTimer);
            noticeTimer = setTimeout(session.dismissTransient, 5000);
          }
          if (
            controller &&
            [
              "audio-stream-closed",
              "whisper-init-failed",
              "asr-start-failed",
              "speech-permission-denied",
              "asr-locale-not-ondevice",
            ].includes(error.code)
          ) {
            void invoke("stop_capture").finally(refresh);
          }
        },
      });
      if (disposed) {
        unlisten.forEach((off) => off());
        return;
      }
      await refresh();
      if (disposed) return;
      ready.value = true;
      if (controller) {
        window.addEventListener("focus", refresh);
      }
    } catch {
      session.onError({
        code: "events",
        userHint: "无法连接字幕服务，请从「应用程序」打开 VoxPerch。",
      });
    }
  });
  onUnmounted(() => {
    disposed = true;
    unlisten.forEach((off) => off());
    window.removeEventListener("focus", refresh);
    clearInterval(clock);
    clearTimeout(staleTimer);
    clearTimeout(signalTimer);
    clearTimeout(noticeTimer);
  });
  return { ready, running, activeService, overlay, output, shortcut, elapsed, signal, latest, mode, refresh };
}
