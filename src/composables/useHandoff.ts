import { emitTo, listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { ref, onMounted, onUnmounted, nextTick, type Ref } from "vue";
import type { SubtitleLine } from "@/types";
import { portable } from "@/ports/native";

function onWindow<T>(event: string, handle: (data: T) => void) {
  let off: (() => void) | undefined;
  let disposed = false;
  onMounted(async () => {
    if (portable || !("__TAURI_INTERNALS__" in window)) return;
    off = await listen<T>(event, (e) => handle(e.payload));
    if (disposed) off();
  });
  onUnmounted(() => {
    disposed = true;
    off?.();
  });
}

// Freeze both views to the same utterance while the native overlay flies out.
// Recognition keeps writing to the normal store throughout the transition.
export function useHandoff(current: Ref<SubtitleLine>, report: (e: unknown) => void) {
  const frozen = ref<SubtitleLine>();
  let ready: (() => void) | undefined;
  onWindow("caption-ready", () => ready?.());
  async function transfer(collapse: boolean) {
    if (frozen.value) return;
    frozen.value = { ...current.value };
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ack = new Promise<void>((resolve) => {
      ready = resolve;
      timer = setTimeout(resolve, 650);
    });
    try {
      await nextTick();
      await emitTo("overlay", "caption-handoff", frozen.value);
      await ack;
      const r = document.querySelector(".current")?.getBoundingClientRect();
      const rect = r ? [r.x, r.y, r.width, r.height] : [0, 0, 0, 0];
      await invoke("caption_transition", { collapse, rect });
    } catch (e) {
      report(e);
    } finally {
      clearTimeout(timer);
      ready = undefined;
      await emitTo("overlay", "caption-settled", null).catch(() => {});
      frozen.value = undefined;
    }
  }
  onWindow("caption-expand", () => void transfer(false));
  return { frozen, transfer };
}

export function useLanding() {
  const frozen = ref<SubtitleLine>();
  const previewLine = ref<SubtitleLine>();
  let timer: ReturnType<typeof setTimeout>;
  onWindow<SubtitleLine>("caption-handoff", async (row) => {
    frozen.value = previewLine.value = row;
    clearTimeout(timer);
    timer = setTimeout(() => (frozen.value = undefined), 6500);
    await nextTick();
    await emitTo("settings", "caption-ready", null);
  });
  onWindow("caption-settled", () => {
    clearTimeout(timer);
    frozen.value = undefined;
  });
  onUnmounted(() => clearTimeout(timer));
  return { frozen, previewLine };
}
