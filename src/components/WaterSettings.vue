<script setup lang="ts">
import { PhCheck, PhX } from "@phosphor-icons/vue";
import { defaultWater, motionOf, type Motion, type WaterStyle } from "@/effects/water";
const props = defineProps<{ modelValue: WaterStyle }>();
const emit = defineEmits<{ "update:modelValue": [style: WaterStyle]; close: [] }>();
const motionNames = { calm: "舒缓", dynamic: "原动态", still: "静止" } as const;
function choose(motion: Motion) {
  // The old speed slider supported zero. Choosing motion explicitly resumes it.
  const speed = motion !== "still" && !props.modelValue.speed ? defaultWater.speed : props.modelValue.speed;
  set({ motion, speed });
}
const colors = {
  海蓝: "#60ceff",
  薄荷: "#5ef1c6",
  月白: "#dae9ff",
  琥珀: "#ffc176",
  珊瑚: "#ff8d99",
  紫罗兰: "#af96ff",
};
const labels = { height: "波幅", density: "粒子密度", speed: "速度", touch: "交互强度" };
function set(change: Partial<WaterStyle>) {
  emit("update:modelValue", { ...props.modelValue, ...change });
}
</script>
<template>
  <section class="sheet water-settings">
    <h2>
      动态背景<button aria-label="关闭动态设置" @click="emit('close')"><PhX size="17" /></button>
    </h2>
    <div class="motion-options" role="group" aria-label="背景动效">
      <button
        v-for="(title, key) in motionNames"
        :key="key"
        type="button"
        :data-testid="'motion-' + key"
        :aria-pressed="motionOf(modelValue) === key"
        @click="choose(key)"
      >
        {{ title }}
      </button>
    </div>
    <div class="swatches" role="group" aria-label="粒子颜色">
      <button
        v-for="(color, name) in colors"
        :key="name"
        :aria-label="name"
        :title="name"
        :style="{ backgroundColor: color }"
        :aria-pressed="color === modelValue.color"
        @click="set({ color })"
      >
        <PhCheck v-if="modelValue.color === color" size="15" weight="bold" />
      </button>
      <label class="wheel" title="自定义颜色"
        ><input
          type="color"
          aria-label="自定义颜色"
          :value="modelValue.color"
          @input="set({ color: ($event.target as HTMLInputElement).value })"
      /></label>
    </div>
    <label v-for="(label, key) in labels" :key="key" class="slider">
      {{ label
      }}<input
        type="range"
        :aria-label="label"
        min="0"
        max="100"
        :disabled="motionOf(modelValue) === 'still' && (key === 'speed' || key === 'touch')"
        :value="modelValue[key]"
        @input="set({ [key]: Number(($event.target as HTMLInputElement).value) })"
      />
      <output>{{ key === "speed" && motionOf(modelValue) === "still" ? "静止" : modelValue[key] }}</output>
    </label>
    <div class="bottom">
      <label
        ><input
          type="checkbox"
          :disabled="motionOf(modelValue) === 'still'"
          :checked="modelValue.reactive"
          @change="set({ reactive: !modelValue.reactive })"
        />跟随音量</label
      >
      <button @click="set(defaultWater)">恢复默认</button>
    </div>
    <p class="motion-note">系统已开启减少动态效果，当前显示静态背景。</p>
  </section>
</template>
<style scoped>
.water-settings {
  left: 0;
  right: auto;
  width: 300px;
}
.motion-options {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  padding: 3px;
  gap: 3px;
  border-radius: 10px;
  background: #0c1420;
  border: 1px solid var(--edge);
  margin-top: 12px;
}
.motion-options button {
  border-radius: 7px;
  min-height: 29px;
  color: var(--subtle);
  font-size: 13px;
}
.motion-options button[aria-pressed="true"] {
  background: #24384a;
  color: var(--accent);
  font-weight: 600;
}
.swatches,
.bottom,
.bottom label {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.swatches {
  margin: 13px 0;
}
.swatches button {
  color: #0b1525;
}
.swatches button,
.wheel {
  border-radius: 50%;
  width: 26px;
  height: 26px;
  box-shadow: inset 0 0 0 1px #06182e19;
  display: grid;
  place-items: center;
}
.swatches button[aria-pressed="true"] {
  outline: 1px solid var(--accent);
  outline-offset: 2px;
}
.wheel {
  background: conic-gradient(#fe656c, #fccc50, #6de996, #5dc8ed, #b490fa, #fe656c);
  position: relative;
  overflow: hidden;
}
.wheel:before {
  content: "";
  border-radius: 50%;
  width: 13px;
  height: 13px;
  background: white;
}
.wheel input {
  inset: 0;
  position: absolute;
  opacity: 0;
  width: 100%;
  height: 100%;
  cursor: pointer;
}
.slider {
  display: grid;
  grid-template-columns: 58px minmax(0, 1fr) 32px;
  align-items: center;
  gap: 9px;
  min-height: 37px;
}
input {
  accent-color: var(--accent);
  min-width: 0;
}
output {
  font-variant-numeric: tabular-nums;
  color: var(--subtle);
  text-align: right;
}
.bottom {
  border-top: 1px solid var(--edge);
  padding-top: 12px;
  margin-top: 7px;
}
.bottom label {
  gap: 7px;
}
.bottom button {
  color: var(--accent);
}
.motion-note {
  display: none;
}
@media (prefers-reduced-motion: reduce) {
  .motion-note {
    display: block;
  }
}
</style>
