<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";

import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { AudioSourceKind } from "@/types";

/**
 * 音频源切换（架构 components/AudioSourcePicker.vue）。
 * 选择即持久化（settings store）；运行中切换走 Rust 侧热重启
 * （set_audio_source 命令：先停再按新源启动，验收"切换即时生效"）。
 */
const settings = useSettingsStore();
const session = useSessionStore();

const sources: { value: AudioSourceKind; label: string; hint?: string }[] = [
  { value: "system", label: "系统声音", hint: "捕获正在播放的音频（零权限弹窗）" },
  { value: "mic", label: "麦克风" },
];

async function pick(kind: AudioSourceKind): Promise<void> {
  if (settings.audioSource === kind) return;
  settings.setAudioSource(kind);
  // 已在运行时通知 Rust 热切换（未运行只改设置，下次启动生效）
  if (session.state === "running" || session.state === "starting") {
    try {
      await invoke("set_audio_source", { source: kind });
    } catch (e) {
      session.onError({
        code: "audio-source-switch-failed",
        userHint: `切换音频源失败：${String(e)}`,
      });
    }
  }
}
</script>

<template>
  <div class="flex gap-2" data-testid="audio-source-picker">
    <button
      v-for="s in sources"
      :key="s.value"
      type="button"
      class="rounded-md px-4 py-2 text-sm transition-colors"
      :class="
        settings.audioSource === s.value
          ? 'bg-sky-600 text-white'
          : 'bg-neutral-800 text-neutral-300 hover:bg-neutral-700'
      "
      :data-testid="`audio-source-${s.value}`"
      :data-selected="settings.audioSource === s.value ? 'true' : 'false'"
      :title="s.hint"
      @click="pick(s.value)"
    >
      {{ s.label }}
    </button>
  </div>
</template>
