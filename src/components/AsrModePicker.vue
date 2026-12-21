<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { PhCaretDown, PhCheck, PhDownloadSimple, PhFolderOpen, PhWaveform } from "@phosphor-icons/vue";
import { invoke } from "@tauri-apps/api/core";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import { whisperNames, type WhisperModel } from "@/types";

interface ModelFile {
  id: WhisperModel;
  size: number;
  ready: boolean;
  file: string;
}
interface ModelStatus {
  models?: ModelFile[];
  model?: WhisperModel | null;
  ready: boolean;
  modelSize?: number;
  downloading: boolean;
  progress?: { fraction: number };
  error?: string | null;
}
type LocalMode = "system-ondevice" | "whisper";
type FileAction = "download" | "cancel" | "import";
const props = defineProps<{ locked?: boolean }>();
const emit = defineEmits<{ refresh: [] }>();
const settings = useSettingsStore();
const session = useSessionStore();
const usage: Record<WhisperModel, string> = {
  tiny: "轻量，适合快速预览",
  base: "适合日常对话",
  small: "适合会议和讲座",
  medium: "侧重准确度，内存占用较高",
  largev3turbo: "兼顾速度和准确度，适合高配置设备",
};

const status = ref<ModelStatus>();
const candidate = ref(settings.whisperModel);
const action = ref<FileAction>();
const pending = ref<LocalMode>();
const message = ref("");
const failure = ref("");
const lookupError = ref("");
const cancelling = ref(false);
const mode = computed(() => pending.value ?? settings.asrMode);
const downloading = computed(() => !!status.value?.downloading);
const busy = computed(() => !!pending.value || !!action.value);
const blocked = computed(() => props.locked || busy.value);
const models = computed<ModelFile[]>(() => {
  const info = status.value;
  if (info?.models?.length) return info.models;
  // Base is the only choice reported by the original single-model bridge.
  return [{ id: "base", size: info?.modelSize || 147951465, ready: !!info?.ready, file: "ggml-base.bin" }];
});
const choice = computed(() => models.value.find((m) => m.id === candidate.value) ?? models.value[0]);
const current = computed(() => settings.asrMode === "whisper" && settings.whisperModel === choice.value.id);
const missing = computed(
  () =>
    status.value &&
    settings.asrMode === "whisper" &&
    !models.value.some((m) => m.id === settings.whisperModel && m.ready),
);
const progress = computed(() =>
  Math.round(100 * Math.max(0, Math.min(1, Number(status.value?.progress?.fraction) || 0))),
);
const taskError = computed(() => {
  const info = status.value;
  if (!info?.error || (info.model && info.model !== choice.value.id)) return "";
  return hint(info.error);
});
const cancelled = computed(() => taskError.value.startsWith("已取消"));
const error = computed(() => failure.value || lookupError.value || (cancelled.value ? "" : taskError.value));
const canUse = computed(
  () => !blocked.value && !lookupError.value && !downloading.value && choice.value.ready,
);
const hint = (e: unknown) =>
  String(e)
    .split("|")
    .pop()!
    .replace(/^Error: /, "")
    .trim() || "操作未完成，请重试。";
const size = (bytes: number) =>
  bytes >= 1e9 ? (bytes / 1e9).toFixed(2) + " GB" : Math.round(bytes / 1e6) + " MB";
let timer: ReturnType<typeof setTimeout> | undefined;
let revision = 0;
let disposed = false;

watch(
  () => settings.whisperModel,
  (id) => {
    if (!downloading.value) candidate.value = id;
  },
);

async function refresh(notify = false) {
  if (disposed) return;
  clearTimeout(timer);
  const ticket = ++revision;
  try {
    const info = await invoke<ModelStatus>("whisper_model_status");
    if (disposed || ticket !== revision) return;
    if (!info) throw "本机服务没有返回模型状态。";
    const finished = downloading.value && !info.downloading;
    const wasMissing = !!missing.value;
    const known = !!status.value;
    status.value = info;
    lookupError.value = "";
    if (info.downloading) candidate.value = info.model || candidate.value;
    if (!info.downloading && cancelling.value) {
      cancelling.value = false;
      if (!info.error && !choice.value.ready) message.value = "已取消下载";
    }
    if ((notify && !info.downloading) || finished || (known && wasMissing !== !!missing.value))
      emit("refresh");
  } catch (e) {
    if (disposed || ticket !== revision) return;
    lookupError.value = "无法检查本机模型。" + hint(e);
  }
  // Schedule only after the previous IPC returns. No idle or overlapping polls.
  if (downloading.value) timer = setTimeout(() => void refresh(), 750);
}

function inspect() {
  if (!busy.value) void refresh();
}
onMounted(() => {
  inspect();
  window.addEventListener("focus", inspect);
});
onUnmounted(() => {
  disposed = true;
  clearTimeout(timer);
  window.removeEventListener("focus", inspect);
});

function select(event: Event) {
  candidate.value = (event.target as HTMLSelectElement).value as WhisperModel;
  message.value = failure.value = "";
}

async function pick(next: LocalMode) {
  if (blocked.value || (next === "whisper" ? !canUse.value || current.value : mode.value === next)) return;
  const model = choice.value.id;
  pending.value = next;
  failure.value = message.value = "";
  session.dismissError();
  try {
    await invoke("set_asr_mode", next === "whisper" ? { mode: next, model } : { mode: next });
    if (next === "whisper") settings.setWhisperModel(model);
    settings.setAsrMode(next);
    if (!disposed) emit("refresh");
  } catch (e) {
    failure.value = hint(e);
    session.onError({ code: "asr-mode-set-failed", userHint: failure.value });
    if (next === "whisper") await refresh();
  } finally {
    pending.value = undefined;
  }
}

async function manage(next: FileAction) {
  if (
    busy.value ||
    cancelling.value ||
    (next === "cancel" ? !downloading.value : props.locked || downloading.value)
  )
    return;
  clearTimeout(timer);
  ++revision;
  action.value = next;
  failure.value = message.value = "";
  try {
    if (next === "import") {
      const imported = await invoke<WhisperModel | null>("whisper_model_import");
      if (!imported) return;
      candidate.value = imported;
      message.value = "已导入 Whisper " + whisperNames[imported];
    } else if (next === "download") {
      await invoke("whisper_model_download", { model: choice.value.id });
    } else {
      await invoke("whisper_model_cancel");
      cancelling.value = true;
    }
    await refresh(next === "import" || next === "download");
  } catch (e) {
    failure.value = hint(e);
    if (downloading.value) await refresh();
  } finally {
    action.value = undefined;
  }
}
</script>

<template>
  <fieldset class="engine-picker" data-testid="asr-picker-root">
    <legend><PhWaveform :size="20" aria-hidden="true" />语音识别</legend>
    <div class="engine-row">
      <label>
        <input
          type="radio"
          name="asr"
          :checked="mode === 'system-ondevice' || mode === 'system-auto'"
          :disabled="blocked"
          data-testid="asr-picker-mode-ondevice"
          @change="pick('system-ondevice')"
        />
        Apple 语音识别
        <small>使用 macOS 本机语音包</small>
      </label>
    </div>
    <div class="engine-row whisper">
      <label>
        <input
          type="radio"
          name="asr"
          :checked="mode === 'whisper'"
          :disabled="!canUse"
          data-testid="asr-picker-mode-whisper"
          @change="pick('whisper')"
        />
        Whisper
        <small>{{
          settings.asrMode === "whisper"
            ? "当前使用 " + whisperNames[settings.whisperModel]
            : "多语言模型，本机离线转写"
        }}</small>
      </label>

      <section class="models" aria-label="Whisper 本机模型">
        <div class="model-controls">
          <div class="choice">
            <select
              aria-label="Whisper 识别模型"
              data-testid="whisper-model"
              :value="choice.id"
              :disabled="busy || downloading || !status"
              :title="choice.file"
              @change="select"
            >
              <option v-for="m in models" :key="m.id" :value="m.id">
                {{ whisperNames[m.id] }} · {{ size(m.size) }}{{ m.ready ? " ✓" : "" }}
              </option>
            </select>
            <PhCaretDown :size="13" aria-hidden="true" />
          </div>
          <small class="usage">
            <span v-if="status && !downloading" :class="{ ready: choice.ready }"
              >{{ choice.ready ? "已安装" : "未安装" }} · </span
            >{{ usage[choice.id] }}
          </small>
          <div class="actions">
            <button
              v-if="!downloading"
              type="button"
              data-testid="whisper-import"
              title="从此 Mac 选择 Whisper 模型文件"
              :disabled="blocked"
              @click="manage('import')"
            >
              <PhFolderOpen :size="15" aria-hidden="true" />{{ action === "import" ? "导入中…" : "导入文件" }}
            </button>
            <button
              v-if="downloading"
              type="button"
              data-testid="whisper-download"
              :disabled="busy || cancelling"
              @click="manage('cancel')"
            >
              {{ cancelling ? "正在取消…" : "取消下载" }}
            </button>
            <button
              v-else-if="lookupError"
              type="button"
              data-testid="whisper-retry"
              :disabled="busy"
              @click="inspect"
            >
              重新检查
            </button>
            <button
              v-else-if="!choice.ready"
              type="button"
              data-testid="whisper-download"
              :disabled="blocked || !status"
              @click="manage('download')"
            >
              <PhDownloadSimple :size="15" aria-hidden="true" />{{
                !status ? "检查中…" : action === "download" ? "准备中…" : "下载模型"
              }}
            </button>
            <button
              v-else
              type="button"
              class="activate"
              data-testid="whisper-activate"
              :disabled="!canUse || current"
              @click="pick('whisper')"
            >
              <PhCheck v-if="current" :size="15" aria-hidden="true" />{{
                current ? "已启用" : "启用 " + whisperNames[choice.id]
              }}
            </button>
          </div>
        </div>
        <div v-if="downloading" class="progress" role="status">
          <progress aria-label="模型下载进度" :value="progress" max="100" />
          <span>{{ whisperNames[choice.id] }} · {{ progress }}%</span>
        </div>
        <p v-if="error" class="problem" role="alert">{{ error }}</p>
        <p v-else-if="cancelled || message" role="status">{{ cancelled ? taskError : message }}</p>
        <p v-if="missing" class="problem" data-testid="whisper-missing">
          当前的 Whisper {{ whisperNames[settings.whisperModel] }} 文件缺失，请重新下载或切换识别方式。
        </p>
        <p v-if="locked">停止字幕后可切换识别方式或安装模型。</p>
      </section>
    </div>
    <slot />
  </fieldset>
</template>

<style scoped src="../styles/engine-picker.css"></style>
<style scoped>
.whisper {
  display: block;
  padding-bottom: 13px;
}
.models {
  margin-left: 26px;
  min-width: 0;
  color: var(--subtle);
  font-size: 12px;
  line-height: 1.55;
}
.model-controls {
  display: grid;
  grid-template-columns: minmax(192px, 30%) minmax(0, 1fr) auto;
  align-items: center;
  gap: 9px 14px;
}
.choice {
  position: relative;
  min-width: 0;
}
.choice select {
  display: block;
  width: 100%;
  appearance: none;
  padding: 6px 25px 6px 10px;
  min-height: 32px;
  background: #10161e;
  border: 1px solid #35485a;
  border-radius: 8px;
  color: #edf3fb;
  font: inherit;
  font-variant-numeric: tabular-nums;
}
.choice svg {
  position: absolute;
  top: 50%;
  right: 9px;
  transform: translateY(-50%);
  pointer-events: none;
}
.usage {
  overflow-wrap: anywhere;
}
.ready {
  color: var(--accent);
}
.actions {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
}
.actions .activate:enabled {
  background: var(--accent);
  border-color: transparent;
  color: #0c1924;
}
.actions .activate:enabled:hover {
  background: #a4e6ff;
}
.models p,
.progress {
  margin: 8px 0 0;
  overflow-wrap: anywhere;
}
.problem {
  color: #ffb298;
}
.progress {
  display: flex;
  align-items: center;
  gap: 12px;
  font-variant-numeric: tabular-nums;
}
.progress progress {
  flex: 1;
  min-width: 0;
  height: 6px;
  accent-color: var(--accent);
}
@container (max-width: 620px) {
  .model-controls {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .usage {
    grid-area: 2/1/3/3;
  }
}
@container (max-width: 496px) {
  .models {
    margin-left: 24px;
  }
  .model-controls {
    grid-template-columns: minmax(0, 1fr);
    gap: 7px;
  }
  .usage {
    grid-area: auto;
  }
  .choice select {
    min-height: 36px;
  }
  .actions button {
    flex-grow: 1;
    justify-content: center;
  }
}
</style>
