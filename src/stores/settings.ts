import { defineStore } from "pinia";
import { computed, reactive, readonly, watch } from "vue";

import {
  DEFAULT_SETTINGS,
  type AppSettings,
  type AudioSourceKind,
  type AsrMode,
  type DisplayMode,
  type TargetLang,
  type TranslateEngine,
} from "@/types";

/**
 * 设置读写（tauri-plugin-store 持久化，key: settings.json）。
 *
 * T01 阶段：store 插件可能未就绪时降级 localStorage（浏览器/vitest 环境），
 * Tauri WebView 内优先走 plugin:store|get/save，两端统一 load/save API。
 * T05：跨窗口同步——设置窗写入 plugin-store 后，overlay 经 onChange 收到
 * 推送即时应用（字号/显示模式即时生效验收项）。
 */

interface StoredSettings extends AppSettings {}

const STORE_FILE = "settings.json";
const STORE_KEY = "settings";

export const useSettingsStore = defineStore("settings", () => {
  const state = reactive<StoredSettings>({ ...DEFAULT_SETTINGS });
  /** plugin-store onChange 注销器（窗口生命周期级，通常无需手动清理） */
  const unlisteners: Array<() => void> = [];
  let backend: "tauri-store" | "local" = "local";
  let storeApi: {
    get: (k: string) => Promise<unknown>;
    set: (k: string, v: unknown) => Promise<void>;
    save: () => Promise<void>;
    onChange: (cb: (key: string, value: unknown) => void) => Promise<() => void>;
  } | null = null;

  async function init(): Promise<void> {
    try {
      const mod = await import("@tauri-apps/plugin-store");
      const store = await mod.load(STORE_FILE, { autoSave: true });
      storeApi = store;
      backend = "tauri-store";
      const raw = await store.get<StoredSettings>(STORE_KEY);
      if (raw) {
        applySnapshot(raw);
      }
      // T05 跨窗口同步：其他窗口（设置窗）保存的设置推送到本窗口即时生效
      try {
        const unlisten = await store.onChange((key, value) => {
          if (key === STORE_KEY && value) {
            applySnapshot(value as Partial<StoredSettings>);
          }
        });
        unlisteners.push(unlisten);
      } catch {
        /* onChange 不可用时不同步（本窗口自身读写不受影响） */
      }
    } catch {
      // 浏览器/vitest 环境降级 localStorage
      backend = "local";
      const raw = window.localStorage.getItem(`${STORE_FILE}:${STORE_KEY}`);
      if (raw) {
        try {
          applySnapshot(JSON.parse(raw));
        } catch {
          /* 损坏配置忽略，用默认值 */
        }
      }
    }
  }

  /** 应用一份快照（合并默认值；非法值回退默认，防脏数据扩散） */
  function applySnapshot(raw: Partial<StoredSettings>): void {
    const merged = { ...DEFAULT_SETTINGS, ...state, ...raw };
    // 字号钳制（PRD 字号自定义范围 16–48）
    merged.fontSize = Math.min(48, Math.max(16, Math.round(merged.fontSize) || DEFAULT_SETTINGS.fontSize));
    if (!["source", "translation", "bilingual"].includes(merged.displayMode)) {
      merged.displayMode = DEFAULT_SETTINGS.displayMode;
    }
    Object.assign(state, merged);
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
  const displayMode = computed<DisplayMode>(() => state.displayMode);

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

  function setDisplayMode(v: DisplayMode): void {
    state.displayMode = v;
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
    displayMode,
    setAudioSource,
    setAsrMode,
    setTranslateEnabled,
    setTranslateEngine,
    setTargetLang,
    setFontSize,
    setDisplayMode,
  };
});
