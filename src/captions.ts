// The console, compact view, floating window and swatches share one type system.
// Only keys and hex colors enter the saved settings. No CSS is read from disk.
export const captionFonts = {
  sans: {
    name: "黑体",
    family:
      '-apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif',
  },
  song: {
    name: "宋体",
    family: 'Georgia, "Songti SC", "STSong", SimSun, "Noto Serif CJK SC", "Source Han Serif SC", serif',
  },
  mono: {
    name: "等宽",
    family: '"SFMono-Regular", Menlo, Consolas, "Roboto Mono", "PingFang SC", "Microsoft YaHei", monospace',
  },
};
export const captionWeights = {
  regular: { name: "常规", value: 450 },
  medium: { name: "中粗", value: 560 },
  bold: { name: "加粗", value: 700 },
};
export const captionEdges = {
  none: { name: "无描边", width: "0px" },
  thin: { name: "细描边", width: "0.055em" },
  strong: { name: "粗描边", width: "0.105em" },
};
export interface Lettering {
  face: keyof typeof captionFonts;
  weight: keyof typeof captionWeights;
  edge: keyof typeof captionEdges;
  color: string;
}
export const captionThemes = {
  ice: { name: "冰蓝", face: "sans", weight: "medium", edge: "thin", color: "#a3ecff" },
  amber: { name: "暖金", face: "song", weight: "bold", edge: "thin", color: "#ffdf98" },
  jade: { name: "青墨", face: "song", weight: "bold", edge: "none", color: "#143e3a" },
  rose: { name: "浅樱", face: "sans", weight: "medium", edge: "none", color: "#ffc6d9" },
  lyric: { name: "标准", face: "sans", weight: "medium", edge: "none", color: "#ffffff" },
  cinema: { name: "电影", face: "sans", weight: "bold", edge: "strong", color: "#fff7db" },
  soft: { name: "柔和", face: "sans", weight: "regular", edge: "none", color: "#e5e8fb" },
  solid: { name: "高对比", face: "sans", weight: "bold", edge: "none", color: "#ffec9f" },
} as const satisfies Record<string, Lettering & { name: string }>;
export type CaptionStyle = keyof typeof captionThemes;
export type LetteringByStyle = Partial<Record<CaptionStyle, Partial<Lettering>>>;
export const captionIds = Object.keys(captionThemes) as CaptionStyle[];
export function isCaptionStyle(key: unknown): key is CaptionStyle {
  return typeof key === "string" && Object.hasOwn(captionThemes, key);
}
export function sanitizeLettering(input: unknown): LetteringByStyle {
  const result: LetteringByStyle = {};
  if (!input || typeof input !== "object") return result;
  for (const id of captionIds) {
    const spec = (input as LetteringByStyle)[id];
    if (!spec || typeof spec !== "object") continue;
    const font: Partial<Lettering> = {};
    if (typeof spec.face === "string" && Object.hasOwn(captionFonts, spec.face)) font.face = spec.face;
    if (typeof spec.weight === "string" && Object.hasOwn(captionWeights, spec.weight))
      font.weight = spec.weight;
    if (typeof spec.edge === "string" && Object.hasOwn(captionEdges, spec.edge)) font.edge = spec.edge;
    if (typeof spec.color === "string" && /^#[a-f0-9]{6}$/i.test(spec.color))
      font.color = spec.color.toLowerCase();
    if (Object.keys(font).length) result[id] = font;
  }
  return result;
}
export function lettering(id: CaptionStyle, custom: LetteringByStyle): Lettering {
  return { ...captionThemes[id], ...custom[id] };
}
function lightInk(hex: string) {
  const linear = (i: number) => {
    const c = Number.parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(1) + 0.7152 * linear(3) + 0.0722 * linear(5) > 0.18;
}
export function captionVariables(id: CaptionStyle, custom: LetteringByStyle) {
  const { face, weight, edge, color } = lettering(id, custom);
  const light = lightInk(color);
  const paper = id === "jade" && !light;
  const shadow = light ? "0 1px 2px #05101be6, 0 2px 9px #020917b3" : "none";
  const panel = !light
    ? paper
      ? "#e2f6ecd9"
      : "#fffffff7"
    : id === "solid"
      ? "#08090b"
      : id === "rose"
        ? "#271a28e8"
        : id === "soft"
          ? "#182232be"
          : "#0a1625dc";
  const clear = light && ["ice", "amber", "lyric", "cinema"].includes(id);
  return {
    "--sub-font": captionFonts[face].family,
    "--sub-weight": captionWeights[weight].value,
    "--sub-color": color,
    "--sub-keyword": !light
      ? "#006351"
      : id === "ice" || id === "rose"
        ? "#ffe29e"
        : id === "lyric" || id === "soft"
          ? "#9ff5df"
          : "#ffffff",
    "--sub-secondary": light ? "#e0e9f4" : "#354c50",
    "--sub-edge": captionEdges[edge].width + " " + (light ? "#06101ee0" : "#ffffffd9"),
    "--sub-shadow": shadow,
    "--sub-track": face === "song" ? "0.055em" : face === "mono" ? "0.008em" : "0.022em",
    "--sub-ground": panel,
    "--sub-solid": panel.slice(0, 7),
    "--sub-stage": clear ? "transparent" : panel,
    "--sub-padding": clear ? "0px" : "0.24em 0.62em 0.28em",
    "--sub-round": id === "solid" ? "0.2em" : id === "jade" ? "0.19em" : "0.45em",
  };
}
