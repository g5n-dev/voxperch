import { afterEach, describe, expect, it } from "vitest";
import { enableAutoUnmount, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { nextTick } from "vue";
import { PhSpinnerGap, PhStop, PhWaveform } from "@phosphor-icons/vue";
import { useSubtitlesStore } from "@/stores/subtitles";
import CaptureButton from "./CaptureButton.vue";

enableAutoUnmount(afterEach);

function setup() {
  const pinia = createPinia();
  const wrapper = mount(CaptureButton, {
    global: { plugins: [pinia] },
    props: { active: false, busy: false, disabled: false, label: "开始字幕" },
  });
  return { wrapper, button: wrapper.element as HTMLButtonElement, subs: useSubtitlesStore(pinia) };
}

describe("字幕主按钮", () => {
  it("开始显示波形，运行后显示停止方块，每次点击只切换一次", async () => {
    const { wrapper, button } = setup();
    expect(wrapper.findComponent(PhWaveform).exists()).toBe(true);
    expect(button.getAttribute("aria-label")).toBe("开始字幕");
    button.click();
    expect(wrapper.emitted("toggle")).toHaveLength(1);
    await wrapper.setProps({ active: true, label: "停止字幕" });
    expect(wrapper.findComponent(PhStop).exists()).toBe(true);
    expect(button.getAttribute("aria-label")).toBe("停止字幕");
    button.click();
    expect(wrapper.emitted("toggle")).toHaveLength(2);
  });

  it("忙碌时优先显示进度，普通停用时保留动作图标，均不触发切换", async () => {
    const { wrapper, button } = setup();
    await wrapper.setProps({ busy: true, active: true, label: "正在停止" });
    expect(wrapper.findComponent(PhSpinnerGap).exists()).toBe(true);
    expect(button.getAttribute("aria-busy")).toBe("true");
    button.click();
    await wrapper.setProps({ busy: false, active: false, disabled: true, label: "开始字幕" });
    expect(wrapper.findComponent(PhWaveform).exists()).toBe(true);
    expect(button.getAttribute("aria-busy")).toBe("false");
    button.click();
    expect(wrapper.emitted("toggle")).toBeUndefined();
  });

  it("音量更新限制在 0 至 1，持续复用同一个停止图标", async () => {
    const { wrapper, button, subs } = setup();
    await wrapper.setProps({ active: true, label: "停止字幕" });
    const icon = wrapper.get("svg").element;
    for (const [level, power] of [
      [0, "0"],
      [1 / 24, "0.5"],
      [1, "1"],
    ] as const) {
      subs.onLevel(level);
      await nextTick();
      expect(button.style.getPropertyValue("--power")).toBe(power);
      expect(button.querySelector("svg")).toBe(icon);
    }
  });
});
