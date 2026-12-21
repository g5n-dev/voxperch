<script setup lang="ts">
import { computed, ref, watch } from "vue";
import type { DisplayMode, SubtitleLine as Line } from "@/types";
import { useSettingsStore } from "@/stores/settings";
import CaptionWords from "./CaptionWords.vue";
import SubtitleLine from "./SubtitleLine.vue";

const props = defineProps<{
  line?: Pick<Line, "id" | "sourceText" | "translatedText">;
  partial: string;
  mode: DisplayMode;
}>();
const settings = useSettingsStore();
const viewport = ref<HTMLElement>();
const showPartial = computed(() => props.partial && props.mode !== "translation");
// Keep the newest words and translation in view, including late translation updates.
function revealLatest() {
  if (viewport.value) viewport.value.scrollTop = viewport.value.scrollHeight;
}
watch(
  () => [
    props.partial,
    props.mode,
    settings.captionCSS,
    settings.state.keywordEffect,
    settings.state.keywords,
    props.line?.sourceText,
    props.line?.translatedText,
    settings.fontSize,
    viewport.value,
  ],
  revealLatest,
  { flush: "post" },
);
</script>
<template>
  <div
    class="caption-text"
    :class="settings.state.captionStyle"
    data-testid="overlay-lines"
    :style="{
      ...settings.captionCSS,
      fontSize: 'calc(' + settings.fontSize + 'px * var(--caption-scale, 1))',
    }"
  >
    <div class="caption-copy" ref="viewport">
      <div v-if="showPartial" class="partial-line" data-testid="overlay-partial">
        <CaptionWords :text="partial" line-id="partial" />
      </div>
      <SubtitleLine
        v-else-if="line"
        @reflow="revealLatest"
        :line="line"
        :display-mode="mode"
        font-size="1em"
      />
    </div>
  </div>
</template>
<style scoped>
.caption-text {
  width: fit-content;
  max-width: 100%;
  margin-inline: auto;
  padding: 0.31em 0.65em 0.36em;
  text-align: center;
  border-radius: var(--sub-round);
  background: var(--sub-ground);
  color: var(--sub-color);
  font-family: var(--sub-font);
  font-weight: var(--sub-weight);
  letter-spacing: var(--sub-track);
  -webkit-text-stroke: var(--sub-edge);
  paint-order: stroke fill;
  text-shadow: var(--sub-shadow);
  box-shadow:
    0 3px 12px #08070e24,
    inset 0 0 0 1px #ffffff1c;
}
.caption-copy {
  max-height: var(--caption-limit, 150px);
  overflow-y: auto;
  overflow-wrap: anywhere;
  text-wrap: wrap;
  line-break: strict;
  scrollbar-width: none;
  padding-inline: 0.07em;
}
.caption-copy::-webkit-scrollbar {
  display: none;
}
.caption-text :deep(.final-line),
.caption-text :deep(.partial-line),
.caption-text :deep(.translated-line) {
  color: inherit;
  font-weight: inherit;
  text-wrap: wrap;
}
.caption-text :deep(.original) {
  font-family: -apple-system, "PingFang SC", "Microsoft YaHei", sans-serif;
  -webkit-text-stroke: 0;
  font-size: 0.74em;
  color: var(--sub-secondary);
  font-weight: 450;
  letter-spacing: 0.005em;
  line-height: 1.29;
  margin-bottom: 0.13em;
}
.caption-text.cinema {
  background: var(--sub-stage);
  box-shadow: none;
}
@media (prefers-reduced-transparency: reduce) {
  .caption-text {
    background: var(--sub-solid);
  }
}
</style>
