import { defineStore } from "pinia";
import { computed, reactive, readonly, watch } from "vue";

import {
  DEFAULT_SETTINGS,
  type AppSettings,
  type AudioSourceKind,
  type AsrMode,
  type TargetLang,
  type TranslateEngine,
} from "@/types";

/**
 * 设置读写（tauri-plugin-store 持久化，key: settings.json）。
 *
 * T01 阶段：store 插件可能未就绪时降级 localStorage（浏览器/vitest 环境），
 * Tauri WebView 内优先走 plugin:store|get/save，两端统一 load/save API。
 */

interface StoredSettings extends AppSettings {}

const STORE_FILE = "settings.json";
const STORE_KEY = "settings";

export const useSettingsStore = defineStore("settings", () => {
  const state = reactive<StoredSettings>({ ...DEFAULT_SETTINGS });
  let backend: "tauri-store" | "local" = "local";
  let storeApi: {
    get: (k: string) => Promise<unknown>;
    set: (k: string, v: unknown) => Promise<void>;
    save: () => Promise<void>;
  } | null = null;

  async function init(): Promise<void> {
    try {
      const mod = await import("@tauri-apps/plugin-store");
      const store = await mod.load(STORE_FILE, { autoSave: true });
      storeApi = store;
      backend = "tauri-store";
      const raw = await store.get<StoredSettings>(STORE_KEY);
      if (raw) {
        Object.assign(state, { ...DEFAULT_SETTINGS, ...raw });
      }
    } catch {
      // 浏览器/vitest 环境降级 localStorage
      backend = "local";
      const raw = window.localStorage.getItem(`${STORE_FILE}:${STORE_KEY}`);
      if (raw) {
        try {
          Object.assign(state, { ...DEFAULT_SETTINGS, ...JSON.parse(raw) });
        } catch {
          /* 损坏配置忽略，用默认值 */
        }
      }
    }
  }

  async function persist(): Promise<void> {
    const snapshot = { ...state };
    if (backend === "tauri-store" && storeApi) {
      await storeApi.set(STORE_KEY, snapshot);
      await storeApi.save();
    } else {
      window.localStorage.setItem(`${STORE_FILE}:${STORE_KEY}`, JSON.stringify(snapshot));
    }
  }

  // 任一设置变更即持久化（重启保留验收项）
  watch(state, () => {
    void persist();
  });

  const audioSource = computed<AudioSourceKind>(() => state.audioSource);
  const asrMode = computed<AsrMode>(() => state.asrMode);
  const translateEnabled = computed<boolean>(() => state.translateEnabled);
  const translateEngine = computed<TranslateEngine>(() => state.translateEngine);
  const targetLang = computed<TargetLang>(() => state.targetLang);
  const fontSize = computed<number>(() => state.fontSize);

  function setAudioSource(v: AudioSourceKind): void {
    state.audioSource = v;
  }

  function setAsrMode(v: AsrMode): void {
    state.asrMode = v;
  }

  function setTranslateEnabled(v: boolean): void {
    state.translateEnabled = v;
  }

  function setTranslateEngine(v: TranslateEngine): void {
    state.translateEngine = v;
  }

  function setTargetLang(v: TargetLang): void {
    state.targetLang = v;
  }

  function setFontSize(v: number): void {
    state.fontSize = v;
  }

  return {
    state: readonly(state),
    backend: computed(() => backend),
    init,
    audioSource,
    asrMode,
    translateEnabled,
    translateEngine,
    targetLang,
    fontSize,
    setAudioSource,
    setAsrMode,
    setTranslateEnabled,
    setTranslateEngine,
    setTargetLang,
    setFontSize,
  };
});
