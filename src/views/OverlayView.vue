<script setup lang="ts">
import { computed, onMounted, onUnmounted, watch } from "vue";

import StatusIndicator from "@/components/StatusIndicator.vue";
import SubtitleLine from "@/components/SubtitleLine.vue";
import { subscribeSubtitleStream } from "@/composables/useSubtitleStream";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import { useSubtitlesStore } from "@/stores/subtitles";

/** 悬浮字幕窗：无装饰/置顶/透明（窗口属性在 tauri.conf.json 配置），此处负责渲染与拖动。 */
const subtitles = useSubtitlesStore();
const session = useSessionStore();
const settings = useSettingsStore();

let unlisteners: Awaited<ReturnType<typeof subscribeSubtitleStream>> = [];

/** 瞬时提示自动消失计时器 */
let noticeTimer: ReturnType<typeof setTimeout> | null = null;

onMounted(async () => {
  // T05：设置加载（含设置窗 onChange 推送订阅——字号/显示模式即时生效）
  void settings.init();
  // T02 起接真实事件流（audio-level 驱动波形；T02.5 起 subtitle-* 接管内容）
  unlisteners = await subscribeSubtitleStream({
    onLevel: (p) => subtitles.onLevel(p.level),
    onError: (e) => session.onError(e),
    onPartial: (p) => subtitles.onPartial(p.text),
    onLine: (l) => {
      subtitles.onFinal({
        id: l.id,
        ts: l.ts,
        sourceText: l.sourceText,
        translatedText: l.translatedText,
      });
    },
    // T03：译文回填（subtitle-updated 按 ULID 原位更新）
    onUpdated: (u) => subtitles.onTranslated(u.id, u.translatedText),
  });
});

onUnmounted(() => {
  for (const u of unlisteners) u();
  if (noticeTimer) clearTimeout(noticeTimer);
});

/** 瞬时提示出现后 5s 自动消失（watchdog 恢复通告不应常驻） */
function armNoticeAutoDismiss(): void {
  if (noticeTimer) clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => session.dismissTransient(), 5000);
}

// transientNotice 变化即重新计时（watchdog 恢复通告 5s 自动消失）
watch(
  () => session.transientNotice,
  (n) => {
    if (n) armNoticeAutoDismiss();
  },
);

/** 悬浮窗整体透明拖动区（data-tauri-drag-region），不拦截内容交互 */
const dragRegionProps = {
  "data-tauri-drag-region": true,
};

/** 字幕字号（T05：接 settings.fontSize，设置窗改动经 plugin-store 推送即时生效） */
const fontSize = computed(() => `${settings.state.fontSize}px`);
/** 显示模式三档（T05：source 仅原文 / translation 仅译文 / bilingual 双语） */
const displayMode = computed(() => settings.state.displayMode);

/** 会话态（E2E 定位锚点：idle/starting/running/error…） */
const dataState = computed(() => session.state);

/** 恢复中横幅（watchdog 自动重启后短暂显示） */
const recovering = computed(() => session.recovering);
</script>

<template>
  <div
    v-bind="dragRegionProps"
    data-testid="overlay-root"
    :data-state="dataState"
    class="flex h-screen w-screen cursor-default flex-col items-center justify-end px-6 pb-8"
    style="background: transparent"
  >
    <div class="subtitle-glass max-w-[80vw] px-6 py-4 shadow-2xl" :data-display-mode="displayMode">
      <!-- 自动恢复横幅（T03.5：watchdog 重启/翻译降级通告，非错误态） -->
      <div
        v-if="recovering"
        data-testid="overlay-notice"
        class="mb-2 rounded-md bg-amber-400/15 px-3 py-1 text-center text-xs text-amber-200/90"
      >
        {{ session.transientNotice }}
      </div>

      <!-- 滚动区：最近 3 行 final（验收：滚动无闪烁；T05 按显示模式渲染） -->
      <transition-group
        name="line"
        tag="div"
        class="flex flex-col gap-1 text-center"
        data-testid="overlay-lines"
      >
        <SubtitleLine
          v-for="line in subtitles.visibleLines"
          :key="line.id"
          :line="line"
          :font-size="fontSize"
          :display-mode="displayMode"
        />
      </transition-group>

      <!-- 当前行：partial 实时刷新区（D5 第一级；原文恒显——partial 无译文概念） -->
      <div
        v-if="subtitles.currentLine"
        class="partial-line mt-2 border-t border-white/10 pt-2 text-center"
        data-testid="overlay-partial"
        :style="{ fontSize }"
      >
        {{ subtitles.currentLine.text }}
      </div>

      <!-- 状态指示：波形条 + 会话态（T02 常驻） -->
      <div class="mt-2">
        <StatusIndicator />
      </div>
    </div>
  </div>
</template>

<style scoped>
.line-enter-active,
.line-leave-active {
  transition: all 0.25s ease;
}
.line-enter-from,
.line-leave-to {
  opacity: 0;
  transform: translateY(6px);
}
.line-leave-active {
  position: absolute;
  visibility: hidden;
}
.line-move {
  transition: transform 0.25s ease;
}
</style>
