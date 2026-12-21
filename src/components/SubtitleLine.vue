<script setup lang="ts">
import { computed } from "vue";

import CaptionWords from "./CaptionWords.vue";
import type { DisplayMode } from "@/types";

/**
 * 单条 final 字幕行（T05 从 OverlayView 抽取组件化）：
 * 按显示模式渲染——source 仅原文 / translation 仅译文 / bilingual 双语。
 * 当前行 partial 由 OverlayView 直渲染（不进本组件）。
 */
const props = withDefaults(
  defineProps<{
    line: { id?: string; sourceText: string; translatedText?: string };
    fontSize?: string;
    displayMode?: DisplayMode;
  }>(),
  {
    fontSize: "28px",
    displayMode: "bilingual",
  },
);

defineEmits<{ reflow: [] }>();
const showSource = computed(() => props.displayMode === "source" || props.displayMode === "bilingual");
/** 仅译文模式下译文未回填时回落原文（避免空白行闪烁） */
const showTranslation = computed(() => {
  if (props.displayMode === "source") return false;
  if (props.displayMode === "translation") return true;
  return Boolean(props.line.translatedText);
});
/** 仅译文模式下无译文时的占位原文（低透明度） */
const fallbackSourceInTranslationOnly = computed(
  () => props.displayMode === "translation" && !props.line.translatedText,
);
</script>

<template>
  <div class="final-line leading-snug" :style="{ fontSize }" data-testid="subtitle-line">
    <div v-if="showSource" :class="{ original: showTranslation && line.translatedText }">
      <CaptionWords
        @reflow="$emit('reflow')"
        :text="line.sourceText"
        :line-id="line.id || ''"
        :muted="showTranslation && !!line.translatedText"
      />
    </div>
    <div v-if="showTranslation && line.translatedText" class="translated-line mt-0.5">
      <CaptionWords @reflow="$emit('reflow')" :text="line.translatedText" :line-id="line.id || ''" />
    </div>
    <div v-else-if="fallbackSourceInTranslationOnly" class="final-line opacity-50">
      <CaptionWords @reflow="$emit('reflow')" :text="line.sourceText" :line-id="line.id || ''" /><span
        class="translated-line"
        >（翻译中…）</span
      >
    </div>
  </div>
</template>
