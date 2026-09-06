<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";

/**
 * 识别模式 + 语言选择 + 授权状态（T02.5）。
 * 语言可用性如实展示（R9）：onDevice=false 的语言置灰并提示
 * “需下载语言资产或等待 whisper 档（M2）”。
 */
const settings = useSettingsStore();
const session = useSessionStore();

interface AsrStatus {
  authStatus: "notDetermined" | "denied" | "restricted" | "authorized";
  locale: string;
  mode: string;
  localeOnDevice: boolean | null;
}

interface LocaleCap {
  id: string;
  onDevice: boolean;
}

const status = ref<AsrStatus | null>(null);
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

async function refreshStatus(): Promise<void> {
  try {
    status.value = await invoke<AsrStatus>("asr_status");
  } catch {
    /* Rust 侧未就绪 */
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

async function pickLocale(locale: string): Promise<void> {
  if (locale === status.value?.locale) return;
  try {
    await invoke("set_asr_language", { locale });
  } catch (e) {
    session.onError({ code: "asr-locale-set-failed", userHint: `切换语言失败：${String(e)}` });
    return;
  }
  await refreshStatus();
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

onMounted(() => {
  void refreshStatus();
  void loadCapabilities();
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
          @change="settings.setAsrMode('system-auto')"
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
          @change="settings.setAsrMode('system-ondevice')"
        />
        仅本机 + 语言校验
      </label>
      <label class="flex items-center gap-2 opacity-50" title="whisper 高精度档（M2）">
        <input type="radio" name="asr-mode-picker" value="whisper" disabled />
        whisper 高精度档（即将支持）
      </label>
    </div>

    <!-- 识别语言（R9 实测：onDevice 才可用） -->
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
              ? '此语言暂不支持本机识别：可在 系统设置 → 键盘 → 听写 下载语言资产，或等待 whisper 档（M2）'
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
