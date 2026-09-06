import { describe, expect, it } from "vitest";

import { DEFAULT_SETTINGS } from "@/types";

describe("types", () => {
  it("DEFAULT_SETTINGS 默认值符合架构（系统声音/系统自动/内置翻译/中文）", () => {
    expect(DEFAULT_SETTINGS.audioSource).toBe("system");
    expect(DEFAULT_SETTINGS.asrMode).toBe("system-auto");
    expect(DEFAULT_SETTINGS.translateEnabled).toBe(true);
    expect(DEFAULT_SETTINGS.translateEngine).toBe("embedded");
    expect(DEFAULT_SETTINGS.targetLang).toBe("zh");
  });
});
