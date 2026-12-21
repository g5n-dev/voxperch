import { describe, expect, it } from "vitest";
import { sceneIds } from "./sceneMatcher";
import { previewKeywords, sceneExample } from "./sceneExamples";

const scenes = [...sceneIds, "plain", "orbit", "wave", "ripple"] as const;
const sources = ["zh-CN", "en-US", "ja-JP", "ko-KR", "fr-FR", "de-DE"] as const;
const targets = ["zh", "en", "ja"] as const;

describe("sceneExample", () => {
  it("给 14 个场景各自独立的中文标题", () => {
    const titles = scenes.map(scene => sceneExample(scene, 0, "zh-CN", "en").title);
    expect(titles).toHaveLength(14);
    expect(new Set(titles).size).toBe(14);
    for (const title of titles) expect(title).toMatch(/^\p{Script=Han}{4,6}$/u);
  });

  it.each(sources)("%s 的两句原文独立，三个目标语种都与原文使用相同场景和句序", locale => {
    const texts = new Set<string>();
    for (const scene of scenes) {
      const title = sceneExample(scene, 0, "zh-CN", "en").title;
      for (const index of [0, 1]) {
        const { sourceText } = sceneExample(scene, index, locale, "zh").line;
        expect(sourceText.trim()).toBe(sourceText);
        expect(sourceText).toMatch(locale === "zh-CN" || locale === "ja-JP" ? /.+[。！？]$/u : /.+[.!?]$/u);
        texts.add(sourceText);
        for (const target of targets) {
          expect(sceneExample(scene, index, locale, target)).toEqual({
            title,
            line: {
              id: `example-${scene}-${index}`,
              ts: "",
              sourceText,
              translatedText: sceneExample(scene, index, target, target).line.sourceText,
            },
          });
        }
      }
    }
    expect(texts.size).toBe(28);
  });

  it.each(scenes)("%s 循环时复用同一条预览的文案和 ID", scene => {
    const preview = (index: number) => sceneExample(scene, index, "en-US", "zh");
    expect(preview(2)).toEqual(preview(0));
    expect(preview(3)).toEqual(preview(1));
    expect(preview(-1)).toEqual(preview(1));
  });

  it("识别地区、脚本及大小写变体，未知语言回退英文", () => {
    const preview = (locale: string) => sceneExample("coast", 0, locale, "zh");
    expect(preview("zh_Hant_TW")).toEqual(preview("zh-CN"));
    expect(preview("JA_jp")).toEqual(preview("ja-JP"));
    expect(preview("fr-CA")).toEqual(preview("fr-FR"));
    for (const locale of ["es-ES", "", "constructor"]) expect(preview(locale)).toEqual(preview("en-US"));
    const translations = sources.map(locale => preview(locale).line.sourceText);
    expect(new Set(translations).size).toBe(6);
  });

  it("海岸、森林和粒子声场使用各自的开场白", () => {
    expect(sceneExample("coast", 0, "zh-CN", "en").line.sourceText).toBe("听，海风吹过来了。");
    expect(sceneExample("forest", 0, "zh-CN", "en")).toMatchObject({
      title: "林间鸟鸣",
      line: { sourceText: "林子里传来几声鸟鸣。", translatedText: "A few birds are singing in the woods." },
    });
    expect(sceneExample("orbit", 0, "en-US", "zh")).toMatchObject({
      title: "粒子声场",
      line: { sourceText: "Dots of light pulse with your voice.", translatedText: "光点跟着你的声音起伏。" },
    });
  });
});

describe("previewKeywords", () => {
  it.each(sources)("%s 的 14 组双句样本各返回一个精确短词，句序不匹配时返回空", locale => {
    for (const scene of scenes) {
      for (const index of [0, 1]) {
        const { id, sourceText } = sceneExample(scene, index, locale, "zh").line;
        const words = previewKeywords(id, sourceText);
        expect(words, id).toHaveLength(1);
        expect(sourceText).toContain(words[0]);
        expect(words[0]).toBe(words[0].trim());
        expect(words[0].length).toBeGreaterThanOrEqual(2);
        expect(words[0].length).toBeLessThanOrEqual(locale === "zh-CN" ? 12 : 14);
        expect(previewKeywords(`example-${scene}-${1 - index}`, sourceText)).toEqual([]);
      }
    }
  });

  it("按同一句原文和译文分别突出场景关键词，保留大小写及空格", () => {
    for (const [scene, zh, en] of [
      ["coast", "海风", "sea breeze"],
      ["forest", "鸟鸣", "birds"],
      ["night", "银河", "Milky Way"],
    ] as const) {
      const { id, sourceText, translatedText } = sceneExample(scene, 0, "en-US", "zh").line;
      expect(previewKeywords(id, sourceText)).toEqual([en]);
      expect(previewKeywords(id, translatedText!)).toEqual([zh]);
    }
  });

  it("仅允许合法场景样本 ID 与对应的完整文本", () => {
    const { id, sourceText } = sceneExample("forest", 0, "zh-CN", "en").line;
    for (const other of [
      "",
      "forest-0",
      "example-constructor-0",
      "example-auto-0",
      "example-coast-0",
      "example-forest-00",
      "example-forest-2",
      "example-forest-0-extra",
      "x-example-forest-0",
    ]) {
      expect(previewKeywords(other, sourceText)).toEqual([]);
    }
    for (const other of ["", "鸟鸣", sourceText.slice(0, -1), sourceText + " "]) {
      expect(previewKeywords(id, other)).toEqual([]);
    }
  });
});
