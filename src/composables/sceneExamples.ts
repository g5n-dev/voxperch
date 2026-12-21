import type { SceneMode, SubtitleLine, TargetLang } from "@/types";

type Scene = Exclude<SceneMode, "auto">;
type Language = TargetLang | "ko" | "fr" | "de";
type SceneCopy = { title: string } & Record<Language, readonly [string, string]>;

// Each position is the same utterance in every language, shared by both preview windows.
const examples = {
  coast: {
    keywords: {
      zh: ["海风", "浪花"],
      en: ["sea breeze", "waves"],
      ja: ["潮風", "波しぶき"],
      ko: ["바닷바람", "파도"],
      fr: ["vent du large", "vagues"],
      de: ["Wind vom Meer", "Wellen"],
    },
    title: "海岸晚风",
    zh: ["听，海风吹过来了。", "浪花溅到了礁石上。"],
    en: ["Listen, here comes the sea breeze.", "The waves splash against the rocks."],
    ja: ["ほら、潮風が吹いてきた。", "岩に波しぶきがかかってる。"],
    ko: ["들어 봐요, 바닷바람이 불어와요.", "바위에 파도가 부딪혀 물보라가 튀어요."],
    fr: ["Écoute, le vent du large se lève.", "Les vagues éclaboussent les rochers."],
    de: ["Hör mal, da kommt der Wind vom Meer.", "Die Wellen spritzen gegen die Felsen."],
  },
  city: {
    keywords: {
      zh: ["街灯", "车灯"],
      en: ["streetlights", "Headlights"],
      ja: ["街灯", "車のライト"],
      ko: ["가로등", "자동차 불빛"],
      fr: ["réverbères", "phares"],
      de: ["Straßenlaterne", "Scheinwerfer"],
    },
    title: "暮色街灯",
    zh: ["街灯一盏接一盏地亮了。", "路面还湿着，映着车灯。"],
    en: ["The streetlights come on one by one.", "Headlights reflect off the wet road."],
    ja: ["街灯が一つずつついていく。", "濡れた道路に車のライトが映ってる。"],
    ko: ["가로등이 하나둘 켜져요.", "젖은 도로에 자동차 불빛이 비쳐요."],
    fr: ["Les réverbères s’allument un à un.", "Les phares se reflètent sur la chaussée mouillée."],
    de: ["Eine Straßenlaterne nach der anderen geht an.", "Die Scheinwerfer spiegeln sich auf der nassen Straße."],
  },
  forest: {
    keywords: {
      zh: ["鸟鸣", "阳光"],
      en: ["birds", "Sunlight"],
      ja: ["鳥の声", "木々の梢"],
      ko: ["새소리", "햇살"],
      fr: ["oiseaux", "soleil"],
      de: ["Vögel", "Sonne"],
    },
    title: "林间鸟鸣",
    zh: ["林子里传来几声鸟鸣。", "雾散了，树梢上有了阳光。"],
    en: ["A few birds are singing in the woods.", "Sunlight reaches the treetops as the mist lifts."],
    ja: ["森の中から鳥の声が聞こえる。", "霧が晴れて、木々の梢に日が差した。"],
    ko: ["숲에서 새소리가 들려요.", "안개가 걷히고 나무 끝에 햇살이 비쳐요."],
    fr: ["Quelques oiseaux chantent dans les bois.", "La brume s’est levée, le soleil éclaire la cime des arbres."],
    de: ["Im Wald singen ein paar Vögel.", "Der Nebel ist weg, die Sonne scheint auf die Baumwipfel."],
  },
  mountain: {
    keywords: {
      zh: ["山谷", "回声"],
      en: ["valley", "echo"],
      ja: ["声をかけた", "やまびこ"],
      ko: ["계곡", "메아리"],
      fr: ["vallée", "écho"],
      de: ["Tal", "Echo"],
    },
    title: "山谷回声",
    zh: ["我朝山谷里喊了一声。", "过了几秒，才听见回声。"],
    en: ["I called out across the valley.", "It took a few seconds to hear the echo."],
    ja: ["谷に向かって声をかけた。", "数秒たって、やまびこが返ってきた。"],
    ko: ["계곡을 향해 소리쳤어요.", "몇 초 뒤에야 메아리가 들렸어요."],
    fr: ["J’ai crié dans la vallée.", "L’écho a mis quelques secondes à revenir."],
    de: ["Ich habe ins Tal gerufen.", "Erst nach ein paar Sekunden kam das Echo zurück."],
  },
  night: {
    keywords: {
      zh: ["银河", "亮着灯"],
      en: ["Milky Way", "lights"],
      ja: ["天の川", "明かり"],
      ko: ["은하수", "산 아래"],
      fr: ["Voie lactée", "éclairées"],
      de: ["Milchstraße", "Licht"],
    },
    title: "山野星河",
    zh: ["今晚能看见银河。", "山脚下还有几户亮着灯。"],
    en: ["We can see the Milky Way tonight.", "A few lights are still on below the ridge."],
    ja: ["今夜は天の川が見える。", "山のふもとにまだ家の明かりがいくつか見える。"],
    ko: ["오늘 밤은 은하수가 보여요.", "산 아래 몇 집은 아직 불이 켜져 있어요."],
    fr: ["On voit la Voie lactée ce soir.", "Quelques maisons sont encore éclairées en contrebas."],
    de: ["Heute Nacht sieht man die Milchstraße.", "Unten am Berg brennt noch in ein paar Häusern Licht."],
  },
  rain: {
    keywords: {
      zh: ["雨点", "尾灯"],
      en: ["Rain", "taillights"],
      ja: ["車の窓", "テールランプ"],
      ko: ["빗방울", "후미등"],
      fr: ["pluie", "feux arrière"],
      de: ["Regen", "Rücklichter"],
    },
    title: "车窗夜雨",
    zh: ["雨点轻轻敲着车窗。", "隔着雨水，尾灯有点模糊。"],
    en: ["Rain taps softly on the car window.", "The taillights blur in the rain."],
    ja: ["雨が車の窓をそっとたたいてる。", "雨でテールランプがにじんで見える。"],
    ko: ["빗방울이 차창을 살며시 두드려요.", "빗속에서 차의 후미등이 흐릿하게 보여요."],
    fr: ["La pluie tapote la vitre de la voiture.", "Les feux arrière se brouillent sous la pluie."],
    de: ["Regen klopft leise an die Autoscheibe.", "Im Regen verschwimmen die Rücklichter."],
  },
  room: {
    keywords: {
      zh: ["窗边", "咖啡"],
      en: ["window", "coffee"],
      ja: ["窓辺", "コーヒー"],
      ko: ["창가", "커피"],
      fr: ["fenêtre", "café"],
      de: ["Fenster", "Kaffee"],
    },
    title: "书店午后",
    zh: ["窗边的座位还空着。", "书才读了几页，咖啡就凉了。"],
    en: ["The seat by the window is still free.", "My coffee went cold after just a few pages."],
    ja: ["窓辺の席がまだ空いてる。", "数ページ読んだだけで、コーヒーが冷めた。"],
    ko: ["창가 자리가 아직 비어 있어요.", "몇 쪽 읽지도 않았는데 커피가 식었어요."],
    fr: ["La place près de la fenêtre est encore libre.", "À peine quelques pages lues, mon café est déjà froid."],
    de: ["Der Platz am Fenster ist noch frei.", "Nach ein paar Seiten war mein Kaffee schon kalt."],
  },
  field: {
    keywords: {
      zh: ["小花", "草地"],
      en: ["flowers", "meadow"],
      ja: ["小さな花", "草原"],
      ko: ["흰 꽃", "들판"],
      fr: ["fleurs", "prairie"],
      de: ["Blumen", "Wiese"],
    },
    title: "夏野微风",
    zh: ["草丛里开满了白色的小花。", "风一吹，整片草地都在晃。"],
    en: ["Tiny white flowers dot the grass.", "The whole meadow sways in the breeze."],
    ja: ["草むらに白い小さな花がいっぱい咲いてる。", "風が吹くと、草原が一面に揺れる。"],
    ko: ["풀밭에 작은 흰 꽃이 가득 피었어요.", "바람이 불면 들판 전체가 일렁여요."],
    fr: ["De petites fleurs blanches parsèment l’herbe.", "Toute la prairie ondule sous la brise."],
    de: ["Überall im Gras blühen kleine weiße Blumen.", "Die ganze Wiese wiegt sich im Wind."],
  },
  desert: {
    keywords: {
      zh: ["沙丘", "细纹"],
      en: ["dunes", "ripples"],
      ja: ["砂丘", "模様"],
      ko: ["모래 언덕", "잔물결"],
      fr: ["dunes", "rides"],
      de: ["Dünen", "Wellen"],
    },
    title: "沙丘落日",
    zh: ["太阳快落到沙丘后面了。", "风在沙地上留下了一道道细纹。"],
    en: ["The sun is about to dip behind the dunes.", "The wind left fine ripples in the sand."],
    ja: ["もうすぐ砂丘の向こうに日が沈む。", "風が砂の上に細かな模様を残した。"],
    ko: ["해가 곧 모래 언덕 너머로 질 거예요.", "바람이 모래 위에 잔물결 무늬를 남겼어요."],
    fr: ["Le soleil va disparaître derrière les dunes.", "Le vent a dessiné de fines rides dans le sable."],
    de: ["Die Sonne verschwindet gleich hinter den Dünen.", "Der Wind hat feine Wellen im Sand hinterlassen."],
  },
  snow: {
    keywords: {
      zh: ["木屋", "雪花"],
      en: ["cabin", "Snowflakes"],
      ja: ["山小屋", "松の枝"],
      ko: ["오두막", "눈송이"],
      fr: ["chalet", "flocons"],
      de: ["Hütte", "Schneeflocken"],
    },
    title: "雪原灯火",
    zh: ["天还没亮，木屋里已经亮灯了。", "雪花轻轻落在松枝上。"],
    en: ["The cabin lights are on before dawn.", "Snowflakes settle softly on the pine branches."],
    ja: ["夜明け前なのに、山小屋にはもう明かりがついてる。", "松の枝に雪がそっと降り積もる。"],
    ko: ["동이 트기도 전에 오두막에 불이 켜졌어요.", "소나무 가지에 눈송이가 사뿐히 내려앉아요."],
    fr: ["Le chalet est déjà éclairé avant l’aube.", "Les flocons se posent doucement sur les branches de pin."],
    de: ["Schon vor Tagesanbruch brennt Licht in der Hütte.", "Schneeflocken fallen leise auf die Kiefernzweige."],
  },
  plain: {
    keywords: {
      zh: ["安静", "记下"],
      en: ["quiet", "wrote down"],
      ja: ["静か", "メモ"],
      ko: ["조용해서", "적어 뒀어요"],
      fr: ["calme", "noté"],
      de: ["ruhig", "aufgeschrieben"],
    },
    title: "轻声对白",
    zh: ["这里很安静，我听得清。", "你刚才说的，我都记下了。"],
    en: ["It’s quiet enough to hear you clearly.", "I wrote down everything you just said."],
    ja: ["ここは静かで、声がよく聞こえる。", "さっき話してくれたこと、全部メモしたよ。"],
    ko: ["여긴 조용해서 목소리가 잘 들려요.", "방금 하신 말씀은 다 적어 뒀어요."],
    fr: ["Ici, c’est calme, je t’entends bien.", "J’ai noté tout ce que tu viens de dire."],
    de: ["Hier ist es ruhig, ich höre dich gut.", "Ich habe alles aufgeschrieben, was du gerade gesagt hast."],
  },
  orbit: {
    keywords: {
      zh: ["光点", "光环"],
      en: ["Dots of light", "ring of light"],
      ja: ["光の粒", "光の輪"],
      ko: ["빛의 입자", "빛의 고리"],
      fr: ["points", "cercle"],
      de: ["Lichtpunkte", "Lichtring"],
    },
    title: "粒子声场",
    zh: ["光点跟着你的声音起伏。", "话音落下，光环慢慢收拢。"],
    en: ["Dots of light pulse with your voice.", "The ring of light shrinks as your voice fades."],
    ja: ["声に合わせて光の粒が揺れる。", "声が途切れると、光の輪がゆっくり縮む。"],
    ko: ["목소리에 맞춰 빛의 입자가 움직여요.", "목소리가 잦아들면 빛의 고리가 천천히 줄어들어요."],
    fr: ["Les points lumineux vibrent au son de ta voix.", "Le cercle de lumière se resserre quand ta voix s’éteint."],
    de: ["Lichtpunkte pulsieren im Takt deiner Stimme.", "Wenn deine Stimme verklingt, zieht sich der Lichtring zusammen."],
  },
  wave: {
    keywords: {
      zh: ["波浪", "波峰"],
      en: ["blue wave", "crest"],
      ja: ["青い波", "波の先"],
      ko: ["물결", "작은 빛"],
      fr: ["vague bleue", "crête"],
      de: ["Welle", "Wellenkamm"],
    },
    title: "微光潮汐",
    zh: ["一道蓝色的波浪缓缓升起。", "波峰上闪着细碎的光。"],
    en: ["A blue wave slowly rises.", "Tiny lights flicker along its crest."],
    ja: ["青い波がゆっくりと盛り上がる。", "波の先で小さな光がきらめく。"],
    ko: ["푸른 물결이 천천히 솟아올라요.", "물결 위로 작은 빛들이 반짝여요."],
    fr: ["Une vague bleue se lève lentement.", "De petites lumières scintillent sur sa crête."],
    de: ["Eine blaue Welle hebt sich langsam.", "Auf dem Wellenkamm funkeln kleine Lichter."],
  },
  ripple: {
    keywords: {
      zh: ["一滴水", "涟漪"],
      en: ["drop", "Ripples"],
      ja: ["しずく", "波紋"],
      ko: ["물 한 방울", "파문"],
      fr: ["goutte", "cercles"],
      de: ["Tropfen", "Wellen"],
    },
    title: "水面涟漪",
    zh: ["一滴水落在了湖面上。", "一圈圈涟漪慢慢散开。"],
    en: ["A single drop lands on the lake.", "Ripples spread out in widening circles."],
    ja: ["湖にしずくが一滴落ちた。", "波紋が幾重にも広がっていく。"],
    ko: ["호수에 물 한 방울이 떨어졌어요.", "동그란 파문이 겹겹이 퍼져 나가요."],
    fr: ["Une goutte d’eau tombe sur le lac.", "Des cercles de plus en plus grands se dessinent sur l’eau."],
    de: ["Ein einzelner Tropfen fällt in den See.", "Die Wellen ziehen immer weitere Kreise."],
  },
} satisfies Record<Scene, SceneCopy & { keywords: Omit<SceneCopy, "title"> }>;

export function previewKeywords(lineId: string, text: string): string[] {
  const match = /^example-([a-z]+)-([01])$/.exec(lineId);
  if (!match || !Object.hasOwn(examples, match[1])) return [];
  const copy = examples[match[1] as Scene];
  const position = match[2] === "1" ? 1 : 0;
  for (const language of Object.keys(copy.keywords) as Language[]) {
    if (copy[language][position] === text) return [copy.keywords[language][position]];
  }
  return [];
}

function sourceLanguage(locale: string): Language {
  const code = locale.trim().split(/[-_]/, 1)[0].toLowerCase();
  return code === "zh" || code === "ja" || code === "ko" || code === "fr" || code === "de" ? code : "en";
}

export function sceneExample(
  scene: Scene,
  index: number,
  sourceLocale: string,
  targetLang: TargetLang,
): { title: string; line: SubtitleLine } {
  const copy = examples[scene];
  const position = Math.abs(Math.trunc(index) % 2) === 1 ? 1 : 0;
  return {
    title: copy.title,
    line: {
      id: `example-${scene}-${position}`,
      ts: "",
      sourceText: copy[sourceLanguage(sourceLocale)][position],
      translatedText: copy[targetLang][position],
    },
  };
}
