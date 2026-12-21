<script setup lang="ts">
import { useSubtitlesStore } from "@/stores/subtitles";
import { computed } from "vue";
import { PhWaveform } from "@phosphor-icons/vue";
defineProps<{ running: boolean; device: string }>();
const subs = useSubtitlesStore();
const db = computed(() => Math.round(20 * Math.log10(subs.audioLevel || 0)));
</script>

<template>
  <div class="device">
    <div v-if="running" class="level" aria-hidden="true">
      <i v-for="step in 14" :key="step" :class="{ on: db >= step * 4 - 60 }" />
    </div>
    <PhWaveform v-else size="16" weight="bold" /><span>{{ device }}</span>
    <span v-if="running" class="digits">{{ db > -60 ? db : "−∞" }} dBFS</span>
  </div>
</template>
