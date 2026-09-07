<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { TranslateEngine } from "@/types";

/**
 * 翻译引擎档位（T03，v0.3 D6）：embedded 内置 qwen2.5:1.5b 默认 /
 * ollama 增强档（探测 qwen2.5:3b 已拉取才可选）/ off ASR-only（模型卸载内存归零）。
 * 档位切换走后端热重建管道（切换 ≤10s 验收）。
 */
const settings = useSettingsStore();
const session = useSessionStore();

/** Ollama 探测结果（null = 未探测） */
const ollamaProbed = ref<boolean | null>(null);
const probing = ref(false);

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

async function refreshStatus(): Promise<void> {
  try {
    status.value = await invoke<TranslationStatus>("translation_status");
  } catch {
    /* Rust 侧未就绪 */
  }
}

async function pickEngine(engine: TranslateEngine): Promise<void> {
  try {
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
  } catch (e) {
    session.onError({
      code: "translate-engine-set-failed",
      userHint: `切换翻译引擎失败：${String(e)}`,
    });
    return;
  }
  await refreshStatus();
}

onMounted(() => {
  void probeOllama();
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
        <template v-if="!status.modelPresent">（模型文件缺失！）</template>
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
