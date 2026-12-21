import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { useSettingsStore } from "@/stores/settings";
import CaptionWords from "./CaptionWords.vue";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@/ports/bridge", () => ({ invoke }));
enableAutoUnmount(afterEach);
beforeEach(() => {
  setActivePinia(createPinia());
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  invoke.mockReset();
});
afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});
const text = "We met robin near the station.";
const render = (lineId: string, muted = false) => mount(CaptionWords, { props: { lineId, text, muted } });
function pendingNames() {
  let resolve!: (names: string[]) => void;
  invoke.mockReturnValueOnce(
    new Promise<string[]>((done) => {
      resolve = done;
    }),
  );
  return resolve;
}

it("同一行共用进行中的本机请求，结束后不缓存原文", async () => {
  const resolve = pendingNames();
  const view = render("a");
  const sample = render("a");
  expect(invoke).toHaveBeenCalledExactlyOnceWith("caption_entities", { text });
  resolve(["robin", "fake"]);
  await flushPromises();
  for (const v of [view, sample]) {
    expect(v.emitted("reflow")).toHaveLength(1);
    expect(v.get(".caption-keyword").text()).toEqual("robin");
    expect(v.get("strong").element.parentElement?.textContent).toEqual(text);
  }
  invoke.mockRejectedValueOnce(new Error("offline"));
  const later = render("b");
  await flushPromises();
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(later.find("strong").exists()).toBe(false);
  expect(later.text()).toBe(text);
});

it("新字幕包含同一单词时，过期的专名提示也不会套用到新字幕", async () => {
  const resolve = pendingNames();
  const view = render("a");
  const replacement = "the robin flew away.";
  await view.setProps({ lineId: "b", text: replacement });
  resolve(["robin"]);
  await flushPromises();
  expect(view.text()).toBe(replacement);
  expect(view.emitted("reflow")).toBeUndefined();
  expect(view.find("strong").exists()).toBe(false);
});

it("增量、等待、示例、次要原文、纯中文和关闭强调均不请求系统专名识别", async () => {
  render("partial");
  render("waiting");
  render("example-forest-0");
  render("a", true);
  mount(CaptionWords, { props: { text: "今天下午三点开会。", lineId: "b" } });
  const settings = useSettingsStore();
  settings.setKeywordEffect("off");
  settings.setKeywords(["robin"]);
  const view = render("c");
  await flushPromises();
  expect(invoke).not.toHaveBeenCalled();
  expect(view.find("strong").exists()).toBe(false);
  expect(view.text()).toBe(text);
});
