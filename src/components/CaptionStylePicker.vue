<script setup lang="ts">
import { computed, ref } from "vue";
import { PhArrowCounterClockwise, PhCheck, PhX } from "@phosphor-icons/vue";
import {
  captionThemes,
  captionIds,
  captionFonts,
  captionWeights,
  captionEdges,
  captionVariables,
  lettering,
  type Lettering,
} from "@/captions";
import { useSettingsStore } from "@/stores/settings";
import { portable } from "@/ports/native";
import type { DisplayMode, SubtitleLine } from "@/types";
import KeywordSettings from "./KeywordSettings.vue";
import CaptionText from "./CaptionText.vue";

defineProps<{
  open: boolean;
  line?: SubtitleLine;
  mode: DisplayMode;
  scenery: { backgroundImage?: string };
}>();
defineEmits<{ close: [] }>();
const settings = useSettingsStore();
const editingWords = ref(false);
const state = settings.state;
const choices = computed(() =>
  captionIds.map((id) => ({
    id,
    name: captionThemes[id].name,
    css: captionVariables(id, state.captionLettering),
  })),
);
const active = computed(() => lettering(state.captionStyle, state.captionLettering));
const customized = computed(() => !!state.captionLettering[state.captionStyle]);
const colors = [
  ["雪白", "#ffffff"],
  ["冰蓝", "#a3ecff"],
  ["薄荷", "#8df3d2"],
  ["暖金", "#ffdf98"],
  ["杏橙", "#ffb28e"],
  ["浅樱", "#ffc6d9"],
  ["薰衣草", "#d8c1ff"],
  ["青墨", "#143e3a"],
] as const;
const customColor = computed(() => !colors.some(([, hex]) => hex === active.value.color));
function change(field: keyof Lettering, e: Event) {
  const control = e.target as HTMLSelectElement | HTMLInputElement;
  settings.updateLettering({ [field]: control.value });
}
</script>
<template>
  <section class="sheet style-sheet" aria-label="字幕外观">
    <h2>
      字幕样式
      <span class="actions">
        <button
          type="button"
          class="reset"
          :disabled="!customized"
          aria-label="重置当前样式"
          title="恢复这套样式的默认字体和颜色"
          @click="settings.updateLettering(null)"
        >
          <PhArrowCounterClockwise size="14" />重置
        </button>
        <button type="button" aria-label="关闭样式设置" @click="$emit('close')"><PhX size="17" /></button>
      </span>
    </h2>
    <div class="style-demo" :style="scenery">
      <CaptionText v-if="open" :line="line" partial="" :mode="mode" />
    </div>
    <KeywordSettings :open="open" @editing="editingWords = $event" />
    <div v-show="!editingWords">
      <div role="group" aria-label="字幕样式选择" class="theme-picks">
        <button
          v-for="item in choices"
          :key="item.id"
          type="button"
          :style="item.css"
          :data-testid="'theme-' + item.id"
          :aria-pressed="state.captionStyle === item.id"
          @click="settings.setCaptionStyle(item.id)"
        >
          <span>{{ item.name }}</span
          ><PhCheck v-if="state.captionStyle === item.id" size="11" weight="bold" />
        </button>
      </div>
      <div class="type-picks">
        <select
          aria-label="字幕字体"
          data-testid="caption-face"
          :value="active.face"
          @change="change('face', $event)"
        >
          <option v-for="(font, id) in captionFonts" :key="id" :value="id">{{ font.name }}</option>
        </select>
        <select
          aria-label="字幕字重"
          data-testid="caption-weight"
          :value="active.weight"
          @change="change('weight', $event)"
        >
          <option v-for="(weight, id) in captionWeights" :key="id" :value="id">{{ weight.name }}</option>
        </select>
        <select
          aria-label="字幕描边"
          data-testid="caption-edge"
          :value="active.edge"
          @change="change('edge', $event)"
        >
          <option v-for="(edge, id) in captionEdges" :key="id" :value="id">{{ edge.name }}</option>
        </select>
      </div>
      <div role="group" aria-label="文字颜色" class="palette">
        <button
          v-for="[name, hex] in colors"
          :key="hex"
          type="button"
          :aria-label="'字色' + name"
          :title="name"
          :style="{ '--ink-chip': hex }"
          :aria-pressed="active.color === hex"
          @click="settings.updateLettering({ color: hex })"
        >
          <PhCheck
            v-if="active.color === hex"
            :color="name === '青墨' ? 'white' : '#192a35'"
            size="13"
            weight="bold"
          />
        </button>
        <label
          class="wheel"
          :class="{ chosen: customColor }"
          :style="customColor ? { '--ink-chip': active.color } : undefined"
          title="自选文字颜色"
        >
          <input
            type="color"
            aria-label="自选文字颜色"
            :value="active.color"
            @change="change('color', $event)"
          />
        </label>
      </div>
      <label class="size-control"
        >字号
        <input
          aria-label="字幕字号"
          type="range"
          min="16"
          max="48"
          step="2"
          :value="settings.fontSize"
          data-testid="font-size-slider"
          @input="settings.setFontSize(Number(($event.target as HTMLInputElement).value))"
        />
        <span class="digits" data-testid="font-size-value">{{ settings.fontSize }}px</span>
      </label>
      <label v-if="!portable" class="fade-control"
        >无新字幕时
        <select
          aria-label="自动隐藏时间"
          :value="state.fadeSeconds"
          @change="settings.setFadeSeconds(Number(($event.target as HTMLSelectElement).value))"
        >
          <option v-for="seconds in [3, 5, 8, 0]" :value="seconds" :key="seconds">
            {{ seconds ? seconds + " 秒后隐藏" : "始终显示" }}
          </option>
        </select>
      </label>
    </div>
  </section>
</template>
<style scoped>
.style-sheet {
  width: 362px;
  padding: 13px 16px 10px;
  scrollbar-width: thin;
  scrollbar-color: #3b5063 transparent;
  overscroll-behavior: contain;
}
.actions,
.reset,
.fade-control,
.size-control,
.palette {
  display: flex;
  align-items: center;
}
.actions {
  gap: 14px;
}
.actions button {
  height: 24px;
}
.reset {
  font-size: 12px;
  gap: 4px;
  font-weight: 450;
}
.style-demo {
  --caption-scale: 0.58;
  --caption-limit: 53px;
  height: 74px;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  place-items: center;
  overflow: hidden;
  padding-inline: 6px;
  border-radius: 9px;
  background: linear-gradient(155deg, #405970, #152c39) center/cover;
  box-shadow: inset 0 0 0 1px #d9edff18;
}
.theme-picks,
.type-picks {
  display: grid;
  gap: 6px;
  margin-top: 7px;
}
.theme-picks {
  grid-template-columns: repeat(4, minmax(0, 1fr));
}
.theme-picks button {
  position: relative;
  display: grid;
  place-items: center;
  background: var(--sub-ground);
  color: var(--sub-color);
  border: 1px solid #8bacc63d;
  border-radius: 7px;
  height: 36px;
  line-height: 1.15;
}
.theme-picks span {
  font-family: var(--sub-font);
  font-weight: var(--sub-weight);
  font-size: 15px;
  letter-spacing: var(--sub-track);
  text-shadow: var(--sub-shadow);
  -webkit-text-stroke: var(--sub-edge);
  paint-order: stroke fill;
}
.theme-picks button[aria-pressed="true"] {
  border-color: var(--accent);
  box-shadow: 0 0 0 0.5px var(--accent);
}
.theme-picks button:hover {
  border-color: #b4d2dc;
}
.theme-picks svg {
  position: absolute;
  right: 2px;
  top: 2px;
  background: #88e6ee;
  color: #11313a;
  border-radius: 50%;
  padding: 1px;
}
.type-picks {
  grid-template-columns: 1fr 1fr 1.15fr;
}
.style-sheet select {
  min-width: 0;
  font-size: 13px;
  cursor: pointer;
  color: #dbe7f0;
  background-color: #101b26;
  height: 32px;
  padding-inline: 9px;
  border: 1px solid #344657;
  border-radius: 7px;
}
.style-sheet select:hover {
  border-color: #658696;
}
.palette {
  justify-content: space-between;
  gap: 2px;
  margin-block: 10px 4px;
}
.palette button,
.wheel {
  width: 28px;
  aspect-ratio: 1;
  position: relative;
  display: grid;
  place-items: center;
  min-width: 0;
  border-radius: 50%;
  cursor: pointer;
}
.palette button::before,
.wheel::before {
  content: "";
  position: absolute;
  inset: 3px;
  border-radius: inherit;
  background: var(--ink-chip);
  box-shadow: inset 0 0 0 1px #fff3;
}
.palette button:is([aria-pressed="true"], :hover),
.wheel:is(:hover, :focus-within, .chosen) {
  box-shadow: inset 0 0 0 1.5px var(--accent);
}
.palette svg {
  z-index: 1;
}
.wheel {
  --ink-chip: conic-gradient(#fd9baf, #ffd689, #96f4b9, #65dcfc, #b8a3ff, #fd9baf);
}
.wheel input {
  opacity: 0;
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  cursor: pointer;
}
.size-control,
.fade-control {
  min-height: 34px;
  gap: 14px;
  justify-content: space-between;
  font-size: 13px;
  color: #cbd9e8;
}
.size-control input {
  min-width: 0;
  flex: 1;
  accent-color: var(--accent);
}
.digits {
  font-size: 12px;
  color: var(--subtle);
  width: 35px;
  text-align: right;
}
.fade-control {
  border-top: 1px solid #bbd9fa1a;
  margin-top: 5px;
  padding-top: 7px;
}
.fade-control select {
  background: transparent;
  border-color: transparent;
  text-align: right;
  height: 27px;
  padding: 0;
}
@media (max-width: 390px) {
  .style-sheet {
    padding-inline: 11px;
  }
  .theme-picks span {
    font-size: 13px;
  }
  .style-sheet select {
    padding-inline: 4px;
    font-size: 12px;
  }
}

@media (max-width: 789px) {
  .stage .style-sheet {
    max-height: max(125px, calc(100dvh - 316px));
  }
  .style-sheet h2 {
    position: sticky;
    top: -13px;
    z-index: 2;
    padding-block: 9px;
    margin-block: -9px 2px;
    background-color: #1b2936;
  }
}
@media (max-width: 789px) and (max-height: 600px) {
  .style-sheet {
    padding-block: 10px;
  }
  .style-sheet h2 {
    top: -10px;
  }
  .style-demo {
    height: 59px;
    --caption-limit: 44px;
    --caption-scale: 0.46;
  }
  .theme-picks button {
    height: 31px;
  }
  .theme-picks,
  .type-picks {
    margin-top: 6px;
  }
  .palette {
    margin-block: 6px 0;
  }
}
</style>
