import { computed, onUnmounted, ref, watch } from "vue";
import { useSettingsStore } from "@/stores/settings";
import { useSubtitlesStore } from "@/stores/subtitles";

import { sceneIds } from "./sceneMatcher";
import { sceneExample } from "./sceneExamples";

/** Keep the just-translated line legible when the next utterance has already begun. */
export function useCaption() {
  const settings = useSettingsStore();
  const subs = useSubtitlesStore();
  const line = computed(() => subs.visibleLines.at(-1));
  const reading = ref(false);
  let hold: ReturnType<typeof setTimeout>;
  watch(
    () => [line.value?.id, line.value?.translatedText],
    () => {
      clearTimeout(hold);
      reading.value = !!line.value;
      if (reading.value) {
        hold = setTimeout(
          () => {
            reading.value = false;
          },
          line.value?.translatedText ? 1450 : 950,
        );
      }
    },
  );
  onUnmounted(() => clearTimeout(hold));
  const partial = computed(() => (reading.value ? "" : subs.currentLine?.text || ""));
  // A fixed background cycles within its own examples. In automatic mode
  // the preview controls both the image and text, independent of keyword matching.
  const example = ref(0);
  const sceneMode = computed(() => settings.state.sceneMode);
  watch(
    sceneMode,
    () => {
      example.value = 0;
    },
    { flush: "sync" },
  );
  const previewScene = computed(() =>
    sceneMode.value === "auto" ? sceneIds[example.value % sceneIds.length] : sceneMode.value,
  );
  const preview = computed(() =>
    sceneExample(
      previewScene.value,
      sceneMode.value === "auto" ? Math.floor(example.value / sceneIds.length) : example.value,
      settings.sourceLocale,
      settings.targetLang,
    ),
  );
  const sample = computed(() => preview.value.line);
  const exampleTitle = computed(() => preview.value.title);
  const nextExample = () => {
    example.value++;
  };
  return { line, partial, sample, exampleTitle, previewScene, nextExample };
}
