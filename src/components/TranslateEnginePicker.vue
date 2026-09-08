<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { TranslateEngine } from "@/types";

/**
 * 翻译引擎档位（T03，v0.3 D6）：embedded 内置 qwen2.5:1.5b 默认 /
 * ollama 增强档（探测 qwen2.5:3b 已拉取才可选）/ cloud 云翻译（T05 P2 显式开关：
 * 二次确认 + 仅发文本 + HTTPS-only）/ off ASR-only（模型卸载内存归零）。
 * 档位切换走后端热重建管道（切换 ≤10s 验收）。
 */
const settings = useSettingsStore();
const session = useSessionStore();

/** Ollama 探测结果（null = 未探测） */
const ollamaProbed = ref<boolean | null>(null);
const probing = ref(false);

/** 云翻译状态（keyConfigured = 环境变量已配置；null = 未查询） */
interface CloudStatus {
  apiBase: string;
  model: string;
  keyConfigured: boolean;
}
const cloud = ref<CloudStatus | null>(null);
const cloudProbing = ref(false);
/** 二次确认：0 未按 / 1 已按一次（再按才切换） */
const cloudConfirmStage = ref(0);

/** 翻译链路状态（丢弃计数等运行指标） */
interface TranslationStatus {
  engine: string;
  enabled: boolean;
  modelPresent: boolean;
  dropped: number;
  degraded: boolean;
}
const status = ref<TranslationStatus | null>(null);

async function probeOllama(): Promise<void> {
  probing.value = true;
  try {
    const r = await invoke<{ available: boolean }>("probe_ollama");
    ollamaProbed.value = r.available;
  } catch {
    ollamaProbed.value = false;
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
  cloudProbing.value = true;
  try {
    const r = await invoke<{ available: boolean; sample?: string; error?: string }>("probe_cloud");
    if (r.available) {
      session.onError({
        code: "cloud-probe-ok",
        userHint: `云翻译可用（示例：${r.sample ?? ""}）`,
      });
    } else {
      session.onError({
        code: "cloud-probe-failed",
        userHint: `云翻译不可用：${r.error ?? "未知错误"}`,
      });
    }
  } catch {
    /* Rust 侧未就绪 */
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

async function applyEngine(engine: TranslateEngine): Promise<void> {
  await invoke("set_translate_engine", { engine });
  settings.setTranslateEngine(engine);
  if (engine === "off") {
    // ASR-only：翻译开关同步关闭（模型卸载内存归零）
    await invoke("set_translation_enabled", { enabled: false });
    settings.setTranslateEnabled(false);
  } else {
    await invoke("set_translation_enabled", { enabled: true });
    settings.setTranslateEnabled(true);
  }
}

async function pickEngine(engine: TranslateEngine): Promise<void> {
  // 云档两步确认（隐私红线：切换前明确"字幕文本将发送到云端"）
  if (engine === "cloud" && cloudConfirmStage.value === 0) {
    cloudConfirmStage.value = 1;
    return;
  }
  cloudConfirmStage.value = 0;
  try {
    await applyEngine(engine);
  } catch (e) {
    session.onError({
      code: "translate-engine-set-failed",
      userHint: `切换翻译引擎失败：${String(e)}`,
    });
    return;
  }
  await refreshStatus();
}

function resetCloudConfirm(): void {
  cloudConfirmStage.value = 0;
}

onMounted(() => {
  void probeOllama();
  void refreshCloud();
  void refreshStatus();
});
</script>

<template>
  <div data-testid="translate-engine-picker" class="flex flex-col gap-2 text-sm">
    <label class="flex items-center gap-2">
      <input
        type="radio"
        name="translate-engine-picker"
        value="embedded"
        :checked="settings.translateEngine === 'embedded'"
        data-testid="translate-engine-embedded"
        @change="pickEngine('embedded')"
      />
      内置引擎（qwen2.5:1.5b，本地 Metal 推理，默认）
    </label>
    <label
      class="flex items-center gap-2"
      :class="ollamaProbed === false ? 'opacity-50' : ''"
      :title="
        ollamaProbed === false
          ? '未探测到 Ollama（qwen2.5:3b）：安装 Ollama 并拉取模型后可用'
          : ''
      "
    >
      <input
        type="radio"
        name="translate-engine-picker"
        value="ollama"
        :checked="settings.translateEngine === 'ollama'"
        :disabled="ollamaProbed === false"
        data-testid="translate-engine-ollama"
        @change="pickEngine('ollama')"
      />
      Ollama 增强档（qwen2.5:3b）
      <span
        v-if="probing"
        class="text-xs text-neutral-500"
      >探测中…</span>
      <span
        v-else-if="ollamaProbed === true"
        class="text-xs text-emerald-400"
        data-testid="translate-engine-ollama-ok"
      >已就绪</span>
      <span
        v-else-if="ollamaProbed === false"
        class="text-xs text-neutral-500"
        data-testid="translate-engine-ollama-missing"
      >未检测到</span>
    </label>
    <label class="flex items-center gap-2">
      <input
        type="radio"
        name="translate-engine-picker"
        value="cloud"
        :checked="settings.translateEngine === 'cloud'"
        data-testid="translate-engine-cloud"
        @change="pickEngine('cloud')"
      />
      云翻译（P2，<span class="text-amber-400">字幕文本将外发</span>）
      <span
        v-if="cloud && !cloud.keyConfigured"
        class="text-xs text-neutral-500"
        data-testid="translate-engine-cloud-nokey"
      >未配置 API Key</span>
    </label>
    <!-- 云档二次确认区（两步确认：第一次点击只亮确认条，再次点击才真正切换） -->
    <div
      v-if="cloudConfirmStage === 1"
      class="ml-6 flex items-center gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs"
      data-testid="cloud-confirm-bar"
    >
      <span class="text-amber-300">
        确认开启云翻译？识别出的字幕文本将发送到 {{ cloud?.apiBase }}（仅文本，不含音频）。
      </span>
      <button
        type="button"
        class="rounded bg-amber-600 px-2 py-1 font-medium text-white hover:bg-amber-500"
        data-testid="cloud-confirm-yes"
        @click="pickEngine('cloud')"
      >确认开启</button>
      <button
        type="button"
        class="rounded bg-neutral-700 px-2 py-1 text-neutral-200 hover:bg-neutral-600"
        data-testid="cloud-confirm-no"
        @click="resetCloudConfirm"
      >取消</button>
    </div>
    <div
      v-if="cloud && cloud.keyConfigured"
      class="ml-6 text-xs text-neutral-500"
      data-testid="cloud-config-summary"
    >
      {{ cloud.apiBase }} · {{ cloud.model }} · Key 已配置
      <button
        type="button"
        class="ml-2 text-sky-400 hover:underline"
        data-testid="cloud-probe-btn"
        :disabled="cloudProbing"
        @click="probeCloud"
      >{{ cloudProbing ? "测试中…" : "测试连通" }}</button>
    </div>
    <label class="flex items-center gap-2">
      <input
        type="radio"
        name="translate-engine-picker"
        value="off"
        :checked="settings.translateEngine === 'off'"
        data-testid="translate-engine-off"
        @change="pickEngine('off')"
      />
      关闭翻译（仅原文，模型卸载）
    </label>

    <!-- 运行指标（丢弃计数/降级状态如实展示，D6） -->
    <div
      v-if="status"
      class="mt-1 text-xs text-neutral-500"
      data-testid="translate-engine-status"
    >
      <template v-if="status.enabled">
        当前引擎 {{ status.engine }}
        <template v-if="!status.modelPresent && status.engine === 'embedded'">（模型文件缺失！）</template>
        · 已丢弃 {{ status.dropped }} 句
        <span
          v-if="status.degraded"
          class="text-amber-400"
          data-testid="translate-engine-degraded"
        >· 已降级（超时保护中，10s 探测恢复）</span>
      </template>
      <template v-else>翻译已关闭（ASR-only）</template>
    </div>
  </div>
</template>

