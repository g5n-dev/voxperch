import { computed, ref, reactive, shallowReactive, shallowRef, watch } from "vue";
import { invoke } from "@/ports/bridge";
import { portable, call } from "@/ports/native";
import type { SubtitleLine } from "@/types";
import {
  sentences,
  appointments,
  calendarFile,
  eventKey,
  eventTime,
  excerpt,
  localText,
  type Appointment,
  type Minutes,
} from "./extract";
import {
  digestText,
  recordLimit,
  useNoteRecords,
  useSummaryPreference,
  type RecordNote,
} from "./noteStorage";
export type { RecordNote } from "./noteStorage";

interface Capabilities {
  available: boolean;
  engine: string;
  hint: string;
  calendar?: "ics" | "editor" | "none";
}
interface CalStatus {
  denied?: boolean;
  authorized: boolean;
  hint: string;
}
const previewLimit = 12;
interface CapturedLine extends SubtitleLine {
  order: number;
  time: number;
}
interface LinePreview {
  line: CapturedLine;
  tasks: string[];
  event?: Appointment;
}
const byTime = (a: CapturedLine, b: CapturedLine) => a.time - b.time || a.order - b.order;
function errorText(e: unknown) {
  return String(e)
    .split("|")
    .pop()!
    .replace(/^Error: /, "")
    .slice(0, 175);
}
const unavailable: Capabilities = {
  available: false,
  engine: "本机摘录",
  hint: "未检测到可用的本机模型，将按关键词摘录原文。",
};
const taskList = (x: unknown): string[] =>
  Array.isArray(x)
    ? [
        ...new Set(x.filter((v) => typeof v === "string" && v.trim()).map((v) => v.trim().slice(0, 600))),
      ].slice(0, 14)
    : [];

export function useMinutes() {
  const warning = ref("");
  const records = useNoteRecords(!portable, () => {
    warning.value = "本机空间不足，最新纪要仅保留到应用关闭。";
  });
  const selected = ref(records.value[0]?.id || "");
  const current = computed(() => records.value.find((r) => r.id === selected.value));
  const draft = ref("");
  const enabled = useSummaryPreference(() => {
    warning.value = "无法保存自动整理偏好，仅在本次使用中生效。";
  });
  const autoCalendar = ref(false);
  const model = ref<Capabilities>();
  const calendar = ref<CalStatus>();
  const authorizing = ref(false);
  const writing = ref("");
  const notice = ref("");
  const pending = computed(() => records.value.some((r) => r.pending));
  const sourceCount = ref(0);
  const recording = ref(false);
  const active = ref(false);
  const lines = new Map<string, CapturedLine>();
  // Only marked lines need reactive entries. They outlive the rolling 5,000-line buffer.
  const marked = shallowReactive(new Map<string, CapturedLine>());
  const latestId = ref<string>();
  const canMark = computed(() => active.value && latestId.value !== undefined);
  const lastMarked = computed(() => canMark.value && marked.has(latestId.value!));
  const orderedMarks = computed(() => Array.from(marked.values()).sort(byTime));
  const marks = computed(() => (active.value ? orderedMarks.value.map(localText) : []));
  const previews = shallowRef<LinePreview[]>([]);
  const previewTime = ref(0);
  const liveTasks = computed(() => {
    if (!active.value) return [];
    const tasks = previews.value.flatMap((p) => p.tasks);
    return [...new Set(tasks.reverse())].slice(0, previewLimit).reverse();
  });
  const liveEvents = computed(() => {
    if (!active.value) return [];
    const byKey = new Map<string, Appointment>();
    for (const { event } of previews.value) {
      if (!event || eventTime(event) <= previewTime.value) continue;
      const key = eventKey(event);
      byKey.delete(key);
      byKey.set(key, event);
    }
    return Array.from(byKey.values()).slice(-previewLimit);
  });
  let markedPositions = new WeakMap<RecordNote, Map<string, number>>();
  let sequence = 0;
  let mode: "idle" | "live" | "test" | "pause" = "idle";
  let ending = false;
  let approval = 0;
  let started = 0;
  let overLimit = false;
  let next = 0;
  let queue = Promise.resolve();
  let cached: Promise<Capabilities> | undefined;

  watch(enabled, (v) => {
    if (!v) {
      approval++;
      autoCalendar.value = false;
    }
  });
  function probe(force = false) {
    if (cached && !force) return cached;
    cached = (async () => {
      const result = await (
        portable ? call<Capabilities>("notesStatus") : invoke<Capabilities>("notes_status")
      ).catch(() => unavailable);
      return (model.value = typeof result?.available === "boolean" ? result : unavailable);
    })();
    return cached;
  }
  async function checkCalendar() {
    if (portable) return;
    const previous = calendar.value;
    const info = await invoke<CalStatus>("calendar_status").catch(() => undefined);
    calendar.value = info;
    if (!info?.authorized) autoCalendar.value = false;
    if (info?.authorized && previous?.denied && warning.value === previous.hint) warning.value = "";
  }
  async function inspect() {
    await Promise.all([probe(true), checkCalendar()]);
  }
  async function permission() {
    if (calendar.value?.authorized) return true;
    authorizing.value = true;
    try {
      const ok = await invoke<boolean>("authorize_calendar").finally(checkCalendar);
      if (!ok || !calendar.value?.authorized)
        throw calendar.value?.hint || "未允许写入日历，已保留日程草稿。";
      return true;
    } finally {
      authorizing.value = false;
    }
  }
  async function enableCalendar(value: boolean) {
    warning.value = "";
    if (!value) {
      approval++;
      autoCalendar.value = false;
      return;
    }
    if (portable || authorizing.value || mode !== "idle") return;
    try {
      const token = ++approval;
      if ((await permission()) && mode === "idle" && token === approval) {
        enabled.value = true;
        autoCalendar.value = true;
      }
    } catch (e) {
      warning.value = errorText(e);
    }
  }
  async function save(event: Appointment, automatic = false) {
    const present = () => records.value.some((r) => r.source !== "sample" && r.events.includes(event));
    if (event.saved || writing.value || !present()) return;
    warning.value = "";
    const startMs = eventTime(event);
    if (
      !event.title.trim() ||
      !Number.isFinite(startMs) ||
      startMs <= Date.now() ||
      !Number.isInteger(event.duration) ||
      event.duration < 1 ||
      event.duration > 480
    ) {
      warning.value = "请填写日程名称、未来时间和 1 到 480 分钟的时长。";
      return;
    }
    if (automatic && (!event.confirmed || !calendar.value?.authorized || portable)) return;
    const args = {
      title: event.title.trim(),
      startMs,
      endMs: startMs + event.duration * 60000,
      note: "来自 VoxPerch 纪要",
      key: eventKey(event),
    };
    writing.value = args.key;
    try {
      if (portable) {
        const saved = await call<boolean | string>("calendarDraft", { ...args, text: calendarFile(event) });
        if (!saved) return;
        event.saved =
          saved === "ics" || model.value?.calendar === "ics"
            ? "已导出日历文件"
            : "已打开草稿，请在日历中确认";
      } else {
        if (!automatic) {
          await permission();
          if (!present()) return;
          if (
            event.title.trim() !== args.title ||
            eventTime(event) !== startMs ||
            startMs + event.duration * 60000 !== args.endMs
          ) {
            warning.value = "日程内容有变化，请核对后重新加入日历。";
            return;
          }
        }
        const result = await invoke<string>("create_calendar_event", args);
        if (!result) throw "日历没有返回写入结果，请核对系统日历。";
        event.saved = "已加入日历";
      }
      notice.value = event.saved;
    } catch (e) {
      warning.value = errorText(e);
      if (!portable && calendar.value?.authorized) await checkCalendar();
      if (automatic) notice.value = "日程未写入，请检查草稿";
    } finally {
      writing.value = "";
    }
  }
  function remove(id: string) {
    records.value = records.value.filter((r) => r.id !== id);
    if (selected.value === id) selected.value = records.value[0]?.id || "";
    notice.value = warning.value = "";
  }
  function clear() {
    draft.value = "";
    records.value = [];
    selected.value = "";
    notice.value = warning.value = "";
    resetCapture();
    approval++;
    autoCalendar.value = false;
  }
  async function generate(
    input: SubtitleLine[],
    source: RecordNote["source"],
    automatic = false,
    truncated = false,
    capture?: { marks: CapturedLine[]; marksOnly: boolean },
  ) {
    const rows = input.filter((r) => r.sourceText.trim());
    if (!rows.length) return;
    const time = Date.parse(rows[0].ts) || Date.now();
    const id = Date.now() + "-" + ++next;
    const events = appointments(rows);
    const base = excerpt(rows);
    const record = reactive<RecordNote>({
      id,
      time,
      count: rows.length,
      source,
      ...base,
      events,
      marks: capture?.marks.length ? capture.marks.map(localText) : undefined,
      done: [],
      pending: !capture?.marksOnly,
      engine: "本机摘录",
      warning: truncated ? "内容过长，仅整理最近 5,000 句。" : "",
    });
    if (capture?.marks.length)
      markedPositions.set(record, new Map(capture.marks.map((row, index) => [row.id, index])));
    records.value = [record, ...records.value.filter((r) => r.source !== "sample")].slice(
      0,
      source === "sample" ? recordLimit + 1 : recordLimit,
    );
    selected.value = id;
    notice.value = "";
    warning.value = "";
    // Turning off automatic summaries keeps just the user's explicit selections.
    if (capture?.marksOnly) {
      notice.value = "已保留 " + capture.marks.length + " 条标记";
      return;
    }
    // Native calendar writes only use original, finished transcript evidence.
    if (source === "live" && automatic && !truncated && events.length === 1 && events[0].confirmed) {
      await save(record.events[0], true);
    }
    const run = async () => {
      if (!records.value.some((r) => r.id === id)) return;
      try {
        const info = await probe();
        if (!info.available) return;
        let text = rows.map(localText).join("\n");
        if (portable && text.length > 1300) {
          text = [...new Set([...base.points, ...base.tasks, base.summary])].join("\n").slice(0, 1300);
          record.warning = "长文本已先摘取重点，再交给本机模型。";
        }
        if (text.length > 120000) {
          text = text.slice(-120000);
          record.warning = "模型仅处理了最后 12 万字。";
        }
        const result = await (portable
          ? call<Minutes>("summarizeNotes", { text })
          : invoke<Minutes>("summarize_notes", { text }));
        if (typeof result?.summary !== "string" || !result.summary.trim()) throw "模型没有生成摘要";
        record.summary = result.summary.trim().slice(0, 2200);
        record.digest = digestText(result.digest);
        record.points = taskList(result.points);
        record.tasks = taskList(result.tasks);
        record.engine = (result as Minutes & { engine?: string }).engine || info.engine;
      } catch (e) {
        record.warning = [record.warning, "已改用原文摘录。" + errorText(e)].filter(Boolean).join(" ");
      } finally {
        record.pending = false;
        if (records.value[0]?.id === id && record.source !== "sample")
          notice.value =
            (record.engine === "本机摘录" ? "摘录已整理" : "纪要已生成") +
            (record.events.length
              ? " · " + (record.events[0].saved || record.events.length + " 项日程草稿")
              : "");
      }
    };
    queue = queue.then(run, run);
    return queue;
  }
  function fromCapture(automatic = false, marksOnly = false) {
    const saved = orderedMarks.value;
    return generate(marksOnly ? saved : [...lines.values()], "live", automatic, !marksOnly && overLimit, {
      marks: saved,
      marksOnly,
    });
  }
  function resetCapture() {
    lines.clear();
    marked.clear();
    latestId.value = undefined;
    previews.value = [];
    markedPositions = new WeakMap();
    sequence = 0;
    sourceCount.value = 0;
    overLimit = false;
  }
  function toggleMark() {
    if (!canMark.value) return;
    const row = lines.get(latestId.value!);
    if (!row) return;
    if (!marked.delete(row.id)) marked.set(row.id, row);
  }
  // Parse only this final line. A translation replaces its hints in place, in
  // transcript order. The full transcript is evaluated only when generating.
  function updatePreview(row: CapturedLine) {
    previewTime.value = Date.now();
    const tasks = excerpt([row]).tasks;
    const [event] = appointments([row], previewTime.value);
    const stale = (p: LinePreview) => p.line.id === row.id || !lines.has(p.line.id);
    if (!tasks.length && !event && !previews.value.some(stale)) return;
    const next = previews.value.filter((p) => !stale(p));
    if (tasks.length || event) {
      // A preview is always a draft, even before a later line changes the plan.
      if (event) event.confirmed = false;
      next.push({ line: row, tasks, event });
      next.sort((a, b) => byTime(a.line, b.line));
    }
    previews.value = next.slice(-previewLimit * 2);
  }
  function reviseLine(row: CapturedLine) {
    // Update only the original positions, even if a later toggle changed the
    // current selection or a new manual summary retained different lines.
    if (marked.has(row.id)) marked.set(row.id, row);
    for (const note of records.value) {
      const index = markedPositions.get(note)?.get(row.id);
      if (index !== undefined && note.marks) note.marks[index] = localText(row);
    }
    if (active.value && lines.has(row.id)) updatePreview(row);
  }
  function arm(test: boolean, resume = false) {
    if (test) {
      mode = "test";
      active.value = false;
      recording.value = false;
      return;
    }
    if (!resume) {
      approval++;
      resetCapture();
      started = Date.now();
      notice.value = "";
    }
    mode = "live";
    active.value = true;
    ending = false;
    recording.value = true;
  }
  function line(row: SubtitleLine) {
    if (mode !== "live" || !row.sourceText.trim()) return;
    const previous = lines.get(row.id);
    // A missing timestamp must never turn a relative date into an automatic write.
    const entry: CapturedLine = {
      ...row,
      translatedText:
        row.translatedText ?? (previous?.sourceText === row.sourceText ? previous.translatedText : undefined),
      order: previous?.order ?? ++sequence,
      time: Date.parse(row.ts) || previous?.time || Date.now(),
    };
    lines.set(row.id, entry);
    if (!previous) latestId.value = row.id;
    if (lines.size > 5000) {
      lines.delete(lines.keys().next().value!);
      overLimit = true;
    }
    sourceCount.value = lines.size;
    if (previous) reviseLine(entry);
    else updatePreview(entry);
  }
  function translated(id: string, text: string) {
    if (mode === "test") return;
    const row = lines.get(id) ?? marked.get(id);
    if (!row || row.translatedText === text) return;
    const entry = { ...row, translatedText: text };
    if (lines.has(id)) lines.set(id, entry);
    reviseLine(entry);
  }
  function pause() {
    mode = "pause";
    recording.value = false;
  }
  function markStop(value = true) {
    ending = value;
  }
  function finish() {
    if (mode === "test") {
      mode = "idle";
      return;
    }
    if (mode === "idle") return;
    mode = "idle";
    active.value = false;
    recording.value = false;
    previews.value = [];
    const canWrite = enabled.value && ending && autoCalendar.value && started > 0;
    autoCalendar.value = false;
    approval++;
    ending = false;
    if (lines.size && (enabled.value || marked.size)) void fromCapture(canWrite, !enabled.value);
  }
  function changed(active: boolean) {
    if (active && mode === "idle") {
      autoCalendar.value = false;
      arm(false);
    }
    if (!active && mode !== "pause") finish();
  }
  function cancelStart(resume: boolean) {
    if (!resume && mode === "live") resetCapture();
    mode = resume ? "pause" : "idle";
    active.value = resume;
    recording.value = false;
  }
  function submitText(text: string, sample = false) {
    const ts = new Date().toISOString();
    const rows = sentences(text).map((sourceText, i) => ({
      id: String(i),
      ts,
      sourceText: sourceText.trim(),
    }));
    return generate(rows, sample ? "sample" : "paste");
  }
  return reactive({
    records,
    current,
    selected,
    pending,
    warning,
    draft,
    model,
    calendar,
    autoCalendar,
    enabled,
    authorizing,
    writing,
    notice,
    sourceCount,
    recording,
    active,
    marks,
    canMark,
    lastMarked,
    toggleMark,
    liveTasks,
    liveEvents,
    inspect,
    checkCalendar,
    enableCalendar,
    save,
    generate,
    submitText,
    remove,
    clear,
    arm,
    line,
    translated,
    pause,
    markStop,
    finish,
    changed,
    cancelStart,
    manual: () => fromCapture(),
  });
}
export type MinutesController = ReturnType<typeof useMinutes>;
