import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { effectScope, nextTick } from "vue";
import { flushPromises } from "@vue/test-utils";
import { useMinutes, type MinutesController } from "./useMinutes";
import * as extract from "./extract";
import type { SubtitleLine } from "@/types";

// Both bridges are mocks. No calendar, speech or local model is opened.
const native = vi.hoisted(() => ({ invoke: vi.fn(), call: vi.fn(), portable: false }));
vi.mock("@/ports/bridge", () => ({ invoke: native.invoke }));
vi.mock("@/ports/native", () => ({
  get portable() {
    return native.portable;
  },
  call: native.call,
}));

const meeting = "明天下午三点确认召开产品评审会。";
const later = "后天上午十点确认召开项目复盘会。";
const stub = { available: true, engine: "本机测试模型", hint: "" };
const summarize = vi.fn();
const grant = vi.fn();
const create = vi.fn();
const storage = "live.notes.1";
let authorized: boolean;
let scope: ReturnType<typeof effectScope>;
let notes: MinutesController;
const controller = () => scope.run(() => useMinutes())!;
const row = (sourceText: string, id = "1", translatedText?: string): SubtitleLine => ({
  id,
  sourceText,
  translatedText,
  ts: new Date().toISOString(),
});

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 4, 5, 9));
  window.localStorage.clear();
  native.portable = authorized = false;
  summarize.mockReset().mockResolvedValue({
    summary: "  决定先开放内测。 ",
    points: [" 样式已确认 ", "", "样式已确认"],
    tasks: ["整理反馈", "整理反馈"],
  });
  grant.mockReset().mockImplementation(() => (authorized = true));
  create.mockReset().mockResolvedValue("saved-id");
  native.call.mockReset();
  native.invoke.mockReset().mockImplementation(async (command, args) => {
    switch (command) {
      case "notes_status":
        return stub;
      case "summarize_notes":
        return summarize(args);
      case "calendar_status":
        return { authorized, hint: authorized ? "" : "未授予日历权限" };
      case "authorize_calendar":
        return grant();
      case "create_calendar_event":
        return create(args);
      default:
        throw new Error("未知命令 " + command);
    }
  });
  scope = effectScope();
  notes = controller();
});

afterEach(() => {
  scope.stop();
  vi.useRealTimers();
  window.localStorage.clear();
});

async function capture(rows: SubtitleLine[], explicitStop = true) {
  notes.arm(false);
  rows.forEach(notes.line);
  if (explicitStop) notes.markStop();
  notes.changed(false);
  await flushPromises();
}

describe("字幕纪要生命周期", () => {
  it("试音、启动取消和空会话都不生成纪要", async () => {
    notes.arm(true);
    notes.changed(true);
    notes.line(row(meeting));
    notes.changed(false);
    notes.arm(false);
    notes.cancelStart(false);
    notes.changed(false);
    await capture([row("  ")]);
    expect(notes.records).toHaveLength(0);
    expect(native.invoke).not.toHaveBeenCalled();
  });

  it("暂停期间不收新句，恢复后合并定稿与后到的中文翻译，结束只整理一次", async () => {
    notes.arm(false);
    notes.line(row("Start."));
    notes.line(row("We decided to start a closed beta."));
    notes.pause();
    notes.changed(false);
    notes.line(row("暂停期间的内容", "2"));
    notes.translated("1", "决定先开放内测。");
    expect(notes.recording).toBe(false);
    expect(notes.sourceCount).toBe(1);
    expect(notes.records).toHaveLength(0);
    notes.arm(false, true);
    notes.line(row("整理反馈。", "3"));
    notes.markStop();
    notes.changed(false);
    notes.finish();
    await flushPromises();
    expect(summarize.mock.calls).toEqual([[{ text: "决定先开放内测。\n整理反馈。" }]]);
    expect(notes.current).toMatchObject({
      source: "live",
      engine: stub.engine,
      count: 2,
      pending: false,
      summary: "决定先开放内测。",
      points: ["样式已确认"],
      tasks: ["整理反馈"],
    });
    expect(notes.active).toBe(false);
    expect(notes.pending).toBe(false);
  });

  it("关闭自动纪要后仍可手动整理，恢复偏好时不自动授权", async () => {
    notes.enabled = false;
    await nextTick();
    await capture([row(meeting)]);
    expect(notes.records).toHaveLength(0);
    await notes.manual();
    expect(notes.current?.events).toHaveLength(1);
    expect(controller().enabled).toBe(false);
    expect(grant).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
  });

  it("未装本机模型时保留启用提示，粘贴多句直接生成摘录和待办", async () => {
    const hint = "请启用本机模型";
    native.invoke.mockResolvedValueOnce({ available: false, engine: "", hint });
    await notes.submitText("决定先开放内测。\n小林负责整理反馈。");
    expect(notes.model?.hint).toBe(hint);
    expect(summarize).not.toHaveBeenCalled();
    expect(notes.current).toMatchObject({
      count: 2,
      source: "paste",
      engine: "本机摘录",
      pending: false,
      points: ["决定先开放内测。"],
      tasks: ["小林负责整理反馈。"],
    });
  });

  it("模型异常或响应无效都会保留本机原文摘录", async () => {
    summarize.mockRejectedValueOnce("model|资源不足").mockResolvedValueOnce({ summary: " " });
    await notes.generate([row("决定先开放内测。")], "history");
    expect(notes.current).toMatchObject({ engine: "本机摘录", summary: "决定先开放内测。", pending: false });
    expect(notes.current?.warning).toContain("资源不足");
    await notes.generate([row("小林负责整理反馈。")], "paste");
    expect(notes.current?.tasks).toContain("小林负责整理反馈。");
    expect(notes.current?.warning).toContain("摘要");
  });

  it("保存待办勾选状态，示例不持久化，移除与清空不保留旧记录", async () => {
    await notes.generate([row("第一段")], "history");
    notes.current!.done[0] = true;
    const first = notes.current!.id;
    await notes.submitText(meeting, true);
    await notes.save(notes.current!.events[0]);
    expect(grant).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    await nextTick();
    vi.setSystemTime(new Date(2026, 4, 5, 10));
    const restored = controller();
    expect(restored.records).toHaveLength(1);
    expect(restored.current).toMatchObject({ id: first, done: [true], pending: false });
    await restored.generate([row("第二段")], "history");
    restored.remove(restored.selected);
    expect(restored.current?.id).toBe(first);
    restored.clear();
    await nextTick();
    expect(window.localStorage.getItem(storage)).toBeNull();
    expect(restored.current).toBeUndefined();
  });

  it("清空后，迟到的摘要不会恢复已删除的记录", async () => {
    let finish!: (result: unknown) => void;
    summarize.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const run = notes.generate([row("这段即将删除。")], "history");
    await flushPromises();
    expect(notes.pending).toBe(true);
    notes.clear();
    finish({ summary: "迟到的摘要" });
    await run;
    await nextTick();
    expect(notes.records).toEqual([]);
    expect(window.localStorage.getItem(storage)).toBeNull();
  });
});

describe("日程草稿和单次授权", () => {
  it("查看权限和生成草稿不触发授权，拒绝后不写入，手工重试成功且不重复", async () => {
    await notes.inspect();
    await notes.generate([row(meeting)], "paste");
    const event = notes.current!.events[0];
    expect(event).toMatchObject({ title: "产品评审会", clock: "15:00" });
    expect(grant).not.toHaveBeenCalled();
    grant.mockReturnValueOnce(false);
    await notes.save(event);
    expect(notes.warning).toContain("未授予");
    expect(event.saved).toBeUndefined();
    expect(create).not.toHaveBeenCalled();
    event.duration = 45;
    await Promise.all([notes.save(event), notes.save(event)]);
    await notes.save(event);
    expect(create).toHaveBeenCalledTimes(1);
    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({
        title: event.title,
        startMs: new Date(2026, 4, 6, 15).getTime(),
        endMs: new Date(2026, 4, 6, 15, 45).getTime(),
      }),
    );
    expect(event.saved).toBeTruthy();
    expect(notes.writing).toBe("");
  });

  it("只有本次显式启用且主动停止的会话才自动写入一条确定日程", async () => {
    await notes.enableCalendar(true);
    expect(notes.autoCalendar).toBe(true);
    await capture([row(meeting)]);
    expect(create).toHaveBeenCalledTimes(1);
    expect(notes.autoCalendar).toBe(false);
    await capture([row(later)]);
    expect(create).toHaveBeenCalledTimes(1);
    expect(notes.current?.events[0].saved).toBeUndefined();
  });

  it("自动写入失败时保留未保存草稿，可手动重试", async () => {
    create.mockRejectedValueOnce("calendar|日历写入失败");
    await notes.enableCalendar(true);
    await capture([row(meeting)]);
    const event = notes.current!.events[0];
    expect(notes.warning).toContain("日历写入失败");
    expect(event.saved).toBeUndefined();
    expect(notes.autoCalendar).toBe(false);
    expect(notes.writing).toBe("");
    await notes.save(event);
    expect(create).toHaveBeenCalledTimes(2);
    expect(event.saved).toBeTruthy();
  });

  it.each(["清空", "删除", "修改标题", "修改时间", "调整时长"])(
    "手工授权时%s，迟到的同意不提交旧日程",
    async (change) => {
      await notes.generate([row(meeting)], "paste");
      const event = notes.current!.events[0];
      let complete!: (ok: boolean) => void;
      grant.mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            complete = resolve;
          }),
      );
      const pending = notes.save(event);
      await flushPromises();
      if (change === "清空") notes.clear();
      if (change === "删除") notes.remove(notes.current!.id);
      if (change === "修改标题") event.title = "其他会议";
      if (change === "修改时间") event.clock = "16:00";
      if (change === "调整时长") event.duration = 90;
      authorized = true;
      complete(true);
      await pending;
      expect(create).not.toHaveBeenCalled();
      expect(notes.writing).toBe("");
    },
  );

  it("上一场结束后，重新启用自动写入仅对下一场生效", async () => {
    await capture([row(meeting)]);
    await notes.enableCalendar(true);
    await capture([row(later)]);
    expect(create).toHaveBeenCalledTimes(1);
    expect(create).toHaveBeenCalledWith(expect.objectContaining({ title: "项目复盘会" }));
  });

  it("授权返回成功但复查未通过时保留草稿", async () => {
    grant.mockReturnValueOnce(true);
    await notes.generate([row(meeting)], "history");
    await notes.save(notes.current!.events[0]);
    expect(create).not.toHaveBeenCalled();
    expect(notes.current?.events[0].saved).toBeUndefined();
  });

  it("等待权限期间撤销自动写入，迟到的同意不重新启用", async () => {
    let finish!: (value: boolean) => void;
    grant.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const pending = notes.enableCalendar(true);
    await flushPromises();
    await notes.enableCalendar(false);
    authorized = true;
    finish(true);
    await pending;
    expect(notes.autoCalendar).toBe(false);
    await capture([row(meeting)]);
    expect(create).not.toHaveBeenCalled();
  });

  it.each([
    ["异常停止", [row(meeting)], false],
    ["原句随后取消", [row(meeting), row("刚才的评审会取消。", "2")], true],
    ["两个候选", [row(meeting), row(later, "2")], true],
    ["只有译文含时间", [row("Product review.", "1", meeting)], true],
    ["试探性建议", [row("要不明天下午三点安排评审会？")], true],
  ] as const)("%s 不写入日历", async (_, lines, stopped) => {
    await notes.enableCalendar(true);
    await capture([...lines], stopped);
    expect(create).not.toHaveBeenCalled();
    expect(notes.autoCalendar).toBe(false);
  });

  it("会话超长丢弃早期字幕后，即使剩下一条确定日程也不自动写入", async () => {
    await notes.enableCalendar(true);
    const rows = Array.from({ length: 5000 }, (_, i) => row("讨论项目。", String(i)));
    await capture([...rows, row(meeting, "5000")]);
    expect(notes.current?.count).toBe(5000);
    expect(notes.current?.events[0]).toMatchObject({ confirmed: true });
    expect(notes.current?.warning).toContain("5,000");
    expect(create).not.toHaveBeenCalled();
  });

  it("模型摘要中的日期和任务不能生成日历事件", async () => {
    summarize.mockResolvedValueOnce({ summary: meeting, points: [meeting], tasks: [later] });
    await notes.enableCalendar(true);
    await capture([row("今天讨论项目。")]);
    expect(notes.current?.events).toEqual([]);
    expect(create).not.toHaveBeenCalled();
  });

  it("撤销自动开关，或手动填写无效日程，都不会写入", async () => {
    await notes.enableCalendar(true);
    await notes.enableCalendar(false);
    await capture([row(meeting)]);
    const event = notes.current!.events[0];
    event.duration = 0;
    await notes.save(event);
    expect(notes.warning).toContain("时长");
    expect(create).not.toHaveBeenCalled();
  });

  it("便携版只能交付日程草稿，取消导出不标记成功，记录不持久化", async () => {
    native.portable = true;
    const portable = controller();
    native.call
      .mockResolvedValueOnce({ ...stub, available: false, calendar: "ics" })
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce("ics");
    await portable.enableCalendar(true);
    expect(portable.autoCalendar).toBe(false);
    await portable.generate([row(meeting)], "history");
    const event = portable.current!.events[0];
    await portable.save(event);
    expect(event.saved).toBeUndefined();
    await portable.save(event);
    expect(event.saved).toContain("导出");
    expect(native.call).toHaveBeenCalledWith(
      "calendarDraft",
      expect.objectContaining({
        text: expect.stringContaining("BEGIN:VCALENDAR"),
      }),
    );
    expect(native.invoke).not.toHaveBeenCalled();
    await nextTick();
    expect(window.localStorage.getItem(storage)).toBeNull();
  });
});

describe("多句摘要和手动标记", () => {
  it("保留本机模型的多句摘要，旧返回和不合法值仍可以展示简述", async () => {
    const digest = "已经完成界面联调。\n下周再收集使用反馈。";
    summarize.mockResolvedValueOnce({
      summary: " 联调完成 ",
      digest: "\n" + digest + "   ",
      tasks: [],
      points: [],
    });
    await notes.submitText("已完成联调。");
    expect(notes.current).toMatchObject({ summary: "联调完成", digest });
    await nextTick();
    expect(controller().current?.digest).toBe(digest);
    await notes.submitText("使用旧版模型。");
    expect(notes.current?.digest).toBeUndefined();
    summarize.mockResolvedValueOnce({ summary: "有效简述", digest: { title: "无效" } });
    await notes.submitText("下一段。");
    expect(notes.current?.digest).toBeUndefined();
    expect(notes.current?.summary).toBe("有效简述");
  });

  it("只有会话定稿可标记，按字幕时间排列，同文不同句保持独立", () => {
    expect(notes.canMark).toBe(false);
    notes.toggleMark();
    notes.arm(false);
    notes.line(row(" "));
    expect(notes.canMark).toBe(false);
    notes.line(row("First", "1", "第一句"));
    expect(notes.canMark).toBe(true);
    expect(notes.lastMarked).toBe(false);
    notes.toggleMark();
    expect(notes.lastMarked).toBe(true);
    expect(notes.marks).toEqual(["第一句"]);
    notes.toggleMark();
    expect(notes.marks).toEqual([]);
    notes.toggleMark();
    notes.line({ ...row("Earlier", "2"), ts: new Date(Date.now() - 1000).toISOString() });
    expect(notes.lastMarked).toBe(false);
    notes.toggleMark();
    notes.line(row("First", "3", "第一句"));
    notes.toggleMark();
    expect(notes.marks).toEqual(["Earlier", "第一句", "第一句"]);
    notes.line(row("First, amended", "1"));
    expect(notes.marks).toEqual(["Earlier", "First, amended", "第一句"]);
    notes.toggleMark();
    expect(notes.marks).toEqual(["Earlier", "First, amended"]);
    expect(native.invoke).not.toHaveBeenCalled();
  });

  it("暂停可标记最后一句，拒绝新句但接收迟到中文，恢复和回填不会重排", async () => {
    notes.arm(false);
    notes.line(row("First", "1"));
    notes.toggleMark();
    notes.line(row("Second", "2"));
    notes.pause();
    notes.changed(false);
    notes.line(row("本句不应录入", "3"));
    expect(notes.canMark).toBe(true);
    notes.toggleMark();
    notes.translated("2", "第二句");
    notes.translated("1", "第一句です");
    expect(notes.marks).toEqual(["First", "第二句"]);
    notes.cancelStart(true);
    notes.arm(false, true);
    notes.translated("1", "第一句");
    expect(notes.marks).toEqual(["第一句", "第二句"]);
    expect(notes.lastMarked).toBe(true);
    notes.finish();
    expect(notes.marks).toEqual([]);
    expect(notes.canMark).toBe(false);
    expect(notes.lastMarked).toBe(false);
    await flushPromises();
    expect(notes.current).toMatchObject({ marks: ["第一句", "第二句"], count: 2 });
    expect(summarize).toHaveBeenCalledWith({ text: "第一句\n第二句" });
    notes.translated("2", "第二句，正式译文");
    expect(notes.current?.marks).toEqual(["第一句", "第二句，正式译文"]);
    await nextTick();
    expect(controller().current?.marks).toEqual(notes.current?.marks);
    expect(summarize).toHaveBeenCalledTimes(1);
    expect(create).not.toHaveBeenCalled();
  });

  it("关闭停时整理只留主动选择的原句，不请求模型、权限或写入日程", async () => {
    notes.enabled = false;
    await nextTick();
    notes.arm(false);
    notes.line(row("其他内容不应写进纪要。", "1"));
    notes.line(row(meeting, "2"));
    notes.toggleMark();
    notes.markStop();
    notes.finish();
    await flushPromises();
    expect(notes.current).toMatchObject({
      marks: [meeting],
      count: 1,
      summary: meeting,
      engine: "本机摘录",
      pending: false,
    });
    expect(window.localStorage.getItem(storage)).not.toContain("其他内容");
    expect(native.invoke).not.toHaveBeenCalled();
    expect(native.call).not.toHaveBeenCalled();
    notes.arm(false);
    notes.line(row("撤销标记后不生成", "3"));
    notes.toggleMark();
    notes.toggleMark();
    notes.finish();
    expect(notes.records).toHaveLength(1);
    await notes.manual();
    expect(notes.current?.marks).toBeUndefined();
    expect(notes.current?.source).toBe("live");
  });

  it("中途手工整理的标记独立于之后的加减，试音、样例和换场不会串入", async () => {
    notes.arm(false);
    notes.line(row("First."));
    notes.toggleMark();
    await notes.manual();
    const previous = notes.current!;
    notes.toggleMark();
    notes.translated("1", "第一句。");
    expect(previous.marks).toEqual(["第一句。"]);
    expect(notes.marks).toEqual([]);
    await notes.submitText("示例内容。", true);
    expect(notes.current?.marks).toBeUndefined();
    notes.finish();
    await flushPromises();
    expect(notes.current?.marks).toBeUndefined();
    notes.arm(true);
    notes.line(row("试音"));
    notes.toggleMark();
    notes.translated("1", "试音译文");
    expect(notes.canMark).toBe(false);
    notes.finish();
    notes.arm(false);
    notes.line(row("Second."));
    notes.translated("1", "第二句。");
    notes.toggleMark();
    expect(previous.marks).toEqual(["第一句。"]);
    expect(notes.marks).toEqual(["第二句。"]);
  });

  it("只保留最近五千句时，已标记原句不随滚动缓冲区丢失", async () => {
    notes.arm(false);
    notes.line(row("Pinned before truncation.", "pinned"));
    notes.toggleMark();
    for (let i = 0; i < 5000; i++) notes.line(row("后续内容。", String(i)));
    notes.translated("pinned", "较早的标记。");
    expect(notes.sourceCount).toBe(5000);
    expect(notes.marks).toEqual(["较早的标记。"]);
    notes.finish();
    await flushPromises();
    expect(notes.current?.marks).toEqual(["较早的标记。"]);
    expect(notes.current?.warning).toContain("5,000");
  });
});

describe("实时待办和日程预览", () => {
  it("每次仅解析新增或更新的一句，读取响应式列表不重跑规则", () => {
    const tasks = vi.spyOn(extract, "excerpt");
    const events = vi.spyOn(extract, "appointments");
    try {
      notes.arm(false);
      for (let i = 0; i < 100; i++) {
        notes.line(row(i % 2 ? meeting : "小林负责写稿。", String(i)));
        void notes.liveTasks;
        void notes.liveEvents;
      }
      notes.translated("99", "已收到。");
      for (let i = 0; i < 100; i++) {
        void notes.liveTasks;
        void notes.liveEvents;
      }
      for (const spy of [tasks, events]) {
        expect(spy).toHaveBeenCalledTimes(101);
        expect(spy.mock.calls.every(([input]) => input.length === 1)).toBe(true);
      }
      expect(native.invoke).not.toHaveBeenCalled();
    } finally {
      tasks.mockRestore();
      events.mockRestore();
    }
  });

  it("新增、纠正和翻译定稿只替换对应的本机预览，按时间去重，预览不能保存日历", async () => {
    notes.arm(false);
    notes.line(row("First task.", "1"));
    notes.line(row("小林负责准备交互稿。", "2"));
    notes.line(row("小林负责准备交互稿。", "3"));
    notes.line(row(meeting, "4"));
    notes.line(row(meeting, "5"));
    expect(notes.liveTasks).toEqual(["小林负责准备交互稿。"]);
    expect(notes.liveEvents).toMatchObject([{ title: "产品评审会", confirmed: false }]);
    await notes.save(notes.liveEvents[0]);
    notes.translated("1", "请小李发送反馈清单。");
    expect(notes.liveTasks).toEqual(["请小李发送反馈清单。", "小林负责准备交互稿。"]);
    notes.line(row("已更正。", "2"));
    expect(notes.liveTasks).toHaveLength(2);
    notes.line(row("无后续安排。", "3"));
    expect(notes.liveTasks).toEqual(["请小李发送反馈清单。"]);
    notes.line(row("更正。", "4"));
    notes.line(row("Product review.", "5"));
    expect(notes.liveEvents).toEqual([]);
    notes.translated("5", later);
    expect(notes.liveEvents).toMatchObject([{ title: "项目复盘会", confirmed: false }]);
    notes.translated("5", "无需跟进。");
    expect(notes.liveEvents).toEqual([]);
    expect(native.invoke).not.toHaveBeenCalled();
    expect(native.call).not.toHaveBeenCalled();
  });

  it("暂停保留预览，清空、取消启动和换场清除，试音和过期回调不生成记录", () => {
    notes.arm(false);
    notes.line(row(meeting, "old"));
    notes.toggleMark();
    notes.pause();
    notes.line(row(later, "paused"));
    expect(notes.liveEvents).toHaveLength(1);
    notes.translated("old", "小林负责写稿。");
    expect(notes.liveTasks).toEqual(["小林负责写稿。"]);
    notes.clear();
    expect(notes.liveEvents).toEqual([]);
    expect(notes.liveTasks).toEqual([]);
    expect(notes.marks).toEqual([]);
    expect(notes.canMark).toBe(false);
    notes.arm(false, true);
    notes.translated("old", meeting);
    expect(notes.liveEvents).toEqual([]);
    notes.line(row("小林负责写稿。"));
    notes.toggleMark();
    notes.cancelStart(false);
    expect(notes.liveTasks).toEqual([]);
    expect(notes.marks).toEqual([]);
    notes.arm(true);
    notes.line(row(meeting));
    notes.translated("1", later);
    notes.toggleMark();
    expect(notes.liveEvents).toEqual([]);
    expect(notes.marks).toEqual([]);
    notes.changed(false);
    expect(notes.records).toHaveLength(0);
    expect(native.invoke).not.toHaveBeenCalled();
  });

  it("预览保留最近的内容，不因反复读取而调用模型。停止后清空，完整纪要另行生成", async () => {
    notes.arm(false);
    for (let i = 0; i < 40; i++) notes.line(row("小林负责项目" + i + "。", String(i)));
    expect(notes.liveTasks).toHaveLength(12);
    expect(notes.liveTasks[0]).toBe("小林负责项目28。");
    expect(notes.liveTasks.at(-1)).toBe("小林负责项目39。");
    const snapshot = notes.liveTasks;
    notes.line(row("没有后续。", "other"));
    expect(notes.liveTasks).toBe(snapshot);
    expect(native.invoke).not.toHaveBeenCalled();
    notes.finish();
    expect(notes.liveTasks).toEqual([]);
    expect(notes.liveEvents).toEqual([]);
    await flushPromises();
    expect(notes.current?.count).toBe(41);
    expect(summarize).toHaveBeenCalledTimes(1);
  });

  it("时间已过的预览在下一条定稿到来时消失，失效字幕不会再触发预览", () => {
    notes.arm(false);
    notes.line(row(meeting, "old"));
    expect(notes.liveEvents).toHaveLength(1);
    vi.setSystemTime(new Date(2026, 4, 6, 16));
    notes.line(row("接着聊。", "2"));
    expect(notes.liveEvents).toEqual([]);
    notes.finish();
    notes.arm(false);
    notes.translated("old", later);
    expect(notes.liveEvents).toEqual([]);
    expect(notes.marks).toEqual([]);
  });

  it("标记和实时预览不改变自动日程的单次授权与完整定稿检查", async () => {
    await notes.enableCalendar(true);
    notes.arm(false);
    notes.line(row(meeting));
    notes.toggleMark();
    notes.liveEvents[0].title = "不能把预览当成真实事件";
    await notes.manual();
    expect(create).not.toHaveBeenCalled();
    notes.markStop();
    notes.finish();
    await flushPromises();
    expect(create).toHaveBeenCalledTimes(1);
    expect(create).toHaveBeenCalledWith(expect.objectContaining({ title: "产品评审会" }));
    expect(notes.current?.marks).toEqual([meeting]);
    await notes.enableCalendar(true);
    notes.arm(false);
    notes.line(row(meeting));
    notes.toggleMark();
    notes.line(row("取消这次会议。", "2"));
    notes.markStop();
    notes.finish();
    await flushPromises();
    expect(create).toHaveBeenCalledTimes(1);
    expect(notes.current?.events[0].confirmed).toBe(false);
    await notes.enableCalendar(true);
    notes.arm(false);
    notes.line(row(meeting));
    notes.toggleMark();
    notes.enabled = false;
    notes.markStop();
    notes.finish();
    await flushPromises();
    expect(create).toHaveBeenCalledTimes(1);
  });
});
