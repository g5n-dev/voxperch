import { defineStore } from "pinia";
import { computed, readonly, ref } from "vue";

import type { PartialLine, SubtitleLine } from "@/types";

/** 滚动区保留的 final 行数（D4：UI 只保留最近 3 行） */
export const VISIBLE_LINES = 3;

/**
 * 字幕环形队列：
 * - currentLine：partial 实时刷新区（不入列、不入库，D5 三级上屏第一级）
 * - lines：final 定稿行（subtitle-line 事件追加，subtitle-updated 按 id 回填译文）
 */
export const useSubtitlesStore = defineStore("subtitles", () => {
  const currentLine = ref<PartialLine | null>(null);
  const lines = ref<SubtitleLine[]>([]);
  const audioLevel = ref(0);

  /** partial 事件：只刷新当前行（过滤部分引擎连续传入的相同中间结果） */
  function onPartial(text: string): void {
    if (currentLine.value?.text === text) return;
    currentLine.value = { text, updatedAt: Date.now() };
  }

  /** final 事件：定稿入列并清空当前行；返回行 ID 供译文回填关联 */
  function onFinal(line: SubtitleLine): void {
    lines.value.push(line);
    if (lines.value.length > VISIBLE_LINES) {
      lines.value.splice(0, lines.value.length - VISIBLE_LINES);
    }
    currentLine.value = null;
  }

  /** subtitle-updated 事件：按 ULID 原位回填译文 */
  function onTranslated(id: string, translatedText: string): void {
    const target = lines.value.find((l) => l.id === id);
    if (target) {
      target.translatedText = translatedText;
    }
  }

  /** audio-level 事件：0.0–1.0 RMS，驱动波形条 */
  function onLevel(level: number): void {
    audioLevel.value = Math.min(1, Math.max(0, level));
  }

  /** T01 占位演示：三行示例滚动 + partial 刷新（验收：3 行滚动无闪烁） */
  function seedDemo(): void {
    lines.value = [
      { id: "demo-1", ts: new Date().toISOString(), sourceText: "Welcome to VoxPerch.", translatedText: "欢迎使用 VoxPerch。" },
      { id: "demo-2", ts: new Date().toISOString(), sourceText: "This overlay window is always on top.", translatedText: "此悬浮窗始终置顶。" },
      { id: "demo-3", ts: new Date().toISOString(), sourceText: "Press Cmd+Shift+L to hide or show it.", translatedText: "按 Cmd+Shift+L 显隐悬浮窗。" },
    ];
    currentLine.value = { text: "Partial result will refresh here in real time…", updatedAt: Date.now() };
  }

  function clear(): void {
    currentLine.value = null;
    lines.value = [];
    audioLevel.value = 0;
  }

  const visibleLines = computed(() => lines.value.slice(-VISIBLE_LINES));

  return {
    currentLine: readonly(currentLine),
    lines: readonly(lines),
    audioLevel: readonly(audioLevel),
    visibleLines,
    onPartial,
    onFinal,
    onTranslated,
    onLevel,
    seedDemo,
    clear,
  };
});
