<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

/** 历史条目（history_recent 返回；serde camelCase 由 HistoryEntry serde 自动转换） */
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

/**
 * 历史面板（T05）：滚动回看 + 导出含时间戳 txt + 两步确认清除。
 * 历史库降级（available=false）时如实提示，不影响其余设置。
 */
const loading = ref(false);
const result = ref<HistoryRecentResult | null>(null);
const exporting = ref(false);
const exportDone = ref(false);
/** 清除两步确认：0 未按 / 1 已按一次（再按执行） */
const clearStage = ref(0);

async function refresh(): Promise<void> {
  loading.value = true;
  try {
    result.value = await invoke<HistoryRecentResult>("history_recent", { limit: 200 });
  } catch {
    result.value = { available: false, entries: [], total: 0 };
  } finally {
    loading.value = false;
  }
}

/** 本地时间短格式（面板展示 HH:MM:SS） */
function localTime(ts: string): string {
  const d = new Date(ts);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

async function exportTxt(): Promise<void> {
  exporting.value = true;
  exportDone.value = false;
  try {
    const content = await invoke<string>("history_export_txt");
    // 浏览器下载（Tauri WebView 支持 a[download] blob）
    const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    const now = new Date();
    const p = (n: number) => String(n).padStart(2, "0");
    a.href = url;
    a.download = `live-subtitles-${now.getFullYear()}${p(now.getMonth() + 1)}${p(now.getDate())}-${p(now.getHours())}${p(now.getMinutes())}.txt`;
    a.click();
    URL.revokeObjectURL(url);
    exportDone.value = true;
  } catch {
    /* 导出失败静默重试（罕见：库不可用时按钮本就禁用） */
  } finally {
    exporting.value = false;
  }
}

async function clearAll(): Promise<void> {
  if (clearStage.value === 0) {
    clearStage.value = 1; // 第一步：变红确认
    return;
  }
  try {
    await invoke("history_clear");
    clearStage.value = 0;
    await refresh();
  } catch {
    clearStage.value = 0;
  }
}

function resetClearStage(): void {
  clearStage.value = 0;
}

onMounted(() => {
  void refresh();
});
</script>

<template>
  <div data-testid="history-panel" class="flex flex-col gap-2">
    <!-- 头部：总数 + 操作 -->
    <div class="flex items-center gap-2 text-xs text-neutral-400">
      <span data-testid="history-count">
        {{ result?.available ? `${result.total} 条记录` : "历史不可用" }}
      </span>
      <span class="flex-1"></span>
      <button
        type="button"
        class="rounded bg-neutral-800 px-2 py-1 hover:bg-neutral-700 disabled:opacity-40"
        data-testid="history-refresh"
        :disabled="!result?.available || loading"
        @click="refresh"
      >
        刷新
      </button>
      <button
        type="button"
        class="rounded bg-neutral-800 px-2 py-1 hover:bg-neutral-700 disabled:opacity-40"
        data-testid="history-export"
        :disabled="!result?.available || exporting || result?.total === 0"
        @click="exportTxt"
      >
        {{ exporting ? "导出中…" : "导出 txt" }}
      </button>
      <button
        type="button"
        class="rounded px-2 py-1"
        :class="
          clearStage === 1
            ? 'bg-red-600 text-white hover:bg-red-500'
            : 'bg-neutral-800 hover:bg-neutral-700 disabled:opacity-40'
        "
        data-testid="history-clear"
        :data-confirm="clearStage === 1 ? 'true' : 'false'"
        :disabled="!result?.available || result?.total === 0"
        @click="clearAll"
        @blur="resetClearStage"
        @mouseleave="resetClearStage"
      >
        {{ clearStage === 1 ? "确认清除？" : "清空历史" }}
      </button>
    </div>

    <!-- 降级提示 -->
    <p v-if="result && !result.available" class="text-xs text-amber-400/80" data-testid="history-unavailable">
      历史数据库不可用（实时字幕不受影响）。可尝试重启应用。
    </p>

    <!-- 列表：滚动回看（升序，最新在底部） -->
    <div
      v-if="result?.available"
      class="max-h-56 overflow-y-auto rounded-md bg-neutral-800/50 p-2 text-xs leading-relaxed"
      data-testid="history-list"
    >
      <p v-if="result.entries.length === 0" class="text-neutral-500">暂无记录（开始捕获后，定稿字幕自动入库）</p>
      <div
        v-for="e in result.entries"
        :key="e.id"
        class="border-b border-neutral-700/50 py-1 last:border-0"
        data-testid="history-entry"
      >
        <span class="mr-2 text-neutral-500 tabular-nums">{{ localTime(e.ts) }}</span>
        <span class="text-neutral-200">{{ e.sourceText }}</span>
        <div v-if="e.translatedText" class="pl-14 text-sky-300/90">
          {{ e.translatedText }}
        </div>
      </div>
    </div>

    <p v-if="exportDone" class="text-xs text-emerald-400/80" data-testid="history-export-done">
      已导出到下载目录
    </p>
  </div>
</template>
