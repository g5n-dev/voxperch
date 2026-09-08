<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";

/**
 * 识别模式 + 语言选择 + 授权状态（T02.5；T04 起 whisper 高精度档激活）。
 * 语言可用性如实展示（R9）：onDevice=false 的语言置灰并提示
 * “下载语言资产或切换 whisper 高精度档”。
 * whisper 档：模型就绪才可选；未就绪展示下载入口（进度 + 取消）。
 */
const settings = useSettingsStore();
const session = useSessionStore();

interface AsrStatus {
  authStatus: "notDetermined" | "denied" | "restricted" | "authorized";
  locale: string;
  mode: string;
  localeOnDevice: boolean | null;
  whisperReady: boolean;
}

interface LocaleCap {
  id: string;
  onDevice: boolean;
}

interface DownloadProgress {
  downloaded: number;
  total: number;
  fraction: number;
  bytesPerSec: number;
}

interface WhisperModelStatus {
  ready: boolean;
  modelPath: string;
  modelSize: number;
  downloading: boolean;
  progress: DownloadProgress;
}

const status = ref<AsrStatus | null>(null);
const whisper = ref<WhisperModelStatus | null>(null);
/** 常用语言（R9 验收语言 + 常见），全量按需展开 */
const COMMON_LOCALES = [
  "zh-CN",
  "en-US",
  "ja-JP",
  "ko-KR",
  "en-GB",
  "zh-TW",
  "fr-FR",
  "de-DE",
] as const;
const caps = ref<Map<string, boolean>>(new Map());
const capsLoading = ref(false);

let unlistenProgress: UnlistenFn | null = null;

async function refreshStatus(): Promise<void> {
  try {
    status.value = await invoke<AsrStatus>("asr_status");
  } catch {
    /* Rust 侧未就绪 */
  }
}

async function refreshWhisper(): Promise<void> {
  try {
    whisper.value = await invoke<WhisperModelStatus>("whisper_model_status");
  } catch {
    /* 命令未就绪（T04 前的产物） */
  }
}

async function loadCapabilities(): Promise<void> {
  capsLoading.value = true;
  try {
    const r = await invoke<{ locales: LocaleCap[] }>("asr_locales");
    caps.value = new Map(r.locales.map((l) => [l.id, l.onDevice]));
  } catch {
    /* 枚举失败保持空（asr_status 单查兜底） */
  } finally {
    capsLoading.value = false;
  }
}

async function requestAuth(): Promise<void> {
  try {
    await invoke<string>("request_speech_authorization");
  } catch (e) {
    session.onError({
      code: "speech-permission-denied",
      userHint: String(e).split("|").pop() ?? "语音识别授权失败",
    });
  }
  await refreshStatus();
}

async function pickMode(mode: "system-auto" | "system-ondevice" | "whisper"): Promise<void> {
  if (mode === "whisper" && !whisper.value?.ready) return; // 未就绪不可选
  try {
    await invoke("set_asr_mode", { mode });
    settings.setAsrMode(mode);
  } catch (e) {
    session.onError({
      code: "asr-mode-set-failed",
      userHint: String(e).split("|").pop() ?? `切换识别模式失败：${String(e)}`,
    });
    return;
  }
  await refreshStatus();
}

async function startDownload(): Promise<void> {
  try {
    await invoke("whisper_model_download");
  } catch (e) {
    session.onError({
      code: "whisper-model-download-failed",
      userHint: String(e).split("|").pop() ?? "whisper 模型下载启动失败",
    });
  }
  await refreshWhisper();
}

async function cancelDownload(): Promise<void> {
  try {
    await invoke("whisper_model_cancel");
  } catch {
    /* 取消幂等 */
  }
  await refreshWhisper();
}

function pickLocale(locale: string): void {
  if (locale === status.value?.locale) return;
  void invoke("set_asr_language", { locale }).then(
    () => void refreshStatus(),
    (e: unknown) => {
      session.onError({
        code: "asr-locale-set-failed",
        userHint: `切换语言失败：${String(e)}`,
      });
    },
  );
}

function localeOnDevice(locale: string): boolean | null {
  if (caps.value.has(locale)) return caps.value.get(locale) ?? null;
  if (status.value?.locale === locale) return status.value.localeOnDevice;
  return null;
}

function isDisabled(locale: string): boolean {
  // 未加载能力前不置灰（避免闪烁）；确认 onDevice=false 才禁用
  return localeOnDevice(locale) === false;
}

function fmtBytes(b: number): string {
  if (b >= 1024 * 1024) return `${(b / 1024 / 1024).toFixed(1)}MB`;
  if (b >= 1024) return `${(b / 1024).toFixed(0)}KB`;
  return `${b}B`;
}

onMounted(() => {
  void refreshStatus();
  void loadCapabilities();
  void refreshWhisper();
  // 下载进度事件（Rust 侧 0.5s 节流推送）
  void listen<DownloadProgress>("whisper-model-progress", (e) => {
    if (whisper.value) {
      whisper.value.downloading = true;
      whisper.value.progress = e.payload;
    }
  }).then((u) => {
    unlistenProgress = u;
  });
});

onUnmounted(() => {
  unlistenProgress?.();
});
</script>

<template>
  <div data-testid="asr-picker-root" class="flex flex-col gap-3">
    <!-- 授权状态条 -->
    <div
      v-if="status && status.authStatus !== 'authorized'"
      data-testid="asr-auth-banner"
      class="rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-amber-200"
    >
      <template v-if="status.authStatus === 'notDetermined'">
        尚未授权语音识别。
        <button
          type="button"
          class="ml-1 underline underline-offset-2 hover:text-amber-100"
          data-testid="asr-auth-request"
          @click="requestAuth"
        >
          立即授权
        </button>
        （弹窗需在 .app 产物下出现）
      </template>
      <template v-else-if="status.authStatus === 'denied'">
        语音识别权限被拒绝——请到 系统设置 → 隐私与安全性 → 语音识别 开启
        <span class="font-medium">Live Subtitles</span> 后重试
      </template>
      <template v-else> 语音识别不可用（系统受限） </template>
    </div>

    <!-- 识别模式 -->
    <div class="flex flex-col gap-2 text-sm">
      <label class="flex items-center gap-2">
        <input
          type="radio"
          name="asr-mode-picker"
          value="system-auto"
          :checked="status?.mode === 'system-auto'"
          data-testid="asr-picker-mode-auto"
          @change="pickMode('system-auto')"
        />
        系统自动（本机识别）
      </label>
      <label class="flex items-center gap-2">
        <input
          type="radio"
          name="asr-mode-picker"
          value="system-ondevice"
          :checked="status?.mode === 'system-ondevice'"
          data-testid="asr-picker-mode-ondevice"
          @change="pickMode('system-ondevice')"
        />
        仅本机 + 语言校验
      </label>
      <label
        class="flex items-center gap-2"
        :class="{ 'opacity-50': !whisper?.ready && !whisper?.downloading }"
        :data-whisper-ready="whisper?.ready ? 'true' : 'false'"
      >
        <input
          type="radio"
          name="asr-mode-picker"
          value="whisper"
          :checked="status?.mode === 'whisper'"
          :disabled="!whisper?.ready"
          data-testid="asr-picker-mode-whisper"
          @change="pickMode('whisper')"
        />
        whisper 高精度档
      </label>

      <!-- whisper 模型卡（未就绪时展示下载入口） -->
      <div
        v-if="whisper && !whisper.ready"
        data-testid="whisper-model-card"
        class="ml-6 rounded-md border border-neutral-700 bg-neutral-800/60 px-3 py-2 text-xs"
      >
        <div class="flex items-center justify-between gap-2">
          <span class="text-neutral-300">whisper base 模型（{{ fmtBytes(whisper.modelSize) }}，仅一次）</span>
          <span
            v-if="whisper.downloading"
            class="text-neutral-400"
            data-testid="whisper-dl-percent"
          >
            {{ (whisper.progress.fraction * 100).toFixed(0) }}%
          </span>
        </div>
        <!-- 进度条 -->
        <div
          v-if="whisper.downloading"
          class="mt-1.5 h-1.5 overflow-hidden rounded bg-neutral-700"
          data-testid="whisper-dl-bar"
        >
          <div
            class="h-full rounded bg-sky-500 transition-[width] duration-300"
            :style="{ width: `${Math.min(100, whisper.progress.fraction * 100)}%` }"
          />
        </div>
        <div class="mt-1.5 flex items-center gap-2">
          <button
            v-if="!whisper.downloading"
            type="button"
            class="rounded bg-sky-600 px-2 py-0.5 text-[11px] text-white hover:bg-sky-500"
            data-testid="whisper-dl-start"
            @click="startDownload"
          >
            下载模型
          </button>
          <button
            v-else
            type="button"
            class="rounded bg-neutral-700 px-2 py-0.5 text-[11px] text-neutral-200 hover:bg-neutral-600"
            data-testid="whisper-dl-cancel"
            @click="cancelDownload"
          >
            取消（支持断点续传）
          </button>
          <span v-if="whisper.downloading" class="text-neutral-500">
            {{ fmtBytes(whisper.progress.bytesPerSec) }}/s
          </span>
        </div>
      </div>
    </div>

    <!-- 识别语言（R9 实测：onDevice 才可用；whisper 档下此选择同样生效——主语言子 tag） -->
    <div class="flex flex-col gap-1.5 text-sm">
      <span class="text-xs text-neutral-400">
        识别语言{{ capsLoading ? "（能力枚举中…）" : "" }}
      </span>
      <div class="flex flex-wrap gap-1.5">
        <button
          v-for="loc in COMMON_LOCALES"
          :key="loc"
          type="button"
          :disabled="isDisabled(loc)"
          :data-testid="`asr-locale-${loc}`"
          :data-active="status?.locale === loc ? 'true' : 'false'"
          :title="
            isDisabled(loc)
              ? '此语言暂不支持本机识别：可在 系统设置 → 键盘 → 听写 下载语言资产，或切换 whisper 高精度档'
              : ''
          "
          class="rounded-md px-2.5 py-1 text-xs transition-colors"
          :class="[
            status?.locale === loc
              ? 'bg-sky-600 text-white'
              : isDisabled(loc)
                ? 'cursor-not-allowed bg-neutral-800 text-neutral-500'
                : 'bg-neutral-800 text-neutral-200 hover:bg-neutral-700',
          ]"
          @click="pickLocale(loc)"
        >
          {{ loc }}
        </button>
      </div>
    </div>
  </div>
</template>
