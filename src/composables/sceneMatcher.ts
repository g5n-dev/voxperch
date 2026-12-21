export const sceneIds = [
  "coast", "city", "forest", "mountain", "night",
  "rain", "room", "field", "desert", "snow",
] as const;
export type SceneId = (typeof sceneIds)[number];

// 东亚文字按词组找线索。拉丁文字要求完整单词，避免 brain、training 等误触发雨景。
function cue(east: RegExp, west: RegExp) {
  return new RegExp(east.source + "|(?:^|[^\\p{L}\\p{N}_])(?:" + west.source + ")(?![\\p{L}\\p{N}_])", "u");
}

// 每个场景前两组为独立意象，同组近义词只计一次。最后一组只在缺少明确意象时提供弱提示。
type Signals = [subject: RegExp, detail: RegExp, hint: RegExp];
const cues: Record<SceneId, Signals> = {
  coast: [
    cue(
      /(?:^|。)海(?=。|$)|大海|海洋|海水|海面|海上|海浪|波浪|海[风風]|潮[风風]|浪花|[听聽看望]海|海[はがへでにをの]|바다|바닷/,
      /oceans?|seas?|seawater|sea breeze|mer|océan|vent du large|meer|meereswellen|seewind/,
    ),
    cue(
      /海[边邊岸湾灣滨濱滩灘港]|沙[滩灘]|海[岛島峡峽]|滨海|沿海|海辺|浜辺|海沿い|ビーチ|해변|해안/,
      /beach(?:es)?|coasts?|coastlines?|seaside|seashore|shorelines?|plages?|côte|strand|küste/,
    ),
    cue(/[灯燈]塔|[帆渔漁]船|潮汐|潮水|海[鸥鷗]|灯台|등대/, /lighthouses?|sailboats?|seagulls?|tides?|phare|leuchtturm/),
  ],
  city: [
    cue(
      /城市|都市|市中心|市[区區]|城[镇鎮]|夜景|[闹鬧]市|繁[华華]街|都会[にのはでが]|都心|도시|도심|야경/,
      /city|cities|downtown|cityscape|metropolis|ville|centre ville|stadt|innenstadt/,
    ),
    cue(
      /街道|街[头頭]|街[区區]|霓虹|摩天[楼樓]|高[楼樓]大[厦廈]|[车車]水[马馬][龙龍]|大通り|ネオン|번화가/,
      /streets?|skyscrapers?|skyline|neon lights?|rues?|gratte ciel|straßen?/,
    ),
    cue(/路[灯燈]|街角|[车車]流|地[铁鐵]|地下鉄|지하철/, /streetlights?|subways?|métro|u bahn/),
  ],
  forest: [
    cue(
      /自然[风風]光|森林|山林|[树樹]林|林[间間]|竹林|松林|雨林|[丛叢]林|森[をへでにのがは]|숲|밀림/,
      /forests?|woods|woodlands?|jungles?|rainforests?|forêts?|bois|wald|wälder/,
    ),
    cue(
      /溪[流水谷]|小溪|溪畔|河畔|瀑布|小川|渓流|せせらぎ|시냇물|폭포/,
      /creeks?|brooks?|waterfalls?|mountain streams?|ruisseaux?|cascades?|wasserfall|waldbach/,
    ),
    cue(/大自然|[枝树樹]叶|樹葉|[鸟鳥][鸣鳴]|苔藓|木漏れ日|새소리/, /birdsong|treetops?|canopy|sous bois|vogelgesang/),
  ],
  mountain: [
    cue(
      /(?:^|。)山(?=。|$)|群山|高山|山[峰脉脈頂顶腰岳坡区區麓岭嶺]|[远遠连連]山|[登爬]山|群峰|山[々にのをへがで]|산맥|산봉우리|등산/,
      /mountains?|mountainside|alps|himalayas|montagnes?|alpes|berg(?:e|en)?|alpen/,
    ),
    cue(
      /峡湾|峽灣|[峡峽]谷|山谷|[悬懸]崖|峭壁|高原|フィヨルド|협곡|피오르/,
      /fjords?|canyons?|cliffs?|valleys?|vallées?|falaises?|schlucht|gebirge/,
    ),
    cue(/徒步|[缆纜][车車]|山路|[云雲]海|稜線|하이킹/, /hiking|summits?|ridgelines?|randonnée|wandern/),
  ],
  night: [
    cue(
      /星空|夜空|天上的星星|星星点点|星辰|星河|繁星|[银銀]河|宇宙|太空|星[际際]|流星|天の川|星[々が]|별빛|밤하늘|우주/,
      /starry|starlit|night sky|stars|milky way|galax(?:y|ies)|outer space|cosmos|ciel étoilé|étoiles|sterne|sternenhimmel|weltall/,
    ),
    cue(/月[亮色光夜球]|[明弯彎满滿]月|月明かり|月が|달빛|보름달/, /moons?|moonlight|moonlit|lune|clair de lune|mond|mondlicht/),
    cue(/深夜|午夜|黑夜|夜[晚色幕]|星光|真夜中|한밤/, /nightfall|midnight|starlight|minuit|mitternacht/),
  ],
  rain: [
    cue(
      /(?:^|。)雨(?=。|$)|下(?:起了?|着|著|了)?雨|[小大暴细細阵陣雷骤驟淋飘飄]雨|雨[声音聲滴点點水中夜季天幕势勢伞傘]|雨[のがでに降]|梅雨|비가|빗소리|소나기/,
      /rain(?:s|ing|y|fall|storm)?|downpours?|drizzl(?:e|ing)|pluie|pleut|regen|regnet/,
    ),
    cue(/[闪閃][电電]|雷[声音聲鸣鳴]|雷[电電]|打雷|雷鳴|천둥|번개/, /thunder(?:storms?)?|lightning|orage|tonnerre|gewitter|donner/),
    cue(/潮[湿濕]|[湿濕]漉漉|[积積]水|水たまり|우산/, /puddles?|umbrellas?|parapluie|regenschirm/),
  ],
  room: [
    cue(
      /咖啡[馆館厅廳店屋]|[书書]房|[图圖図][书書]館|图书馆|房[间間]|客[厅廳]|[卧臥]室|室[内內]|教室|寝室|部屋|喫茶店|カフェ|書斎|카페|서재|거실/,
      /cafés?|cafes?|coffee (?:shop|house)|rooms?|bedrooms?|classrooms?|bibliothèque|wohnzimmer|schlafzimmer/,
    ),
    cue(/[书書][桌架]|台[灯燈]|[窗床][边邊前]|本棚|窓辺|책상/, /desks?|bookshel(?:f|ves)|desk lamp|bureau|schreibtisch/),
    cue(/咖啡|[读讀看]书|讀書|[阅閱][读讀]|[学學][习習]|読書|勉強|커피|공부/, /coffee|studying|reading a book|kaffee|étudier/),
  ],
  field: [
    cue(
      /田野|原野|草[原地甸坪]|牧[场場]|田[园園]|[农農]田|[麦麥稻]田|平原|畑|野原|초원|들판/,
      /meadows?|prairies?|grasslands?|pastures?|(?:green|wheat|open) fields?|champs?|wiesen?|weiden/,
    ),
    cue(
      /花海|花田|花[园園圃]|向日葵|薰衣草|[樱櫻]花|野花|花畑|花園|꽃밭/,
      /wildflowers?|sunflowers?|lavender fields?|fields? of flowers|jardins?|blumenwiese/,
    ),
    cue(/花[开開]|微[风風]|麦穗|麥穗|新[绿綠]|春風|봄바람/, /blossoms?|blooming|fleurs|blüten/),
  ],
  desert: [
    cue(/沙漠|大漠|戈壁|撒哈拉|荒漠|沙海|砂漠|사막/, /deserts?|sahara|gobi|déserts?|wüsten?/),
    cue(/沙丘|[黄黃]沙|沙[尘塵]暴|流沙|砂丘|모래언덕/, /(?:sand )?dunes?|sandstorms?|dünen?|sandsturm/),
    cue(/[骆駱][驼駝]|仙人掌|干旱|乾旱|ラクダ|낙타/, /camels?|cacti|cactus|chameaux?|kamele?/),
  ],
  snow: [
    cue(
      /(?:^|。)雪(?=。|$)|下(?:起了?|着|著|了)?雪|白雪[皑皚]|[大积積风風飘飄飞飛冰初暴滑]雪|雪[地山原花夜景天人白片]|雪[がの降に]|吹雪|눈이 내|폭설|설경/,
      /snow(?:s|y|ing|fall|flakes?|storm)?|blizzards?|neige|schnee|schneit/,
    ),
    cue(/冰川|冰原|冰河|冰[冻凍]湖|氷河|빙하/, /glaciers?|frozen lakes?|gletscher/),
    cue(/冬[日天季]|寒冬|[结結]冰|真冬|겨울/, /winter|frosty|hiver/),
  ],
};

// 丢弃片名、署名和高频歧义搭配，保留句中其余有意义的场景词。
const metadata = /https?:\/\/[^\s]+|《[^》\n]*》|(?:歌手|演唱|作[词詞曲]|曲名|artist|lyrics|album)\s*:[^,。\n;]*/gu;
const ambiguous = /上海|海淀|流量高峰|[机機]器[学學][习習]|深度[学學][习習]|都市[传傳伝][说說説]|月光奏[鸣鳴]曲|\b(?:frank ocean|the beach boys|snow patrol|moonlight sonata|rain check|room for (?:improvement|error)|movie stars|manchester city|wall street|street address|peak hours?)\b/gu;
const breakAt = /[,。.!?;、\n]|而是|而在|但是|[却卻]是|不过|不過|\b(?:but|however|instead|mais|sondern|aber)\b/u;
const negative = /不是|并非|並非|[没沒][有在下去]|不[在下想去像再会會是要]|[无無][雨雪]|別去|别去|(?:^|[^\p{L}])(?:not|never|without|no|[a-z]+n['’]t|ne|pas|sans|kein(?:e|er|en|em|es)?|nicht|ohne)(?!\p{L})/u;
const negativeEnd = /ない|ません|아니|않|없/u;

function prepare(text: string) {
  return text.normalize("NFKC").toLowerCase()
    .replace(/([一-鿿ぁ-ん])[ \t]+(?=[一-鿿ぁ-ん])/gu, "$1")
    .replace(metadata, " ")
    .replace(ambiguous, " ")
    .replace(/流星雨/g, "流星")
    .replace(/\brain forests?\b/g, "rainforest")
    .replace(/[^\n\S]+|[-‐‑–—]+/gu, " ")
    .replace(/(?:では|じゃ)なくて?|아니라/gu, "ない。")
    .split(breakAt)
    .map((part) => negativeEnd.test(part) ? "" : part.split(negative, 1)[0].trim())
    .join("。");
}

function scoreFor(text: string, [subject, detail, hint]: Signals) {
  if (!text) return 0;
  const score = Number(subject.test(text)) * 3 + Number(detail.test(text)) * 3;
  return score || Number(hint.test(text));
}

/** 单句纯文本判断。原文与译文是同一句的两种表述，取较高分，不累加。 */
export function matchScene(source: string, translated?: string): { scene: SceneId; score: number } | undefined {
  const original = prepare(source);
  const translation = translated ? prepare(translated) : "";
  let best: { scene: SceneId; score: number } | undefined;
  for (const scene of sceneIds) {
    const score = Math.max(scoreFor(original, cues[scene]), scoreFor(translation, cues[scene]));
    // 显著天气与地点同时出现时优先选天气，如「雨夜的街道」。弱提示不参与该优先级。
    const weather = score >= 3 && score === best?.score && (scene === "rain" || scene === "snow");
    if (weather || score > (best?.score ?? 0)) best = { scene, score };
  }
  return best;
}
