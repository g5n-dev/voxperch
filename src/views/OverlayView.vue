<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { PhDotsSix, PhEyeSlash, PhCornersOut, PhMinus, PhPlus } from "@phosphor-icons/vue";
import CaptionText from "@/components/CaptionText.vue";
import { useCaption } from "@/composables/useCaption";
import { useLive } from "@/composables/useLive";
import { useSettingsStore } from "@/stores/settings";

import { useLanding } from "@/composables/useHandoff";
const { frozen, previewLine } = useLanding();
const settings = useSettingsStore();
const { ready, running, overlay, mode } = useLive();
const { line, partial, sample } = useCaption();

// 只有在待机时主动打开悬浮窗才预览。停止捕获和隐藏窗口是两条独立事件。
const preview = ref(false);
watch([overlay, running], ([shown, active], [wasShown]) => {
  preview.value = shown && !active && (!wasShown || !!frozen.value);
  if (!shown || (active && previewLine.value?.id.startsWith("example-"))) previewLine.value = undefined;
});

const hasText = computed(() => !!(line.value || (mode.value !== "translation" && partial.value.trim())));
const expired = ref(false);
const visible = computed(
  () =>
    !!frozen.value ||
    (ready.value &&
      (running.value
        ? (hasText.value && !expired.value) || (overlay.value && !hasText.value && !!previewLine.value)
        : preview.value)),
);

// 只以新字幕计时。电平和设置变化不延长停留时间，过期字幕不会因切换样式而重现。
const lastTextAt = ref(0);
function noteText() {
  lastTextAt.value = Date.now();
}
watch([() => line.value?.id, () => line.value?.sourceText], noteText);
watch(
  () => line.value?.translatedText,
  (text) => {
    if (text && mode.value !== "source") noteText();
  },
);
watch(partial, (text) => {
  if (text.trim() && (mode.value !== "translation" || !line.value)) noteText();
});

let timer: ReturnType<typeof setTimeout>;
watch([lastTextAt, hasText, overlay, () => settings.state.fadeSeconds], () => {
  clearTimeout(timer);
  expired.value = false;
  const seconds = settings.state.fadeSeconds;
  if (!hasText.value || !seconds) return;
  const remaining = lastTextAt.value + seconds * 1000 - Date.now();
  if (remaining <= 0) expired.value = true;
  else
    timer = setTimeout(() => {
      expired.value = true;
    }, remaining);
});
onUnmounted(() => clearTimeout(timer));

// CSS 的 pointer-events 只能作用于网页内，窗口级穿透需要同步到 macOS。
// 串行发送，确保快速淡出再显现时，以最后一次的可见状态为准。
let cursorUpdate = Promise.resolve();
watch(
  visible,
  (show) => {
    cursorUpdate = cursorUpdate
      .then(() => getCurrentWindow().setIgnoreCursorEvents(!show))
      .catch((error) => {
        if ("__TAURI_INTERNALS__" in window) console.warn("无法更新悬浮窗鼠标穿透", error);
      });
  },
  { immediate: true },
);

// An occluded WebView can suspend animation frames. Always mount fully opaque
// before the native snapshot, and bound how long a leaving caption can remain.
function fadeOut(element: Element, done: () => void) {
  if (!element.animate || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    done();
    return;
  }
  const el = element as HTMLElement;
  el.style.pointerEvents = "none";
  const exit = el.animate([{ opacity: 1 }, { opacity: 0 }], {
    duration: 200,
    easing: "ease-in",
    fill: "forwards",
  });
  const fallback = setTimeout(done, 230);
  exit.finished.then(
    () => {
      clearTimeout(fallback);
      done();
    },
    () => {
      clearTimeout(fallback);
      done();
    },
  );
}
function drag(event: MouseEvent) {
  if (event.detail > 1 || event.button !== 0 || (event.target as Element).closest("button")) return;
  void getCurrentWindow().startDragging();
}
</script>

<template>
  <div
    class="overlay"
    data-testid="overlay-root"
    :data-state="running ? 'running' : 'idle'"
    :data-visible="visible"
  >
    <Transition :css="false" @leave="fadeOut">
      <div
        v-if="visible"
        class="caption"
        data-testid="overlay-card"
        :data-display-mode="mode"
        @mousedown="drag"
        @keydown.esc="invoke('hide_overlay')"
      >
        <CaptionText
          @dblclick="invoke('open_settings')"
          :line="frozen || (running ? line || previewLine : previewLine || sample)"
          :partial="running && !frozen ? partial : ''"
          :mode="mode"
        />
        <div class="tools" role="group" aria-label="悬浮字幕操作">
          <button aria-label="打开控制台" title="展开主窗口" @click="invoke('open_settings')">
            <PhCornersOut :size="17" weight="bold" />
          </button>
          <button
            aria-label="缩小字号"
            title="缩小字号"
            :disabled="settings.fontSize <= 16"
            @click="settings.setFontSize(Math.max(16, settings.fontSize - 2))"
          >
            <PhMinus :size="15" weight="bold" />
          </button>
          <span role="img" aria-label="拖动悬浮窗" title="拖动悬浮窗">
            <PhDotsSix :size="20" weight="bold" />
          </span>
          <button
            aria-label="放大字号"
            title="放大字号"
            :disabled="settings.fontSize >= 48"
            @click="settings.setFontSize(Math.min(48, settings.fontSize + 2))"
          >
            <PhPlus :size="15" weight="bold" />
          </button>
          <button aria-label="隐藏悬浮窗" title="隐藏悬浮窗" @click="invoke('hide_overlay')">
            <PhEyeSlash :size="18" weight="regular" />
          </button>
        </div>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.overlay {
  height: 100dvh;
  display: flex;
  justify-content: center;
  align-items: flex-end;
  padding: 0 12px 10px;
  pointer-events: none;
  -webkit-user-select: none;
}
.caption {
  /* 上方保留工具栏空间。em 在字幕正文中按用户的实际字号求值。 */
  --caption-limit: calc(100dvh - 60px - 0.67em);
  position: relative;
  max-width: 100%;
  min-width: 0;
  cursor: grab;
  pointer-events: auto;
}
.caption:active {
  cursor: grabbing;
}
.tools {
  position: absolute;
  left: 50%;
  bottom: calc(100% + 6px);
  display: flex;
  width: max-content;
  align-items: center;
  padding: 3px;
  border: 1px solid #ffffff26;
  border-radius: 10px;
  color: #f6f7fa;
  background: linear-gradient(#223042fa, #101822fa);
  gap: 3px;
  box-shadow:
    0 3px 10px #0003,
    inset 0 1px #ffffff09;
  opacity: 0;
  pointer-events: none;
  transform: translate(-50%, 3px);
  transition:
    opacity 140ms ease,
    transform 140ms ease;
}
/* 填平悬停路径中的空隙，沿字幕中心上移时工具栏不会消失。 */
.tools::after {
  content: "";
  position: absolute;
  inset: 100% 0 auto;
  height: 8px;
}
.caption:is(:hover, :focus-within) .tools {
  opacity: 1;
  pointer-events: auto;
  transform: translate(-50%, 0);
}
.tools > * {
  display: grid;
  place-items: center;
  width: 33px;
  height: 28px;
}
.tools span {
  color: #b4bac5;
}
.tools button {
  color: inherit;
  cursor: pointer;
  border-radius: 7px;
  transition:
    background 0.15s,
    transform 0.14s,
    color 0.15s;
}
.tools button:first-child {
  color: #87dfff;
  background: #80dfff17;
}
.tools button:enabled:active {
  transform: scale(0.9);
}
.tools button:last-child {
  color: #b7c7db;
}
.tools button:disabled {
  opacity: 0.4;
  cursor: default;
}
.tools button:enabled:hover,
.tools button:focus-visible {
  background: #ffffff22;
  color: #8bdfff;
}
.tools button:focus-visible {
  outline: 2px solid #ffffffce;
  outline-offset: -2px;
}
@media (max-height: 160px) {
  .overlay {
    padding-bottom: 4px;
  }
  .caption {
    --caption-limit: calc(100dvh - 40px - 0.67em);
  }
  .tools {
    bottom: calc(100% + 4px);
    padding: 2px;
  }
  .tools > * {
    height: 24px;
  }
}
@media (prefers-reduced-transparency: reduce) {
  .tools {
    background: #191c22;
  }
}
@media (prefers-reduced-motion: reduce) {
  .tools {
    transition: none;
  }
  .tools {
    transform: translate(-50%, 0);
  }
}
</style>
