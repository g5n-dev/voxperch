import { describe, expect, it } from "vitest";
import { matchScene, sceneIds, type SceneId } from "./sceneMatcher";

describe("按单句字幕选择场景", () => {
  const examples: Record<SceneId, string[]> = {
    coast: ["听，海风吹过来了", "沿著沙灘散步", "Listen to the sea breeze.", "潮風が吹いてきた。", "바닷바람이 불어요", "La plage est calme.", "Am Strand."],
    city: ["都市的夜景真漂亮", "街頭的霓虹燈亮了", "Busy streets after dark", "都会の街並み", "도시의 야경", "Au centre-ville", "Die Stadt erwacht."],
    forest: ["山林里有条小溪", "走進樹林", "Through the forest", "森の中を歩こう", "숲으로 가요", "Dans la forêt", "Ein Spaziergang im Wald"],
    mountain: ["群山环绕着峡湾", "山頂看得很遠", "Above the mountains", "山々が見える", "높은 산맥", "Les montagnes", "In den Alpen"],
    night: ["满天繁星", "銀河，月光", "A STARRY night", "夜空に星が輝く", "밤하늘의 별", "La lune brille", "Am Sternenhimmel"],
    rain: ["雨夜听雨声", "窗外下起了雨", "It’s raining.", "雨が降っている", "비가 내려요", "Il pleut.", "Es regnet."],
    room: ["在窗边的咖啡馆学习", "安靜的書房", "A cozy room", "静かな喫茶店", "카페에 앉아서", "Au café", "Im Wohnzimmer"],
    field: ["一望无际的草原", "田野裡的花海", "Walk across a meadow", "春の花畑", "넓은 초원", "Dans les champs", "Grüne Wiesen"],
    desert: ["沙漠中的沙丘", "黃沙漫天", "The Sahara desert", "砂漠を横断する", "사막을 건너요", "En plein désert", "In der Wüste"],
    snow: ["下雪了", "白雪皚皚", "Heavy snowfall", "雪が降り始めた", "눈이 내리고 있어", "La neige tombe", "Es schneit."],
  };

  it("每个场景都有明确线索", () => {
    expect(sceneIds).toEqual(Object.keys(examples));
    for (const scene of sceneIds) {
      for (const text of examples[scene]) {
        const hit = matchScene(text);
        expect(hit?.scene, text).toBe(scene);
        expect(hit?.score, text).toBeGreaterThanOrEqual(3);
      }
    }
  });

  it("独立意象可加分，同义词、重复原文与翻译不累加", () => {
    const coast = matchScene("海岸")!;
    expect(matchScene("海边、海岸、沙滩，海边。")).toEqual(coast);
    expect(matchScene("ＢＥＡＣＨ", "沙滩")).toEqual(coast);
    expect(matchScene("海岸", "海岸")).toEqual(coast);
    expect(matchScene("海浪拍打着沙滩")!.score).toBeGreaterThan(coast.score);
    expect(matchScene("海浪拍打着沙滩", "Ocean waves at the beach")).toEqual(matchScene("海浪拍打着沙滩"));
    expect(matchScene("群山与峡湾")!.score).toBeGreaterThan(matchScene("群山")!.score);
  });

  it("单个弱线索不能直接切换，多个明确意象优先于弱线索", () => {
    expect(matchScene("喝一杯咖啡", "Coffee, please.")).toEqual({ scene: "room", score: 1 });
    expect(matchScene("灯塔灯塔灯塔")).toEqual({ scene: "coast", score: 1 });
    expect(matchScene("午夜时分，下雨了。")?.scene).toBe("rain");
    expect(matchScene("海边有一群骆驼，正在穿过沙漠里的沙丘。")?.scene).toBe("desert");
  });

  it("译文能补充场景，无跨句状态残留", () => {
    expect(matchScene("", "漫步在沙滩上")?.scene).toBe("coast");
    expect(matchScene("Just here.", "这是一座繁忙的城市")?.scene).toBe("city");
    expect(matchScene("那我们明天见吧")).toBeUndefined();
    expect(matchScene("在 沙 滩 上")?.scene).toBe("coast");
    expect(matchScene("")).toBeUndefined();
    expect(matchScene(" \n ", "…")).toBeUndefined();
  });

  it("保留肯定语义，跳过前后置否定", () => {
    const pairs: [string, SceneId][] = [
      ["这里不是海边而是山区", "mountain"],
      ["並非高山，而是海邊。", "coast"],
      ["今天没有下雨，去图书馆。", "room"],
      ["It isn't raining, but it is snowing.", "snow"],
      ["Not the desert but the city.", "city"],
      ["海ではなく山に行く。", "mountain"],
      ["雨じゃなくて雪が降ってる", "snow"],
      ["바다가 아니라 사막이에요", "desert"],
      ["Kein Regen, sondern Schnee", "snow"],
      ["Il ne pleut pas, mais il neige.", "snow"],
    ];
    for (const [text, expected] of pairs) expect(matchScene(text)?.scene, text).toBe(expected);
    for (const text of ["没有下雨", "不是海边", "There is no snow.", "雨が降っていない。", "雪ではありません"]) {
      expect(matchScene(text), text).toBeUndefined();
    }
  });

  it("上下文中容易混淆的意象归到合适的画面", () => {
    expect(matchScene("人们在城市里看雪花飘落")?.scene).toBe("snow");
    expect(matchScene("雨夜的街道")?.scene).toBe("rain");
    expect(matchScene("来看流星雨吧")?.scene).toBe("night");
    expect(matchScene("A tropical rain forest")?.scene).toBe("forest");
    expect(matchScene("上海市中心的车流")?.scene).toBe("city");
    expect(matchScene("We’re on a beach with Frank Ocean.")?.scene).toBe("coast");
  });

  it("不过度匹配地名、技术词、复合词、歌手姓名和曲名", () => {
    for (const text of [
      "从上海飞往北京海淀", "上海的经济增长很快。", "程序正在运行", "每个人都会写程序", "经济增长达到顶峰", "机器学习与深度学习", "云计算和大数据",
      "周杰伦、林俊杰、张雨生、韩雪和朴树", "歌手：小雨", "我在听《夜空中最亮的星》", "《月光奏鸣曲》",
      "Cloud computing and data streams", "There is space for another field in the program.",
      "A trainer used a rainbow chart for the brain model.", "A dessert recipe with snowball cookies.",
      "Frank Ocean, Snow Patrol, The Beach Boys", "Bruno Mars", "Listen to Moonlight Sonata.",
      "Artist: Night Sky", "https://example.org/city/snow", "Let's take a rain check.",
      "東京都の大学を卒業した", "山田さんのプログラム", "データベースのフィールド",
    ]) expect(matchScene(text), text).toBeUndefined();
  });
});
