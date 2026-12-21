<script setup lang="ts">
import { useSubtitlesStore } from "@/stores/subtitles";
import { PhSpinnerGap, PhStop, PhWaveform } from "@phosphor-icons/vue";
defineProps<{ label: string; busy: boolean; active: boolean; disabled: boolean }>();
const emit = defineEmits<{ toggle: [] }>();
const subs = useSubtitlesStore();
</script>

<template>
  <button
    type="button"
    class="capture"
    :title="label + '（空格键）'"
    :aria-label="label"
    :aria-busy="busy"
    :disabled="disabled || busy"
    data-testid="capture-toggle"
    :data-running="active"
    :style="{ '--power': Math.min(1, Math.sqrt(subs.audioLevel * 6)) }"
    @click="emit('toggle')"
  >
    <span class="disc" aria-hidden="true">
      <span class="cap">
        <PhSpinnerGap v-if="busy" class="spinner" weight="bold" size="25" />
        <PhStop v-else-if="active" weight="fill" size="26" />
        <PhWaveform v-else weight="bold" size="30" />
      </span>
    </span>
    <span class="cap-label">{{ label }}</span>
  </button>
</template>

<style scoped>
.disc {
  background: #101d29;
  box-shadow: 0 2px 5px #030a1238;
}
.disc::after {
  content: "";
  position: absolute;
  inset: 0;
  border: 1px solid #a3cfdf;
  border-radius: inherit;
  opacity: 0.24;
  pointer-events: none;
}
.cap {
  color: #0b2d3a;
  background: #7adfe9;
  box-shadow:
    inset 0 1px 0 #ffffff4d,
    inset 0 -1px 0 #07172438;
}
.capture[data-running="true"]:enabled {
  color: #acede0;
}
.capture[data-running="true"]:enabled .disc::after {
  border-color: #80dfd0;
  opacity: 0.42;
}
.capture[data-running="true"]:enabled .cap {
  background: #203d49;
  color: #a2f3df;
  box-shadow: inset 0 0 0 1px #87e7d990;
}
.capture:disabled {
  opacity: 1;
  color: #90a3b6;
}
.capture:disabled .cap {
  color: inherit;
  background: #283847;
  box-shadow: inset 0 0 0 1px #b4cde11a;
}
.capture[aria-busy="true"] {
  color: #abe5ee;
}
@media (hover: hover) {
  .capture:enabled:hover .cap {
    filter: brightness(1.08);
  }
}
button.capture:enabled:active {
  transform: none;
}
.capture:enabled:active .cap {
  filter: brightness(0.92);
}
@media (prefers-reduced-motion: no-preference) {
  .cap {
    transition: filter 0.12s ease-out;
  }
  .capture[data-running="true"]:enabled .disc::after {
    opacity: calc(0.42 + 0.16 * var(--power));
    transition: opacity 0.25s linear;
  }
}
@media (prefers-reduced-motion: reduce) {
  .capture,
  .spinner {
    animation: none;
    transition: none;
  }
}
</style>
