<script setup lang="ts">
import { ref, onMounted, onUnmounted, computed, watch } from "vue";
import { WaterSurface, motionOf, rgb, type WaterMode, type WaterStyle } from "@/effects/water";
import { ParticleField, type FieldPhase } from "@/effects/field";
import { pointRenderer } from "@/effects/points";
import { useSubtitlesStore } from "@/stores/subtitles";
const props = defineProps<{
  mode: WaterMode;
  styleOptions: WaterStyle;
  phase?: FieldPhase;
  impulse?: number;
  demoLevel?: number;
}>();
const emit = defineEmits<{ mark: [x: number, y: number]; interact: [] }>();
const canvas = ref<HTMLCanvasElement>();
const aperture = ref<HTMLElement>();
let fieldWidth = 1,
  fieldHeight = 1,
  targetWidth = 1,
  targetHeight = 1;
const sky = computed(() => rgb(props.styleOptions.color).join(","));
const subs = useSubtitlesStore();
const field = new ParticleField();
const surface = new WaterSurface();
let renderer: ReturnType<typeof pointRenderer>;
let resize: ResizeObserver | undefined;
let reduced: MediaQueryList | undefined;
let frame: number | undefined;
let previous: number | undefined;
let deadline = 0;
const framePeriod = 1000 / 60;
let w = 0,
  h = 0,
  dpr = 1;
let pointer = -1,
  startX = 0,
  startY = 0,
  lastDrop = 0,
  lastTap = -500,
  lastX = 0,
  lastY = 0,
  moved = false;
let disposed = false;
const still = () => !!reduced?.matches || motionOf(props.styleOptions) === "still";
const canDraw = () => !!renderer && w > 0 && h > 0 && !disposed && !document.hidden;
function stopClock() {
  if (frame !== undefined) cancelAnimationFrame(frame);
  frame = previous = undefined;
}
function schedule() {
  if (!canDraw()) {
    stopClock();
    return;
  }
  if (still()) {
    stopClock();
    paint(0, true);
    return;
  }
  if (frame === undefined) frame = requestAnimationFrame(animate);
}
function animate(now: number) {
  frame = undefined;
  if (!canDraw() || still()) {
    schedule();
    return;
  }
  frame = requestAnimationFrame(animate);
  // Keep the fractional remainder. Restarting the threshold at each paint
  // causes a 60 Hz display to skip alternate frames when timestamps jitter.
  const slack = 1.5;
  if (previous !== undefined && now + slack < deadline) return;
  const dt = previous === undefined ? 0 : Math.min(0.05, Math.max(0, now - previous) / 1000);
  if (previous === undefined) deadline = now;
  deadline += (1 + Math.floor((now + slack - deadline) / framePeriod)) * framePeriod;
  previous = now;
  paint(dt, false);
}
function paint(dt: number, stationary: boolean) {
  const orbit = props.mode === "orbit";
  const style = props.styleOptions;
  const level = props.demoLevel ?? subs.audioLevel;
  const ratio = Math.max(0.95, w / h);
  field.advance(dt, style, level);
  if (!orbit) surface.advance(dt, style, level, ratio);
  // Only the rings move into the available reading area. Input and sparks still span the full stage.
  const blend = stationary ? 1 : 1 - Math.exp(-dt * 16);
  fieldWidth += (targetWidth - fieldWidth) * blend;
  fieldHeight += (targetHeight - fieldHeight) * blend;
  const n = orbit
    ? field.project(surface.vertices, style, w, h, dpr, fieldWidth, fieldHeight)
    : surface.project(props.mode, style, w, h, dpr);
  if (!stationary) field.affect(surface.vertices, n, w, h);
  const total = stationary ? n : field.sparks(surface.vertices, n, w, h, dpr);
  renderer?.paint(surface.vertices, total, style.color);
}
function measure() {
  const el = canvas.value!;
  w = el.clientWidth;
  h = el.clientHeight;
  dpr = Math.min(2, window.devicePixelRatio || 1);
  if (!w || !h) {
    stopClock();
    return;
  }
  targetWidth = (aperture.value?.clientWidth || w) / w;
  targetHeight = (aperture.value?.clientHeight || h) / h;
  if (el.width !== Math.round(w * dpr)) el.width = Math.round(w * dpr);
  if (el.height !== Math.round(h * dpr)) el.height = Math.round(h * dpr);
  schedule();
}
function pause(event: Event) {
  event.preventDefault();
  stopClock();
  renderer = undefined;
}
function initialize() {
  const el = canvas.value!;
  try {
    renderer = pointRenderer(el);
  } catch {
    // A WebGL context that fails shader compilation cannot switch modes.
    const fallback = document.createElement("canvas");
    fallback.style.cssText = "position:absolute;inset:0;width:100%;height:100%;touch-action:none;";
    el.replaceWith(fallback);
    canvas.value = fallback;
    resize?.unobserve(el);
    resize?.observe(fallback);
    renderer = pointRenderer(fallback, true);
  }
  measure();
}
function position(e: PointerEvent) {
  const rect = canvas.value!.getBoundingClientRect();
  return { x: (e.clientX - rect.left) / w, y: (e.clientY - rect.top) / h };
}
function press(e: PointerEvent) {
  if (e.button !== 0 || pointer !== -1 || !w || !h) return;
  pointer = e.pointerId;
  startX = e.clientX;
  startY = e.clientY;
  moved = false;
  (e.currentTarget as HTMLElement).setPointerCapture?.(pointer);
  const { x, y } = position(e);
  emit("interact");
  if (still() || props.styleOptions.touch === 0) return;
  field.hover(x, y, true);
  const force = (props.styleOptions.touch ?? 70) / 70;
  field.pulse(x, y, force * (props.styleOptions.motion === "dynamic" ? 1 : 0.28));
  if (props.mode !== "orbit") surface.drop(x, y, Math.max(0.95, w / h), force);
}
function move(e: PointerEvent) {
  if (!w || !h || (pointer !== -1 && e.pointerId !== pointer)) return;
  const held = pointer === e.pointerId;
  if (held && Math.hypot(e.clientX - startX, e.clientY - startY) > 7) moved = true;
  if (still() || props.styleOptions.touch === 0) return;
  const { x, y } = position(e);
  field.hover(x, y, held);
  if (held && moved && e.timeStamp - lastDrop > 95) {
    lastDrop = e.timeStamp;
    const force = (props.styleOptions.touch ?? 70) / 70;
    if (props.mode !== "orbit") surface.drop(x, y, Math.max(0.95, w / h), 0.6 * force);
    if (props.styleOptions.motion === "dynamic") field.pulse(x, y, 0.36 * force);
  }
}
function leave() {
  if (pointer === -1) field.leave();
}
function release(e: PointerEvent) {
  if (e.pointerId !== pointer) return;
  pointer = -1;
  field.leave();
  if (e.type !== "pointerup" || moved) {
    lastTap = -500;
    return;
  }
  const near = Math.hypot(e.clientX - lastX, e.clientY - lastY) < 32;
  if (e.timeStamp - lastTap < 340 && near) {
    emit("mark", e.clientX, e.clientY);
    lastTap = -500;
  } else {
    lastTap = e.timeStamp;
    lastX = e.clientX;
    lastY = e.clientY;
  }
}
function fly(fromX: number, fromY: number, toX: number, toY: number) {
  if (still() || !w || !h || props.styleOptions.touch === 0) return;
  const box = canvas.value!.getBoundingClientRect();
  field.send((fromX - box.left) / w, (fromY - box.top) / h, (toX - box.left) / w, (toY - box.top) / h);
}
defineExpose({ fly });
watch(
  () => props.styleOptions.touch,
  (v) => {
    if (v === 0) field.clearEffects();
  },
);
watch(
  () => props.phase,
  (phase) => {
    field.setPhase(phase || "idle", props.styleOptions.motion === "dynamic" && !still());
  },
  { immediate: true },
);
watch(
  () => props.impulse,
  () => {
    if (props.styleOptions.motion === "dynamic" && !still() && props.styleOptions.touch !== 0)
      field.pulse(0.5, 0.5, 1.3);
  },
);
watch(() => [props.mode, props.styleOptions], schedule, { deep: true });
onMounted(() => {
  if (typeof window.matchMedia !== "function" || typeof ResizeObserver === "undefined") return;
  reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  reduced.addEventListener("change", schedule);
  document.addEventListener("visibilitychange", schedule);
  resize = new ResizeObserver(measure);
  initialize();
  resize.observe(canvas.value!);
  resize.observe(aperture.value!);
});
onUnmounted(() => {
  disposed = true;
  stopClock();
  resize?.disconnect();
  renderer?.dispose();
  document.removeEventListener("visibilitychange", schedule);
  reduced?.removeEventListener("change", schedule);
});
</script>
<template>
  <div
    class="water"
    :class="{ orbital: mode === 'orbit', calm: styleOptions.motion !== 'dynamic' }"
    :style="{ '--tint': sky }"
    aria-hidden="true"
    @pointerdown="press"
    @pointermove.passive="move"
    @pointerup="release"
    @pointerleave="leave"
    @pointercancel="release"
    @lostpointercapture="release"
  >
    <canvas ref="canvas" @webglcontextlost="pause" @webglcontextrestored="initialize" />
    <span ref="aperture" class="aperture" />
  </div>
</template>
<style scoped>
.water,
.water canvas,
.water:after,
.water:before {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
}
.water {
  overflow: hidden;
  touch-action: none;
  cursor: grab;
  background: radial-gradient(ellipse at 40% 32%, rgba(var(--tint), 0.16), transparent 65%), #030a16;
}
.water:active {
  cursor: grabbing;
}
.water:after,
.water:before {
  content: "";
  pointer-events: none;
}
.water:after {
  background:
    radial-gradient(ellipse 48% 41% at 50% 54%, #030a16e8, #030a16a8 46%, transparent),
    linear-gradient(#02071294, transparent 24%, transparent 78%, #010715ab);
}
.water.orbital {
  background:
    radial-gradient(ellipse 52% 56% at 50% 50%, #040912 25%, rgba(var(--tint), 0.09) 64%, transparent 98%),
    #050b12;
}
.aperture {
  position: absolute;
  width: var(--field-width, 100%);
  height: var(--field-height, 100%);
  inset: 0;
  pointer-events: none;
}
.orbital .aperture {
  background: radial-gradient(ellipse 34% 29% at center, #030a15dd 0%, #030a1591 57%, transparent 94%);
}
.orbital.calm .aperture {
  background: radial-gradient(
    ellipse 40% 35% at center,
    #040c17f5 12%,
    #040c17df 51%,
    #040c1775 74%,
    transparent 100%
  );
}
.orbital:after {
  background: linear-gradient(#050b12, transparent 16%, transparent 82%, #050b12);
}
.orbital:before {
  background:
    radial-gradient(ellipse 32% 46% at 22% 48%, rgba(var(--tint), 0.095), transparent),
    radial-gradient(ellipse 32% 46% at 78% 52%, rgba(var(--tint), 0.085), transparent);
}
</style>
