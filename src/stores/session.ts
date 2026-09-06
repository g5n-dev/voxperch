import { defineStore } from "pinia";
import { readonly, ref } from "vue";

import type { ErrorPayload, SessionState } from "@/types";

/** 捕获会话状态机（idle/starting/running/paused/error）+ 错误 toast 载体 */
export const useSessionStore = defineStore("session", () => {
  const state = ref<SessionState>("idle");
  const lastError = ref<ErrorPayload | null>(null);

  function setState(next: SessionState): void {
    state.value = next;
  }

  function onError(payload: ErrorPayload): void {
    lastError.value = payload;
    state.value = "error";
  }

  function dismissError(): void {
    lastError.value = null;
  }

  return {
    state: readonly(state),
    lastError: readonly(lastError),
    setState,
    onError,
    dismissError,
  };
});
