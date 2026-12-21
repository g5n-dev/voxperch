import { expect, it } from "vitest";
import { captionParts, normalizeKeywords } from "./captionKeywords";
const pick = (text: string, id = "final", custom: string[] = [], native: string[] = []) => {
  const parts = captionParts(text, id, custom, native);
  expect(parts.map((part) => part.text).join("")).toBe(text);
  return parts.filter((part) => part.highlight).map((part) => part.text);
};
it("自选词支持带标点的专名，重叠保留较长词，不能替换原文", () => {
  expect(pick("📌 本期讨论阿拉基斯、C++ 和海岸线。", "final", ["阿拉", "阿拉基斯", "C++", "海"])).toEqual([
    "阿拉基斯",
    "C++",
  ]);
  expect(pick("Mountain View is beautiful.", "final", ["mount"], ["Mountain View"])).toEqual([
    "Mountain View",
  ]);
  expect(pick("可以提一句吗？", "waiting", ["一句"])).toEqual([]);
  expect(normalizeKeywords(["Cat", "cat", "", null, 123, "万物", "++", "雪".repeat(21)])).toEqual([
    "Cat",
    "万物",
  ]);
});
it("增量结果保留末尾不稳定的词，定稿再强调", () => {
  expect(pick("本期聊聊阿拉基斯", "partial", ["阿拉基斯"])).toEqual([]);
  expect(pick("本期聊聊阿拉基斯。", "partial", ["阿拉基斯"])).toEqual(["阿拉基斯"]);
  expect(pick("本期聊聊阿拉基斯", "final", ["阿拉基斯"])).toEqual(["阿拉基斯"]);
});
it("长段落只突出可见尾端，保留组合文字、表情和多行内容", () => {
  expect(
    pick("一开始是苹果。" + "🍎".repeat(1600) + "\n正在讨论北极星计划。\n", "final", ["苹果", "北极星"]),
  ).toEqual(["北极星"]);
});
it("样例、金额与单位只强调文字局部", () => {
  expect(pick("听，海风吹过来了。", "example-coast-0")).toEqual(["海风"]);
  expect(pick("本季度预算是 120 万元，增长 18.5%。")).toEqual(["120 万元", "18.5%"]);
});
