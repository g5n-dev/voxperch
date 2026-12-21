import { computed, onUnmounted, ref } from "vue";
import { appointments, excerpt } from "@/notes/extract";
import type { MinutesController } from "@/notes/useMinutes";
import type { SubtitleLine } from "@/types";

// This is an interactive, silent walkthrough. Never start the audio subsystem,
// feed the real transcript, arm a calendar write or save the demonstration.
export const practiceLines = [
  "最终决定先开放内部测试。",
  "本次发布只保留实时字幕和会议纪要。",
  "我们确定明天下午三点召开产品评审会。",
  "小林负责准备交互稿。",
  "请王宁在周五前整理反馈清单。",
];
export function useRehearsal(notes: MinutesController) {
  const steps = ref<SubtitleLine[]>([]);
  const marks = ref<string[]>([]);
  const marked = computed(() => marks.value.includes(current.value?.sourceText || ""));
  const current = computed(() => steps.value.at(-1));
  const active = computed(() => !!current.value);
  const tasks = computed(() => excerpt(steps.value).tasks);
  const events = computed(() => appointments(steps.value));
  const complete = ref(false);
  let timer: ReturnType<typeof setTimeout>;
  function stop() {
    clearTimeout(timer);
    steps.value = [];
    marks.value = [];
  }
  function toggleMark() {
    const text = current.value?.sourceText;
    if (!text) return;
    if (marked.value) marks.value = marks.value.filter((t) => t !== text);
    else marks.value.push(text);
  }
  function advance() {
    const i = steps.value.length;
    if (i >= practiceLines.length) {
      const rows = steps.value,
        selected = marks.value;
      stop();
      void notes.generate(rows, "sample");
      if (notes.current?.source === "sample") {
        notes.current.marks = [...selected];
        complete.value = true;
      }
      return;
    }
    steps.value.push({ id: "rehearse-" + i, sourceText: practiceLines[i], ts: new Date().toISOString() });
    timer = setTimeout(advance, 2600);
  }
  function start() {
    if (notes.active || notes.pending || active.value) return;
    complete.value = false;
    advance();
  }
  onUnmounted(stop);
  return { start, stop, active, marked, toggleMark, current, tasks, events, marks, complete };
}
