import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { portable, invokePort, subscribe } from "./native";

export const invoke: typeof tauriInvoke = portable
  ? (((command, args) => invokePort(command, args as Parameters<typeof invokePort>[1])) as typeof tauriInvoke)
  : tauriInvoke;
export const listen: typeof tauriListen = portable
  ? async <T>(name: string, handler: (e: { event: string; id: number; payload: T }) => void) =>
      subscribe<T>(name, (payload) => handler({ event: name, id: 0, payload }))
  : tauriListen;
