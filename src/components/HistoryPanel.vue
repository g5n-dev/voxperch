<script setup lang="ts">
import { portable, call } from "@/ports/native";
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { invoke } from "@/ports/bridge";
import {
  PhArrowClockwise,
  PhClockCounterClockwise,
  PhDownloadSimple,
  PhMagnifyingGlass,
  PhNotebook,
  PhTrash,
  PhXCircle,
} from "@phosphor-icons/vue";

export interface HistoryEntry {
  id: string;
  ts: string;
  sourceText: string;
  translatedText?: string;
}

interface HistoryRecentResult {
  available: boolean;
  entries: HistoryEntry[];
  total: number;
}

const emit = defineEmits<{
  summarize: [lines: HistoryEntry[]];
  cleared: [];
}>();

const limit = 200;
const result = ref<HistoryRecentResult | null>(null);
const list = ref<HTMLElement | null>(null);
const search = ref("");
const query = computed(() => search.value.trim());
const operation = ref<"load" | "export" | "clear" | null>(null);
const confirmClear = ref(false);
const error = ref("");
const exportDone = ref(false);
const hasEntries = computed(() => result.value?.available && result.value.total > 0);

const dateFormat = new Intl.DateTimeFormat("zh-CN", { dateStyle: "long" });
const timeFormat = new Intl.DateTimeFormat("zh-CN", { timeStyle: "medium", hour12: false });
const rows = computed(() => {
  let lastDay = "";
  const entries = (result.value?.entries ?? [])
    .slice()
    .sort((a, b) => (Date.parse(a.ts) || 0) - (Date.parse(b.ts) || 0));
  // 保留输入的标点与大小写。用文本片段渲染高亮，原始字幕不会作为 HTML 解析。
  const matcher = query.value
    ? new RegExp("(" + query.value.replace(/[.*+?^$|{}()[\]\\]/g, "\\$&") + ")", "iu")
    : null;
  return entries.flatMap((entry) => {
    const lines = [entry.sourceText];
    if (entry.translatedText && entry.translatedText !== entry.sourceText) lines.push(entry.translatedText);
    const parts = lines.map((line) => (matcher ? line.split(matcher) : [line]));
    if (matcher && parts.every((segments) => segments.length === 1)) return [];
    const date = new Date(entry.ts);
    const valid = Number.isFinite(date.getTime());
    const day = valid ? dateFormat.format(date) : "";
    const heading = day === lastDay ? "" : day;
    lastDay = day;
    return { entry, parts, heading, time: valid ? timeFormat.format(date) : "—" };
  });
});

function summarize(): void {
  if (operation.value || confirmClear.value || !result.value?.available || !rows.value.length) return;
  emit("summarize", rows.value.map(({ entry }) => ({ ...entry })));
}

// 记录按时间升序显示。搜索时从首条匹配开始，退出搜索后回到最新一句。
function positionList() {
  if (list.value) list.value.scrollTop = query.value ? 0 : list.value.scrollHeight;
}
watch(query, positionList, { flush: "post" });

function resetNotice(): void {
  confirmClear.value = false;
  error.value = "";
  exportDone.value = false;
}

async function refresh(): Promise<void> {
  if (operation.value) return;
  resetNotice();
  operation.value = "load";
  try {
    result.value = await invoke<HistoryRecentResult>("history_recent", { limit });
    await nextTick();
    positionList();
  } catch {
    error.value = "读取字幕历史失败，请刷新重试。";
  } finally {
    operation.value = null;
  }
}

async function exportTxt(): Promise<void> {
  if (operation.value || !hasEntries.value) return;
  resetNotice();
  operation.value = "export";
  try {
    const content = await invoke<string>("history_export_txt");
    if (portable) {
      exportDone.value = await call<boolean>("exportTxt", { text: content });
      return;
    }
    const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
    const link = document.createElement("a");
    const url = URL.createObjectURL(blob);
    try {
      link.href = url;
      link.download = "voxperch-" + new Date().toISOString().replace(/[:.]/g, "-") + ".txt";
      document.body.appendChild(link);
      link.click();
      exportDone.value = true;
    } finally {
      link.remove();
      // 给 WebKit 留出处理下载的时间。
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    }
  } catch {
    error.value = "导出失败，请重试。";
  } finally {
    operation.value = null;
  }
}

async function clearAll(): Promise<void> {
  if (operation.value || !hasEntries.value || query.value) return;
  if (!confirmClear.value) {
    resetNotice();
    confirmClear.value = true;
    return;
  }
  confirmClear.value = false;
  operation.value = "clear";
  try {
    await invoke("history_clear");
    emit("cleared");
    search.value = "";
    result.value = { available: true, entries: [], total: 0 };
  } catch {
    error.value = "清空历史失败，请重试。";
    return;
  } finally {
    operation.value = null;
  }
  await refresh();
}

onMounted(refresh);
</script>

<template>
  <div class="history" data-testid="history-panel" @keydown.esc="confirmClear = false">
    <div class="history-tools">
      <div class="search-box">
        <PhMagnifyingGlass :size="16" aria-hidden="true" />
        <input
          v-model="search"
          type="search"
          data-testid="history-search"
          :placeholder="result && result.total > limit ? '搜索最近 ' + limit + ' 条字幕' : '搜索原文或译文'"
          aria-label="搜索原文或译文"
          :disabled="!hasEntries || confirmClear"
          @keydown.esc.stop="search = ''"
        />
        <button v-if="search" type="button" aria-label="清除搜索" class="reset-search" @click="search = ''">
          <PhXCircle :size="16" weight="fill" aria-hidden="true" />
        </button>
      </div>

      <div class="history-actions">
        <template v-if="!confirmClear">
          <button
            type="button"
            class="summarize"
            data-testid="history-summarize"
            :title="'将当前显示的 ' + rows.length + ' 条字幕整理为纪要'"
            :aria-label="'将当前显示的 ' + rows.length + ' 条字幕整理为纪要'"
            :disabled="!!operation || !result?.available || !rows.length"
            @click="summarize"
          >
            <PhNotebook :size="16" aria-hidden="true" />
            整理为纪要
          </button>
          <button type="button" data-testid="history-refresh" :disabled="!!operation" @click="refresh">
            <PhArrowClockwise :size="16" aria-hidden="true" />
            {{ operation === "load" ? "刷新中…" : "刷新" }}
          </button>
          <button
            type="button"
            data-testid="history-export"
            title="导出全部字幕为 TXT 文件"
            :disabled="!!operation || !hasEntries"
            @click="exportTxt"
          >
            <PhDownloadSimple :size="16" aria-hidden="true" />
            {{ operation === "export" ? "导出中…" : query ? "导出全部" : "导出 TXT" }}
          </button>
        </template>
        <button v-else type="button" data-testid="history-cancel" @click="confirmClear = false">取消</button>
        <button
          type="button"
          class="clear"
          data-testid="history-clear"
          :title="query ? '先清除搜索，再清空全部历史' : '清空全部历史和本机纪要'"
          :data-confirm="confirmClear"
          :disabled="!!operation || !hasEntries || !!query"
          @click="clearAll"
        >
          <PhTrash :size="16" aria-hidden="true" />
          {{ confirmClear ? "确认清空全部" : operation === "clear" ? "清空中…" : "清空历史" }}
        </button>
      </div>
    </div>

    <div class="count" data-testid="history-count" aria-live="polite">
      <template v-if="result?.available">
        <span v-if="query">找到 {{ rows.length }} 条匹配记录</span>
        <span v-else>共 {{ result.total }} 条记录</span>
        <span v-if="result.total > limit"> · 仅显示最近 {{ limit }} 条</span>
      </template>
      <template v-else>{{ operation === "load" ? "正在读取…" : "历史不可用" }}</template>
    </div>
    <p v-if="confirmClear" class="warning" role="alert">将清空全部字幕记录和本机纪要，清空后无法恢复。</p>
    <p v-else-if="error" class="warning" data-testid="history-error" role="alert">{{ error }}</p>
    <p v-else-if="exportDone" class="success" data-testid="history-export-done" role="status">
      {{ portable ? "已导出 TXT 文件。" : "已发起 TXT 文件下载。" }}
    </p>
    <p
      v-else-if="result && !result.available"
      class="warning"
      data-testid="history-unavailable"
      role="status"
    >
      暂时无法打开历史记录。实时字幕仍可使用，请刷新或重启应用。
    </p>

    <div
      v-if="result?.available"
      ref="list"
      data-testid="history-list"
      class="records"
      tabindex="0"
      role="region"
      aria-label="字幕记录"
    >
      <div v-if="!rows.length" class="history-empty" data-testid="history-empty">
        <template v-if="query">
          <PhMagnifyingGlass :size="38" weight="light" aria-hidden="true" />
          <strong>没有找到匹配的字幕</strong>
          <button type="button" @click="search = ''">查看全部记录</button>
        </template>
        <template v-else>
          <PhClockCounterClockwise :size="42" weight="light" aria-hidden="true" />
          <strong>暂无字幕记录</strong>
          <p>{{ portable ? "退出应用前，请导出需要保留的字幕。" : "识别完成的字幕会自动保存在这台 Mac 上。" }}</p>
        </template>
      </div>
      <template v-for="row in rows" :key="row.entry.id">
        <h3 v-if="row.heading">{{ row.heading }}</h3>
        <div class="entry" data-testid="history-entry">
          <time :datetime="row.entry.ts">{{ row.time }}</time>
          <div>
            <p v-for="(segments, index) in row.parts" :key="index" dir="auto" :class="{ translation: index }">
              <template v-for="(segment, i) in segments" :key="i">
                <mark v-if="i % 2">{{ segment }}</mark
                ><template v-else>{{ segment }}</template>
              </template>
            </p>
          </div>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.history {
  --accent: #74d8ff;
  --subtle: #9cacc1;
  --edge: #2d3847;
  --panel: #171e28;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  height: 100%;
  color: #edf3fb;
  background: #10161e;
  color-scheme: dark;
  font-size: 13px;
  line-height: 1.55;
  container-type: inline-size;
}
.history-tools,
.history-actions,
.search-box,
.history button {
  display: flex;
  align-items: center;
}
.history-tools {
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 10px;
}
.search-box {
  gap: 7px;
  width: clamp(170px, 30%, 300px);
  height: 36px;
  padding: 0 10px;
  color: var(--subtle);
  background: var(--panel);
  border: 1px solid var(--edge);
  border-radius: 9px;
}
.search-box:focus-within {
  border-color: var(--accent);
  color: var(--accent);
}
.search-box input {
  font: inherit;
  background: transparent;
  color: #edf3fb;
  width: 0;
  min-width: 0;
  flex: 1;
  outline: none;
  appearance: none;
  user-select: text;
  -webkit-user-select: text;
}
.search-box input:focus-visible {
  outline: none;
}
.search-box input::-webkit-search-cancel-button {
  display: none;
}
.search-box input::placeholder {
  color: var(--subtle);
}
.history-actions {
  flex-wrap: wrap;
  gap: 6px;
}
.history button {
  gap: 5px;
  justify-content: center;
  padding: 6px 10px;
  min-height: 36px;
  background: var(--panel);
  border: 1px solid var(--edge);
  color: #edf3fb;
  font-size: 13px;
  font-weight: 500;
  border-radius: 9px;
  white-space: nowrap;
  cursor: pointer;
}
.history button:hover:enabled {
  background: #222e3d;
  border-color: #47576b;
}
.history .summarize {
  color: #10161e;
  background: var(--accent);
  border-color: transparent;
  font-weight: 600;
}
.history .summarize:enabled:hover {
  background: #9be3ff;
  border-color: transparent;
}
.history button:disabled {
  opacity: 0.48;
  cursor: default;
}
.history .reset-search {
  padding: 4px;
  min-height: 28px;
  margin-right: -5px;
  color: var(--subtle);
  background: transparent;
  border-color: transparent;
}
.history button:focus-visible,
.records:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
.history .summarize:focus-visible {
  outline-color: #10161e;
  outline-offset: -4px;
}
.history .clear:hover:enabled,
.history .clear[data-confirm="true"] {
  background: #382028;
  border-color: #77424b;
  color: #ffabb1;
}
.warning,
.success {
  margin: 0;
  padding: 7px 0 10px;
  color: #ffabb1;
  font-size: 13px;
}
.success {
  color: var(--accent);
}
.count,
time,
.history-empty {
  font-size: 12px;
  color: var(--subtle);
}
.count {
  padding: 10px 0;
  font-variant-numeric: tabular-nums;
}
.records {
  min-height: 150px;
  flex: 1;
  overflow-y: auto;
  overscroll-behavior: contain;
  -webkit-user-select: text;
  user-select: text;
  background: var(--panel);
  border: 1px solid var(--edge);
  border-radius: 12px;
  scrollbar-color: #435267 transparent;
}
.records h3 {
  position: sticky;
  top: 0;
  margin: 0;
  padding: 8px 14px;
  font-size: 12px;
  font-weight: 600;
  color: var(--subtle);
  background: #1c2531;
  border-bottom: 1px solid var(--edge);
}
.entry {
  display: grid;
  grid-template-columns: 62px minmax(0, 1fr);
  gap: 14px;
  padding: 11px 14px;
  font-size: 14px;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}
.entry + .entry {
  border-top: 1px solid var(--edge);
}
.entry:hover {
  background: #1c2531;
}
.entry p {
  margin: 0;
}
.entry mark {
  background: #204759;
  color: #bbecff;
  border-radius: 2px;
}
.entry time {
  font-variant-numeric: tabular-nums;
  line-height: 22px;
}
.entry .translation {
  margin-top: 3px;
  color: var(--subtle);
}
.history-empty {
  min-height: 100%;
  display: grid;
  place-content: center;
  justify-items: center;
  text-align: center;
  padding: 12px 16px 32px;
  gap: 6px;
}
.history-empty svg {
  color: var(--subtle);
}
.history-empty strong {
  margin-top: 5px;
  color: #edf3fb;
  font-size: 15px;
  font-weight: 550;
}
.history-empty p {
  margin: 0;
  font-size: 13px;
}
.history-empty button {
  margin-top: 6px;
  color: var(--accent);
}
@container (max-width: 600px) {
  .search-box,
  .history-actions {
    width: 100%;
  }
  .history-actions button {
    flex: 1 0 auto;
  }
  .entry {
    gap: 7px;
  }
}
@container (max-width: 435px) {
  .history-actions button {
    padding-inline: 6px;
  }
  .history-actions button svg {
    display: none;
  }
  .entry,
  .records h3 {
    padding-inline: 10px;
  }
}
@media (pointer: coarse) {
  .history-actions button,
  .search-box {
    min-height: 42px;
  }
}
</style>
