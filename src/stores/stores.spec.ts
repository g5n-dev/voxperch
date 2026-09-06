import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

import { useSubtitlesStore, VISIBLE_LINES } from "@/stores/subtitles";

describe("subtitles store", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
  });

  it("onPartial 刷新当前行并携带时间戳", () => {
    const store = useSubtitlesStore();
    store.onPartial("hello");
    expect(store.currentLine?.text).toBe("hello");
    expect(store.currentLine?.updatedAt).toBeGreaterThan(0);
  });

  it("onFinal 定稿入列并清空当前行", () => {
    const store = useSubtitlesStore();
    store.onPartial("hello wor");
    store.onFinal({ id: "ulid-1", ts: "2026-09-06T00:00:00Z", sourceText: "hello world" });
    expect(store.lines).toHaveLength(1);
    expect(store.lines[0]?.sourceText).toBe("hello world");
    expect(store.currentLine).toBeNull();
  });

  it("超出 VISIBLE_LINES 丢弃最旧行（环形队列）", () => {
    const store = useSubtitlesStore();
    for (let i = 0; i < VISIBLE_LINES + 5; i++) {
      store.onFinal({ id: `ulid-${i}`, ts: "2026-09-06T00:00:00Z", sourceText: `line ${i}` });
    }
    expect(store.lines).toHaveLength(VISIBLE_LINES);
    // 共推入 VISIBLE_LINES+5 行，保留最后 VISIBLE_LINES 行：首行 = ulid-(VISIBLE_LINES+2)，末行 = ulid-(VISIBLE_LINES+4)
    expect(store.lines[0]?.id).toBe(`ulid-${VISIBLE_LINES + 2}`);
    expect(store.lines[VISIBLE_LINES - 1]?.id).toBe(`ulid-${VISIBLE_LINES + 4}`);
  });

  it("onTranslated 按 ULID 原位回填译文", () => {
    const store = useSubtitlesStore();
    store.onFinal({ id: "ulid-a", ts: "2026-09-06T00:00:00Z", sourceText: "hi" });
    store.onFinal({ id: "ulid-b", ts: "2026-09-06T00:00:01Z", sourceText: "there" });
    store.onTranslated("ulid-a", "你好");
    expect(store.lines.find((l) => l.id === "ulid-a")?.translatedText).toBe("你好");
    expect(store.lines.find((l) => l.id === "ulid-b")?.translatedText).toBeUndefined();
  });

  it("onLevel 钳制到 [0,1]", () => {
    const store = useSubtitlesStore();
    store.onLevel(1.5);
    expect(store.audioLevel).toBe(1);
    store.onLevel(-0.2);
    expect(store.audioLevel).toBe(0);
  });

  it("seedDemo 注入 3 行 + partial 演示", () => {
    const store = useSubtitlesStore();
    store.seedDemo();
    expect(store.visibleLines).toHaveLength(3);
    expect(store.currentLine).not.toBeNull();
  });
});

describe("session store", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.restoreAllMocks();
  });

  it("onError 进入 error 态并携带 userHint", async () => {
    const { useSessionStore } = await import("@/stores/session");
    const store = useSessionStore();
    store.onError({ code: "speech-permission-denied", userHint: "请到系统设置开启语音识别权限" });
    expect(store.state).toBe("error");
    expect(store.lastError?.userHint).toContain("系统设置");
  });
});
