<script setup lang="ts">
import { computed } from "vue";

import { useSessionStore } from "@/stores/session";
import { useSubtitlesStore } from "@/stores/subtitles";

/**
 * 状态/电平指示（架构 components/StatusIndicator.vue）。
 * - 波形条：audio-level 事件驱动（0.0–1.0 RMS → 高度）
 * - 会话状态徽标 + 错误 toast（lastError.userHint）
 * T02 阶段挂在悬浮字幕窗底部常驻（点击可临时隐藏错误提示）。
 */
const subtitles = useSubtitlesStore();
const session = useSessionStore();

/** 波形条高度（px）：4–24 线性映射 + 平滑衰减视觉 */
const levelHeight = computed(() => `${4 + subtitles.audioLevel * 20}px`);

/** 电平点亮态（>2% 即认为有声） */
const active = computed(() => subtitles.audioLevel > 0.02);

const stateLabel = computed(() => {
  switch (session.state) {
    case "idle":
      return "未启动";
    case "starting":
      return "启动中";
    case "running":
      return "监听中";
    case "paused":
      return "已暂停";
    case "error":
      return "出错";
    default:
      return session.state;
  }
});
</script>

<template>
  <div
    class="flex items-center justify-center gap-2 text-xs text-white/50"
    data-testid="status-indicator"
  >
    <!-- 波形条（audio-level 驱动） -->
    <span
      class="inline-block rounded-sm transition-[height] duration-75 ease-out"
      :class="active ? 'bg-sky-400/80' : 'bg-white/20'"
      :style="{ height: levelHeight, width: '6px' }"
      data-testid="status-level-bar"
      :data-active="active ? 'true' : 'false'"
    />
    <span data-testid="status-state">{{ stateLabel }}</span>
    <span
      v-if="session.lastError"
      class="text-red-300"
      data-testid="status-error"
      :data-error-code="session.lastError.code"
    >
      {{ session.lastError.userHint }}
    </span>
  </div>
</template>
