import { android, portable } from "@/ports/native";
import type { AudioSourceKind } from "@/types";

export const permissionNames = {
  system: "系统录音",
  mic: "麦克风",
  speech: "语音识别",
  calendar: "日历",
};
export type PermissionKind = keyof typeof permissionNames;

export function permissionPath(kind: PermissionKind) {
  if (portable) {
    return android ? "应用信息 → 权限 → 麦克风" : "设置 → 隐私和安全性 → 麦克风 → 允许桌面应用访问麦克风";
  }
  const page = kind === "system" ? "录屏与系统录音 → 仅系统录音" : permissionNames[kind];
  return "系统设置 → 隐私与安全性 → " + page;
}

// Offer a way to inspect access. An audio failure or silence is not proof of denial.
export function permissionForError(code: string, source: AudioSourceKind): PermissionKind | undefined {
  if (code === "mic-access" && (!portable || source === "mic")) return "mic";
  if (portable) return;
  switch (code) {
    case "speech-permission-denied":
      return "speech";
    case "audio-tap-create-failed":
    case "audio-aggregate-create-failed":
    case "system-audio-silent":
      return "system";
    case "audio-device-start-failed":
      return source;
  }
}
