import { describe, expect, it } from "vitest";

import { createPinia } from "pinia";
import { mount } from "@vue/test-utils";

import SubtitleLine from "@/components/SubtitleLine.vue";
import type { DisplayMode } from "@/types";

/**
 * T05 SubtitleLine 显示模式渲染测试：
 * source 仅原文 / translation 仅译文（未回填回落原文+提示）/ bilingual 双语。
 */
const line = { sourceText: "hello world", translatedText: "你好世界" };

function mountLine(mode: DisplayMode, l?: { sourceText: string; translatedText?: string }) {
  return mount(SubtitleLine, {
    global: { plugins: [createPinia()] },
    props: { line: l ?? line, fontSize: "28px", displayMode: mode },
  });
}

describe("SubtitleLine display modes", () => {
  it("bilingual：原文 + 译文都渲染", () => {
    const w = mountLine("bilingual");
    expect(w.text()).toContain("hello world");
    expect(w.text()).toContain("你好世界");
  });

  it("source：仅原文，无译文", () => {
    const w = mountLine("source");
    expect(w.text()).toContain("hello world");
    expect(w.text()).not.toContain("你好世界");
  });

  it("translation：仅译文，无原文", () => {
    const w = mountLine("translation");
    expect(w.text()).not.toContain("hello world");
    expect(w.text()).toContain("你好世界");
  });

  it("translation 模式译文未回填：回落原文 + 翻译中提示（不闪空行）", () => {
    const w = mountLine("translation", { sourceText: "pending line" });
    expect(w.text()).toContain("pending line");
    expect(w.text()).toContain("翻译中");
  });

  it("bilingual 模式译文未回填：只渲染原文（等待 subtitle-updated 回填）", () => {
    const w = mountLine("bilingual", { sourceText: "pending line" });
    expect(w.text()).toContain("pending line");
    expect(w.text()).not.toContain("翻译中");
  });
});
