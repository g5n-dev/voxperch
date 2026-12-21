import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import HistoryPanel from "@/components/HistoryPanel.vue";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

const entries = [
  { id: "a", ts: "2026-09-08T04:00:01Z", sourceText: "hello", translatedText: "你好" },
  { id: "b", ts: "2026-09-08T04:00:05Z", sourceText: "world" },
];
const recent = { available: true, entries, total: 2 };
const empty = { available: true, entries: [], total: 0 };

async function panel(initial = recent) {
  invokeMock.mockResolvedValueOnce(initial);
  const wrapper = mount(HistoryPanel);
  await flushPromises();
  return wrapper;
}

describe("HistoryPanel", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("挂载时加载最近记录，原文和译文按时间显示", async () => {
    const w = await panel();
    expect(invokeMock).toHaveBeenCalledWith("history_recent", { limit: 200 });
    const rows = w.findAll('[data-testid="history-entry"]');
    expect(rows).toHaveLength(2);
    expect(rows[0].text()).toContain("hello");
    expect(rows[0].text()).toContain("你好");
    expect(rows[1].text()).toContain("world");
    expect(w.findAll("h3")).toHaveLength(1);
    expect(w.get('[data-testid="history-count"]').text()).toContain("2 条记录");
  });

  it("相同原文和译文只显示一次，条数超限提示显示范围", async () => {
    const w = await panel({
      available: true,
      entries: [{ ...entries[0], translatedText: "hello" }],
      total: 231,
    });
    expect(w.get('[data-testid="history-entry"]').findAll("p")).toHaveLength(1);
    expect(w.get('[data-testid="history-count"]').text()).toContain("最近 200 条");
  });

  it("空记录时可刷新，导出和删除不可点", async () => {
    const w = await panel(empty);
    expect(w.get('[data-testid="history-empty"]').text()).toContain("暂无字幕记录");
    expect(w.get('[data-testid="history-refresh"]').attributes("disabled")).toBeUndefined();
    for (const id of ["clear", "export"]) {
      expect(w.get('[data-testid="history-' + id + '"]').attributes("disabled")).toBeDefined();
    }
  });

  it("按原文或译文查找最近的记录，按 Esc 恢复列表且不会重新读库", async () => {
    const w = await panel();
    const search = w.get('[data-testid="history-search"]');
    await search.setValue("  WORLD ");
    expect(w.findAll('[data-testid="history-entry"]')).toHaveLength(1);
    expect(w.get('[data-testid="history-entry"]').text()).toContain("world");
    expect(w.findAll("h3")).toHaveLength(1);
    expect(w.get('[data-testid="history-count"]').text()).toContain("找到 1 条匹配记录");
    await search.setValue("你好");
    expect(w.get('[data-testid="history-entry"]').text()).toContain("hello");
    await search.setValue("没有匹配项");
    expect(w.get('[data-testid="history-empty"]').text()).toContain("没有找到匹配的字幕");
    await search.trigger("keydown", { key: "Escape" });
    expect(w.findAll('[data-testid="history-entry"]')).toHaveLength(2);
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it("搜索词里的特殊符号按字面含义高亮，字幕按纯文本显示", async () => {
    const w = await panel({
      available: true,
      total: 1,
      entries: [{ ...entries[0], sourceText: "<b>Hello?</b> Hello?" }],
    });
    const search = w.get('[data-testid="history-search"]');
    await search.setValue("HELLO?");
    expect(w.findAll("mark").map((m) => m.text())).toEqual(["Hello?", "Hello?"]);
    expect(w.find("b").exists()).toBe(false);
    expect(w.get(".entry p").text()).toBe("<b>Hello?</b> Hello?");
    await search.setValue("[");
    expect(w.findAll(".entry")).toHaveLength(0);
  });

  it("筛选时明确导出范围，清空全部历史必须先清除筛选", async () => {
    const w = await panel();
    await w.get('[data-testid="history-search"]').setValue("hello");
    expect(w.get('[data-testid="history-export"]').text()).toBe("导出全部");
    expect(w.get('[data-testid="history-clear"]').attributes("disabled")).toBeDefined();
    await w.get('[aria-label="清除搜索"]').trigger("click");
    expect(w.get('[data-testid="history-clear"]').attributes("disabled")).toBeUndefined();
    expect(w.get('[data-testid="history-clear"]').attributes("data-confirm")).toBe("false");
  });

  it("库不可用时显示提示，允许重试", async () => {
    const w = await panel({ ...empty, available: false });
    expect(w.find('[data-testid="history-unavailable"]').exists()).toBe(true);
    expect(w.find('[data-testid="history-list"]').exists()).toBe(false);
    invokeMock.mockResolvedValueOnce(recent);
    await w.get('[data-testid="history-refresh"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="history-unavailable"]').exists()).toBe(false);
    expect(w.text()).toContain("hello");
  });

  it("刷新失败保留上次数据并提示用户", async () => {
    const w = await panel();
    invokeMock.mockRejectedValueOnce("history-db");
    await w.get('[data-testid="history-refresh"]').trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toContain("读取字幕历史失败");
    expect(w.text()).toContain("hello");
  });

  it("取消清空不会执行命令，确认两次后才能清空并刷新", async () => {
    const w = await panel();
    const btn = w.get('[data-testid="history-clear"]');
    expect(btn.attributes("data-confirm")).toBe("false");
    await btn.trigger("click");
    expect(btn.attributes("data-confirm")).toBe("true");
    await w.get('[data-testid="history-cancel"]').trigger("click");
    expect(btn.attributes("data-confirm")).toBe("false");
    await btn.trigger("click");
    expect(invokeMock).toHaveBeenCalledTimes(1);
    invokeMock.mockResolvedValueOnce(null).mockResolvedValueOnce(empty);
    await btn.trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenNthCalledWith(2, "history_clear");
    expect(invokeMock).toHaveBeenNthCalledWith(3, "history_recent", { limit: 200 });
    expect(w.find('[data-testid="history-empty"]').exists()).toBe(true);
  });

  it("清空失败保留记录，重试需要再次确认", async () => {
    const w = await panel();
    const btn = w.get('[data-testid="history-clear"]');
    invokeMock.mockRejectedValueOnce("history-db");
    await btn.trigger("click");
    await btn.trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toContain("清空历史失败");
    expect(btn.attributes("data-confirm")).toBe("false");
    expect(w.text()).toContain("hello");
  });

  it("导出调用 history_export_txt 并触发下载，延迟释放链接", async () => {
    const w = await panel();
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const createObjectURL = vi.fn(() => "blob:mock");
    const revokeObjectURL = vi.fn();
    vi.stubGlobal("URL", { createObjectURL, revokeObjectURL });
    vi.useFakeTimers();
    invokeMock.mockResolvedValueOnce("# export content");
    await w.get('[data-testid="history-export"]').trigger("click");
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("history_export_txt");
    expect(createObjectURL).toHaveBeenCalledWith(expect.any(Blob));
    expect(click).toHaveBeenCalledOnce();
    expect(w.find('[data-testid="history-export-done"]').exists()).toBe(true);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1000);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:mock");
  });

  it("导出失败时保留记录并给出提示", async () => {
    const w = await panel();
    invokeMock.mockRejectedValueOnce("history-db");
    await w.get('[data-testid="history-export"]').trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toContain("导出失败");
    expect(w.find('[data-testid="history-export-done"]').exists()).toBe(false);
    expect(w.text()).toContain("hello");
  });
});
