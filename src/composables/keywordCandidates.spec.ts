import { expect, it } from "vitest";
import { keywordCandidates } from "./keywordCandidates";

function words(text: string) {
  return keywordCandidates(text)
    .sort((a, b) => a.start - b.start)
    .map(({ start, end, score }) => {
      expect(score).toBeGreaterThanOrEqual(45);
      expect(score).toBeLessThanOrEqual(88);
      expect(start).toBeGreaterThanOrEqual(0);
      expect(end).toBeLessThanOrEqual(text.length);
      expect(end).toBeGreaterThan(start);
      return text.slice(start, end);
    });
}

it("按原文 UTF-16 偏移返回中文时间、人名、机构和片名", () => {
  expect(words("📌 周五下午三点，张伟将在北京大学介绍《星际航行》。")).toEqual([
    "周五下午三点",
    "张伟",
    "北京大学",
    "星际航行",
  ]);
  expect(words("她将前往杭州参加会议，由王芳负责。")).toEqual(["杭州", "王芳"]);
});
it("识别演示纪要里的责任人、时间和会议主题", () => {
  expect(words("请王宁在周五前整理反馈清单。")).toEqual(["王宁", "周五"]);
  expect(words("我们确定明天下午三点召开产品评审会。")).toEqual(["明天下午三点", "产品评审会"]);
  expect(words("小林负责准备交互稿。")).toEqual(["小林"]);
});
it("识别明确主题，排除代词和整句话", () => {
  expect(words("关键是数据安全，截止到 6 月 12 日。")).toEqual(["数据安全", "6 月 12 日"]);
  expect(words("重点是我们不能迟到，关键是他们。")).toEqual([]);
  expect(words("我说“你好”，你说“我也在这里”，还有「大家」。")).toEqual([]);
  expect(words("今天我们讨论“数字孪生”。")).toEqual(["数字孪生"]);
});
it("保留货币、千位符、百分号和计量单位", () => {
  expect(words("本季度预算是 120 万元，增长 18.5%。")).toEqual(["120 万元", "18.5%"]);
  expect(words("较上年增长百分之三点五。")).toEqual(["百分之三点五"]);
  expect(words("总价 $12,500.50，折扣百分之二十。")).toEqual(["$12,500.50", "百分之二十"]);
  expect(words("内存 16 GB，下降到 40 ms，约 120 分钟。")).toEqual(["16 GB", "40 ms", "120 分钟"]);
  expect(words("明天早上八点半到场，计划在 2026 年 4 月 18 日 8:30 完成。")).toEqual([
    "明天早上八点半",
    "2026 年 4 月 18 日 8:30",
  ]);
});
it("兼顾英日文常见专名、日期和简称", () => {
  expect(words("OpenAI released a new API on June 12.")).toEqual(["OpenAI", "API", "June 12"]);
  expect(words("Meet Alice Smith at New York University.")).toEqual(["Alice Smith", "New York University"]);
  expect(words("We arrived in Seattle at 11:45 pm.")).toEqual(["Seattle", "11:45 pm"]);
  expect(words("東京大学で「量子計算」を紹介します。")).toEqual(["東京大学", "量子計算"]);
  expect(words("金曜日午後三時に会おう。")).toEqual(["金曜日午後三時"]);
});
it("网址和邮件内不标记，屏蔽不改变后面文字的下标", () => {
  expect(
    words("https://OpenAI.org/💡/API?x=15% 和 AI@example.com 或 www.Example.io/June，请在 10:30 重试。"),
  ).toEqual(["10:30"]);
});
it.each([
  "小心一点，大家说一下，这件事情我一个人负责。",
  "这个城市的风景很美。",
  "我有三点意见，第一点是不要迟到。",
  "我们一起出发吧。听，海风吹过来了。",
  "我有一点不确定，一家人去看一场电影吗？",
  "这是一点建议，也是第一次，注意这个新名称。",
  "需要 1 人民，2 米饭，1 名称，4 元素。",
  "今天没有时间，只有 3 个问题。",
  "It was so nice. We love it. Do you agree?",
  "Good morning! Hello there. They all seem fine.",
  "The value is 7 and the package is 12modules.",
])("普通话语、孤立数字或非单位不触发 %s", (text) => {
  expect(words(text)).toEqual([]);
});
