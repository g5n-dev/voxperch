import { computed, ref, watch, type ComputedRef } from "vue";
import type { Appointment, Minutes } from "./extract";

export interface RecordNote extends Minutes {
  id: string;
  time: number;
  count: number;
  source: "live" | "history" | "paste" | "sample";
  engine: string;
  events: Appointment[];
  marks?: string[];
  done: boolean[];
  pending: boolean;
  warning: string;
}
const autoKey = "live.minutes.auto";
const storageKey = "live.notes.1";
export const recordLimit = 30;
export const digestText = (value: unknown) =>
  typeof value === "string" ? value.trim().slice(0, 6000) || undefined : undefined;
export function useSummaryPreference(onFailure: () => void) {
  const enabled = ref(true);
  try {
    enabled.value = window.localStorage.getItem(autoKey) !== "0";
  } catch {
    onFailure();
  }
  watch(enabled, (value) => {
    try {
      window.localStorage.setItem(autoKey, value ? "1" : "0");
    } catch {
      onFailure();
    }
  });
  return enabled;
}

function loadNotes(): RecordNote[] {
  try {
    const raw = JSON.parse(window.localStorage.getItem(storageKey) || "[]");
    return Array.isArray(raw)
      ? raw
          .filter(
            (n) =>
              n &&
              typeof n.summary === "string" &&
              [n.events, n.tasks, n.done, n.points].every(Array.isArray),
          )
          .slice(0, recordLimit)
          .map((n) => ({
            ...n,
            digest: digestText(n.digest),
            marks: Array.isArray(n.marks)
              ? n.marks.filter((item: unknown) => typeof item === "string" && item.trim())
              : undefined,
            pending: false,
          }))
      : [];
  } catch {
    return [];
  }
}

/** Keep the original, atomic JSON array. A late translation or task edit only
 * needs to serialize the one changed record, not visit every field of every note. */
export function useNoteRecords(persist: boolean, onFailure: () => void) {
  const records = ref<RecordNote[]>(persist ? loadNotes() : []);
  if (!persist) return records;

  const encoded = new WeakMap<RecordNote, ComputedRef<string>>();
  function encode(note: RecordNote) {
    let value = encoded.get(note);
    if (!value) {
      value = computed(() => JSON.stringify(note));
      encoded.set(note, value);
    }
    return value.value;
  }
  function snapshot() {
    try {
      return records.value.filter((note) => note.source !== "sample").map(encode);
    } catch {
      return null;
    }
  }

  watch(
    snapshot,
    (body) => {
      if (body === null) return onFailure();
      try {
        if (body.length) window.localStorage.setItem(storageKey, "[" + body.join(",") + "]");
        else window.localStorage.removeItem(storageKey);
      } catch {
        onFailure();
      }
    },
    { flush: "post" },
  );
  return records;
}
