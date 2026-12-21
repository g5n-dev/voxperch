import { describe, expect, it } from "vitest";

import { DEFAULT_SETTINGS } from "@/types";

describe("types", () => {
  it("默认使用系统声音、本机识别和 Apple 翻译", () => {
    expect(DEFAULT_SETTINGS.audioSource).toBe("system");
    expect(DEFAULT_SETTINGS.asrMode).toBe("system-ondevice");
    expect(DEFAULT_SETTINGS.translateEnabled).toBe(true);
    expect(DEFAULT_SETTINGS.translateEngine).toBe("apple");
    expect(DEFAULT_SETTINGS.targetLang).toBe("zh");
  });
});
