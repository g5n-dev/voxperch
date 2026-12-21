<script setup lang="ts">
import { computed, shallowRef, watch } from "vue";
import { captionParts, localNames } from "@/composables/captionKeywords";
import { useSettingsStore } from "@/stores/settings";

const props = defineProps<{ text: string; lineId: string; muted?: boolean }>();
const emit = defineEmits<{ reflow: [] }>();
const settings = useSettingsStore();
const names = shallowRef<string[]>([]);
const enabled = computed(() => !props.muted && settings.state.keywordEffect !== "off");
watch(
  [enabled, () => props.lineId, () => props.text],
  ([on, id, text], _, cleanup) => {
    if (names.value.length) names.value = [];
    if (!on) return;
    const pending = localNames(text, id);
    if (!pending) return;
    let current = true;
    cleanup(() => {
      current = false;
    });
    void pending.then((results) => {
      if (current && results.length) names.value = results;
    });
  },
  { immediate: true, flush: "pre" },
);
// Native hints can arrive after the initial scroll and create an extra line.
watch(
  names,
  (results) => {
    if (results.length) emit("reflow");
  },
  { flush: "post" },
);
const parts = computed(() =>
  enabled.value ? captionParts(props.text, props.lineId, settings.state.keywords, names.value) : [],
);
</script>
<template>
  <template v-if="!enabled">{{ text }}</template>
  <template v-for="part in parts" :key="part.start">
    <strong
      v-if="part.highlight"
      class="caption-keyword"
      :class="{ together: part.text.length <= 4, emphatic: settings.state.keywordEffect === 'bold' }"
      >{{ part.text }}</strong
    >
    <template v-else>{{ part.text }}</template>
  </template>
</template>
<style scoped>
.caption-keyword {
  color: var(--sub-keyword);
  font-size: 1.15em;
  line-height: 0;
  font-weight: 750;
  letter-spacing: 0.016em;
  paint-order: stroke fill;
}
.caption-keyword.together {
  white-space: nowrap;
}
.caption-keyword.emphatic {
  font-size: 1.26em;
  font-weight: 800;
  background: linear-gradient(
    transparent 87%,
    color-mix(in srgb, currentColor 36%, transparent) 87%,
    color-mix(in srgb, currentColor 36%, transparent) 96%,
    transparent 96%
  );
  -webkit-box-decoration-break: clone;
  box-decoration-break: clone;
}
</style>
