import type { KeywordEffect } from "./composables/captionKeywords";
import type { CaptionStyle, LetteringByStyle } from "./captions";
export type { CaptionStyle } from "./captions";
import { defaultWater, type WaterStyle, type WaterMode } from "./effects/water";
import type { SceneId } from "./composables/sceneMatcher";
export type SceneMode = "auto" | "plain" | SceneId | WaterMode;
// 共享类型：与 src-tauri/src/events.rs 的事件 payload 一一对应（serde 强类型）。
// T01 阶段 audio/subtitle 事件仅定义类型与 mock 驱动，Rust 侧 T02/T02.5 起真实推送。

/** 捕获会话状态机：idle → running ⇄ paused；错误态可恢复重试 */
export type SessionState = "idle" | "starting" | "running" | "paused" | "error";

/** 音频源：system = 系统声卡输出（Process Tap），mic = 麦克风（P2） */
export type AudioSourceKind = "system" | "mic";

/** 识别模式档位（architecture 1.3）：system-auto 默认 / system-ondevice 仅本机+语言校验 / whisper（M2） */
export type AsrMode = "system-auto" | "system-ondevice" | "whisper" | "service";
export const whisperNames = {
  tiny: "Tiny",
  base: "Base",
  small: "Small",
  medium: "Medium",
  largev3turbo: "Large v3 Turbo",
} as const;
export type WhisperModel = keyof typeof whisperNames;
export interface AudioService {
  id: string;
  endpoint: string;
  model: string;
}

/** 翻译引擎。Apple Translation 默认在本机翻译。 */
export type TranslateEngine = "apple" | "off" | "embedded" | "ollama" | "cloud";

/** 目标语言 */
export type TargetLang = "zh" | "en" | "ja";

/** 显示模式三档（PRD US-4：仅原文 / 仅译文 / 双语） */
export type DisplayMode = "source" | "translation" | "bilingual";

/** 单条字幕行：final 定稿原文先行，译文经 subtitle-updated 以同 ULID 回填 */
export interface SubtitleLine {
  /** ULID，final 与译文回填共用同一 ID 关联 */
  id: string;
  /** ISO 8601 UTC */
  ts: string;
  sourceText: string;
  translatedText?: string;
}

/** 当前 partial 实时行（不入列、不入库，只刷新渲染区） */
export interface PartialLine {
  text: string;
  /** 最近一次 partial 更新时间（ms epoch），用于渲染节流 */
  updatedAt: number;
}

/** 用户设置（tauri-plugin-store 持久化，key: settings.json） */

export interface AppSettings {
  sceneMode: SceneMode;
  water: WaterStyle;
  captionStyle: CaptionStyle;
  captionLettering: LetteringByStyle;
  keywordEffect: KeywordEffect;
  keywords: string[];
  fadeSeconds: number;
  sourceLocale: string;
  audioSource: AudioSourceKind;
  asrMode: AsrMode;
  whisperModel: WhisperModel;
  ollamaModel: string;
  cloudModel: string;
  audioEndpoint: string;
  audioModel: string;
  translateEnabled: boolean;
  translateEngine: TranslateEngine;
  targetLang: TargetLang;
  /** 悬浮窗字号（px） */
  fontSize: number;
  /** 显示模式三档（T05） */
  displayMode: DisplayMode;
}

export const DEFAULT_SETTINGS: AppSettings = {
  sceneMode: "orbit",
  water: defaultWater,
  sourceLocale: "en-US",
  captionStyle: "ice",
  captionLettering: {},
  keywordEffect: "gentle",
  keywords: [],
  fadeSeconds: 5,
  audioSource: "system",
  asrMode: "system-ondevice",
  whisperModel: "base",
  ollamaModel: "qwen2.5:3b",
  cloudModel: "gpt-4o-mini",
  audioEndpoint: "",
  audioModel: "whisper-1",
  translateEnabled: true,
  translateEngine: "apple",
  targetLang: "zh",
  fontSize: 28,
  displayMode: "bilingual",
};

/** Rust events.rs 错误事件 payload（thiserror 分层 → {code,userHint,detail}） */
export interface ErrorPayload {
  code: string;
  userHint: string;
  detail?: string;
}

/** 心跳事件 payload（pipeline 每 5s） */
export interface HeartbeatPayload {
  ts: string;
  /** 管道累计处理的音频秒数 */
  audioSeconds: number;
}

/** audio-level 事件 payload（0.0–1.0 线性 RMS） */
export interface AudioLevelPayload {
  level: number;
}
