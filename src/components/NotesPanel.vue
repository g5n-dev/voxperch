<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import {
  PhArrowClockwise,
  PhCalendarPlus,
  PhCaretLeft,
  PhCheck,
  PhCheckSquare,
  PhClockCounterClockwise,
  PhCopy,
  PhCpu,
  PhListBullets,
  PhNotePencil,
  PhPlus,
  PhSpinnerGap,
  PhTrash,
  PhWaveform,
  PhBookmarkSimple,
  PhX,
} from "@phosphor-icons/vue";
import type { MinutesController, RecordNote } from "@/notes/useMinutes";
import { practiceLines } from "@/composables/useRehearsal";
import PermissionButton from "@/components/PermissionButton.vue";
import { portable, android } from "@/ports/native";
const props = defineProps<{ notes: MinutesController }>();
const emit = defineEmits<{ back: []; history: [] }>();
const note = computed(() => props.notes.current);
const text = computed({
  get: () => props.notes.draft,
  set: (v) => {
    props.notes.draft = v;
  },
});
const sample = practiceLines.join("\n");
const source = { live: "实时字幕", history: "字幕历史", paste: "粘贴文字", sample: "示例" };
const stamp = (n: RecordNote) =>
  new Date(n.time).toLocaleString("zh-CN", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
const dateTitle = (n: RecordNote) => source[n.source] + " · " + stamp(n);
const copied = ref("");
const confirmDelete = ref(false);
const confirmAuto = ref(false);
const body = ref<HTMLDivElement>();
const action = computed(() => {
  if (!portable) return "加入日历";
  if (props.notes.model?.calendar === "none") return "日历不可用";
  return android && props.notes.model?.calendar !== "ics" ? "打开日历" : "导出 ICS";
});
function toggleAuto() {
  if (props.notes.autoCalendar) {
    void props.notes.enableCalendar(false);
    return;
  }
  confirmAuto.value = !confirmAuto.value;
  if (confirmAuto.value && body.value) body.value.scrollTop = 0;
}
const name = computed(() => (props.notes.model?.available ? props.notes.model.engine : "本机摘录"));
const details = computed(() =>
  note.value?.points.filter(
    (p) =>
      !note.value?.summary.includes(p) &&
      !note.value?.digest?.includes(p) &&
      !note.value?.marks?.includes(p) &&
      !note.value?.tasks.includes(p) &&
      !note.value?.events.some((e) => e.evidence === p),
  ),
);
function select(id = "") {
  props.notes.selected = id;
  props.notes.warning = "";
  confirmAuto.value = false;
}
function make(demo = false) {
  void props.notes.submitText(demo ? sample : text.value, demo);
  if (!demo) text.value = "";
}
async function copy(n: RecordNote) {
  const result = [
    n.summary,
    ...(n.digest ? [n.digest] : []),
    ...(n.marks || []).map((t) => "★ " + t),
    ...n.points.filter((p) => !n.summary.includes(p)).map((p) => "• " + p),
    ...n.tasks.map((t, i) => (n.done[i] ? "[✓] " : "[ ] ") + t),
    ...n.events.map((e) => [e.date, e.clock, e.title, e.duration + " 分钟"].join(" ")),
  ].join("\n");
  try {
    await navigator.clipboard.writeText(result);
    copied.value = "已复制";
  } catch {
    copied.value = "请选中文字复制";
  }
}
watch(note, () => {
  copied.value = "";
  confirmDelete.value = false;
  if (body.value) body.value.scrollTop = 0;
});
watch(
  () => props.notes.active,
  () => {
    confirmAuto.value = false;
  },
);
function refreshDeniedCalendar() {
  if (props.notes.calendar?.denied) void props.notes.checkCalendar();
}
onMounted(() => {
  void props.notes.inspect();
  window.addEventListener("focus", refreshDeniedCalendar);
});
onUnmounted(() => window.removeEventListener("focus", refreshDeniedCalendar));
</script>
<template>
  <section class="minutes" data-testid="notes-panel">
    <aside>
      <header>
        <button aria-label="返回" title="返回实时字幕" @click="emit('back')">
          <PhCaretLeft weight="bold" size="18" />
        </button>
        <h1>会议纪要</h1>
        <button @click="select()" class="square" title="粘贴文字" aria-label="粘贴文字">
          <PhPlus size="19" weight="bold" />
        </button>
      </header>
      <button v-if="notes.sourceCount" class="manual" :disabled="notes.pending" @click="notes.manual()">
        <PhWaveform size="17" />整理{{ notes.active ? "当前" : "上次" }}字幕 · {{ notes.sourceCount }} 句
      </button>
      <div class="library">
        <button
          v-for="item in notes.records"
          :key="item.id"
          :aria-pressed="notes.selected === item.id"
          @click="select(item.id)"
        >
          <small><PhSpinnerGap v-if="item.pending" class="spinner" size="13" />{{ dateTitle(item) }}</small>
          <span>{{ item.summary || "正在整理…" }}</span>
        </button>
        <div v-if="!notes.records.length" class="empty">还没有纪要</div>
      </div>
      <select
        v-if="notes.records.length"
        class="library-select"
        aria-label="选择纪要"
        :value="notes.selected"
        @change="select(($event.target as HTMLSelectElement).value)"
      >
        <option value="">粘贴文字</option>
        <option v-for="n in notes.records" :key="n.id" :value="n.id">
          {{ dateTitle(n) }}　{{ n.summary.slice(0, 18) }}
        </option>
      </select>
      <div class="switches">
        <button role="switch" :aria-checked="notes.enabled" @click="notes.enabled = !notes.enabled">
          停止时整理<i />
        </button>
        <button
          v-if="!portable"
          role="switch"
          :aria-checked="notes.autoCalendar"
          :disabled="notes.authorizing || (!notes.autoCalendar && notes.active)"
          :title="notes.active ? '请在开始字幕前开启' : '仅对下一场字幕生效'"
          @click="toggleAuto()"
        >
          自动建日程<i />
        </button>
        <p>
          {{
            portable
              ? "关闭应用后清空纪要。"
              : notes.autoCalendar
                ? "对下一场生效，停止后重置。"
                : notes.active
                  ? "开始字幕前可开启自动日程。"
                  : "最近 30 份纪要保存在本机。"
          }}
        </p>
      </div>
    </aside>
    <div class="paper" ref="body">
      <div class="inner">
        <div class="engine">
          <PhCpu size="17" /><strong>{{ notes.model ? name : "正在检查本机模型" }}</strong>
          <button @click="notes.inspect()" title="重新检查本机服务" aria-label="重新检查本机服务">
            <PhArrowClockwise size="15" />
          </button>
          <span v-if="note" class="tools">
            <button @click="copy(note)" :disabled="note.pending" aria-label="复制纪要" title="复制纪要">
              <PhCopy size="16" />{{ copied || "复制" }}
            </button>
            <button
              :disabled="!!notes.writing"
              @click="confirmDelete = !confirmDelete"
              aria-label="删除纪要"
              title="删除纪要"
            >
              <PhTrash size="16" />
            </button>
          </span>
        </div>
        <p v-if="notes.model && !notes.model.available" class="hint">
          {{ notes.model.hint || "未找到本机模型，将按关键词提取原句。" }}
        </p>
        <section v-if="confirmDelete && note" class="alert">
          <p>删除这份纪要？已加入日历的事件会保留。</p>
          <button @click="confirmDelete = false">取消</button
          ><button class="danger" @click="notes.remove(note.id)">删除纪要</button>
        </section>
        <section v-if="confirmAuto" class="alert">
          <h3>允许下一场自动创建日程？</h3>
          <p>
            停止字幕时，若原文中只有一项明确的未来约定，将写入系统默认日历，默认时长 30
            分钟。语音识别可能有误，日历可能随账户同步。仅在可信内容中开启。
          </p>
          <button @click="confirmAuto = false">取消</button
          ><button
            class="primary"
            :disabled="notes.authorizing"
            @click="
              confirmAuto = false;
              notes.enableCalendar(true);
            "
          >
            仅开启一次
          </button>
        </section>
        <template v-if="!note">
          <div class="compose">
            <h2>整理会议内容</h2>
            <p>粘贴一段对话，或从字幕历史中整理要点、待办和日程。</p>
            <div class="editor">
              <textarea
                v-model="text"
                maxlength="120000"
                aria-label="会议文字"
                placeholder="粘贴会议文字…"
                spellcheck="false"
              />
              <footer>
                <button @click="make(true)" :disabled="notes.pending" data-testid="example">体验示例</button
                ><button class="primary" :disabled="!text.trim() || notes.pending" @click="make()">
                  <PhNotePencil size="17" />整理文字
                </button>
              </footer>
            </div>
            <button @click="emit('history')"><PhClockCounterClockwise size="17" />从字幕历史整理</button>
          </div>
        </template>
        <article v-else :key="note.id">
          <div class="meta">
            {{ dateTitle(note) }} · {{ note.count }} 句 ·
            {{
              note.pending
                ? "正在本机整理…"
                : note.engine === "本机摘录" || portable
                  ? note.engine
                  : note.engine + " 辅助摘录"
            }}
          </div>
          <p class="hint" v-if="note.warning">{{ note.warning }}</p>
          <h2 :class="{ long: note.summary.length > 100 }">{{ note.summary }}</h2>
          <p class="digest" v-if="note.digest">{{ note.digest }}</p>
          <section v-if="note.marks?.length" class="marked">
            <h3><PhBookmarkSimple size="18" weight="fill" />我标记的重点</h3>
            <blockquote v-for="(quote, i) in note.marks" :key="i">{{ quote }}</blockquote>
          </section>
          <section v-if="details?.length">
            <h3><PhListBullets size="18" />关键要点</h3>
            <ul>
              <li v-for="point in details" :key="point">{{ point }}</li>
            </ul>
          </section>
          <section v-if="note.tasks.length">
            <h3>
              <PhCheckSquare size="18" />待办
              <small>{{ note.done.filter(Boolean).length }} / {{ note.tasks.length }}</small>
            </h3>
            <label v-for="(task, i) in note.tasks" :key="task" :class="{ done: note.done[i] }"
              ><input v-model="note.done[i]" type="checkbox" :disabled="note.pending" />{{ task }}</label
            >
          </section>
          <section v-if="note.events.length">
            <h3><PhCalendarPlus size="18" />日程{{ note.source === "sample" ? "示例" : "安排" }}</h3>
            <div class="event" v-for="(e, i) in note.events" :key="i">
              <div class="evidence">“{{ e.evidence }}”</div>
              <div class="saved" v-if="e.saved">
                <PhCheck size="17" />{{ e.saved }} · {{ e.date }} {{ e.clock }} {{ e.title }}
              </div>
              <fieldset v-else :disabled="!!notes.writing || notes.authorizing">
                <input
                  v-model="e.title"
                  type="text"
                  aria-label="日程名称"
                  placeholder="日程名称"
                  maxlength="150"
                />
                <input v-model="e.date" type="date" aria-label="日期" />
                <input v-model="e.clock" type="time" aria-label="开始时间" />
                <label
                  ><input
                    v-model.number="e.duration"
                    aria-label="时长（分钟）"
                    type="number"
                    min="1"
                    max="480"
                  />分钟</label
                >
                <button
                  v-if="note.source !== 'sample'"
                  :disabled="notes.model?.calendar === 'none'"
                  @click="notes.save(e)"
                  class="primary"
                >
                  {{ action }}</button
                ><span v-else>仅预览</span>
              </fieldset>
            </div>
            <p v-if="portable && notes.model?.calendar === 'none'" class="hint">
              请安装系统日历或文件保存器，然后重新检查本机服务。
            </p>
            <p v-if="!portable && note.source !== 'sample' && note.events.some((e) => !e.saved)" class="hint">
              请核对时间。系统默认日历可能随账户同步。
            </p>
          </section>
        </article>
        <div role="alert" class="alert warning" v-if="notes.warning">
          <span>{{ notes.warning }}</span>
          <PermissionButton
            v-if="!portable && notes.calendar?.denied && notes.warning === notes.calendar.hint"
            kind="calendar"
          />
          <button @click="notes.warning = ''" aria-label="关闭警告"><PhX size="14" /></button>
        </div>
      </div>
    </div>
  </section>
</template>
<style scoped>
.digest {
  font-size: 15px;
  line-height: 1.8;
  color: #c6d7e1;
  margin-top: 10px;
  white-space: pre-line;
}
.marked blockquote {
  border-left: 2px solid var(--accent);
  background: #6df9dd08;
  margin-top: 8px;
  padding: 8px 12px;
  border-radius: 0 7px 7px 0;
}

.minutes {
  min-height: 0;
  display: grid;
  grid-template-columns: clamp(220px, 24vw, 300px) minmax(0, 1fr);
  background: #10161e;
  font-size: 14px;
}
aside {
  background: #131a23;
  border-right: 1px solid var(--edge);
  padding: 19px 15px 17px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  overflow: auto;
}
header,
.engine,
.tools,
.manual,
footer,
h3,
label,
fieldset,
.saved,
small {
  display: flex;
  align-items: center;
  gap: 8px;
}
h1,
h2,
h3 {
  font-weight: 620;
}
h1 {
  font-size: 17px;
}
h2.long {
  font-size: 16px;
  line-height: 1.75;
}
h2 {
  font-size: clamp(19px, 2.1vw, 25px);
  line-height: 1.46;
  text-wrap: pretty;
}
button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 6px 9px;
  color: #bfccdc;
  border-radius: 8px;
  font-size: 13px;
  min-height: 32px;
}
button:enabled:hover {
  background: #ffffff0d;
  color: white;
}
header button,
.engine button {
  padding: 6px;
}
.square,
.tools {
  margin-left: auto;
}
.square,
.manual {
  color: var(--accent);
  background: #74d8ff14;
}
.library {
  flex: 1;
  min-height: 80px;
  overflow: auto;
}
.library button {
  display: block;
  text-align: left;
  padding: 13px;
  width: 100%;
  margin-bottom: 4px;
  border: 1px solid transparent;
}
.library button[aria-pressed="true"] {
  background: #1c3040;
  border-color: #2e4d63;
  color: white;
}
.library span {
  display: block;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  font-size: 14px;
  font-weight: 520;
}
.library small {
  color: var(--subtle);
  margin-bottom: 6px;
  font-size: 12px;
}
.library [aria-pressed="true"] small,
.saved,
h3 svg,
.engine > svg {
  color: var(--accent);
}
.library-select {
  display: none;
}
.empty {
  font-size: 13px;
  color: var(--subtle);
  text-align: center;
  padding: 25px 0;
}
.switches {
  border-top: 1px solid var(--edge);
  padding-top: 12px;
}
.switches button {
  width: 100%;
  justify-content: space-between;
  min-height: 37px;
}
.switches p,
.hint,
.meta,
.evidence {
  color: var(--subtle);
  font-size: 12px;
  line-height: 1.65;
}
.switches p {
  padding: 7px 9px 0;
}
i {
  display: block;
  width: 30px;
  height: 18px;
  background: #394654;
  border-radius: 10px;
  padding: 3px;
  transition: background 0.15s;
}
i::before {
  content: "";
  display: block;
  border-radius: 50%;
  background: #dae4ef;
  width: 12px;
  height: 12px;
  transition: transform 0.22s;
}
[aria-checked="true"] i {
  background: var(--accent);
}
[aria-checked="true"] i::before {
  transform: translateX(12px);
  background: #0d293c;
}
.paper {
  overflow: auto;
}
.inner {
  margin: 0 auto;
  padding: 16px clamp(18px, 3.6vw, 65px) 48px;
  max-width: 960px;
  overflow-wrap: anywhere;
}
.engine {
  font-size: 13px;
  border-bottom: 1px solid var(--edge);
  padding-bottom: 12px;
  margin-bottom: 17px;
}
.engine strong {
  font-weight: 530;
}
.engine button {
  color: var(--subtle);
}
article {
  user-select: text;
  animation: slideIn 0.22s ease-out;
}
.meta {
  margin-bottom: 8px;
}
article section {
  margin-top: 20px;
  line-height: 1.7;
  color: #d4dfeb;
}
h3 {
  font-size: 14px;
  color: #f4f9ff;
  margin-bottom: 8px;
}
h3 small {
  color: var(--subtle);
  font-weight: 450;
  font-size: 12px;
}
li {
  padding-left: 3px;
  list-style: disc;
  margin: 3px 0 3px 19px;
}
li::marker {
  color: #7c90a8;
}
label {
  cursor: pointer;
  gap: 10px;
  margin-top: 5px;
}
.done {
  color: var(--subtle);
  text-decoration: line-through;
}
input {
  accent-color: var(--accent);
  flex-shrink: 0;
}
input[type="checkbox"] {
  width: 15px;
  height: 15px;
}
.event {
  background: #161f2b;
  border-radius: 11px;
  padding: 12px 14px;
  margin-bottom: 9px;
  border: 1px solid var(--edge);
}
fieldset {
  flex-wrap: wrap;
  gap: 7px;
  font-size: 13px;
  color: var(--subtle);
}
.evidence {
  margin-bottom: 9px;
}
fieldset input,
select {
  background: #101720;
  border: 1px solid #324153;
  color: #edf3fb;
  border-radius: 7px;
  padding: 5px 7px;
  max-width: 100%;
  height: 34px;
  min-width: 0;
  user-select: text;
}
fieldset [type="text"] {
  flex: 1 1 135px;
}
fieldset [type="number"] {
  width: 55px;
}
fieldset label {
  margin: 0;
  gap: 5px;
}
fieldset span,
fieldset button {
  margin-left: auto;
}
.alert {
  padding: 12px 16px;
  border-radius: 10px;
  background: #342c21;
  color: #ffdaa3;
  margin-bottom: 15px;
  font-size: 13px;
}
.warning {
  position: sticky;
  bottom: 4px;
  margin-top: 8px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  box-shadow: 0 4px 16px #0004;
}
.alert p {
  margin-bottom: 8px;
}
.danger {
  color: #ff9d91;
}
.compose {
  padding-top: clamp(5px, 5.2vh, 65px);
}
.compose p {
  color: var(--subtle);
  margin-top: 8px;
  font-size: 14px;
}
.editor {
  margin: 20px 0 8px;
  background: #161f29;
  border: 1px solid #2c3948;
  border-radius: 14px;
  overflow: hidden;
}
.editor:focus-within {
  border-color: #67bbde;
}
textarea {
  width: 100%;
  display: block;
  min-height: 96px;
  height: clamp(100px, 20vh, 255px);
  padding: 16px;
  resize: vertical;
  outline: 0;
  user-select: text;
}
footer {
  padding: 12px;
  justify-content: space-between;
}
.primary,
.primary:enabled:hover {
  background: #88dcff;
  color: #0c2536;
  font-weight: 610;
  padding: 7px 13px;
}
.primary:enabled:hover {
  background: #bdefff;
}
@media (max-width: 700px) {
  .minutes {
    display: flex;
    flex-direction: column;
    overflow: auto;
  }
  aside,
  .paper {
    overflow: visible;
  }
  aside {
    gap: 7px;
    padding: 8px 16px;
    border: 0;
    border-bottom: 1px solid var(--edge);
  }
  .library,
  .switches p {
    display: none;
  }
  .library-select {
    display: block;
    width: 100%;
  }
  .switches {
    display: flex;
    justify-content: space-between;
    gap: 5px;
    padding: 0;
    border: 0;
  }
  .switches button {
    width: auto;
    flex: 1;
  }
  .inner {
    padding: 8px 16px 30px;
  }
  .engine {
    padding-bottom: 5px;
    margin-bottom: 12px;
  }
  .compose {
    padding: 5px 0;
  }
  fieldset [type="text"] {
    flex-basis: 100%;
  }
  .alert {
    scroll-margin-top: 10px;
  }
}
</style>
