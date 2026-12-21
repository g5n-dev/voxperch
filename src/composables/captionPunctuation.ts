// Display-only fallback for recognizers without usable word timings. Keep
// numerals, names and the underlying transcript intact. Never cut every N words.
const boundary =
  /[，。；！？、：…,.!?:;\n]|与此同时|同一时间|换句话说|也就是说|另一方面|接下来|紧接着|从那以后|而现在|而現在|现在却|然而|但是|可是|随后|因此|所以|于是|不过|另外|比如说|也就是|事实上|实际上|導致|导致|然後|然后|不過|接下來|實際上|於是|同時|反而|以前|过去|過去/g;
const end = /[，。；！？、：…,.!?:;\n]/;
const strong = /^(?:另一方面|与此同时|然而|实际上|事實上|事实上|接下来|接下來|同一时间)$/;
const han = /\p{Script=Han}/u;

export function punctuate(text: string, final: boolean): string {
  if (text.length < 2 || !han.test(text)) return text;
  // System results can contain spaces before full-width punctuation.
  text = text.replace(/[ \t\u3000]+(?=[，。！？、；：])/g, "");
  let result = "",
    from = 0,
    clause = 0;
  if (text.length >= 14) {
    for (const match of text.matchAll(boundary)) {
      const at = match.index!;
      const token = match[0];
      if (end.test(token)) {
        clause = at + 1;
        continue;
      }
      if (at - clause < 7 || !han.test(text[at - 1]) || !han.test(text[at + token.length] || "")) continue;
      const prefix = text.slice(clause, at);
      if (
        /[的与與和或把将將向因从從在是由也被让讓为為]$/.test(prefix) ||
        /(?:很久|不久|之前|多年|小时|分钟|个月|星期|年代|當時|[零一二三四五六七八九十百千萬万\d][年月日天周秒])$/.test(
          prefix,
        )
      )
        continue;
      const temporal = /^(?:以前|过去|過去)$/.test(token);
      if (temporal && !/[了呢吗嗎]$/.test(prefix)) continue;
      const stop = temporal || (strong.test(token) && at - clause >= 13) || /[了呢]$/.test(prefix);
      result += text.slice(from, at) + (/[吗嗎]$/.test(prefix) ? "？" : stop ? "。" : "，");
      from = clause = at;
    }
  }
  result += text.slice(from);
  if (!final) return result;
  if (/[吗嗎]$/.test(result)) return result + "？";
  if (
    text.length - clause >= 5 &&
    /\p{Script=Han}$/u.test(text) &&
    !/(?:[的地得把与與或从從在给給将將而也和但就为為让讓]|所以|因此|比如|然后|还有|如果|因为|但是|包括|通过|以及|导致)$/.test(
      text,
    )
  )
    return result + "。";
  return result;
}
