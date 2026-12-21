/** Offsets always refer to the unmodified UTF-16 subtitle, end exclusive. */
type Candidate = { start: number; end: number; score: number };
type Add = (start: number, value: string, score: number) => void;

// Replace in place, including both code units of any surrogate pair in a URL.
// The sentinel also stops a quote or a phrase from accidentally spanning a link.
const link =
  /\b(?:(?:[a-z]{2,12}:\/\/|www\.)|(?:[\w.+-]{1,64}@)?(?:[\w-]{1,63}\.){1,6}(?:com|org|net|edu|gov|io|ai|dev|app|cn|jp|uk|co|de|fr|me|info)\b)[^\s，。！？、；「」《》“”"<>]*/gi;
const year = String.raw`(?:[12]\d{3}|[一二][〇零一二三四五六七八九]{3})`;
const month = String.raw`(?:1[0-2]|0?[1-9]|十[一二]?|[一二三四五六七八九])`;
const day = String.raw`(?:3[01]|[12]\d|0?[1-9]|三十一?|二?十[一二三四五六七八九]?|[一二三四五六七八九])`;
const hour = String.raw`(?:2[0-3]|[01]?\d|二十[一二三]?|十[一二三四五六七八九]?|[零〇一二两兩三四五六七八九])`;
const minute = String.raw`(?:[0-5]?\d|[二三四五]?十[一二三四五六七八九]?|[零〇]?[一二三四五六七八九])`;
const clock =
  String.raw`(?:凌晨|早上|上午|中午|下午|傍晚|晚上|午前|午後)?[ \t]{0,2}` +
  String.raw`(?:${hour}[ \t]?(?:[点點时時](?:钟|鐘|半|[一三]刻|[ \t]?${minute}分)?` +
  String.raw`|:[0-5]\d(?::[0-5]\d)?(?: ?[ap]m\b)?)|(?:1[0-2]|0?[1-9]) ?[ap]m\b)`;
const date = [
  `(?:${year} ?年 ?)?${month} ?月 ?${day} ?[日号號]`,
  `${year} ?年`,
  String.raw`[12]\d{3}[-/.](?:1[0-2]|0?[1-9])[-/.](?:3[01]|[12]\d|0?[1-9])`,
  "(?:下下?|本|这|這)?(?:周|週|星期|礼拜|禮拜)[一二三四五六日天]|[月火水木金土日]曜日",
  `(?:今天|明天|后天|後天|今晚|明晚|明早|今日|明日|明後日)(?=${clock})`,
].join("|");
const calendar = new RegExp(`(?:${date})(?:${clock})?|${clock}`, "giu");
const englishDate =
  /\b(?:(?:january|february|march|april|may|june|july|august|september|october|november|december) (?:3[01]|[12]\d|0?[1-9])(?:st|nd|rd|th)?(?:,? [12]\d{3})?|(?:mon|tues|wednes|thurs|fri|satur|sun)day)\b/gi;

const decimal = String.raw`(?:\d{1,3}(?:,\d{3}){1,4}|\d{1,12})(?:\.\d{1,6})?`;
const amount = `(?:${decimal}|[零〇一二两兩三四五六七八九十百千万萬亿億]{1,10}(?:[点點][零一二三四五六七八九]{1,5})?)`;
const scale = "(?:[千百]?[万萬亿億]|million|billion|thousand)";
const money =
  "(?:人民币|人民幣|美元|美金|欧元|歐元|日元|日圓|港币|港幣|英镑|英鎊|元|円|USD|EUR|CNY|JPY|RMB|dollars?|euros?)";
const unit =
  "(?:%|个百分点|個百分點|毫秒|秒钟?|分鐘|分钟|分間|[个個]?小[时時]|時間|星期|[个個]月|公里|千米|厘米|毫米|公尺|米|公斤|千克|毫升|千瓦|摄氏度|℃|°C|名|人|台|件|份|次|项|項|家|km/h|[kmg]hz|[kmgt]b(?:ps)?|cm|mm|kg|ml|ms|fps|hours?|minutes?|seconds?|days?|people|users?|percent|k?m)";
const quantities = new RegExp(
  [
    `(?:[¥￥$€£]|USD|EUR|RMB|CNY|JPY|人民币|人民幣) ?[+-]?${decimal}(?: ?${scale})?(?: ?${money})?`,
    `百分之 ?${amount}`,
    `[+-]?${amount} ?(?:${scale} ?)?(?:${money}|${unit})`,
    `${decimal} ?${scale}`,
  ].join("|"),
  "giu",
);

function numbers(text: string, add: Add) {
  for (const match of text.matchAll(calendar)) {
    const value = match[0].trimStart();
    const at = match.index + match[0].length - value.length;
    const before = text.slice(Math.max(0, at - 2), at);
    const after = text.slice(at + value.length, at + value.length + 3);
    if (/^\d/.test(value) && (/[a-z\d_]$|\d[.:/,-]$/i.test(before) || /^\d/.test(after))) continue;
    if (
      /^[一1][点點时時]$/.test(value) ||
      (/[点點]$/.test(value) && /^[零一二三四五六七八九\d儿兒多水建原问个個需很意要注]/.test(after))
    )
      continue;
    if ((/日$/.test(value) && /^本/.test(after)) || (/[时時]$/.test(value) && /^[间間]/.test(after)))
      continue;
    if (before.endsWith("第") || before.endsWith("分之")) continue;
    add(at, value, /[点點时時:]|[ap]m$/i.test(value) ? 84 : 80);
  }
  for (const match of text.matchAll(englishDate)) add(match.index, match[0], 80);
  for (const match of text.matchAll(quantities)) {
    const value = match[0];
    const after = text.slice(match.index + value.length, match.index + value.length + 2);
    const before = text.slice(Math.max(0, match.index - 2), match.index);
    if (/周$|週$|星期$/.test(before) && /^[一二三四五六日]/.test(value)) continue;
    if (/^[\d+-]/.test(value) && /[a-z\d_]$|\d[.,:]$/i.test(before)) continue;
    if (/[a-z\d]$/i.test(value) && /^[a-z\d_]/i.test(after)) continue;
    if (before.endsWith("第") || /^[一二两兩三四五六七八九][人台件份次名家项項]$|^[千万萬亿億]/.test(value))
      continue;
    if (
      /人[民工事类類]|家[庭人]|名[字称稱]|台[灣湾上]|元[素件]|米[饭飯粉]|次[要数數]|秒[杀殺]/.test(
        value.slice(-1) + after[0],
      )
    )
      continue;
    add(
      match.index,
      value,
      /[%¥￥$€£元円币幣]|百分|USD|EUR|CNY|JPY|RMB|dollar|euro|percent/i.test(value) ? 83 : 72,
    );
  }
}

const pronoun =
  /^(?:[我你您他她它咱]们?|大家|自己|这个|这边|那个|什么|怎么|这样|那样|今天|明天|现在|这里|那里|好的|可以|没有|真的|yes|no|you|we|they|this|that|it)$/i;
const quoted =
  /《[^《》\0\n]{2,16}》|「[^「」\0\n]{2,12}」|『[^『』\0\n]{2,12}』|“[^“”\0\n]{2,12}”|"[^"\0\n]{2,16}"/gu;
const focus =
  /(?:重点是|重點是|关键是|關鍵是|核心是|主题是|關鍵詞|关键词|务必记住|ポイントは)[：: ]{0,2}(\p{Script=Han}{2,8})(?=$|[，,。.!！？?、\s；;])/gu;

function topics(text: string, add: Add) {
  for (const hit of text.matchAll(quoted)) {
    const value = hit[0].slice(1, -1);
    if (value.trim() !== value || /[，,。.!！？?、]/.test(value) || pronoun.test(value)) continue;
    if (!"《『".includes(hit[0][0]) && /^(?:我|你|他|她|这|那|大家)|[吧吗呢啊呀了]$/.test(value)) continue;
    add(hit.index + 1, value, 87);
  }
  for (const hit of text.matchAll(focus)) {
    const value = hit[1];
    if (
      pronoun.test(value) ||
      /[我你您他她它们咱了的吧吗呢啊呀在要得]|^(?:这|那|是|不|还|能|会|有|大家|什么|怎么)/.test(value)
    )
      continue;
    add(hit.index + hit[0].length - value.length, value, 88);
  }
}

// Require both a plausible name and explicit cues. Avoid treating every
// 2–3 character segment (or every sentence-initial capital) as a name.
const surname =
  "[赵钱孙李周吴郑王冯陈褚卫蒋沈韩杨朱秦许何吕张孔曹金严魏陶姜谢邹苏潘范彭马胡郭刘黄罗徐林梁宋唐高邓田叶程蔡肖方杜钟汪白龙段雷侯顾趙錢孫吳鄭陳韓楊許張謝蘇馬劉黃羅葉]";
const person = new RegExp(
  String.raw`(?:^|[\s，。！？、,：:]|请|由|邀请|欢迎|记者|主持人|交给|交給|谢谢|感谢|请问|和)` +
    String.raw`(${surname}\p{Script=Han}{1,2}?|[小老]${surname})` +
    String.raw`(?=(和|与|先生|女士|教授|老师|博士|同学|经理|主任|负责|負責|说|說|表示|认为|指出|[在将將会會去到])|[\s，。、！？,：:]|$)`,
  "gu",
);
const meeting =
  /(?:召开|舉行|举行|开|举办|参加|出席)(\p{Script=Han}{2,5}?(?:会议|评审会|发布会|启动会|研讨会|分享会|总结会|例会|面试|讲座))/gu;
const institution =
  /(?:^|[\s，。！？、,：:]|在|于|到|从|由|去|赴|往|和|与|的|访问|参观|来自|加入|就读|去了|抵达)((?!访问|参观|加入|就读|抵达)(?:(?![我你您他们她它这那是的了有在从去到和将会向与往])\p{Script=Han}){2,6}?(?:大学|大學|学院|學院|研究院|科学院|研究所|实验室|有限公司|集团|集團|银行|銀行|医院|醫院|图书馆|博物馆|博物館|国际机场|空港|省|市|県))/gu;
const destination =
  /(?:前往|飞往|到达|抵达|来自|出发去|回到|迁往|去了|搬到)(\p{Script=Han}{2,4}?)(?=$|[\s，。！？、,：:]|出差|旅行|开会|工作|参加|旅游|[与和]|的)/gu;

function easternNames(text: string, add: Add) {
  for (const [pattern, score] of [
    [person, 85],
    [institution, 84],
    [destination, 76],
    [meeting, 81],
  ] as const) {
    for (const hit of text.matchAll(pattern)) {
      const value = hit[1];
      if (
        pronoun.test(value) ||
        /[我你您他们她它这那是的一了有在从去到和将]|^.{0,2}个|^(?:今天|明天|现在|大家|自己|所有|什么|很多|哪个|这个|城市|市场|欢迎|记者|前往|图书馆|博物馆|办公室|学校|家里|那里)/u.test(
          value,
        )
      )
        continue;
      const end = hit.index + hit[0].length;
      // A bare name needs a title or reporting verb, unless introduced explicitly.
      if (pattern === person && !hit[2] && hit[0].length - value.length <= 1) continue;
      if (
        (pattern === person && /^.(?:老师|教授|博士|先生|女士)$/.test(value)) ||
        (pattern === person &&
          /^(?:周[一二三四五六日末]|高[兴中速]|许多|马[上路]|白[天色]|黄[金色]|田野|林间|时间|银行|张开|陈述|金[额天])/.test(
            value,
          )) ||
        (/[省市]$/.test(value) && text[end] === "场")
      )
        continue;
      add(end - value.length, value, score);
    }
  }
}

const stopWord =
  /^(?:I|It|He|She|You|We|They|My|Your|Our|Their|Where|What|Why|How|When|Which|Who|There|Here|That|This|These|Those|The|And|But|Or|An|To|In|On|At|From|For|By|After|Before|As|If|So|Today|Tomorrow|Yesterday|Good|Morning|Evening|Hello|Hi|Welcome|Happy|Next|Last|Now|Then|Yes|No|Just|Please|See|Meet|Visit|Thanks|Thank|All|Ok|Not|Is|Are|Was|Will|Can|May|AM|PM|USD|EUR|CNY|RMB|JPY|[kmgt]b(?:ps)?|[kmg]hz|km|kg|cm|mm|ml|ms|fps)$/i;
function westernNames(text: string, add: Add) {
  for (const hit of text.matchAll(/\b(?:[A-Z]{2,8}(?:-?\d{1,3})?|[a-zA-Z]{1,12}[A-Z][a-zA-Z]{1,12})\b/g)) {
    const value = hit[0];
    if (!stopWord.test(value) && !/^[A-Z]{9,}$/.test(value))
      add(hit.index, value, /[a-z]/.test(value) ? 82 : 77);
  }
  for (const hit of text.matchAll(/\b[A-Z][a-z]{1,14}(?: [A-Z][a-z]{1,14}){0,2}\b/g)) {
    const words = hit[0].split(" ");
    while (words.length && stopWord.test(words[0])) words.shift();
    if (!words.length || words.some((word) => stopWord.test(word))) continue;
    const value = words.join(" ");
    const at = hit.index + hit[0].length - value.length;
    if (
      words.length > 1 ||
      /(?:\b(?:in|to|from|near|at|visited|by|Mr\.|Dr\.) |在|由|从|去|到|来自)$/.test(
        text.slice(Math.max(0, at - 9), at),
      )
    )
      add(at, value, words.length > 1 ? 82 : 70);
  }
}

/** Return short, overlapping candidates. The renderer decides which ones to emphasize. */
export function keywordCandidates(text: string): Candidate[] {
  const safe =
    text.includes(".") || text.includes("://") ? text.replace(link, (s) => "\0".repeat(s.length)) : text;
  const out: Candidate[] = [];
  const add: Add = (start, value, score) => {
    if (value.length < 2 || value.length > 30 || !/[\p{L}\d]/u.test(value)) return;
    out.push({ start, end: start + value.length, score });
  };
  numbers(safe, add);
  topics(safe, add);
  if (/\p{Script=Han}/u.test(safe)) easternNames(safe, add);
  if (/[A-Z]/.test(safe)) westernNames(safe, add);
  return out;
}
