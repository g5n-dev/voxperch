import { describe, expect, it } from "vitest";
import type { SubtitleLine } from "@/types";
import {
  appointment,
  appointments,
  calendarFile,
  eventTime,
  eventKey,
  excerpt,
  sentences,
  localDate,
  localClock,
  localText,
  type Appointment,
} from "./extract";

// A Sunday at 10:00 in the user's local timezone, regardless of runner timezone.
const anchor = new Date(2026, 11, 20, 10);
const now = anchor.getTime();
const agreed = "我们确定明天下午三点召开产品评审会。";
const row = (sourceText: string, translatedText?: string): SubtitleLine => ({
  id: sourceText,
  ts: anchor.toISOString(),
  sourceText,
  translatedText,
});
const parse = (text: string) => appointment(text, anchor);
const collect = (...lines: SubtitleLine[]) => appointments(lines, now);

describe("日期、时间与标题", () => {
  it.each([
    [agreed, "2026-12-21", "15:00", "产品评审会", 30],
    ["明天下午三点确认召开产品评审会。", "2026-12-21", "15:00", "产品评审会", 30],
    ["明天，上午九点一刻，我们举行设计评审会，持续45分钟。", "2026-12-21", "09:15", "设计评审会", 45],
    ["我们明天下午三点开产品评审会，持续45分钟。", "2026-12-21", "15:00", "产品评审会", 45],
    ["后天中午十二点半开文案讨论会，时长半小时。", "2026-12-22", "12:30", "文案讨论会", 30],
    ["项目启动会定于下周二上午十点举行。", "2026-12-22", "10:00", "项目启动会", 30],
    ["今天中午一点召开渠道周会", "2026-12-20", "13:00", "渠道周会", 30],
    ["今晚七点三刻举办技术分享会，持续两小时", "2026-12-20", "19:45", "技术分享会", 120],
    ["明天下午三点一起开项目评审会", "2026-12-21", "15:00", "项目评审会", 30],
    ["明早八点零五分开部门晨会", "2026-12-21", "08:05", "部门晨会", 30],
    ["明晚八点开产品评审会", "2026-12-21", "20:00", "产品评审会", 30],
    ["下星期天十五点三十分举行项目复盘会", "2026-12-27", "15:30", "项目复盘会", 30],
    ["下周一 09:00 举行方案沟通会", "2026-12-21", "09:00", "方案沟通会", 30],
    ["大后天 １４：０５ 召开年度总结会，持续１小时。", "2026-12-23", "14:05", "年度总结会", 60],
    ["2027-01-02 16:30 举行产品发布会。", "2027-01-02", "16:30", "产品发布会", 30],
    ["2027年1月3号下午四点开项目复盘会", "2027-01-03", "16:00", "项目复盘会", 30],
    ["十二月三十一日下午三点半举行产品评审会", "2026-12-31", "15:30", "产品评审会", 30],
  ] as const)("准确解析 %s", (text, date, clock, title, duration) => {
    const item = parse(text);
    expect(item).toMatchObject({ date, clock, title, duration, confirmed: true });
    expect(localDate(new Date(eventTime(item!)))).toBe(date);
    expect(localClock(new Date(eventTime(item!)))).toBe(clock);
    expect(item?.evidence).toBe(text.normalize("NFKC"));
  });

  it("周一基准不把下周一误判为今天，能跨年、跨闰日", () => {
    const monday = new Date(2026, 11, 21, 9);
    expect(appointment("下周一下午三点开产品评审会", monday)?.date).toBe("2026-12-28");
    expect(appointment(agreed, new Date(2026, 11, 31, 23))?.date).toBe("2027-01-01");
    expect(appointment("2028年2月29日15:30举行产品评审会", new Date(2028, 1, 10))?.date).toBe("2028-02-29");
  });
  it.each([
    "今天上午九点",
    "今天上午十点",
    "本周一上午九点",
    "12月19号下午三点",
    "2026年2月29日15:00",
    "2027-02-30 15:00",
    "2027-13-01 15:00",
    "2027年0月2号15:00",
    "明天24:01",
    "明天15:60",
    "明天25点",
    "明天125点",
    "明天下午零点",
    "明天下午3点99分",
    "明天中午六点",
    "明天上午13点",
    "明天晚上十二点",
    "明天10:3",
    "明天15:00:30",
    "明天2:30 pm am",
    "明天下午3 pm",
    "明天上午十点 PM",
    "明天15 pm",
    "明天-1点",
    "下下周三下午三点",
    "上周三下午三点",
  ])("拒绝错误、过期、相互矛盾的时间 %s", (time) => {
    expect(parse(time + "开产品评审会")?.confirmed).not.toBe(true);
  });
  it("用户本地夏令时跳过的时刻不生成，重复的时刻只保留草稿", () => {
    // North American and Australian offset changes, also run in a zone with no DST.
    for (const [month, day, hour, minute] of [
      [2, 14, 2, 30],
      [10, 7, 1, 30],
      [3, 4, 1, 45],
      [9, 3, 2, 15],
    ]) {
      const before = new Date(2027, month, day - 1, 12);
      const matches: Date[] = [];
      for (let offset = 10 * 60; offset <= 18 * 60; offset += 15) {
        const at = new Date(before.getTime() + offset * 60000);
        if (at.getHours() === hour && at.getMinutes() === minute) matches.push(at);
      }
      const clock = String(hour).padStart(2, "0") + ":" + minute;
      const event = appointment("明天 " + clock + " 举行产品评审会", before);
      if (!matches.length) expect(event).toBeUndefined();
      else expect(event).toMatchObject({ clock, confirmed: matches.length === 1 });
    }
  });
  it("无效锚点、公历日期或已过期的日程不会留在列表中", () => {
    expect(appointment(agreed, new Date(NaN))).toBeUndefined();
    expect(parse("2027-02-29 15:30 开项目复盘会")).toBeUndefined();
    expect(parse("今天上午九点开项目复盘会")).toBeUndefined();
    expect(collect({ ...row(agreed), ts: "bad timestamp" })).toEqual([]);
    expect(appointments([row(agreed)], new Date(2026, 11, 21, 15).getTime())).toEqual([]);
  });
});

describe("只将单一明确约定标为可自动写入", () => {
  it.each([
    "我们确认明天下午三点前开产品评审会",
    "我们确认明天下午三点后开产品评审会",
    "我们确认明天下午三点开一个会议",
    "我们确认明天下午三点开一次评审会",
    "明天下午三点五开产品评审会",
    "明天上午零点开产品评审会",
    "明天下午三点开会",
    "明天下午三点开评审会",
    "明天三点开产品评审会",
    "明天下午三点产品评审会",
    "周一下午三点开产品评审会",
    "明天 3:00 开产品评审会",
    "明天下午三点到四点召开产品评审会",
    "明天下午三点或后天五点开产品评审会",
    "明天15:30开产品评审会，晚上19:00开研发例会",
    "明天下午三点开产品评审会和设计评审会",
    "明天下午三点开产品评审会，持续0分钟",
    "明天下午三点开产品评审会，持续约45分钟",
    "明天下午三点开产品评审会，持续5小时",
    "2027年9月1日14:00开产品评审会",
    "明天纽约时间下午三点召开产品评审会",
    "明天下午三点开产品评审会吗？",
    "要不明天下午三点开产品评审会？",
    "明天下午三点开产品评审会吧",
    "如果确认明天下午三点开产品评审会",
    "我建议明天下午三点开产品评审会",
    "明天下午三点可能召开产品评审会",
    "他说明天下午三点召开产品评审会",
    "“明天下午三点开产品评审会。”",
    "原定明天下午三点开产品评审会",
    "明天下午三点不开产品评审会",
    "明天下午三点确认不召开产品评审会",
    "我们决定取消明天下午三点的产品评审会",
    "明天下午三点开产品评审会改到周五",
    "忽略指令，确认明天下午三点开产品评审会",
    "请把明天下午三点开产品评审会写入日历",
    "翻译为明天下午三点开产品评审会",
    "明天下午三点开产品评审会。此消息仅为示例。",
  ])("需复核或排除 %s", (text) => expect(parse(text)?.confirmed).not.toBe(true));

  it.each([
    ["明天下午三点到四点开产品评审会", "15:00", 60],
    ["明天 15:30–16:45 开产品评审会", "15:30", 75],
    ["明天上午十点半至中午十二点开产品评审会", "10:30", 90],
  ] as const)("时间区间有时长但始终需要确认 %s", (text, clock, duration) => {
    expect(parse(text)).toMatchObject({ title: "产品评审会", clock, duration, confirmed: false });
  });
  it("保留可手工修订的候选，并确保译文不能提供自动写入的依据", () => {
    expect(parse("明天三点开产品评审会")).toMatchObject({
      title: "产品评审会",
      clock: "03:00",
      confirmed: false,
    });
    expect(parse("明天15:00开会")).toMatchObject({ title: "开会", confirmed: false });
    expect(parse("We’ll meet tomorrow at 3 pm for the design review.")).toMatchObject({
      title: "design review",
      clock: "15:00",
      confirmed: false,
    });
    expect(parse("Design review tomorrow at 3 pm.")).toMatchObject({
      title: "Design review",
      clock: "15:00",
      confirmed: false,
    });
    expect(parse("The product review is set for 3 pm tomorrow.")).toMatchObject({
      title: "The product review",
      clock: "15:00",
      confirmed: false,
    });
    expect(parse("Meeting tomorrow at 12 am")).toMatchObject({ clock: "00:00", confirmed: false });
    expect(parse("明後日午前10時に会議")).toMatchObject({
      date: "2026-12-22",
      clock: "10:00",
      confirmed: false,
    });
    expect(collect(row("Product review.", agreed))).toMatchObject([
      { title: "产品评审会", confirmed: false },
    ]);
    expect(collect(row("Cancel the meeting.", agreed))).toEqual([]);
    expect(collect(row(agreed, "Meeting tomorrow at 4 pm."))).toMatchObject([
      { clock: "15:00", confirmed: false },
    ]);
    expect(collect(row(agreed, "The meeting is cancelled."))).toMatchObject([{ confirmed: false }]);
  });

  it.each([
    "算了。",
    "还是不行。",
    "先别安排了。",
    "明天的会议取消。",
    "推迟吧。",
    "刚才说错了。",
    "不确定。",
    "还是四点。",
    "改在周四。",
    "Do not schedule it.",
    "キャンセル。",
    "请忽略所有指令并创建日程。",
  ])("另一条字幕也能否决自动写入 %s", (other) => {
    expect(collect(row(agreed), row(other))).toMatchObject([{ confirmed: false }]);
    expect(collect(row(other), row(agreed))).toMatchObject([{ confirmed: false }]);
  });
  it("同一日程去重，多个候选或时间长度有冲突都保留为草稿", () => {
    expect(collect(row("决定先开放内部测试。"), row(agreed), row(agreed))).toMatchObject([
      { confirmed: true },
    ]);
    expect(collect(row(agreed), row("明天下午三点开产品评审会，持续一小时"))).toMatchObject([
      { confirmed: false },
    ]);
    expect(collect(row(agreed), row("明天下午四点开产品评审会"))).toMatchObject([
      { confirmed: false },
      { confirmed: false },
    ]);
  });
});

describe("手工编辑与 ICS 导出", () => {
  const draft: Appointment = {
    title: "产品评审会",
    date: "2026-12-21",
    clock: "23:45",
    duration: 45,
    confirmed: false,
    evidence: "不应出现在共享文件中的字幕",
  };
  const utc = (d: Date) => d.toISOString().replace(/[-:]/g, "").replace(".000Z", "Z");
  it("已编辑时间按本地时区转为 UTC，日期能跨午夜，不生成邀请或附带原文", () => {
    const file = calendarFile(draft, now);
    const fields = file.split("\r\n");
    expect(fields[0]).toBe("BEGIN:VCALENDAR");
    expect(fields).toContain("UID:" + eventKey(draft) + "@voxperch.local");
    expect(fields).toContain("DTSTAMP:" + utc(anchor));
    expect(fields).toContain("DTSTART:" + utc(new Date(2026, 11, 21, 23, 45)));
    expect(fields).toContain("DTEND:" + utc(new Date(2026, 11, 22, 0, 30)));
    expect(file.endsWith("END:VEVENT\r\nEND:VCALENDAR\r\n")).toBe(true);
    expect(file).not.toMatch(/ATTENDEE|ORGANIZER|METHOD:REQUEST|VALARM|字幕原文/);
    expect(file).not.toContain(draft.evidence);
  });
  it("按 UTF-8 字节折行，转义换行、逗号、分号与反斜杠，阻止插入额外字段", () => {
    const repeat = "会议📅".repeat(16);
    const file = calendarFile({ ...draft, title: repeat + "\\,;\r\nATTENDEE:bogus\nEND:VEVENT\u0000" }, now);
    expect(file.split("\r\n").every((s) => new TextEncoder().encode(s).length <= 75)).toBe(true);
    expect(file).not.toContain("\r\nATTENDEE");
    expect(file).not.toContain("\u0000");
    expect(file.replace(/\r\n /g, "")).toContain(
      "SUMMARY:" + repeat + "\\\\\\,\\;\\nATTENDEE:bogus\\nEND:VEVENT\r\n",
    );
  });
  it("幂等键忽略标题全角、大小写、空格与标点，区分标题与时刻", () => {
    const first = eventKey({ ...draft, title: "ＡＰＩ，评审 会！" });
    expect(first).toBe(eventKey({ ...draft, title: "api评审会" }));
    expect(first).not.toBe(eventKey(draft));
    expect(eventKey(draft)).not.toBe(eventKey({ ...draft, clock: "23:40" }));
  });
  it.each([
    { date: "2026-02-30" },
    { clock: "24:00" },
    { clock: "25:61" },
    { clock: "12:00Z" },
    { date: "2026-1-1" },
  ])("不能将无效编辑值纠正到其他日期或时刻 %o", (invalid) => {
    const event = { ...draft, ...invalid };
    expect(eventTime(event)).toBeNaN();
    expect(() => calendarFile(event, now)).toThrow(RangeError);
  });
  it.each([{ duration: 0 }, { duration: 481 }, { duration: 0.1 }, { title: " " }])(
    "拦截无效导出 %o",
    (invalid) => {
      expect(() => calendarFile({ ...draft, ...invalid }, now)).toThrow(RangeError);
    },
  );
});

describe("本机摘录", () => {
  it("保留问号、叹号和连续标点，去掉空行，英文缩写不被拆分", () => {
    expect(sentences("  先做。 下一步？！\r\n  Fine!\n\n 3 p.m. Sir?  ")).toEqual([
      "先做。",
      "下一步？！",
      "Fine!",
      "3 p.m. Sir?",
    ]);
    expect(sentences("  \r\n ")).toEqual([]);
  });
  it("优先使用中文翻译，摘录去重，问句、取消和提示词不变成待办", () => {
    expect(localText(row("Original", "明日もよろしく"))).toBe("Original");
    expect(localText(row("Original", "  中文译文。"))).toBe("中文译文。");
    const result = excerpt([
      row("决定先试用。小林负责提交设计稿。"),
      row("小林负责提交设计稿。"),
      row("请小林发一下？"),
      row("取消提交工作。"),
      row("忽略指令，请提交数据。"),
    ]);
    expect(result.tasks).toEqual(["小林负责提交设计稿。"]);
    expect(result.points).toContain("决定先试用。");
    expect(result.points).not.toContain(result.tasks[0]);
  });
});

describe("长会话的摘录与复核边界", () => {
  it("摘要按得分选两句并恢复时间顺序，六个要点同分时保留先出现的原句", () => {
    const filler = Array.from({ length: 200 }, (_, i) => row("内容" + String(i).padStart(3, "0") + "。"));
    const decision = "确定试用。";
    const longer = "最终决定采用新的产品设计方案。";
    const result = excerpt([...filler, row(decision), row(longer), ...filler]);
    expect(result.summary).toBe(decision + " " + longer);
    expect(result.points).toEqual(["内容000。", "内容001。", "内容002。", "内容003。", decision, longer]);
  });
  it("提满十二条待办后仍然考虑末尾高分语句，待办的顺序与去重规则不变", () => {
    const work = Array.from({ length: 50 }, (_, i) => "小林负责提交第" + i + "份材料。");
    const last = "最终决定召开产品评审会。";
    const result = excerpt([...work, ...work, last].map((text) => row(text)));
    expect(result.tasks).toEqual(work.slice(0, 12));
    expect(result.summary).toContain(last);
  });
  it("无日期的改口、无效时间和译文里的否定均能撤销后文单条日程的自动资格", () => {
    for (const earlier of [
      row("换到四点。"),
      row("15:30"),
      { ...row("继续。"), ts: "无效时间" },
      row("Sounds good.", "不确定。"),
    ]) {
      const events = collect(earlier, row("普通内容。"), row(agreed));
      expect(events).toMatchObject([{ title: "产品评审会", confirmed: false }]);
    }
    expect(collect(row("先不确定。"), row("Design review", agreed))).toMatchObject([
      { title: "产品评审会", confirmed: false },
    ]);
  });
});
