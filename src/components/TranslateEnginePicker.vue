<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { PhTranslate } from "@phosphor-icons/vue";
import { invoke } from "@tauri-apps/api/core";

import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { TranslateEngine } from "@/types";

const settings = useSettingsStore();
const session = useSessionStore();

const localModels = ref<string[]>([]);
const localError = ref("");
const localDraft = ref(settings.ollamaModel);
const probing = ref(false);
const hasLocal = computed(() => !probing.value && localModels.value.includes(localDraft.value));
const localHint = computed(() => {
  if (probing.value) return "正在检查本机模型…";
  if (localError.value) return localError.value;
  if (!localModels.value.length) return "暂无本机模型，请在 Ollama 安装后刷新。";
  if (!hasLocal.value) return "未找到 " + localDraft.value + "，请重新选择。";
  return "本机翻译 · " + localModels.value.length + " 个已安装模型";
});

function validName(name: string) {
  return (
    /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$/.test(name) &&
    !name.includes("//") &&
    !name.includes("..") &&
    !/[/:]$/.test(name)
  );
}

/** 云翻译状态（keyConfigured = 环境变量已配置；null = 未查询） */
interface CloudStatus {
  apiBase: string;
  model: string;
  keyConfigured: boolean;
}
const cloud = ref<CloudStatus | null>(null);
const cloudDraft = ref(settings.cloudModel);
const cloudName = computed(() => cloudDraft.value.trim());
const cloudValid = computed(() => validName(cloudName.value));
const cloudProbing = ref(false);
const cloudResult = ref<{ available: boolean; message: string }>();
const confirmingCloud = ref(false);
const pending = ref<TranslateEngine>();
const selected = computed(() => pending.value ?? settings.translateEngine);
const busy = computed(() => !!pending.value);

watch(
  () => settings.ollamaModel,
  (name) => (localDraft.value = name),
);
watch(
  () => settings.cloudModel,
  (name) => (cloudDraft.value = name),
);
watch(cloudDraft, () => {
  confirmingCloud.value = false;
  cloudResult.value = undefined;
});

/** 翻译链路状态（丢弃计数等运行指标） */
interface TranslationStatus {
  engine: string;
  enabled: boolean;
  modelExists: boolean;
  dispatcher?: { dropped: number };
}
const status = ref<TranslationStatus | null>(null);

async function probeOllama(): Promise<void> {
  if (probing.value) return;
  probing.value = true;
  localError.value = "";
  try {
    const models = await invoke<string[]>("ollama_models");
    localModels.value = models.filter(validName);
  } catch {
    localModels.value = [];
    localError.value = "无法连接本机 Ollama，请启动服务后刷新。";
  } finally {
    probing.value = false;
  }
}

async function refreshCloud(): Promise<void> {
  try {
    cloud.value = await invoke<CloudStatus>("cloud_config");
  } catch {
    /* Rust 侧未就绪 */
  }
}

async function probeCloud(): Promise<void> {
  if (!cloud.value?.keyConfigured || !cloudValid.value || cloudProbing.value) return;
  const model = cloudName.value;
  cloudProbing.value = true;
  cloudResult.value = undefined;
  try {
    const r = await invoke<{ available: boolean; sample?: string; error?: string }>("probe_cloud", { model });
    if (cloudName.value !== model) return;
    cloudResult.value = {
      available: r.available,
      message: r.available
        ? "连接成功" + (r.sample ? " · " + r.sample : "")
        : r.error?.split("|").pop() || "连接失败，请检查云翻译设置。",
    };
  } catch {
    if (cloudName.value === model)
      cloudResult.value = { available: false, message: "无法连接云翻译，请稍后重试。" };
  } finally {
    cloudProbing.value = false;
  }
}

async function refreshStatus(): Promise<void> {
  try {
    status.value = await invoke<TranslationStatus>("translation_status");
  } catch {
    /* Rust 侧未就绪 */
  }
}

function confirmCloud() {
  if (!cloud.value?.keyConfigured || !cloudValid.value || busy.value) return;
  confirmingCloud.value = selected.value !== "cloud" || cloudName.value !== settings.cloudModel;
}

async function pickEngine(engine: TranslateEngine): Promise<void> {
  if (busy.value || (engine === "ollama" && !hasLocal.value)) return;
  if (engine === "cloud" && !(confirmingCloud.value && cloud.value?.keyConfigured && cloudValid.value))
    return;
  const model = engine === "cloud" ? cloudName.value : engine === "ollama" ? localDraft.value : undefined;
  confirmingCloud.value = false;
  pending.value = engine;
  session.dismissError();
  try {
    await invoke("set_translate_engine", model ? { engine, model } : { engine });
    const enabled = engine !== "off";
    if (settings.translateEnabled !== enabled) await invoke("set_translation_enabled", { enabled });
    if (engine === "ollama" && model) settings.setOllamaModel(model);
    if (engine === "cloud" && model) settings.setCloudModel(model);
    settings.setTranslateEngine(engine);
    settings.setTranslateEnabled(enabled);
  } catch (e) {
    if (engine === "ollama") localDraft.value = settings.ollamaModel;
    session.onError({
      code: "translate-engine-set-failed",
      userHint: String(e).split("|").pop() || "无法切换翻译引擎，请重试。",
    });
    return;
  } finally {
    pending.value = undefined;
  }
  await refreshStatus();
}

onMounted(() => {
  void probeOllama();
  void refreshCloud();
  void refreshStatus();
});
</script>

<template>
  <fieldset class="engine-picker" data-testid="translate-engine-picker" :disabled="busy">
    <legend><PhTranslate :size="20" aria-hidden="true" />翻译引擎</legend>

    <div class="engine-row">
      <label>
        <input
          type="radio"
          name="engine"
          :checked="selected === 'apple'"
          data-testid="translate-engine-apple"
          @change="pickEngine('apple')"
        />
        Apple 系统翻译
        <small>使用本机语言包</small>
      </label>
    </div>
    <div class="engine-row">
      <label>
        <input
          type="radio"
          name="engine"
          :checked="selected === 'off'"
          data-testid="translate-engine-off"
          @change="pickEngine('off')"
        />
        关闭翻译
        <small>仅显示原文</small>
      </label>
    </div>
    <div class="engine-row">
      <label>
        <input
          type="radio"
          name="engine"
          :checked="selected === 'embedded'"
          :disabled="!status?.modelExists"
          @change="pickEngine('embedded')"
        />
        Qwen
        <small>{{ status?.modelExists ? "本机模型已安装" : "模型未安装" }}</small>
      </label>
    </div>
    <div class="engine-row model-row">
      <label>
        <input
          type="radio"
          name="engine"
          data-testid="translate-engine-ollama"
          :checked="selected === 'ollama'"
          :disabled="!hasLocal"
          @change="pickEngine('ollama')"
        />
        Ollama
        <small>{{ localHint }}</small>
      </label>
      <button type="button" data-testid="ollama-refresh" :disabled="probing" @click="probeOllama">
        刷新列表
      </button>
      <section v-if="localModels.length" class="model-controls">
        <select
          v-model="localDraft"
          aria-label="Ollama 本机翻译模型"
          data-testid="ollama-model"
          :disabled="probing"
          @change="selected === 'ollama' && pickEngine('ollama')"
        >
          <option v-if="!localModels.includes(localDraft)" :value="localDraft" disabled>
            选择已安装的模型
          </option>
          <option v-for="name in localModels" :key="name" :value="name">{{ name }}</option>
        </select>
        <button
          v-if="selected !== 'ollama'"
          type="button"
          :disabled="!hasLocal"
          @click="pickEngine('ollama')"
        >
          启用
        </button>
      </section>
    </div>
    <div class="engine-row model-row">
      <label>
        <input
          type="radio"
          name="engine"
          :checked="selected === 'cloud'"
          :disabled="!cloud?.keyConfigured || !cloudValid"
          data-testid="translate-engine-cloud"
          @click.prevent="confirmCloud"
        />
        云翻译
        <small>{{ cloud?.keyConfigured ? "仅发送字幕文本，音频留在本机" : "未配置 API Key" }}</small>
      </label>
      <button
        v-if="cloud?.keyConfigured"
        type="button"
        data-testid="probe-cloud"
        :disabled="cloudProbing || !cloudValid"
        title="仅发送一句示例文本，不发送当前字幕或音频"
        @click="probeCloud"
      >
        {{ cloudProbing ? "测试中…" : "测试连接" }}
      </button>
      <section v-if="cloud?.keyConfigured" class="model-controls">
        <input
          v-model="cloudDraft"
          class="cloud-name"
          type="text"
          autocomplete="off"
          autocapitalize="none"
          spellcheck="false"
          aria-label="云翻译模型名称"
          :aria-invalid="!cloudValid"
          placeholder="输入云翻译模型名"
          data-testid="cloud-model"
          @keydown.enter.prevent="confirmCloud"
        />
        <button
          v-if="selected !== 'cloud' || cloudName !== settings.cloudModel"
          type="button"
          data-testid="apply-cloud-model"
          :disabled="!cloudValid"
          @click="confirmCloud"
        >
          {{ selected === "cloud" ? "应用模型" : "启用" }}
        </button>
        <small v-if="!cloudValid" class="invalid">请输入有效模型名，最长 128 个字符，如 gpt-4o-mini。</small>
      </section>
    </div>
    <section
      v-if="confirmingCloud"
      class="confirm-cloud"
      data-testid="cloud-confirm-bar"
      role="alert"
      @keydown.esc.stop="confirmingCloud = false"
    >
      <p>
        确认使用 {{ cloudName }} 后，字幕文本会发送到 {{ cloud?.apiBase }}。{{
          settings.audioService ? "音频另由已配置的转写服务处理。" : "音频留在本机。"
        }}
      </p>
      <button type="button" @click="confirmingCloud = false">取消</button>
      <button type="button" class="accept-cloud" @click="pickEngine('cloud')">确认开启</button>
    </section>
    <p v-if="cloudResult" class="engine-status" :class="{ failed: !cloudResult.available }" role="status">
      {{ cloudResult.message }}
    </p>
    <p v-if="status?.dispatcher" class="engine-status">本次已跳过 {{ status.dispatcher.dropped }} 句翻译</p>
  </fieldset>
</template>

<style scoped src="../styles/engine-picker.css"></style>
<style scoped>
.model-row {
  flex-wrap: wrap;
  row-gap: 0;
}
.model-controls {
  display: flex;
  align-items: center;
  flex: 1 0 100%;
  flex-wrap: wrap;
  min-width: 0;
  gap: 8px;
  padding: 0 0 10px 26px;
}
.model-controls select,
.model-controls .cloud-name {
  flex: 1 1 0;
  width: 0;
  min-width: 0;
  height: 34px;
  padding-inline: 10px;
  border: 1px solid #35485a;
  border-radius: 8px;
  background: #10161e;
  color: #edf3fb;
  font-size: 13px;
  text-overflow: ellipsis;
}
.model-controls .cloud-name {
  appearance: auto;
  box-shadow: none;
  cursor: text;
  user-select: text;
  -webkit-user-select: text;
}
.model-controls .cloud-name[aria-invalid="true"] {
  border-color: #b85f6a;
}
.model-controls .invalid {
  flex-basis: 100%;
  color: #ffabb1;
}
@container (max-width: 480px) {
  .model-controls {
    padding-left: 0;
  }
  .model-controls select,
  .model-controls .cloud-name {
    height: 38px;
  }
}
.confirm-cloud {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  flex-wrap: wrap;
  margin-top: 10px;
  padding: 12px;
  background: #251f24;
  border: 1px solid #5b3a44;
  border-radius: 12px;
  font-size: 13px;
  gap: 8px;
}
.confirm-cloud p {
  margin: 0 auto 0 0;
  flex: 1 1 245px;
  overflow-wrap: anywhere;
}
@container (max-width: 480px) {
  .confirm-cloud p {
    flex-basis: 100%;
  }
}
.engine-picker .accept-cloud {
  color: #ffabb1;
  background: #382028;
  border-color: #77424b;
}
.engine-picker .accept-cloud:hover:enabled {
  background: #472831;
  border-color: #ffabb1;
}
.engine-status {
  margin: 10px 0 0;
  font-size: 12px;
  color: var(--subtle);
  overflow-wrap: anywhere;
}
.engine-status.failed {
  color: #ffabb1;
}
</style>
