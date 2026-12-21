import { computed, ref, watch, onUnmounted, type Ref } from "vue";
import { useSettingsStore } from "@/stores/settings";
import { matchScene, type SceneId } from "./sceneMatcher";
import type { SubtitleLine } from "@/types";
export const names: Record<SceneId, string> = {
  coast: "海岸",
  city: "城市",
  forest: "森林",
  mountain: "山谷",
  night: "星空",
  rain: "雨天",
  room: "室内",
  field: "田野",
  desert: "沙漠",
  snow: "雪景",
};
export const sceneURL = (name: SceneId) => import.meta.env.BASE_URL + "scenes/" + name + ".png";

export function useScene(final: Ref<SubtitleLine | undefined>, running: Ref<boolean>) {
  const settings = useSettingsStore();
  const selected = ref<SceneId>("coast");
  const recent = new Map<string, SceneId | undefined>();
  let lastChange = 0;
  let scheduled: ReturnType<typeof setTimeout>;
  const mode = computed(() => settings.state.sceneMode);
  const scene = computed(() => (mode.value === "auto" ? selected.value : mode.value));
  function clear() {
    clearTimeout(scheduled);
    recent.clear();
    lastChange = 0;
  }
  watch([running, mode], clear, { flush: "sync" });
  watch(
    () => [mode.value, running.value, final.value?.id, final.value?.sourceText, final.value?.translatedText],
    () => {
      if (mode.value !== "auto" || !final.value) return;
      const line = final.value;
      const hit = matchScene(line.sourceText, line.translatedText);
      recent.set(line.id, hit?.scene);
      if (recent.size > 3) recent.delete(recent.keys().next().value!);
      if (!hit || (hit.score < 3 && [...recent.values()].filter((id) => id === hit.scene).length < 2)) return;
      clearTimeout(scheduled);
      if (hit.scene === selected.value) return;
      const change = () => {
        selected.value = hit.scene;
        lastChange = Date.now();
      };
      const delay = lastChange + 4000 - Date.now();
      if (running.value && lastChange && delay > 0) scheduled = setTimeout(change, delay);
      else change();
    },
    { immediate: true },
  );
  onUnmounted(clear);
  return { scene, mode };
}
