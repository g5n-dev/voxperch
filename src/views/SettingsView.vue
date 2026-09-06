<script setup lang="ts">
import { onMounted } from "vue";
import { invoke } from "@tauri-apps/api/core";

import AudioSourcePicker from "@/components/AudioSourcePicker.vue";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";

/** 主控面板（T02 版）：捕获启停 + 源选择 + 识别模式 + 翻译开关/引擎 + 目标语言；T05 完整化。 */
const settings = useSettingsStore();
const session = useSessionStore();

onMounted(() => {
  void settings.init();
});

const langs = [
  { value: "zh", label: "中文" },
  { value: "en", label: "English" },
  { value: "ja", label: "日本語" },
] as const;

/** 捕获状态（capture_status 轮询） */
interface CaptureStatus {
  running: boolean;
  source: string;
  uptimeSecs: number;
}

async function refreshStatus(): Promise<void> {
  try {
    const st = await invoke<CaptureStatus>("capture_status");
    session.setState(st.running ? "running" : "idle");
  } catch {
    /* Rust 侧未就绪时忽略 */
  }
}

async function toggleCapture(): Promise<void> {
  if (session.state === "running" || session.state === "starting") {
    session.setState("idle");
    await invoke("stop_capture");
  } else {
    session.setState("starting");
    try {
      await invoke("start_capture");
      session.setState("running");
    } catch (e) {
      session.onError({
        code: "capture-start-failed",
        userHint: `启动捕获失败：${String(e)}`,
      });
    }
  }
  await refreshStatus();
}

onMounted(() => {
  void refreshStatus();
});
</script>

<template>
  <div
    data-testid="settings-root"
    class="min-h-screen w-full bg-neutral-900 px-8 py-6 text-neutral-100"
  >
    <h1 class="mb-1 text-lg font-semibold">Live Subtitles</h1>
    <p class="mb-6 text-xs text-neutral-400">
      实时字幕翻译 · 本地优先 · {{ settings.backend === "tauri-store" ? "配置已持久化" : "本地调试模式" }}
    </p>

    <!-- 捕获控制 -->
    <section class="mb-6" data-testid="settings-capture">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">字幕捕获</h2>
      <button
        type="button"
        class="rounded-md px-4 py-2 text-sm font-medium transition-colors"
        :class="
          session.state === 'running'
            ? 'bg-red-600 text-white hover:bg-red-500'
            : 'bg-emerald-600 text-white hover:bg-emerald-500'
        "
        data-testid="capture-toggle"
        :data-running="session.state === 'running' ? 'true' : 'false'"
        @click="toggleCapture"
      >
        {{ session.state === "running" ? "停止捕获" : "开始捕获" }}
      </button>
    </section>

    <!-- 音频源 -->
    <section class="mb-6" data-testid="settings-audio-source">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">音频源</h2>
      <AudioSourcePicker />
    </section>

    <!-- 识别模式 -->
    <section class="mb-6" data-testid="settings-asr-mode">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">识别模式</h2>
      <div class="flex flex-col gap-2 text-sm">
        <label class="flex items-center gap-2">
          <input
            type="radio"
            name="asr-mode"
            value="system-auto"
            :checked="settings.asrMode === 'system-auto'"
            data-testid="asr-mode-system-auto"
            @change="settings.setAsrMode('system-auto')"
          />
          系统自动（默认，本机识别）
        </label>
        <label class="flex items-center gap-2">
          <input
            type="radio"
            name="asr-mode"
            value="system-ondevice"
            :checked="settings.asrMode === 'system-ondevice'"
            data-testid="asr-mode-system-ondevice"
            @change="settings.setAsrMode('system-ondevice')"
          />
          仅本机 + 语言校验
        </label>
        <label class="flex items-center gap-2 opacity-50" title="whisper 高精度档（M2）">
          <input type="radio" name="asr-mode" value="whisper" disabled />
          whisper 高精度档（即将支持）
        </label>
      </div>
    </section>

    <!-- 翻译 -->
    <section class="mb-6" data-testid="settings-translate">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">翻译</h2>
      <label class="mb-2 flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          :checked="settings.translateEnabled"
          data-testid="translate-enabled"
          @change="settings.setTranslateEnabled(($event.target as HTMLInputElement).checked)"
        />
        开启双语翻译（内置 qwen2.5:1.5b）
      </label>
      <div class="flex items-center gap-2 text-sm">
        <span class="text-neutral-400">目标语言</span>
        <select
          v-model="settings.state.targetLang"
          data-testid="target-lang"
          class="rounded-md bg-neutral-800 px-3 py-1.5"
        >
          <option v-for="l in langs" :key="l.value" :value="l.value">{{ l.label }}</option>
        </select>
      </div>
    </section>

    <p class="mt-10 text-xs text-neutral-500">
      Cmd+Shift+L 显示/隐藏悬浮窗 · 播放任意音频可见底部波形条跳动
    </p>
  </div>
</template>
