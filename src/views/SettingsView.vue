<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { invoke } from "@/ports/bridge";
import {
  PhArrowRight,
  PhBookmarkSimple,
  PhPlanet,
  PhCpu,
  PhArrowsLeftRight,
  PhCaretDown,
  PhClockCounterClockwise,
  PhGearSix,
  PhSlidersHorizontal,
  PhWaves,
  PhDrop,
  PhTextAa,
  PhPictureInPicture,
  PhNotebook,
  PhPause,
  PhPlay,
  PhCaretRight,
  PhCornersOut,
  PhCornersIn,
  PhImage,
  PhArrowClockwise,
  PhDownloadSimple,
  PhCheck,
  PhHeadphones,
  PhCaretLeft,
  PhMicrophone,
  PhTranslate,
  PhSpinnerGap,
  PhSpeakerHigh,
  PhWaveform,
  PhX,
} from "@phosphor-icons/vue";

import { waterModes, type WaterStyle } from "@/effects/water";
import PermissionButton from "@/components/PermissionButton.vue";
import { permissionForError } from "@/composables/permissions";
import AudioMeter from "@/components/AudioMeter.vue";
import CaptureButton from "@/components/CaptureButton.vue";
import ParticleWater from "@/components/ParticleWater.vue";
import WaterSettings from "@/components/WaterSettings.vue";
import SceneBackdrop from "@/components/SceneBackdrop.vue";
import { useScene, names, sceneURL } from "@/composables/useScene";
import { sceneIds } from "@/composables/sceneMatcher";
import { useHandoff } from "@/composables/useHandoff";
import { portable, android, call } from "@/ports/native";
import { sources } from "@/composables/useLanguageResources";
import AudioService from "@/components/AudioService.vue";
import AsrModePicker from "@/components/AsrModePicker.vue";
import AudioSourcePicker from "@/components/AudioSourcePicker.vue";
import HistoryPanel from "@/components/HistoryPanel.vue";
import CaptionWords from "@/components/CaptionWords.vue";
import CaptionStylePicker from "@/components/CaptionStylePicker.vue";
import { useCaption } from "@/composables/useCaption";
import TranslateEnginePicker from "@/components/TranslateEnginePicker.vue";
import { useCaptureController } from "@/composables/useCaptureController";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import { useSubtitlesStore } from "@/stores/subtitles";
import type { TargetLang, SubtitleLine } from "@/types";
import "@/styles/console.css";
import NotesPanel from "@/components/NotesPanel.vue";
import { useMinutes } from "@/notes/useMinutes";

import { useRehearsal } from "@/composables/useRehearsal";
import SessionInsights from "@/components/SessionInsights.vue";
import type { FieldPhase } from "@/effects/field";
const settings = useSettingsStore();
const session = useSessionStore();
const subs = useSubtitlesStore();
const notes = useMinutes();
const practice = useRehearsal(notes);
const { active: rehearsing, complete: exampleReady } = practice;
const impulse = ref(0);
const touched = ref(false);
const markReady = computed(() => rehearsing.value || notes.canMark);
const marked = computed(() => (rehearsing.value ? practice.marked.value : notes.lastMarked));
const markedLines = computed(() => (rehearsing.value ? practice.marks.value : notes.marks));
const liveEvents = computed(() => (rehearsing.value ? practice.events.value : notes.liveEvents));
const liveTasks = computed(() => (rehearsing.value ? practice.tasks.value : notes.liveTasks));
const totalInsights = computed(
  () => markedLines.value.length + liveTasks.value.length + liveEvents.value.length,
);
const particles = ref<InstanceType<typeof ParticleWater>>();
const counter = ref<HTMLElement>();
const pin = ref<HTMLButtonElement>();
function mark(x?: number, y?: number) {
  if (!markReady.value) return;
  if (rehearsing.value) practice.toggleMark();
  else notes.toggleMark();
  const from = pin.value?.getBoundingClientRect(),
    to = counter.value?.getBoundingClientRect();
  if (marked.value && from && to && to.width) {
    particles.value?.fly(
      x ?? from.left + from.width / 2,
      y ?? from.top + from.height / 2,
      to.left + to.width / 2,
      to.top + to.height / 2,
    );
  }
  impulse.value++;
}
watch(practice.current, () => {
  if (rehearsing.value) impulse.value++;
});
function rehearse() {
  if (rehearsing.value) {
    practice.stop();
    return;
  }
  if (busy.value || running.value || paused.value || notes.pending || notes.active || notes.authorizing)
    return;
  testResult.value = undefined;
  menu.value = undefined;
  session.dismissError();
  practice.start();
}
function openNotes() {
  if (rehearsing.value) practice.stop();
  if (exampleReady.value) exampleReady.value = false;
  page.value = "notes";
}

const controller = useCaptureController(notes, report);
const { ready, running, output, signal, latest, mode, activeService } = controller.live;
const serviceDestination = computed(
  () =>
    activeService.value ||
    (settings.audioService
      ? { host: settings.audioService.endpoint.split("/")[2], model: settings.audioService.model }
      : undefined),
);
const { busy, testing, paused, pausedRow, testResult, task, duration, awaitingSystem, sourceBusy } =
  controller;
const page = ref<"main" | "history" | "advanced" | "notes">("main");
type Menu = "insights" | "water" | "scene" | "source" | "style" | "language";
const menu = ref<Menu>();
const focusMode = ref(false);
const openMenu = (name: Menu) => {
  menu.value = menu.value === name ? undefined : name;
};
// Move the reflected light locally without re-rendering the subtitle tree.
function highlight(event: PointerEvent) {
  if (event.pointerType !== "mouse" || !(event.target instanceof Element)) return;
  const el = event.target.closest<HTMLElement>(
    ".controls label,.controls button:not(:disabled),.toolbar button,.tool-button",
  );
  if (!el) return;
  const r = el.getBoundingClientRect();
  el.style.setProperty("--hot-x", Math.round(event.clientX - r.left) + "px");
  el.style.setProperty("--hot-y", Math.round(event.clientY - r.top) + "px");
}
function closeOutside(event: Event) {
  if (!(event.target instanceof Element) || event.target.closest(".options")) return;
  if (menu.value === "insights" && event.target.closest(".insights, .water, .words, .pin")) return;
  menu.value = undefined;
}
function escape() {
  if (compact.value) {
    void detach();
    return;
  }
  if (menu.value) menu.value = undefined;
  else if (rehearsing.value) practice.stop();
  else if (page.value !== "main") page.value = "main";
  else focusMode.value = false;
}
function onKey(event: KeyboardEvent) {
  if (
    event.code === "KeyM" &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.repeat &&
    !event.isComposing &&
    page.value === "main" &&
    markReady.value &&
    !(event.target instanceof Element && event.target.closest("input,select,textarea,[contenteditable]"))
  ) {
    event.preventDefault();
    mark();
    return;
  }

  if (
    event.code !== "Space" ||
    event.ctrlKey ||
    event.metaKey ||
    event.altKey ||
    event.shiftKey ||
    menu.value ||
    page.value !== "main" ||
    event.repeat ||
    (event.target instanceof Element &&
      event.target.closest("input,select,textarea,button,[contenteditable]"))
  )
    return;
  event.preventDefault();
  void toggleCapture();
}
onMounted(() => window.addEventListener("keydown", onKey));
onUnmounted(() => window.removeEventListener("keydown", onKey));
const { partial, sample, exampleTitle, previewScene, nextExample } = useCaption();
const targets = { zh: "简体中文", en: "英语", ja: "日语" };
const sourceFor = { zh: "zh-CN", en: "en-US", ja: "ja-JP" };
const displays = { bilingual: "双语", source: "仅原文", translation: "仅译文" };
const {
  apple,
  lang,
  legacyAuth,
  missing,
  native,
  needsTranslation,
  noSystem,
  onDevice,
  pack,
  preparing,
  resourceNote,
  same,
  speech,
  speechPreparing,
  system,
  translate,
  translatorName,
  voiceName,
  whisper,
  service,
  prepare,
  enumerate,
  checkResources,
  sourceName,
} = controller.resources;
const errorGuide = computed(() =>
  session.lastError ? permissionForError(session.lastError.code, settings.audioSource) : undefined,
);
const canSwap = computed(() => Object.hasOwn(targets, lang.value) && translate.value && !same.value);
const locked = computed(
  () => rehearsing.value || busy.value || preparing.value || running.value || paused.value,
);
const time = computed(() =>
  [Math.floor(duration.value / 3600), Math.floor(duration.value / 60) % 60, duration.value % 60]
    .map((x) => String(x).padStart(2, "0"))
    .join(":"),
);
const captureLabel = computed(() =>
  rehearsing.value
    ? "结束演示"
    : task.value || (testing.value ? "正在试音" : running.value || paused.value ? "停止字幕" : "开始字幕"),
);
const device = computed(() => (system.value ? output.value || "系统默认输出" : "系统默认麦克风"));
const status = computed(() => {
  if (rehearsing.value) return "会议演示";
  if (task.value) return task.value;
  if (testing.value) return "正在试音";
  if (paused.value) return "已暂停";
  if (!running.value) return testResult.value ? "试音结果" : exampleTitle.value;
  return "实时字幕";
});
function report(e: unknown) {
  const [code, hint] = String(e).split("|");
  session.onError({ code, userHint: hint || code });
}
function pauseOrResume() {
  menu.value = undefined;
  if (paused.value) page.value = "main";
  return controller.pauseOrResume();
}
function toggleCapture(testOnly = false) {
  if (rehearsing.value) {
    practice.stop();
    return;
  }
  exampleReady.value = false;
  menu.value = undefined;
  if (!running.value && !paused.value) page.value = "main";
  return controller.toggleCapture(testOnly);
}

async function changeLanguages(source: string, target: TargetLang) {
  if (locked.value) return;
  busy.value = true;
  session.dismissError();
  try {
    if (target !== settings.targetLang) {
      await invoke("set_target_lang", { lang: target });
      settings.setTargetLang(target);
    }
    if (source !== settings.sourceLocale) settings.setSourceLocale(source);
  } catch (e) {
    report(e);
  } finally {
    busy.value = false;
  }
}

function chooseTarget(value: string) {
  session.dismissError();
  if (value === "off") {
    settings.setTranslateEnabled(false);
    return;
  }
  if (settings.translateEngine === "off") settings.setTranslateEngine("apple");
  settings.setTranslateEnabled(true);
  void changeLanguages(settings.sourceLocale, value as TargetLang);
}
const demo = computed(() => !rehearsing.value && !running.value && !paused.value && !testResult.value);
const final = computed(() =>
  rehearsing.value
    ? practice.current.value
    : running.value
      ? latest.value
      : paused.value
        ? pausedRow.value
        : testResult.value || sample.value,
);
const { scene: liveScene, mode: sceneMode } = useScene(
  computed(() => (demo.value ? undefined : final.value)),
  running,
);
const scene = computed(() => (demo.value ? previewScene.value : liveScene.value));
const dynamic = computed(() => scene.value === "wave" || scene.value === "ripple" || scene.value === "orbit");
const phase = computed<FieldPhase>(() =>
  busy.value && !testing.value
    ? "starting"
    : paused.value
      ? "paused"
      : running.value || rehearsing.value
        ? "listening"
        : notes.pending
          ? "thinking"
          : notes.notice || exampleReady.value
            ? "complete"
            : "idle",
);
watch([running, paused, rehearsing], () => {
  if (!(notes.active || rehearsing.value) && menu.value === "insights") menu.value = undefined;
});

const showInsights = computed(
  () =>
    menu.value === "insights" &&
    !compact.value &&
    !focusMode.value &&
    !testing.value &&
    (notes.active || rehearsing.value),
);

const sceneName = computed(() =>
  sceneMode.value === "auto"
    ? "跟随字幕"
    : scene.value === "plain"
      ? "纯色"
      : { ...names, ...waterModes }[scene.value],
);
const styleScenery = computed(() => {
  const id = scene.value;
  return id === "plain" || id === "wave" || id === "ripple" || id === "orbit"
    ? {}
    : { backgroundImage: "url(" + sceneURL(id) + ")" };
});
const draftWater = ref<WaterStyle>();
let saveWater: ReturnType<typeof setTimeout>;
function commitWater() {
  clearTimeout(saveWater);
  if (draftWater.value) {
    settings.setWaterStyle(draftWater.value);
    draftWater.value = undefined;
  }
}
function customize(style: WaterStyle) {
  draftWater.value = style;
  clearTimeout(saveWater);
  saveWater = setTimeout(commitWater, 180);
}
watch(menu, commitWater);
onUnmounted(commitWater);
const waiting = computed(() =>
  paused.value
    ? "字幕已暂停"
    : signal.value
      ? "正在识别语音…"
      : system.value
        ? "等待系统播放声音…"
        : "等待麦克风输入…",
);
const livePartial = computed(() => running.value && mode.value !== "translation" && !!partial.value);
const current = computed<SubtitleLine>(() =>
  livePartial.value
    ? { id: "partial", ts: "", sourceText: partial.value }
    : final.value || { id: "waiting", ts: "", sourceText: waiting.value },
);
const previous = computed(() =>
  running.value ? subs.visibleLines.at(livePartial.value ? -1 : -2) : undefined,
);
const { transfer, frozen } = useHandoff(current, report);
const row = computed(() => frozen.value || current.value);
const words = ref<HTMLElement>();
const longCaption = computed(() => {
  if (!running.value) return false;
  const { sourceText, translatedText } = row.value;
  const long = (text: string) =>
    text.length > 32 && (text.length > 75 || /[\u3040-\u9fff\uac00-\ud7af]/.test(text));
  return (
    ((mode.value !== "translation" || !translatedText) && long(sourceText)) ||
    (mode.value !== "source" && !!translatedText && long(translatedText))
  );
});
function revealLatest() {
  const viewport = words.value;
  if (!viewport) return;
  const currentText = viewport.querySelector<HTMLElement>(".current");
  if (currentText && longCaption.value) {
    for (const line of currentText.querySelectorAll<HTMLElement>(":scope > div")) {
      line.scrollTop = line.scrollHeight;
    }
  }
  viewport.scrollTop = viewport.scrollHeight;
}
watch(
  () => [
    row.value.sourceText,
    row.value.translatedText,
    settings.fontSize,
    settings.captionCSS,
    settings.state.keywordEffect,
    settings.state.keywords,
    mode.value,
  ],
  revealLatest,
  { flush: "post" },
);
const compact = ref(false);
async function detach() {
  menu.value = undefined;
  if (!portable) return transfer(true);
  if (!compact.value && !native.value?.compact) return;
  if (busy.value) return;
  busy.value = true;
  const target = !compact.value;
  if (target) compact.value = true;
  try {
    await call("compact", { enabled: target });
    compact.value = target;
  } catch (e) {
    compact.value = !target;
    report(e);
  } finally {
    busy.value = false;
  }
}
watch(
  () => settings.audioSource,
  () => (menu.value = undefined),
);
watch(page, (value) => {
  menu.value = undefined;
  if (value !== "main") {
    practice.stop();
    exampleReady.value = false;
  }
  if (value === "notes") notes.notice = "";
});
</script>
<template>
  <main
    class="console"
    :class="{
      secondary: page !== 'main',
      focus: focusMode,
      portable,
      compact,
      'has-notes': page === 'notes',
      'in-session': running || paused || rehearsing,
      orbit: scene === 'orbit',
      dynamic: dynamic,
      'has-menu': !!menu,
    }"
    data-testid="settings-root"
    @pointerdown="closeOutside"
    @pointermove.passive="highlight"
    @keydown.esc="escape"
  >
    <header class="titlebar" data-tauri-drag-region="deep">
      <button class="brand" title="返回实时字幕" @click="page = 'main'">
        <PhWaveform weight="bold" size="24" />实时字幕
      </button>
      <nav class="toolbar" aria-label="工具">
        <button
          aria-label="会议纪要"
          title="会议纪要"
          data-testid="notes-toggle"
          :aria-pressed="page === 'notes'"
          @click="page = page === 'notes' ? 'main' : 'notes'"
        >
          <PhSpinnerGap v-if="notes.pending" class="spinner" size="18" /><PhNotebook v-else size="19" /><span
            >纪要</span
          >
          <i v-if="notes.notice && page !== 'notes'" />
        </button>
        <button
          title="字幕历史"
          aria-label="字幕历史"
          :aria-pressed="page === 'history'"
          @click="page = page === 'history' ? 'main' : 'history'"
        >
          <PhClockCounterClockwise size="19" /><span>历史</span>
        </button>
        <button
          title="引擎设置"
          aria-label="引擎设置"
          :aria-pressed="page === 'advanced'"
          @click="page = page === 'advanced' ? 'main' : 'advanced'"
        >
          <PhGearSix size="20" />
        </button>
        <button
          v-if="page === 'main' && (!portable || native?.compact)"
          class="detach"
          v-show="!rehearsing"
          data-testid="overlay-toggle"
          :disabled="!!frozen || busy"
          title="收起为悬浮字幕"
          aria-label="收起为悬浮字幕"
          @click="detach"
        >
          <PhPictureInPicture size="19" /><span>收起为字幕</span>
        </button>
      </nav>
    </header>
    <div v-if="session.lastError" class="message" role="alert">
      <span>{{ session.lastError.userHint }}</span>
      <PermissionButton v-if="errorGuide" :kind="errorGuide" />
      <button aria-label="关闭提示" @click="session.dismissError"><PhX size="16" /></button>
    </div>
    <div v-else-if="session.transientNotice" class="message" role="status">{{ session.transientNotice }}</div>

    <NotesPanel v-if="page === 'notes'" :notes="notes" @history="page = 'history'" @back="page = 'main'" />
    <section v-else-if="page !== 'main'" class="secondary-body">
      <div class="back-title">
        <button aria-label="返回" title="返回实时字幕" @click="page = 'main'">
          <PhCaretLeft size="20" weight="bold" />
        </button>
        <h1>{{ page === "history" ? "字幕历史" : "引擎设置" }}</h1>
      </div>
      <section v-if="page === 'history'" class="history-host" data-testid="settings-history">
        <HistoryPanel
          @summarize="
            (rows) => {
              page = 'notes';
              notes.generate(rows, 'history');
            }
          "
          @cleared="notes.clear"
        />
      </section>
      <section v-else class="engine-host">
        <section class="permissions" aria-label="系统权限">
          <h2>权限引导</h2>
          <PermissionButton v-if="!portable" kind="system" detailed />
          <PermissionButton kind="mic" detailed />
          <PermissionButton
            v-if="!portable && !service && !whisper && speech?.usesAnalyzer === false"
            kind="speech"
            detailed
          />
          <PermissionButton v-if="!portable" kind="calendar" detailed />
        </section>
        <section v-if="portable" class="portable-settings">
          <h2>本机语音识别</h2>
          <p>{{ voiceName }} · {{ sourceName }}</p>
          <p>
            {{
              native?.speechHint ||
              (speech?.speechAsset === "installed" ? "语音资源已安装" : "开始字幕时检查语音权限。")
            }}
          </p>
          <h2>本机翻译</h2>
          <p>{{ !translate || same ? "当前仅转写原文" : translatorName }}</p>
          <p v-if="translate && !same">
            {{
              native?.translationHint ||
              (pack === "installed" ? "翻译资源已安装" : "请在主界面检查所需语言包。")
            }}
          </p>
          <h2>声音来源</h2>
          <p>{{ noSystem ? "此版本使用麦克风，开始时需要录音权限。" : "可选择系统声音或麦克风。" }}</p>
          <p>最近 500 句只保留在当前会话，关闭应用后清空。</p>
          <button @click="checkResources()">重新检查语言资源</button>
        </section>
        <template v-else>
          <AsrModePicker :locked="locked" @refresh="checkResources(true)">
            <AudioService :locked="locked" />
          </AsrModePicker>
          <p v-if="locked" class="storage-note">停止字幕或结束演示后可切换识别模型。</p>
          <TranslateEnginePicker />
          <p class="storage-note">已完成的字幕保存在本机，可在「历史记录」中导出或清空。</p></template
        >
      </section>
    </section>

    <section
      v-else
      class="stage"
      :class="{ split: showInsights, styling: menu === 'style' }"
      :data-phase="phase"
      data-testid="settings-display"
    >
      <ParticleWater
        ref="particles"
        v-if="scene === 'wave' || scene === 'ripple' || scene === 'orbit'"
        :phase="phase"
        :impulse="impulse"
        @mark="mark"
        @interact="touched = true"
        v-show="!compact"
        :mode="scene"
        :style-options="draftWater || settings.state.water"
      />
      <SceneBackdrop v-else :scene="scene" />
      <div class="stage-header">
        <div class="stage-status">
          <div class="state">
            <i :class="{ live: running }" /><span data-testid="scene-title">{{ status }}</span>
            <span v-if="demo && !task" class="preview-label">预览</span>
            <span class="digits" v-if="running || paused">{{ time }}</span>
            <button
              v-else-if="demo"
              @click="nextExample"
              aria-label="换个例句"
              :title="sceneMode === 'auto' ? '预览下个场景' : '换一句' + exampleTitle + '的字幕'"
            >
              <PhArrowClockwise size="16" />
            </button>
          </div>
          <button
            class="walkthrough"
            v-if="!running && !paused && !testing && !busy && !notes.pending && !rehearsing"
            data-testid="demo"
            title="静音演示会议字幕和本机纪要，不开启录音"
            @click="rehearse"
          >
            <PhPlay weight="fill" size="12" />演示
          </button>
        </div>
        <button
          v-if="
            !focusMode &&
            !compact &&
            !(notes.active || rehearsing) &&
            (notes.notice || notes.pending || notes.autoCalendar || exampleReady)
          "
          class="result"
          aria-live="polite"
          @click="openNotes"
        >
          <PhSpinnerGap v-if="notes.pending" class="spinner" size="16" /><PhNotebook v-else size="16" />{{
            notes.pending
              ? "正在本机整理"
              : exampleReady
                ? "查看演示纪要"
                : notes.autoCalendar
                  ? "已开启自动日程"
                  : notes.notice
          }}
          <PhCaretRight size="12" />
        </button>
        <div class="stage-tools">
          <section v-if="(notes.active || rehearsing) && !testing" class="options monitor">
            <button
              class="walkthrough"
              :aria-expanded="menu === 'insights'"
              aria-label="随听笔记"
              @click="openMenu('insights')"
            >
              <PhNotebook size="17" />随听笔记 <b ref="counter" :key="totalInsights">{{ totalInsights }}</b>
            </button>
          </section>
          <button
            class="expand"
            :title="focusMode ? '显示控制栏' : '只看字幕'"
            @click="focusMode = !focusMode"
          >
            <PhCornersIn v-if="focusMode" size="19" /><PhCornersOut v-else size="19" />
          </button>
        </div>
      </div>
      <div
        class="words"
        :class="{ reading: running && row.id !== 'waiting', long: longCaption }"
        ref="words"
        data-testid="preview"
        :style="{ '--size': settings.fontSize + 'px' }"
      >
        <div v-if="previous" class="previous">
          {{ mode === "source" ? previous.sourceText : previous.translatedText || previous.sourceText }}
        </div>
        <div
          class="current"
          :style="row.id === 'waiting' ? undefined : settings.captionCSS"
          :key="row.id"
          :class="[{ waiting: row.id === 'waiting' }, 'style-' + settings.state.captionStyle]"
        >
          <div
            v-if="mode !== 'translation' || !row.translatedText"
            :class="{ original: mode === 'bilingual' && row.translatedText }"
          >
            <CaptionWords
              @reflow="revealLatest"
              :text="row.sourceText"
              :line-id="row.id"
              :muted="mode === 'bilingual' && !!row.translatedText"
            />
          </div>
          <div v-if="mode !== 'source' && row.translatedText">
            <CaptionWords @reflow="revealLatest" :text="row.translatedText" :line-id="row.id" />
          </div>
        </div>
      </div>
      <SessionInsights
        v-if="showInsights"
        :demo="rehearsing"
        :tasks="liveTasks"
        :marks="markedLines"
        :events="liveEvents"
        :enabled="notes.enabled"
        @close="menu = undefined"
        @open="openNotes"
      />
      <button v-if="compact" class="restore" :disabled="busy" title="展开主窗口" @click="detach">
        <PhCornersOut size="18" />
      </button>
      <div class="stage-bar">
        <div class="left-actions">
          <section class="options">
            <button
              class="tool-button"
              aria-label="场景背景"
              :aria-expanded="menu === 'scene'"
              @click="openMenu('scene')"
            >
              <PhPlanet v-if="scene === 'orbit'" size="20" /><PhWaves v-else-if="dynamic" size="18" /><PhImage
                v-else
                size="18"
              />{{ sceneName }}<PhCaretDown size="12" weight="bold" />
            </button>
            <div v-if="menu === 'scene'" class="sheet scenes">
              <h2>
                场景背景<button aria-label="关闭背景设置" @click="menu = undefined"><PhX size="16" /></button>
              </h2>
              <div class="auto-scene">
                <button
                  v-for="id in ['auto', 'plain'] as const"
                  :data-testid="'scene-' + id"
                  :key="id"
                  :aria-pressed="sceneMode === id"
                  @click="
                    settings.setSceneMode(id);
                    menu = undefined;
                  "
                >
                  {{ id === "auto" ? "跟随字幕" : "纯色"
                  }}<PhCheck v-if="sceneMode === id" size="15" weight="bold" />
                </button>
              </div>
              <div class="auto-scene dynamic-picks">
                <button
                  v-for="(label, key) in waterModes"
                  :data-testid="'scene-' + key"
                  :key="key"
                  :aria-pressed="sceneMode === key"
                  @click="
                    settings.setSceneMode(key);
                    menu = undefined;
                  "
                >
                  <PhPlanet v-if="key === 'orbit'" size="18" /><PhWaves
                    v-else-if="key === 'wave'"
                    size="18"
                  /><PhDrop v-else size="17" />{{ label }}
                </button>
              </div>
              <div class="thumbnails">
                <button
                  v-for="id in sceneIds"
                  :data-testid="'scene-' + id"
                  :key="id"
                  :aria-pressed="id === sceneMode"
                  @click="
                    settings.setSceneMode(id);
                    menu = undefined;
                  "
                >
                  <img :src="sceneURL(id)" alt="" draggable="false" />{{ names[id] }}
                </button>
              </div>
            </div>
          </section>
          <section v-if="dynamic" class="options water-options">
            <button
              class="tool-button"
              aria-label="动态设置"
              title="动态设置"
              :aria-expanded="menu === 'water'"
              @click="openMenu('water')"
            >
              <PhSlidersHorizontal size="19" /><span>动态设置</span>
            </button>
            <WaterSettings
              v-if="menu === 'water'"
              :model-value="draftWater || settings.state.water"
              @update:model-value="customize"
              @close="menu = undefined"
            />
          </section>
        </div>
        <button
          v-if="(notes.active || rehearsing) && !testing"
          class="pin"
          :disabled="!markReady"
          :aria-pressed="marked"
          data-testid="mark"
          ref="pin"
          aria-label="标记重点"
          :title="dynamic ? '双击粒子或按 M，标记最近一句完整字幕' : '按 M 标记最近一句完整字幕'"
          @click="mark()"
        >
          <PhBookmarkSimple :weight="marked ? 'fill' : 'regular'" size="17" /><span>{{
            marked ? "已标记" : "标记重点"
          }}</span
          ><kbd>M</kbd>
        </button>
        <div
          v-else-if="dynamic && settings.state.water.touch && settings.state.water.speed"
          class="gesture"
          :class="{ touched }"
        >
          <span>拖动{{ scene === "orbit" ? "旋转" : "造浪" }}</span
          ><i />点按涟漪
        </div>
        <div class="display-actions">
          <section class="options">
            <button
              class="tool-button"
              title="字幕显示模式"
              aria-label="字幕显示模式"
              :aria-expanded="menu === 'language'"
              @click="openMenu('language')"
            >
              <PhTranslate size="21" /><span>{{ displays[mode] }}</span>
            </button>
            <div v-show="menu === 'language'" class="sheet modes">
              <h2>显示模式</h2>
              <div class="segment" data-testid="display-mode-picker" role="group" aria-label="显示模式">
                <button
                  v-for="(name, key) in displays"
                  :key="key"
                  :data-testid="'display-mode-' + key"
                  :disabled="key !== 'source' && (!translate || same)"
                  :aria-pressed="mode === key"
                  :data-active="mode === key"
                  @click="
                    settings.setDisplayMode(key);
                    menu = undefined;
                  "
                >
                  {{ name }}<PhCheck v-if="mode === key" size="16" weight="bold" />
                </button>
              </div>
              <p v-if="!translate || same">
                {{ !translate ? "在设置中开启翻译可显示双语。" : "原声和字幕同语种，只显示原文。" }}
              </p>
            </div>
          </section>
          <section class="options">
            <button
              class="tool-button"
              title="字幕样式"
              aria-label="字幕样式"
              data-testid="style-toggle"
              :aria-expanded="menu === 'style'"
              @click="openMenu('style')"
            >
              <PhTextAa size="23" /><span>字幕样式</span>
            </button>
            <CaptionStylePicker
              v-show="menu === 'style'"
              :open="menu === 'style'"
              :mode="mode"
              :scenery="styleScenery"
              :line="menu === 'style' ? (row.id === 'waiting' ? sample : row) : undefined"
              @close="menu = undefined"
            />
          </section>
        </div>
      </div>
    </section>
    <footer
      v-show="!compact && (page === 'main' || running || paused || busy)"
      class="deck"
      :data-phase="phase"
      data-testid="settings-capture"
    >
      <div class="controls">
        <section class="source-area options" data-testid="settings-audio-source">
          <button
            class="source-summary"
            :disabled="paused || rehearsing || busy"
            aria-label="切换声音来源"
            :aria-expanded="menu === 'source'"
            :title="device"
            @click="openMenu('source')"
          >
            <div class="audio-emblem">
              <PhSpeakerHigh v-if="system" size="22" /><PhMicrophone v-else size="22" />
            </div>
            <span><small>声音来源</small>{{ system ? "系统声音" : "麦克风" }}</span>
            <PhCaretDown size="12" weight="bold" />
          </button>
          <button
            v-if="
              !portable &&
              !rehearsing &&
              !paused &&
              ((system && !service && !running && settings.translateEngine !== 'cloud') || testing)
            "
            data-testid="voice-test"
            title="播放一句测试语音，结束后自动停止，不存入历史"
            :disabled="busy || !ready || preparing || notes.authorizing"
            @click="toggleCapture(true)"
          >
            <PhHeadphones size="15" />{{ testing ? "试音中" : "试音" }}
          </button>
          <div v-show="menu === 'source'" class="sheet source-sheet">
            <h2>声音来源</h2>
            <AudioSourcePicker
              :running="running"
              :busy="busy || !ready || (portable && running)"
              :no-system="noSystem"
              @busy="sourceBusy"
            />
            <p>
              {{
                noSystem
                  ? "此设备只支持麦克风收音。"
                  : system
                    ? "只读取当前设备播放的声音。"
                    : "使用系统默认麦克风收音。"
              }}
            </p>
            <PermissionButton v-if="!portable || !system" :kind="settings.audioSource" />
          </div>
        </section>
        <section class="pair" aria-label="语言" data-testid="settings-asr">
          <label>
            <small>原声语言</small>
            <select
              aria-label="原声语言"
              :value="settings.sourceLocale"
              :disabled="locked"
              data-testid="source-locale"
              @pointerenter="enumerate"
              @focus="enumerate"
              @change="changeLanguages(($event.target as HTMLSelectElement).value, settings.targetLang)"
            >
              <option v-for="[value, name] in sources" :key="value" :value="value">
                {{ name }}{{ !whisper && !service && onDevice.get(value) === false ? " · 需检查语音包" : "" }}
              </option>
            </select>
            <span>{{ sourceName }} <PhCaretDown size="12" weight="bold" /></span>
          </label>
          <button
            class="swap"
            title="交换语言"
            aria-label="交换语言"
            :disabled="locked || !canSwap"
            @click="changeLanguages(sourceFor[settings.targetLang], lang as TargetLang)"
          >
            <PhArrowsLeftRight v-if="canSwap" size="18" /><PhArrowRight v-else size="18" />
          </button>
          <label>
            <small>字幕语言</small>
            <select
              aria-label="字幕语言"
              :value="translate ? settings.targetLang : 'off'"
              :disabled="locked"
              data-testid="target-lang"
              @change="chooseTarget(($event.target as HTMLSelectElement).value)"
            >
              <option value="off">仅转写</option>
              <option v-for="(name, key) in targets" :value="key" :key="key">{{ name }}</option>
            </select>
            <span
              >{{ translate ? targets[settings.targetLang] : "仅转写" }} <PhCaretDown size="12" weight="bold"
            /></span>
          </label>
        </section>
        <div class="transport">
          <button
            v-if="(running || paused) && !testing"
            class="pause"
            data-testid="pause-toggle"
            :title="paused ? '继续字幕' : '暂停字幕'"
            :aria-label="paused ? '继续字幕' : '暂停字幕'"
            :disabled="busy"
            @click="pauseOrResume"
          >
            <PhPlay v-if="paused" weight="fill" size="19" /><PhPause v-else weight="fill" size="19" />
          </button>
          <CaptureButton
            :label="captureLabel"
            :busy="busy"
            :active="running || paused || rehearsing"
            :disabled="busy || !ready || preparing || notes.authorizing"
            @toggle="toggleCapture()"
          />
        </div>
      </div>
      <div class="resources" data-testid="settings-translate">
        <AudioMeter :running="running" :device="device" />
        <div class="engines">
          <button title="引擎设置" :disabled="busy" @click="page = 'advanced'">
            <PhCpu size="15" />{{ voiceName
            }}<template v-if="translate && !same"> · {{ translatorName }}</template>
          </button>
          <span v-if="apple" data-testid="apple-translation-status">
            <template v-if="pack === 'installed'">语言包已就绪</template>
            <template v-else-if="!pack">检查语言包…</template>
          </span>
          <span v-else-if="same && translate">同语种仅转写</span>
        </div>
      </div>
      <div v-if="serviceDestination && !rehearsing" class="service-notice" role="status">
        {{ running ? "音频发送至" : "开始后将发送音频至" }} {{ serviceDestination.host }} ·
        {{ serviceDestination.model }}
      </div>
      <div v-if="awaitingSystem" role="status" class="helper">
        如有系统录音请求，请先在弹窗中确认。没有看到弹窗？
        <PermissionButton kind="system" />
      </div>
      <div
        v-if="
          missing ||
          (needsTranslation && pack) ||
          legacyAuth ||
          (system && noSystem) ||
          (native?.speech === 'checking' && !running) ||
          (whisper && speech && !speech.whisperReady)
        "
        class="downloads"
        role="status"
      >
        <div v-if="system && noSystem">系统声音不可用，请在声音来源中选择麦克风。</div>
        <div v-if="missing">
          <template v-if="speech?.speechAsset === 'downloading'">正在安装{{ sourceName }}语音包…</template>
          <template v-else-if="speech?.speechAsset === 'supported'">
            <span>{{
              native?.speechHint?.replace(settings.sourceLocale, sourceName) ||
              sourceName + "识别需要本机语音包"
            }}</span>
            <button :disabled="locked" data-testid="speech-prepare" @click="prepare(true)">
              <PhDownloadSimple size="16" />{{
                preparing && speechPreparing
                  ? "等待系统…"
                  : portable && !android
                    ? "打开系统语言设置"
                    : "下载" + sourceName + "语音包"
              }}
            </button>
          </template>
          <template v-else
            >{{ native?.speechHint || sourceName + "暂不支持本机识别。"
            }}<button v-if="!portable" @click="page = 'advanced'">查看离线引擎</button></template
          >
        </div>
        <div v-if="whisper && speech && !speech.whisperReady">
          本机缺少 Whisper 模型<button @click="page = 'advanced'">前往下载</button>
        </div>
        <div v-if="native?.speech === 'checking' && !running">
          {{ native.speechHint || "开始时将检查麦克风权限和语音包。" }}
        </div>
        <div v-if="needsTranslation && pack">
          <template v-if="pack === 'supported'"
            ><span>{{
              native?.translationHint || sourceName + " → " + targets[settings.targetLang] + " 需要翻译资源"
            }}</span>
            <button :disabled="locked" data-testid="apple-translation-prepare" @click="prepare()">
              <PhDownloadSimple size="16" />{{ preparing && !speechPreparing ? "等待下载…" : "下载翻译包" }}
            </button></template
          >
          <template v-else-if="native?.translation === 'checking'">{{
            native.translationHint || "正在检查离线翻译包…"
          }}</template
          ><template v-else
            >{{ native?.translationHint || "此语言组合暂时无法在本机翻译。"
            }}<button :disabled="locked" @click="chooseTarget('off')">仅转写原文</button></template
          >
        </div>
        <div v-if="resourceNote && !preparing">
          {{ resourceNote }}<button @click="checkResources()">重新检查</button>
        </div>
        <div v-if="legacyAuth" data-testid="asr-auth-banner">
          <template v-if="speech?.authStatus === 'denied'">
            语音识别权限已关闭。
            <PermissionButton v-if="errorGuide !== 'speech'" kind="speech" />
          </template>
          <template v-else-if="speech?.authStatus === 'restricted'"
            >此设备限制了语音识别，可在设置中切换到 Whisper。</template
          >
          <template v-else>开始时请在系统提示中允许语音识别。</template>
        </div>
      </div>
    </footer>
  </main>
</template>
