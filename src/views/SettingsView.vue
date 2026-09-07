<script setup lang="ts">
import { onMounted } from "vue";
import { invoke } from "@tauri-apps/api/core";

import AsrModePicker from "@/components/AsrModePicker.vue";
import AudioSourcePicker from "@/components/AudioSourcePicker.vue";
import HistoryPanel from "@/components/HistoryPanel.vue";
import TranslateEnginePicker from "@/components/TranslateEnginePicker.vue";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { DisplayMode } from "@/types";

/** 主控面板（T05 完整版）：捕获启停 + 源选择 + 识别模式 + 翻译开关/引擎 + 目标语言 + 显示模式/字号 + 历史。 */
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

/** 显示模式三档（PRD US-4：切换即时生效——plugin-store onChange 推送到 overlay） */
const displayModes: Array<{ value: DisplayMode; label: string }> = [
  { value: "source", label: "仅原文" },
  { value: "translation", label: "仅译文" },
  { value: "bilingual", label: "双语" },
];

function onDisplayModeChange(mode: DisplayMode): void {
  settings.setDisplayMode(mode);
}

function onFontSizeChange(e: Event): void {
  const v = Number((e.target as HTMLInputElement).value);
  if (Number.isFinite(v)) {
    settings.setFontSize(v);
  }
}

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

/** 目标语言切换同步后端（运行中热切换走 set_target_lang 重建链路） */
async function onTargetLangChange(): Promise<void> {
  try {
    await invoke("set_target_lang", { lang: settings.state.targetLang });
  } catch (e) {
    session.onError({
      code: "target-lang-set-failed",
      userHint: `切换目标语言失败：${String(e)}`,
    });
  }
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

    <!-- 识别模式 + 语言（T02.5：AsrModePicker 含授权状态/语言可用性） -->
    <section class="mb-6" data-testid="settings-asr">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">语音识别</h2>
      <AsrModePicker />
    </section>

    <!-- 翻译（T03：引擎档位 + 目标语言） -->
    <section class="mb-6" data-testid="settings-translate">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">翻译</h2>
      <TranslateEnginePicker />
      <div class="mt-3 flex items-center gap-2 text-sm">
        <span class="text-neutral-400">目标语言</span>
        <select
          v-model="settings.state.targetLang"
          data-testid="target-lang"
          class="rounded-md bg-neutral-800 px-3 py-1.5"
          @change="onTargetLangChange"
        >
          <option v-for="l in langs" :key="l.value" :value="l.value">{{ l.label }}</option>
        </select>
      </div>
    </section>

    <!-- 显示（T05：模式三档 + 字号；改动经 plugin-store 即时推送到悬浮窗） -->
    <section class="mb-6" data-testid="settings-display">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">显示</h2>
      <div class="flex items-center gap-3 text-sm" data-testid="display-mode-picker">
        <button
          v-for="m in displayModes"
          :key="m.value"
          type="button"
          class="rounded-md px-3 py-1.5"
          :class="
            settings.state.displayMode === m.value
              ? 'bg-sky-600 text-white'
              : 'bg-neutral-800 text-neutral-300 hover:bg-neutral-700'
          "
          :data-testid="`display-mode-${m.value}`"
          :data-active="settings.state.displayMode === m.value ? 'true' : 'false'"
          @click="onDisplayModeChange(m.value)"
        >
          {{ m.label }}
        </button>
      </div>
      <div class="mt-3 flex items-center gap-3 text-sm">
        <span class="text-neutral-400">字号</span>
        <input
          type="range"
          min="16"
          max="48"
          step="2"
          :value="settings.state.fontSize"
          data-testid="font-size-slider"
          class="w-40"
          @input="onFontSizeChange"
        />
        <span class="w-10 tabular-nums text-neutral-300" data-testid="font-size-value">
          {{ settings.state.fontSize }}px
        </span>
      </div>
    </section>

    <!-- 历史（T05：回看 + 导出 + 清除） -->
    <section class="mb-6" data-testid="settings-history">
      <h2 class="mb-2 text-sm font-medium text-neutral-300">历史</h2>
      <HistoryPanel />
    </section>

    <p class="mt-10 text-xs text-neutral-500">
      Cmd+Shift+L 显示/隐藏悬浮窗 · 播放任意音频可见底部波形条跳动
    </p>
  </div>
</template>
