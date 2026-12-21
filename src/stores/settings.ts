import { normalizeKeywords, type KeywordEffect } from "@/composables/captionKeywords";
import { captionVariables, isCaptionStyle, sanitizeLettering, type Lettering } from "@/captions";
import { waterStyle, type WaterStyle } from "@/effects/water";
import { sceneIds } from "@/composables/sceneMatcher";
import { defineStore } from "pinia";
import { computed, reactive, readonly, ref, watch } from "vue";

import {
  DEFAULT_SETTINGS,
  whisperNames,
  type WhisperModel,
  type AudioService,
  type AppSettings,
  type AudioSourceKind,
  type AsrMode,
  type DisplayMode,
  type CaptionStyle,
  type SceneMode,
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

interface StoredSettings extends AppSettings {
  version: number;
}

const STORE_FILE = "settings.json";
const STORE_KEY = "settings";
const SETTINGS_VERSION = 2;

export const useSettingsStore = defineStore("settings", () => {
  const state = reactive<StoredSettings>({ ...DEFAULT_SETTINGS, version: SETTINGS_VERSION });
  const sourceLocale = computed(() => state.sourceLocale);
  let applying = false;
  /** plugin-store onChange 注销器（窗口生命周期级，通常无需手动清理） */
  const unlisteners: Array<() => void> = [];
  const backend = ref<"tauri-store" | "local">("local");
  let storeApi: {
    get: (k: string) => Promise<unknown>;
    set: (k: string, v: unknown) => Promise<void>;
    save: () => Promise<void>;
    onChange: (cb: (key: string, value: unknown) => void) => Promise<() => void>;
  } | null = null;

  async function init(): Promise<void> {
    try {
      if (import.meta.env.VITE_PORTABLE) throw new Error("local preferences");
      const mod = await import("@tauri-apps/plugin-store");
      const store = await mod.load(STORE_FILE, { autoSave: true });
      storeApi = store;
      backend.value = "tauri-store";
      const raw = await store.get<StoredSettings>(STORE_KEY);
      if (raw) {
        applySnapshot(raw);
        if (raw.version !== SETTINGS_VERSION) await persist();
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
      backend.value = "local";
      const raw = window.localStorage.getItem(`${STORE_FILE}:${STORE_KEY}`);
      if (raw) {
        try {
          applySnapshot(JSON.parse(raw));
        } catch {
          /* 损坏配置忽略，用默认值 */
        }
      }
      // Restore saved styling before applying the Android input constraint.
      // The synchronous persistence watcher would otherwise overwrite it with defaults.
      if (import.meta.env.VITE_PORTABLE && /Android/i.test(navigator.userAgent)) state.audioSource = "mic";
    }
  }

  /** 应用一份快照（合并默认值；非法值回退默认，防脏数据扩散） */
  function applySnapshot(raw: Partial<StoredSettings>): void {
    const merged = { ...DEFAULT_SETTINGS, ...state, ...raw, version: SETTINGS_VERSION };
    if (raw.version === undefined && raw.translateEngine === "embedded") {
      merged.translateEngine = DEFAULT_SETTINGS.translateEngine;
    }
    // 字号钳制（PRD 字号自定义范围 16–48）
    merged.fontSize = Math.min(48, Math.max(16, Math.round(merged.fontSize) || DEFAULT_SETTINGS.fontSize));
    if (!["source", "translation", "bilingual"].includes(merged.displayMode)) {
      merged.displayMode = DEFAULT_SETTINGS.displayMode;
    }
    if (!isCaptionStyle(merged.captionStyle)) merged.captionStyle = DEFAULT_SETTINGS.captionStyle;
    merged.captionLettering = sanitizeLettering(merged.captionLettering);
    if (!["off", "gentle", "bold"].includes(merged.keywordEffect))
      merged.keywordEffect = DEFAULT_SETTINGS.keywordEffect;
    merged.keywords = normalizeKeywords(merged.keywords);
    merged.water = waterStyle(merged.water);
    if (!["plain", "auto", "wave", "ripple", "orbit", ...sceneIds].includes(merged.sceneMode))
      merged.sceneMode = "auto";
    if (![0, 3, 5, 8].includes(merged.fadeSeconds)) merged.fadeSeconds = DEFAULT_SETTINGS.fadeSeconds;
    if (merged.audioSource !== "mic") merged.audioSource = "system";
    if (merged.asrMode !== "whisper" || import.meta.env.VITE_PORTABLE) merged.asrMode = "system-ondevice";
    if (!Object.hasOwn(whisperNames, merged.whisperModel)) merged.whisperModel = "base";
    for (const key of ["ollamaModel", "cloudModel", "audioModel"] as const) {
      const value = merged[key];
      if (
        typeof value !== "string" ||
        !/^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$/.test(value) ||
        value.includes("//") ||
        value.includes("..") ||
        /[/:]$/.test(value)
      )
        merged[key] = DEFAULT_SETTINGS[key];
    }
    if (
      typeof merged.audioEndpoint !== "string" ||
      merged.audioEndpoint.length > 2048 ||
      /[?#@\\]/.test(merged.audioEndpoint)
    )
      merged.audioEndpoint = "";
    if (!["apple", "off", "embedded", "ollama", "cloud"].includes(merged.translateEngine)) {
      merged.translateEngine = DEFAULT_SETTINGS.translateEngine;
    }
    if (!["zh", "en", "ja"].includes(merged.targetLang)) merged.targetLang = DEFAULT_SETTINGS.targetLang;
    if (typeof merged.sourceLocale !== "string" || !/^[a-z]{2,3}-[A-Z]{2}$/.test(merged.sourceLocale)) {
      merged.sourceLocale = DEFAULT_SETTINGS.sourceLocale;
    }
    // A snapshot received from the other window must never be written back over newer changes.
    applying = true;
    try {
      // Only persist known preferences. A previous build or malformed snapshot
      // must never restore service approval, credentials or other transient fields.
      for (const key of Object.keys(state) as (keyof StoredSettings)[]) {
        Reflect.set(state, key, merged[key]);
      }
    } finally {
      applying = false;
    }
  }

  async function persist(): Promise<void> {
    const snapshot = { ...state };
    if (backend.value === "tauri-store" && storeApi) {
      await storeApi.set(STORE_KEY, snapshot);
      await storeApi.save();
    } else {
      window.localStorage.setItem(`${STORE_FILE}:${STORE_KEY}`, JSON.stringify(snapshot));
    }
  }

  // 任一设置变更即持久化（重启保留验收项）
  watch(
    state,
    () => {
      if (!applying) void persist();
    },
    { flush: "sync" },
  );

  const audioSource = computed<AudioSourceKind>(() => state.audioSource);
  // An audio destination is enabled for this launch only. No credential or approval in store snapshots.
  const audioService = ref<AudioService>();
  const asrMode = computed<AsrMode>(() => (audioService.value ? "service" : state.asrMode));
  const whisperModel = computed(() => state.whisperModel);
  const ollamaModel = computed(() => state.ollamaModel);
  const cloudModel = computed(() => state.cloudModel);
  function enableAudioService(info: AudioService) {
    audioService.value = { id: info.id, endpoint: info.endpoint, model: info.model };
    state.audioEndpoint = info.endpoint;
    state.audioModel = info.model;
  }
  const translateEnabled = computed<boolean>(() => state.translateEnabled);
  const translateEngine = computed<TranslateEngine>(() => state.translateEngine);
  const targetLang = computed<TargetLang>(() => state.targetLang);
  const captionCSS = computed(() => captionVariables(state.captionStyle, state.captionLettering));
  function updateLettering(patch: Partial<Lettering> | null) {
    const id = state.captionStyle;
    const next = { ...state.captionLettering };
    if (patch) next[id] = { ...next[id], ...patch };
    else delete next[id];
    state.captionLettering = sanitizeLettering(next);
  }
  const fontSize = computed<number>(() => state.fontSize);
  const displayMode = computed<DisplayMode>(() => state.displayMode);

  function setAudioSource(v: AudioSourceKind): void {
    state.audioSource = v;
  }

  function setAsrMode(v: AsrMode): void {
    if (v === "service") return;
    audioService.value = undefined;
    state.asrMode = v;
  }

  function setSourceLocale(locale: string): void {
    state.sourceLocale = locale;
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
    backend: readonly(backend),
    init,
    audioSource,
    asrMode,
    sourceLocale: readonly(sourceLocale),
    translateEnabled,
    translateEngine,
    targetLang,
    fontSize,
    displayMode,
    setAudioSource,
    setAsrMode,
    whisperModel,
    ollamaModel,
    cloudModel,
    audioService: readonly(audioService),
    enableAudioService,
    setWhisperModel: (v: WhisperModel) => {
      state.whisperModel = v;
    },
    setOllamaModel: (v: string) => {
      state.ollamaModel = v;
    },
    setCloudModel: (v: string) => {
      state.cloudModel = v;
    },
    setSourceLocale,
    setTranslateEnabled,
    setTranslateEngine,
    setTargetLang,
    setWaterStyle: (style: WaterStyle) => {
      state.water = waterStyle(style);
    },
    setSceneMode: (mode: SceneMode) => {
      state.sceneMode = mode;
    },
    captionCSS,
    updateLettering,
    setKeywordEffect: (effect: KeywordEffect) => {
      state.keywordEffect = effect;
    },
    setKeywords: (words: string[]) => {
      state.keywords = normalizeKeywords(words);
    },
    setCaptionStyle: (value: CaptionStyle) => {
      state.captionStyle = value;
    },
    setFadeSeconds: (seconds: number) => {
      state.fadeSeconds = seconds;
    },
    setFontSize,
    setDisplayMode,
  };
});
