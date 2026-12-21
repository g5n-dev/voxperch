import { effectScope, nextTick, type EffectScope } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useNoteRecords, useSummaryPreference, type RecordNote } from "./noteStorage";

const key = "live.notes.1";
const record = (id: string): RecordNote => ({
  id,
  source: "live",
  time: 1,
  count: 2,
  engine: "摘录",
  pending: false,
  warning: "",
  summary: "第" + id + "场",
  points: ["开始评审。"],
  marks: ["标记内容"],
  tasks: ["整理材料"],
  done: [],
  events: [
    {
      title: "项目评审会",
      evidence: "评审会原句",
      date: "2027-05-05",
      clock: "14:00",
      duration: 30,
      confirmed: false,
    },
  ],
});
const stored = (): RecordNote[] => JSON.parse(window.localStorage.getItem(key) || "[]");
let scope: EffectScope;
beforeEach(() => {
  scope = effectScope();
  window.localStorage.clear();
});
afterEach(() => {
  scope.stop();
  vi.restoreAllMocks();
  window.localStorage.clear();
});

describe("纪要存储边界", () => {
  it("嵌套变化仅序列化对应记录，同步编辑只写入一次，旧记录顺序与内容保持一致", async () => {
    const records = scope.run(() => useNoteRecords(true, vi.fn()))!;
    const old = record("1");
    const read = vi.fn(() => "上一场摘要");
    Object.defineProperty(old, "digest", { enumerable: true, get: read });
    records.value = [record("2"), old];
    await nextTick();
    expect(read).toHaveBeenCalled();
    read.mockClear();
    const put = vi.spyOn(Storage.prototype, "setItem");
    records.value[0].marks![0] = "迟到的译文";
    records.value[0].done[0] = true;
    records.value[0].events[0].title = "改成新的标题";
    await nextTick();
    expect(put).toHaveBeenCalledTimes(1);
    expect(stored()).toMatchObject([
      { id: "2", marks: ["迟到的译文"], done: [true], events: [{ title: "改成新的标题" }] },
      { id: "1", digest: "上一场摘要", done: [] },
    ]);
    records.value.reverse();
    await nextTick();
    expect(stored().map((note) => note.id)).toEqual(["1", "2"]);
    expect(read).not.toHaveBeenCalled();
    records.value[0].events[0].duration = 45;
    await nextTick();
    expect(read).toHaveBeenCalled();
    expect(stored()[0].events[0].duration).toBe(45);
  });

  it("示例与已移除的记录不会触发额外写入，清空时移除旧键", async () => {
    const records = scope.run(() => useNoteRecords(true, vi.fn()))!;
    records.value = [record("1"), record("2")];
    await nextTick();
    const removed = records.value[1];
    records.value = [{ ...record("sample"), source: "sample" }, records.value[0]];
    await nextTick();
    expect(stored().map((note) => note.id)).toEqual(["1"]);
    const put = vi.spyOn(Storage.prototype, "setItem");
    removed.done[0] = true;
    records.value[0].summary = "试用内容";
    await nextTick();
    expect(put).not.toHaveBeenCalled();
    records.value = [];
    await nextTick();
    expect(window.localStorage.getItem(key)).toBeNull();
  });

  it("便携模式跳过纪要的读取、序列化和写入", async () => {
    window.localStorage.setItem(key, "[]");
    const get = vi.spyOn(Storage.prototype, "getItem");
    const put = vi.spyOn(Storage.prototype, "setItem");
    const read = vi.fn(() => "个人标记");
    const note = record("a");
    Object.defineProperty(note, "digest", { enumerable: true, get: read });
    const records = scope.run(() => useNoteRecords(false, vi.fn()))!;
    records.value = [note];
    await nextTick();
    records.value[0].done[0] = true;
    await nextTick();
    expect(get).not.toHaveBeenCalled();
    expect(put).not.toHaveBeenCalled();
    expect(read).not.toHaveBeenCalled();
  });

  it("写入失败保留内存记录，下一次编辑可正常保存整组内容", async () => {
    const onFailure = vi.fn();
    const records = scope.run(() => useNoteRecords(true, onFailure))!;
    vi.spyOn(Storage.prototype, "setItem").mockImplementationOnce(() => {
      throw new Error("quota");
    });
    records.value = [record("a")];
    await nextTick();
    expect(onFailure).toHaveBeenCalledOnce();
    expect(records.value[0].summary).toBe("第a场");
    records.value[0].done[0] = true;
    await nextTick();
    expect(stored()).toMatchObject([{ id: "a", summary: "第a场", done: [true] }]);
  });

  it("偏好写入失败不阻断本次关闭操作", async () => {
    const onFailure = vi.fn();
    const enabled = scope.run(() => useSummaryPreference(onFailure))!;
    vi.spyOn(Storage.prototype, "setItem").mockImplementationOnce(() => {
      throw new Error("quota");
    });
    enabled.value = false;
    await nextTick();
    expect(enabled.value).toBe(false);
    expect(onFailure).toHaveBeenCalledOnce();
  });
});
