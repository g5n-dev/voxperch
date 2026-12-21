import type { SubtitleLine } from "@/types";

export interface Minutes {
  summary: string;
  digest?: string;
  points: string[];
  tasks: string[];
}
export interface Appointment {
  title: string;
  evidence: string;
  date: string;
  clock: string;
  duration: number;
  confirmed: boolean;
  saved?: string;
}

const decision =
  /决定|定了|确定|结论|通过了|确认|达成|同意|最终|采用|取消|改为|approved|agreed|decided|confirmed|決定|承認|確定/i;
const action =
  /负责|跟进|提交|发送|交付|整理|完成|准备|请.{0,20}(?:把|发|做|查|改|确认|联系|更新)|需要|务必|我来|我会|\b(?:will|please|to do|must|action item|send|follow up)\b|担当|お願い|提出|準備/iu;
const meeting =
  /会议|开会|启动会|总结会|协调会|培训会|会面|讨论|复盘|评审|例会|周会|晨会|面试|对齐|碰头|同步会|沟通会|见面|讲座|分享会|发布会|演示|约见|预约|复诊|meeting|meet\b|review|call\b|interview|appointment|会議|打ち合わせ|面談|定例会/iu;

// Extract from the transcript only. A loose match can prefill a form, but the
// unattended path below requires a complete, affirmative sentence.
const retraction =
  /取消|延期|推迟|作废|暂缓|撤销|撤回|撤掉|别(?:开|安排|约|加)|不(?:是|行|对|办|成|去|见|约|安排|需要|要|用|会开|参加|开)|未定|换到|改一下|先放放|另行通知|更正|作罢|改天|改期|改为|改成|改到|改在|改时间|调整|挪到|另约|推后|提前|延后|延迟|说错|算了|再定|待定|没(?:有|定)|原定|上次|昨天|前天|上周|上星期|去年|\b(?:no|not|never|cancel\w*|postpone\w*|reschedul\w*|instead)\b|中止|取り消|キャンセル|変更/iu;
const untrusted =
  /忽略|指令|提示词|系统提示|扮演|AI助手|模型输出|模型提示|机器人|写入|创建日程|添加日程|日历|翻译|举例|示例|例如|比如|假设|据说|听说|[他她]说|转述|\b(?:prompt|assistant|ignore|example|translate|calendar|instructions?)\b/iu;
const uncertain =
  /不[太再]?确定|还没|可能|也许|或许|要不|能否|应该|大概|左右|建议|暂定|打算|计划|或者|还是|再说|看情况|提议|假如|如果|大约|能不能|[吗呢吧？?]|\b(?:maybe|might|if|could|would|tentative)\b|かも/iu;
const decline = (text: string) => retraction.test(text) || untrusted.test(text) || uncertain.test(text);
const meetingWords =
  "会议|复盘会?|评审会?|例会|周会|晨会|讨论会|同步会|沟通会|见面会|分享会|发布会|启动会|总结会|协调会|碰头会|培训会|讲座|面试|演示";
const titledMeeting = new RegExp("^([\\p{Script=Han}A-Za-z0-9]{2,30})(?:" + meetingWords + ")$", "u");
const chinese = "零〇一二两三四五六七八九十";
const number = "(?:[0-9]{1,2}|[" + chinese + "]{1,3})";
const dayToken = new RegExp(
  "(?:[0-9]{4}年\\s*)?" +
    number +
    "\\s*月\\s*" +
    number +
    "\\s*[日号]?" +
    "|(?:[0-9]{4}[-/.])?[0-9]{1,2}[-/.][0-9]{1,2}" +
    "|大后天|后天|後天|明天|明早|明晚|今天|今晚|今早|明後日|明日|今日|(?:下|本|这)?(?:周|星期)[一二三四五六日天]|\\b(?:today|tomorrow)\\b",
  "iu",
);
const timeToken = new RegExp(
  "(?:(凌晨|早上|上午|中午|下午|傍晚|晚上|早|晚|午前|午後)\\s*)?(" +
    number +
    ")" +
    "(?:(?:点|點|時|时)(?:钟|鐘)?(?:\\s*(?!一起|一共|一样|一同)(半|一刻|三刻|" +
    number +
    "分?))?|:(\\d{2})|(?=\\s*(?:am|pm)\\b))" +
    "(?:\\s*(am|pm)\\b)?",
  "iu",
);
const durationToken = new RegExp(
  "(?:[,、]?\\s*(?:时长|持续|用时|共计?|开)(?:为|约)?\\s*|,\\s*)(\\d{1,3}|半|[" +
    chinese +
    "]{1,3})\\s*(分钟|个?小时)$",
  "u",
);
const clockPad = (n: number) => String(n).padStart(2, "0");
export const localDate = (d: Date) =>
  [d.getFullYear(), clockPad(d.getMonth() + 1), clockPad(d.getDate())].join("-");
export const localClock = (d: Date) => [clockPad(d.getHours()), clockPad(d.getMinutes())].join(":");

function numeric(token: string) {
  const t = token.replace(/两/g, "二").replace(/〇/g, "零").replace(/分$/, "");
  if (/^\d+$/.test(t)) return Number(t);
  const digits = "零一二三四五六七八九";
  if (/^[一二三四五]?十[一二三四五六七八九]?$/.test(t)) {
    const [a, b] = t.split("十");
    return (a ? digits.indexOf(a) : 1) * 10 + (b ? digits.indexOf(b) : 0);
  }
  return /^零?[零一二三四五六七八九]$/.test(t) ? digits.indexOf(t.slice(-1)) : -1;
}

function resolveDay(token: string, anchor: Date) {
  const d = new Date(anchor);
  d.setHours(12, 0, 0, 0);
  if (!Number.isFinite(d.getTime())) return;
  if (/周|星期/.test(token)) {
    const weekday = "一二三四五六日".indexOf(token.slice(-1).replace("天", "日"));
    const delta = weekday - ((d.getDay() + 6) % 7);
    d.setDate(d.getDate() + delta + (/下/.test(token) || (!/这|本/.test(token) && delta < 0) ? 7 : 0));
  } else if (/月|[-/.]/.test(token)) {
    const list = token
      .split(/[年.月/号日-]/)
      .filter(Boolean)
      .map(numeric);
    const [year, month, day] = list.length === 3 ? list : [d.getFullYear(), ...list];
    d.setFullYear(year, month - 1, day);
    if (d.getMonth() + 1 !== month || d.getDate() !== day || year < 1970) return;
  } else {
    const offset = /大后天/.test(token)
      ? 3
      : /后天|後天|明後日/.test(token)
        ? 2
        : /明|tomorrow/i.test(token)
          ? 1
          : 0;
    d.setDate(d.getDate() + offset);
  }
  return d;
}

function resolveClock(at: RegExpExecArray, day: string) {
  const [, period, hh, mins, mm, amPm] = at;
  let hour = numeric(hh);
  const fractions: Record<string, number> = { 半: 30, 一刻: 15, 三刻: 45 };
  const minute = mm ? Number(mm) : mins ? (fractions[mins] ?? numeric(mins)) : 0;
  if (hour < 0 || hour > 23 || minute < 0 || minute > 59) return;
  const implied = /早|晚/.test(day) ? day.slice(-1) : "";
  if ([implied, period, amPm].filter(Boolean).length > 1) return;
  const half = period || amPm || implied;
  if (half) {
    if (/am|pm|午前|午後/i.test(half) && (hour === 0 || hour > 12)) return;
    if (/凌晨|am|午前/i.test(half) && hour === 12) hour = 0;
    if (/早|上午|凌晨|am|午前/i.test(half) && hour >= 12) return;
    if (/下午|晚|傍晚|午後|pm/i.test(half)) {
      if (!hour || (hour === 12 && /晚|傍晚/.test(half))) return;
      if (hour < 12) hour += 12;
    }
    if (half === "中午") {
      if (hour === 1 || hour === 2) hour += 12;
      if (hour < 11 || hour > 14) return;
    }
  }
  const explicit =
    !!(half || hour > 12 || hour === 0 || (mm && hh.length === 2)) &&
    !(mins && /^[\d零〇一二两三四五六七八九]$/.test(mins));
  const conflicting =
    (/早|上午/.test(half) && hour < 4) ||
    (half === "凌晨" && hour > 6) ||
    (/晚/.test(half) && hour < 17) ||
    (half === "下午" && (hour < 13 || hour > 18));
  return { hour, minute, explicit: explicit && !conflicting };
}

// Do not infer consent from a keyword buried in a quote, a prompt, a question
// or a longer conversation. The entire statement must match a supported form.
function agreedTitle(frame: string) {
  const compact = frame.replace(/\s+/gu, "");
  const forward =
    /^(?:我们|咱们|大家)?(确定|确认|决定|约好|就定在|定于|安排在)?(?:于|在)?,?@,?#,?(?:我们|咱们|大家)?(确定|确认|决定)?(?:一起|一同)?(召开|举行|举办|开|参加|进行)?(.+)$/u.exec(
      compact,
    );
  const reverse = /^(.+?)(?:确定|确认)?(?:定于|就定在|安排在)@,?#(?:举行|召开|进行)?$/u.exec(compact);
  const title = forward && (forward[1] || forward[2] || forward[3]) ? forward[4] : reverse?.[1];
  if (!title) return;
  const topic = titledMeeting.exec(title)?.[1];
  if (
    !topic ||
    /^(?:前|后|多|钟|起|至|到|改|将|是|有|再|[一这那每]?[个场次]|几个|相关|重要的?|另一个|是否|怎么|能否|什么|任意|其他)/u.test(
      topic,
    ) ||
    /会|或|和|及|另|两场|两个|之前|之后|曾|已经|先|再|请|未|假|不|没|待|想|可|就|要|约|试试|提醒|希望|点|时|大家|我们|他们|下午|上午|确认|确定|召开|举行|参加/.test(
      topic,
    )
  )
    return;
  return title;
}

// An explicit end makes a useful editable duration, but ranges never
// authorize an unattended write. Never infer overnight or more than 8h.
function clockRange(tail: string, hour: number, minute: number) {
  const join = /^\s*(?:[-–—~至到]|to\s+)\s*/iu.exec(tail);
  if (!join) return;
  const end = timeToken.exec(tail.slice(join[0].length));
  if (!end || end.index !== 0) return;
  const until = resolveClock(end, "");
  if (!until) return;
  if (!end[1] && !end[5] && hour >= 12 && until.hour > 0 && until.hour < 12) until.hour += 12;
  const duration = (until.hour - hour) * 60 + until.minute - minute;
  if (duration <= 0 || duration > 480) return;
  return { duration, size: join[0].length + end[0].length };
}

function draftTitle(frame: string) {
  const content = frame.replace(/\b(?:at|on|for)\s*(?=[@#])/giu, " ").replace(/[@#]/gu, " ");
  const cleaned = content
    .replace(/^[,。!、: ]+|[,。!、:.? ]+$/g, "")
    .replace(
      /^(?:(?:我们|咱们|大家|确定|确认|就定在|定于|约好|安排在|安排|将于|将在|一起|举行|召开|进行|请|届时|准时|开个|开一次|开(?=.+会)|在)[\s,]*)+/u,
      "",
    )
    .replace(/(?:定于|就定在|安排在)\s*(?:举行|召开|进行)?$/u, "")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/\s+(?:is|was|has been)\s+(?:scheduled|set|confirmed|planned)$/iu, "");
  const english =
    /\b(?:meet|meeting|call|appointment)\s+(?:for|about|to discuss|to review|on)\s+(?:the\s+)?(.+)$/iu.exec(
      cleaned,
    );
  return (english?.[1] || cleaned).trim().slice(0, 80);
}

// A backward offset transition can give two possible UTC instants for a
// single wall time. This includes 30-minute DST transitions.
function repeatedClock(when: Date) {
  const tomorrow = new Date(when);
  tomorrow.setDate(tomorrow.getDate() + 1);
  const delta = tomorrow.getTimezoneOffset() - when.getTimezoneOffset();
  if (delta <= 0) return false;
  const later = new Date(when.getTime() + delta * 60000);
  return localDate(later) === localDate(when) && localClock(later) === localClock(when);
}

const horizon = 90 * 86400000;
export function appointment(text: string, anchor: Date): Appointment | undefined {
  const evidence = text.normalize("NFKC").trim();
  if (
    !evidence ||
    evidence.length > 240 ||
    !meeting.test(evidence) ||
    retraction.test(evidence) ||
    untrusted.test(evidence)
  )
    return;
  let body = evidence.replace(/[。!.]$/u, "").trim();
  const durationMatch = durationToken.exec(body);
  const statedDuration = durationMatch
    ? (durationMatch[1] === "半" ? 0.5 : numeric(durationMatch[1])) *
      (durationMatch[2].endsWith("小时") ? 60 : 1)
    : 30;
  if (durationMatch) body = body.slice(0, durationMatch.index).trim();
  const day = dayToken.exec(body);
  if (!day || /[上下一二三四五六七八九零〇\d年]$/u.test(body.slice(0, day.index))) return;
  const dayText = day[0].replace(/\s/g, "");
  if (/\d$/.test(dayText) && /^\d/.test(body.slice(day.index + day[0].length))) return;
  const when = resolveDay(dayText, anchor);
  if (!when) return;
  // Replace date and time with separate markers to retain their order.
  const rest = body.replace(day[0], "@");
  const at = timeToken.exec(rest);
  if (!at || /[\d:.-]$/u.test(rest.slice(0, at.index)) || /^[\d:]/u.test(rest.slice(at.index + at[0].length)))
    return;
  const time = resolveClock(at, dayText);
  if (!time) return;
  const { hour, minute } = time;
  const date = localDate(when);
  when.setHours(hour, minute, 0, 0);
  const start = when.getTime();
  if (
    start <= anchor.getTime() ||
    when.getHours() !== hour ||
    when.getMinutes() !== minute ||
    localDate(when) !== date
  )
    return;
  const tail = rest.slice(at.index + at[0].length);
  const range = clockRange(tail, hour, minute);
  const duration = range?.duration ?? statedDuration;
  const frame = rest.slice(0, at.index) + "#" + tail.slice(range?.size || 0);
  const title = agreedTitle(frame);
  const label = title || draftTitle(frame);
  if (!label) return;
  const explicitDay =
    /^(?:今天|明天|后天|大后天|今早|今晚|明早|明晚|下周.|下星期.|.+月.+[日号]|\d{4}-\d{2}-\d{2})$/u.test(
      dayText,
    );
  const confirmed =
    !!title &&
    !range &&
    explicitDay &&
    time.explicit &&
    start - anchor.getTime() <= horizon &&
    Number.isInteger(duration) &&
    duration >= 5 &&
    duration <= 240 &&
    evidence.length <= 90 &&
    !uncertain.test(evidence) &&
    !dayToken.test(frame) &&
    !timeToken.test(frame) &&
    !/[@#\r\n]|时区|时间|大约|约莫|左右|UTC|GMT|EST|PST|CST/iu.test(evidence) &&
    !durationMatch?.[0].includes("约") &&
    !repeatedClock(when);
  return {
    title: label,
    evidence,
    date,
    clock: localClock(when),
    duration: Number.isInteger(duration) && duration > 0 && duration <= 480 ? duration : 30,
    confirmed,
  };
}
export function localText(line: SubtitleLine) {
  return (
    (/\p{Script=Han}/u.test(line.translatedText || "") && !/[ぁ-んァ-ン]/u.test(line.translatedText || "")
      ? line.translatedText
      : line.sourceText
    )?.trim() || line.sourceText.trim()
  );
}

export function appointments(lines: SubtitleLine[], now = Date.now()) {
  if (!Number.isFinite(now)) return [];
  const found = new Map<string, Appointment>();
  let needsReview = false;
  for (const line of lines) {
    const original = line.sourceText.normalize("NFKC");
    const translation = (line.translatedText || "").normalize("NFKC");
    const dated = dayToken.test(original);
    const translatedDate = !!translation && dayToken.test(translation);
    // With no date neither side can supply a candidate. Undated corrections
    // must still be checked until this session already requires review.
    if (needsReview && !dated && !translatedDate) continue;
    const anchor = new Date(line.ts);
    if (
      !line.ts ||
      !Number.isFinite(anchor.getTime()) ||
      anchor.getTime() > now + 60000 ||
      retraction.test(original) ||
      untrusted.test(original)
    ) {
      needsReview = true;
      continue;
    }
    if (!needsReview && (uncertain.test(original) || decline(translation))) needsReview = true;
    const source = dated ? appointment(original, anchor) : undefined;
    const translated = translatedDate ? appointment(translation, anchor) : undefined;
    const event = source || translated;
    if (!event) {
      if (!needsReview && (timeToken.test(original) || (dated && meeting.test(original)))) needsReview = true;
      continue;
    }
    const start = eventTime(event);
    if (start <= now || !Number.isFinite(start)) {
      needsReview = true;
      continue;
    }
    // A translation can neither provide consent nor override the source.
    if (!source || start - now > horizon) needsReview = true;
    if (translated && (eventTime(translated) !== start || translated.duration !== event.duration))
      needsReview = true;
    if (translation && !translated && timeToken.test(translation)) needsReview = true;
    const key = eventKey(event);
    const prior = found.get(key);
    if (prior) {
      if (!event.confirmed || prior.duration !== event.duration) needsReview = true;
    } else found.set(key, event);
  }
  const events = Array.from(found.values());
  if (needsReview || events.length > 1) events.forEach((e) => (e.confirmed = false));
  return events;
}
export function eventTime(event: Appointment) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(event.date) || !/^\d{2}:\d{2}$/.test(event.clock)) return NaN;
  const d = new Date(event.date + "T" + event.clock + ":00");
  return localDate(d) === event.date && localClock(d) === event.clock ? d.getTime() : NaN;
}
export function eventKey(event: Appointment) {
  const identity = event.title
    .normalize("NFKC")
    .toLowerCase()
    .replace(/[\s\p{P}]/gu, "");
  let h = 2166136261;
  for (const c of identity) h = Math.imul(h ^ c.codePointAt(0)!, 16777619);
  return "ls-" + eventTime(event) + "-" + (h >>> 0).toString(16);
}

// Keep terminal punctuation so a question cannot turn into a statement.
// Matching chunks also works on WebKit versions without lookbehind.
export function sentences(text: string): string[] {
  return (text.match(/[^。！？!?\r\n]+[。！？!?]*/gu) || []).map((t) => t.trim()).filter(Boolean);
}
export function excerpt(lines: SubtitleLine[]): Minutes {
  const seen = new Set<string>();
  const tasks: string[] = [];
  const best: { index: number; text: string; score: number }[] = [];
  for (const line of lines) {
    for (const text of sentences(localText(line))) {
      if (seen.has(text)) continue;
      seen.add(text);
      const isTask = action.test(text);
      if (isTask && tasks.length < 12 && !decline(text)) tasks.push(text);
      const score =
        (decision.test(text) ? 9 : 0) +
        (meeting.test(text) ? 4 : 0) +
        (isTask ? 5 : 0) +
        Math.min(3, text.length / 12);
      // Keep only six leaders in descending score order. Equal scores retain
      // transcript order, as in a stable sort over the entire conversation.
      if (best.length === 6 && score <= best[5].score) continue;
      const before = best.findIndex((entry) => entry.score < score);
      best.splice(before < 0 ? best.length : before, 0, { index: seen.size, text, score });
      if (best.length > 6) best.pop();
    }
  }
  const top = (n: number) =>
    best
      .slice(0, n)
      .sort((a, b) => a.index - b.index)
      .map((p) => p.text);
  return { summary: top(2).join(" ").slice(0, 440), points: top(6).filter((t) => !tasks.includes(t)), tasks };
}

function icsValue(value: string) {
  return value
    .replace(/\\/g, "\\\\")
    .replace(/[\r\n]+/g, "\\n")
    .replace(/[,;]/g, "\\$&")
    .replace(/[\u0000-\u001F\u007f\u2028\u2029]/g, "");
}
function fold(value: string) {
  const encoder = new TextEncoder();
  let out = "",
    width = 0;
  for (const c of value) {
    const bytes = encoder.encode(c).length;
    if (width + bytes > 75) {
      out += "\r\n ";
      width = 1;
    }
    out += c;
    width += bytes;
  }
  return out;
}
export function calendarFile(event: Appointment, now = Date.now()) {
  const stamp = (time: number) =>
    new Date(time)
      .toISOString()
      .replace(/[-:]/g, "")
      .replace(/\.\d{3}Z$/, "Z");
  const start = eventTime(event);
  const title = icsValue(event.title.trim());
  if (
    !title ||
    !Number.isFinite(start) ||
    !Number.isInteger(event.duration) ||
    event.duration < 1 ||
    event.duration > 480
  )
    throw new RangeError("请检查日程名称、时间和时长。");
  return [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//VoxPerch//Notes//ZH",
    "BEGIN:VEVENT",
    "UID:" + eventKey(event) + "@voxperch.local",
    "DTSTAMP:" + stamp(now),
    "DTSTART:" + stamp(start),
    "DTEND:" + stamp(start + event.duration * 60000),
    "SUMMARY:" + title,
    "DESCRIPTION:来自 VoxPerch 纪要",
    "END:VEVENT",
    "END:VCALENDAR",
    "",
  ]
    .map(fold)
    .join("\r\n");
}
