import { it, expect } from "vitest";
import { sanitizeLettering, captionIds, captionVariables, isCaptionStyle } from "./captions";

it("逐项清理非法外观设置，拒绝外部 CSS 及原型属性", () => {
  expect(
    sanitizeLettering({
      ice: { color: "url(https://example.com)", weight: "600", edge: "none", face: "constructor" },
      other: { color: "#123456" },
      rose: { color: "#A1B2C3" },
    }),
  ).toEqual({ ice: { edge: "none" }, rose: { color: "#a1b2c3" } });
  expect(isCaptionStyle("__proto__")).toBe(false);
  expect(isCaptionStyle(["ice"])).toBe(false);
});
it.each(captionIds)("%s 不会让深色字直接落在深色画面上", (id) => {
  const dark = captionVariables(id, { [id]: { color: "#132334" } });
  expect(dark["--sub-stage"]).not.toBe("transparent");
  expect(dark["--sub-ground"]).toBe(dark["--sub-stage"]);
  expect(dark["--sub-solid"]).toMatch(/^#[a-f0-9]{6}$/);
});
