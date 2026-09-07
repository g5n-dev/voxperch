import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import HistoryPanel from "@/components/HistoryPanel.vue";

import { mount } from "@vue/test-utils";

/**
 * T05 HistoryPanel 语义测试（invoke mock）：
 * 加载渲染 / 降级提示 / 两步确认清除 / 导出触发。
 */

const ENTRIES = [
  { id: "a", ts: "2026-09-08T04:00:01Z", sourceText: "hello", translatedText: "你好" },
  { id: "b", ts: "2026-09-08T04:00:05Z", sourceText: "world" },
];

function recentResult() {
  return { available: true, entries: ENTRIES, total: 2 };
}

describe("HistoryPanel", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
  });

  it("挂载即拉取并渲染条目（原文+译文）", async () => {
    invokeMock.mockResolvedValue(recentResult());
    const w = mount(HistoryPanel);
    await new Promise((r) => setTimeout(r, 0));
    expect(invokeMock).toHaveBeenCalledWith("history_recent", { limit: 200 });
    expect(w.text()).toContain("hello");
    expect(w.text()).toContain("你好");
    expect(w.find('[data-testid="history-count"]').text()).toContain("2 条记录");
  });

  it("库降级：如实提示且不渲染列表", async () => {
    invokeMock.mockResolvedValue({ available: false, entries: [], total: 0 });
    const w = mount(HistoryPanel);
    await new Promise((r) => setTimeout(r, 0));
    expect(w.find('[data-testid="history-unavailable"]').exists()).toBe(true);
    expect(w.find('[data-testid="history-list"]').exists()).toBe(false);
  });

  it("清除需两步确认（第一次变确认态，第二次才调命令）", async () => {
    invokeMock.mockResolvedValue(recentResult());
    const w = mount(HistoryPanel);
    await new Promise((r) => setTimeout(r, 0));
    const btn = w.find('[data-testid="history-clear"]');
    expect(btn.attributes("data-confirm")).toBe("false");
    await btn.trigger("click");
    expect(btn.attributes("data-confirm")).toBe("true");
    expect(invokeMock).toHaveBeenCalledTimes(1); // 仅初始 history_recent
    await btn.trigger("click");
    expect(invokeMock).toHaveBeenCalledWith("history_clear");
  });

  it("导出调用 history_export_txt 并触发下载", async () => {
    invokeMock.mockResolvedValue(recentResult());
    const w = mount(HistoryPanel);
    await new Promise((r) => setTimeout(r, 0));
    // mock URL/blob 下载链路
    const clickMock = vi.fn();
    const anchor = { href: "", download: "", click: clickMock } as unknown as HTMLAnchorElement;
    const createElementOrig = document.createElement.bind(document);
    vi.spyOn(document, "createElement").mockImplementation((tag: string) => {
      if (tag === "a") return anchor;
      return createElementOrig(tag);
    });
    const revokeMock = vi.fn();
    Object.defineProperty(globalThis, "URL", {
      value: {
        createObjectURL: vi.fn(() => "blob:mock"),
        revokeObjectURL: revokeMock,
      },
      writable: true,
    });
    invokeMock.mockResolvedValueOnce({ available: true, entries: ENTRIES, total: 2 });
    invokeMock.mockResolvedValueOnce("# export content");
    await w.find('[data-testid="history-export"]').trigger("click");
    await new Promise((r) => setTimeout(r, 0));
    expect(invokeMock).toHaveBeenCalledWith("history_export_txt");
    expect(clickMock).toHaveBeenCalled();
    expect(w.find('[data-testid="history-export-done"]').exists()).toBe(true);
  });
});
