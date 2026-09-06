<script setup lang="ts">
import { computed, onMounted, ref } from "vue";

import { useSessionStore } from "@/stores/session";
import { useSubtitlesStore } from "@/stores/subtitles";

/** 悬浮字幕窗：无装饰/置顶/透明（窗口属性在 tauri.conf.json 配置），此处负责渲染与拖动。 */
const subtitles = useSubtitlesStore();
const session = useSessionStore();

const showStatus = ref(false);

onMounted(() => {
  // T01 占位演示数据；T02.5 起由 useSubtitleStream 的真实事件接管
  subtitles.seedDemo();
});

/** 悬浮窗整体透明拖动区（data-tauri-drag-region），不拦截内容交互 */
const dragRegionProps = {
  "data-tauri-drag-region": true,
};

/** 电平条高度（audio-level 驱动，T02 接真实 PCM 电平） */
const levelHeight = computed(() => `${4 + subtitles.audioLevel * 20}px`);

const fontSize = computed(() => `${28}px`);

function onBodyClick(): void {
  showStatus.value = !showStatus.value;
}
</script>

<template>
  <div
    v-bind="dragRegionProps"
    data-testid="overlay-root"
    class="flex h-screen w-screen cursor-default flex-col items-center justify-end px-6 pb-8"
    style="background: transparent"
  >
    <div class="subtitle-glass max-w-[80vw] px-6 py-4 shadow-2xl">
      <!-- 滚动区：最近 3 行 final（验收：滚动无闪烁） -->
      <transition-group
        name="line"
        tag="div"
        class="flex flex-col gap-1 text-center"
        data-testid="overlay-lines"
      >
        <div
          v-for="line in subtitles.visibleLines"
          :key="line.id"
          class="final-line leading-snug"
          :style="{ fontSize }"
        >
          {{ line.sourceText }}
          <div
            v-if="line.translatedText"
            class="translated-line mt-0.5"
            :style="{ fontSize: `calc(${fontSize} * 0.72)` }"
          >
            {{ line.translatedText }}
          </div>
        </div>
      </transition-group>

      <!-- 当前行：partial 实时刷新区（D5 第一级） -->
      <div
        v-if="subtitles.currentLine"
        class="partial-line mt-2 border-t border-white/10 pt-2 text-center"
        data-testid="overlay-partial"
        :style="{ fontSize }"
      >
        {{ subtitles.currentLine.text }}
      </div>

      <!-- 状态指示（点击窗体切换显示，T02 起常驻电平条） -->
      <div
        v-if="showStatus"
        class="mt-2 flex items-center justify-center gap-2 text-xs text-white/50"
        data-testid="overlay-status"
        @click="onBodyClick"
      >
        <span
          class="inline-block rounded-sm bg-white/20"
          :style="{ height: levelHeight, width: '6px' }"
        />
        <span>{{ session.state }}</span>
        <span v-if="session.lastError" class="text-red-300">{{ session.lastError.userHint }}</span>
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
