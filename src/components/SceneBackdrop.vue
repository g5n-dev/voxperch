<script setup lang="ts">
import { watch, ref, onUnmounted } from "vue";
import { sceneURL } from "@/composables/useScene";
import type { SceneId } from "@/composables/sceneMatcher";
const props = defineProps<{ scene: SceneId | "plain" }>();
const url = (id: SceneId | "plain") => (id === "plain" ? "" : sceneURL(id));
const active = ref(url(props.scene));
const fading = ref("");
let timer: ReturnType<typeof setTimeout>;
// Keep the last loaded image on top until the replacement is ready. The
// first image needs no decode promise or animation frame to become visible.
watch(
  () => props.scene,
  (id, old) => {
    clearTimeout(timer);
    fading.value = url(old);
    active.value = url(id);
    if (id === "plain") fade();
  },
);
const loaded = ref("");
function fade() {
  loaded.value = active.value;
  clearTimeout(timer);
  timer = setTimeout(() => {
    fading.value = "";
  }, 760);
}
onUnmounted(() => clearTimeout(timer));
</script>
<template>
  <div class="scenery" aria-hidden="true">
    <img
      v-if="active"
      :key="'active' + active"
      :src="active"
      @load="fade"
      @error="fade"
      alt=""
      draggable="false"
    />
    <img
      v-if="fading"
      :key="'last' + fading"
      :class="{ old: loaded === active }"
      :src="fading"
      alt=""
      draggable="false"
    />
  </div>
</template>
<style scoped>
.scenery,
.scenery img,
.scenery:after {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
}
.scenery {
  overflow: hidden;
  background: #233242;
}
.scenery img {
  object-fit: cover;
}
.scenery:after {
  content: "";
  background: linear-gradient(180deg, #0817245c, transparent 30%, #06132230 47%, #040f1d7a 80%, #04101dab);
}
.old {
  animation: dissolve 0.72s ease both;
}
@keyframes dissolve {
  from {
    opacity: 1;
  }
  to {
    opacity: 0;
  }
}
@media (prefers-reduced-motion: reduce) {
  .old {
    animation: none;
    opacity: 0;
  }
}
</style>
