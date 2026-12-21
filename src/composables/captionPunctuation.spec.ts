import { describe, it, expect } from "vitest";
import { punctuate } from "./captionPunctuation";

describe("普通话实时字幕", () => {
  it("长段保留全部文字，为没有停顿标记的转折和因果增加分隔", () => {
    const raw =
      "信仰莫阿迪波的宗教的狂热在弗雷曼人内部也开始分化权力的格局也彻底变了以前皇帝各大家族组成的联合会垄断星际航行的宇航工会三方互相牵制而现在香料掌控在皇帝保罗一人手里导致连一向保持相对中立的宇航工会也";
    const output = punctuate(raw, false);
    expect(output).toContain("变了。以前");
    expect(output).toContain("牵制，而现在");
    expect(output).toContain("手里，导致");
    expect(output.replace(/[。，]/g, "")).toBe(raw);
    expect(punctuate(output, false)).toBe(output);
    expect(output.endsWith("也")).toBe(true);
  });
  it("半句不加尾标点，定稿补齐疑问句和句号", () => {
    expect(punctuate("明天还开会吗", false)).toBe("明天还开会吗");
    expect(punctuate("明天还开会吗", true)).toBe("明天还开会吗？");
    expect(punctuate("我们明天继续讨论", true)).toBe("我们明天继续讨论。");
    expect(punctuate("明天开会之前我们需要先把", true)).toBe("明天开会之前我们需要先把");
  });
  it("清理系统识别在中文标点前插入的空格，保留字母间距", () => {
    expect(punctuate("请大家准备会议材料 ，现在可以开始了吗 ？", true)).toBe(
      "请大家准备会议材料，现在可以开始了吗？",
    );
    expect(punctuate("实时字幕 VoxPerch　。", false)).toBe("实时字幕 VoxPerch。");
  });
  it.each([
    "这是第一句。但是，下一句呢？",
    "带上 3.14 和 v1.2.3。",
    "请在二〇二六年十二月五日以前返回。",
    "https://example.com/42",
    "The meeting starts at 3:14.",
  ])("保留原有标点与专有数据 %s", (text) => {
    expect(punctuate(text, true)).toBe(text);
  });
});
