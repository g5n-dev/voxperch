import { computed, onUnmounted, ref, watch } from "vue";
import { invoke } from "@/ports/bridge";
import { portable } from "@/ports/native";
import { useSettingsStore } from "@/stores/settings";
import { useSessionStore } from "@/stores/session";
import { useSubtitlesStore } from "@/stores/subtitles";
import type { SubtitleLine } from "@/types";
import type { MinutesController } from "@/notes/useMinutes";
import { useLive } from "./useLive";
import { useLanguageResources } from "./useLanguageResources";

// Both desktop and mobile use the same session boundary. The silent demo never enters it.
export function useCaptureController(notes: MinutesController, report: (e: unknown) => void) {
  const settings = useSettingsStore();
  const session = useSessionStore();
  const subs = useSubtitlesStore();
  const live = useLive(true, notes);
  const { ready, running, elapsed, latest, refresh } = live;
  const resources = useLanguageResources(ready, report);
  const { preparing, system, checkForCapture } = resources;
  const paused = ref(false);
  const pausedRow = ref<SubtitleLine>();
  const carried = ref(0);
  let swapping = false;
  async function sourceBusy(value: boolean) {
    if (value) busy.value = true;
    // A running Core Audio source switch briefly stops and restarts the pipeline.
    if (value && running.value && !portable) {
      swapping = true;
      carried.value = duration.value;
      notes.pause();
    } else if (!value && swapping) {
      swapping = false;
      await refresh();
      if (running.value) notes.arm(false, true);
      else notes.finish();
    }
    if (!value) busy.value = false;
  }
  const busy = ref(false);
  const testing = ref(false);
  const testResult = ref<SubtitleLine>();
  const heard = ref(false);
  watch(
    () => (testing.value ? subs.audioLevel : 0),
    (level) => {
      if (testing.value && level > 0.001) heard.value = true;
    },
  );
  watch(
    () => [settings.sourceLocale, settings.targetLang, settings.audioSource, settings.translateEngine],
    () => {
      testResult.value = undefined;
    },
  );
  const task = ref("");
  const awaitingSystem = ref(false);
  let hintTimer: ReturnType<typeof setTimeout>;
  watch(task, (label) => {
    clearTimeout(hintTimer);
    awaitingSystem.value = false;
    if (!portable && label === "正在连接系统声音")
      hintTimer = setTimeout(() => {
        awaitingSystem.value = true;
      }, 3000);
  });
  onUnmounted(() => clearTimeout(hintTimer));
  const duration = computed(() => carried.value + (running.value ? elapsed.value : 0));
  async function pauseOrResume() {
    if (busy.value || testing.value) return;
    if (paused.value) return toggleCapture(false, true);
    if (!running.value) return;
    const at = duration.value;
    pausedRow.value = latest.value;
    busy.value = true;
    notes.pause();
    try {
      await invoke("stop_capture");
      carried.value = at;
      paused.value = true;
    } catch (e) {
      notes.arm(false, true);
      report(e);
    } finally {
      await refresh();
      busy.value = false;
    }
  }
  async function toggleCapture(testOnly = false, resume = false) {
    if (busy.value || !ready.value || preparing.value || notes.authorizing) return;
    busy.value = true;
    session.dismissError();
    testResult.value = undefined;
    let armed = false;
    try {
      if (paused.value && !resume) {
        notes.markStop();
        notes.finish();
        paused.value = false;
        return;
      }
      if (running.value) {
        task.value = "正在停止";
        notes.markStop();
        await invoke("stop_capture");
        notes.finish();
        return;
      }
      task.value = "正在检查";
      const checked = await checkForCapture(() => {
        task.value = "等待语音授权";
      });
      task.value = system.value ? "正在连接系统声音" : "正在连接麦克风";
      if (!resume) carried.value = 0;
      notes.arm(testOnly, resume);
      armed = true;
      const testId = await invoke<string | null>("start_capture", {
        ...(checked ? { checked } : {}),
        config: {
          ...(testOnly ? { testOnly: true } : {}),
          audioSource: settings.audioSource,
          sourceLocale: settings.sourceLocale,
          asrMode: settings.asrMode,
          ...(settings.asrMode === "whisper" ? { whisperModel: settings.whisperModel } : {}),
          ...(settings.audioService ? { serviceId: settings.audioService.id } : {}),
          ...(settings.translateEngine === "ollama"
            ? { translationModel: settings.ollamaModel }
            : settings.translateEngine === "cloud"
              ? { translationModel: settings.cloudModel }
              : {}),
          translateEnabled: settings.translateEnabled,
          translateEngine: settings.translateEngine,
          targetLang: settings.targetLang,
        },
      });
      paused.value = false;
      if (testOnly && !testId) {
        await invoke("stop_capture");
        throw "未能建立试音会话，请重新试音。";
      }
      if (testOnly && testId) {
        testing.value = true;
        heard.value = false;
        task.value = "";
        try {
          await invoke("play_test_voice", { testId });
          await new Promise((resolve) => setTimeout(resolve, 3000));
          if (latest.value) testResult.value = { ...latest.value };
          else if (!heard.value)
            throw "system-audio-silent|未收到测试声音，请检查播放设备和「仅系统录音」权限。";
          else throw "已收到系统声音，但尚未识别出整句。请检查语音语言或切换识别引擎。";
        } finally {
          testing.value = false;
          await invoke("stop_capture", { testId });
        }
      }
    } catch (e) {
      if (armed) notes.cancelStart(resume);
      else notes.markStop(false);
      report(e);
    } finally {
      await refresh();
      busy.value = false;
      task.value = "";
    }
  }

  return {
    live,
    resources,
    busy,
    testing,
    paused,
    pausedRow,
    testResult,
    task,
    duration,
    awaitingSystem,
    sourceBusy,
    pauseOrResume,
    toggleCapture,
  };
}
