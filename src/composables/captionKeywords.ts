import { keywordCandidates } from "./keywordCandidates";
import { previewKeywords } from "./sceneExamples";
import { invoke } from "@/ports/bridge";
import { portable } from "@/ports/native";

export type KeywordEffect = "off" | "gentle" | "bold";

export function normalizeKeywords(input: unknown): string[] {
  if (!Array.isArray(input)) return [];
  const words = new Map<string, string>();
  for (const raw of input.slice(0, 64)) {
    if (typeof raw !== "string") continue;
    const word = raw.trim();
    if (!word || word.length > 40 || Array.from(word).length > 20 || /[\r\n,，、;；]/.test(word)) continue;
    if (!/[\p{L}\p{N}]/u.test(word)) continue;
    const key = word.toLowerCase();
    if (!words.has(key)) words.set(key, word);
    if (words.size === 12) break;
  }
  return Array.from(words.values());
}
type Span = { start: number; end: number; score: number };
export interface CaptionPart {
  start: number;
  text: string;
  highlight: boolean;
}
function includeLiterals(text: string, words: readonly string[], score: number, out: Span[]) {
  for (const word of words) {
    if (!word || word.length > 40) continue;
    // Use literal matches. Do not alter code-unit offsets in mixed scripts.
    const regex = new RegExp(word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu");
    for (const hit of text.matchAll(regex)) {
      const start = hit.index!;
      const end = start + hit[0].length;
      if (/[a-z0-9]/i.test(word[0]) && /[a-z0-9]/i.test(text[start - 1] || "")) continue;
      if (/[a-z0-9]/i.test(word.at(-1)!) && /[a-z0-9]/i.test(text[end] || "")) continue;
      out.push({ start, end, score });
    }
  }
}

// Limit the scan to the visible tail on long-running recognition streams.
// This is a rendering aid only. Never rewrite the stored transcript.
export function captionParts(
  text: string,
  id: string,
  custom: readonly string[],
  entities: string[] = [],
): CaptionPart[] {
  const plain = [{ start: 0, text, highlight: false }];
  if (!text || id === "waiting") return plain;
  let offset = Math.max(0, text.length - 240);
  if (offset && /[\uDC00-\uDFFF]/.test(text[offset])) offset++;
  const slice = text.slice(offset);
  const sample = id.startsWith("example-");
  const candidates: Span[] = sample ? [] : keywordCandidates(slice);
  if (sample) includeLiterals(slice, previewKeywords(id, text), 95, candidates);
  else includeLiterals(slice, entities, 90, candidates);
  includeLiterals(slice, custom, 110, candidates);
  const partial = id === "partial";
  const selected: Span[] = [];
  const cap = slice.length < 12 ? 1 : 2;
  const cutoff = Math.max(0, slice.length - (/\p{Script=Han}/u.test(slice) ? 58 : 112));
  candidates.sort((a, b) => b.score - a.score || b.end - b.start - (a.end - a.start) || a.start - b.start);
  for (const item of candidates) {
    const { start, end } = item;
    if (start < cutoff || start >= end || end > slice.length || end - start > 40) continue;
    // Wait for another word before enlarging unstable hypotheses.
    if (partial && end === slice.length) continue;
    if (start === 0 && end === slice.length && item.score < 100) continue;
    if (selected.some((x) => x.start < end && start < x.end)) continue;
    // Keep repeated names from dominating one line.
    if (selected.some((x) => slice.slice(start, end) === slice.slice(x.start, x.end))) continue;
    if (
      selected.length &&
      item.score < 100 &&
      end - start + (selected[0].end - selected[0].start) > slice.length * 0.65
    )
      continue;
    selected.push(item);
    if (selected.length >= cap) break;
  }
  if (!selected.length) return plain;
  const result: CaptionPart[] = [];
  let at = 0;
  for (const { start, end } of selected.sort((a, b) => a.start - b.start)) {
    if (start + offset > at)
      result.push({ start: at, text: text.slice(at, start + offset), highlight: false });
    result.push({ start: start + offset, text: slice.slice(start, end), highlight: true });
    at = offset + end;
  }
  if (at < text.length) result.push({ start: at, text: text.slice(at), highlight: false });
  return result;
}

// The preview swatch and main caption often request the same line together.
// Coalesce requests only while in flight, no transcript cache between sessions.
const inFlight = new Map<string, Promise<string[]>>();
export function localNames(text: string, id: string): Promise<string[]> | undefined {
  if (
    portable ||
    !("__TAURI_INTERNALS__" in window) ||
    !id ||
    id === "partial" ||
    id === "waiting" ||
    id.startsWith("example-") ||
    text.length > 600 ||
    !/[A-ZÀ-Þ][\p{L}.]/u.test(text)
  )
    return;
  let lookup = inFlight.get(text);
  if (!lookup && inFlight.size < 2) {
    lookup = invoke<unknown>("caption_entities", { text })
      .then((data) =>
        Array.isArray(data)
          ? data.filter((s): s is string => typeof s === "string" && text.includes(s)).slice(0, 6)
          : [],
      )
      .catch(() => [] as string[])
      .finally(() => inFlight.delete(text));
    inFlight.set(text, lookup);
  }
  return lookup;
}
