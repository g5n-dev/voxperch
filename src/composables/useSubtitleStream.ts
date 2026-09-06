import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { AudioLevelPayload, ErrorPayload, HeartbeatPayload, SubtitleLine } from "@/types";

/** events.rs 事件常量（前后端唯一对齐面） */
export const EVENTS = {
  subtitlePartial: "subtitle-partial",
  subtitleLine: "subtitle-line",
  subtitleUpdated: "subtitle-updated",
  audioLevel: "audio-level",
  heartbeat: "heartbeat",
  error: "error",
} as const;

export interface SubtitlePartialPayload {
  text: string;
}

export interface SubtitleUpdatedPayload {
  id: string;
  translatedText: string;
}

/** 事件订阅封装（T02.5 起由视图挂载调用；T01 供联调 mock 使用） */
export async function subscribeSubtitleStream(handlers: {
  onPartial?: (p: SubtitlePartialPayload) => void;
  onLine?: (l: SubtitleLine) => void;
  onUpdated?: (u: SubtitleUpdatedPayload) => void;
  onLevel?: (a: AudioLevelPayload) => void;
  onHeartbeat?: (h: HeartbeatPayload) => void;
  onError?: (e: ErrorPayload) => void;
}): Promise<UnlistenFn[]> {
  const unlisteners: UnlistenFn[] = [];
  const bind = async <T>(event: string, cb?: (p: T) => void): Promise<void> => {
    if (!cb) return;
    unlisteners.push(await listen<T>(event, (e) => cb(e.payload)));
  };

  await bind(EVENTS.subtitlePartial, handlers.onPartial);
  await bind(EVENTS.subtitleLine, handlers.onLine);
  await bind(EVENTS.subtitleUpdated, handlers.onUpdated);
  await bind(EVENTS.audioLevel, handlers.onLevel);
  await bind(EVENTS.heartbeat, handlers.onHeartbeat);
  await bind(EVENTS.error, handlers.onError);

  return unlisteners;
}
