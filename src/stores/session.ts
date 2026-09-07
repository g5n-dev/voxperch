import { defineStore } from "pinia";
import { computed, readonly, ref } from "vue";

import type { ErrorPayload, SessionState } from "@/types";

/** 捕获会话状态机（idle/starting/running/paused/error）+ 错误 toast 载体 */

/** 瞬时提示类错误码：只 toast 不把会话态翻成 error（会话仍在正常运行） */
const TRANSIENT_ERROR_CODES = new Set([
  "translate-degraded",
  "translate-recovered",
  "pipeline-watchdog-restart",
]);

export const useSessionStore = defineStore("session", () => {
  const state = ref<SessionState>("idle");
  const lastError = ref<ErrorPayload | null>(null);
  /** 瞬时提示（自动恢复/降级通告；几秒后自动消失） */
  const transientNotice = ref<string | null>(null);

  function setState(next: SessionState): void {
    state.value = next;
  }

  function onError(payload: ErrorPayload): void {
    if (TRANSIENT_ERROR_CODES.has(payload.code)) {
      // T03.5：watchdog 自动恢复 / 翻译降级-恢复是通告不是故障——
      // 字幕流未断，会话态保持 running
      transientNotice.value = payload.userHint;
      if (state.value === "error") {
        state.value = "running";
      }
      return;
    }
    lastError.value = payload;
    state.value = "error";
  }

  function dismissError(): void {
    lastError.value = null;
  }

  function dismissTransient(): void {
    transientNotice.value = null;
  }

  /** overlay 恢复中横幅（watchdog 重启后的短暂提示态） */
  const recovering = computed(() =>
    transientNotice.value !== null && state.value === "running",
  );

  return {
    state: readonly(state),
    lastError: readonly(lastError),
    transientNotice: readonly(transientNotice),
    recovering,
    setState,
    onError,
    dismissError,
    dismissTransient,
  };
});
