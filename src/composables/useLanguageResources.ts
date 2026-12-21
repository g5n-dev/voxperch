import { ref, computed, onMounted, onUnmounted, watch, type Ref } from "vue";
import { whisperNames } from "@/types";
import { invoke } from "@/ports/bridge";
import {
  android,
  portable,
  call,
  prepareTranslation,
  status as nativeStatus,
  refreshEvent,
  type Request,
  type Capabilities,
} from "@/ports/native";
import { useSettingsStore } from "@/stores/settings";
import { useSessionStore } from "@/stores/session";

export const sources = [
  ["en-US", "英语（美国）"],
  ["zh-CN", "普通话"],
  ["ja-JP", "日语"],
  ["ko-KR", "韩语"],
  ["en-GB", "英语（英国）"],
  ["zh-TW", "中文（台湾）"],
  ["fr-FR", "法语"],
  ["de-DE", "德语"],
] as const;

interface SpeechStatus {
  locale: string;
  authStatus: "notDetermined" | "restricted" | "denied" | "authorized";
  usesAnalyzer: boolean;
  localeOnDevice: boolean | null;
  whisperReady: boolean;
  speechAsset?: "installed" | "supported" | "downloading" | "unavailable" | "unsupported";
}

/** One owner for resource checks, download progress and the check immediately before recording. */
export function useLanguageResources(ready: Readonly<Ref<boolean>>, report: (e: unknown) => void) {
  const settings = useSettingsStore();
  const session = useSessionStore();
  const sourceName = computed(
    () => sources.find(([key]) => key === settings.sourceLocale)?.[1] || settings.sourceLocale,
  );
  const preparing = ref(false);
  const speechPreparing = ref(false);
  const engineLabel = {
    apple: "Apple 翻译",
    off: "不翻译",
    embedded: "Qwen",
    ollama: "Ollama",
    cloud: "云翻译",
  };
  const system = computed(() => settings.audioSource === "system");
  const whisper = computed(() => settings.asrMode === "whisper");
  const service = computed(() => settings.asrMode === "service");
  const lang = computed(() => settings.sourceLocale.split("-")[0]);
  const translate = computed(() => settings.translateEnabled && settings.translateEngine !== "off");
  const same = computed(() => lang.value === settings.targetLang);
  const apple = computed(() => settings.translateEngine === "apple" && translate.value && !same.value);
  const speech = ref<SpeechStatus>();
  const onDevice = ref(new Map<string, boolean>());
  const pack = ref<"installed" | "supported" | "unsupported" | "unavailable">();
  const legacyAuth = computed(
    () =>
      !whisper.value &&
      !service.value &&
      speech.value?.usesAnalyzer === false &&
      speech.value.authStatus !== "authorized",
  );
  const pairing = () => ({ sourceLang: settings.sourceLocale, targetLang: settings.targetLang });
  const native = ref<Capabilities>();
  const noSystem = computed(() => portable && (android || native.value?.systemAudio === false));
  const missing = computed(
    () => !whisper.value && !service.value && !!speech.value && speech.value.localeOnDevice !== true,
  );
  const route = () => ({
    source: settings.sourceLocale,
    target: settings.targetLang,
    audio: settings.audioSource,
  });
  const resourceNote = ref("");
  const needsTranslation = computed(() => apple.value && pack.value !== "installed");
  const voiceName = computed(() =>
    portable
      ? native.value?.speechEngine || "本机语音识别"
      : service.value
        ? "服务转写"
        : whisper.value
          ? "Whisper " + whisperNames[settings.whisperModel]
          : "Apple 本机识别",
  );
  const translatorName = computed(() =>
    portable ? native.value?.translationEngine || "本机翻译" : engineLabel[settings.translateEngine],
  );
  let request = 0;
  let disposed = false;
  let pending: Promise<void> | undefined;
  let validated: { request: Request; info: Capabilities } | undefined;
  let retry: ReturnType<typeof setTimeout>;
  function pollResources() {
    clearTimeout(retry);
    retry = setTimeout(() => void checkResources(), 3500);
  }
  onUnmounted(() => {
    disposed = true;
    clearTimeout(retry);
    request++;
  });

  // Coalesce focus and start checks only while a matching request is in flight.
  function checkResources(force = false): Promise<void> {
    if (disposed || !ready.value) return Promise.resolve();
    if (!force && pending) return pending;
    const id = ++request;
    pending = readResources(id).finally(() => {
      if (id === request) pending = undefined;
    });
    return pending;
  }
  async function readResources(id: number) {
    validated = undefined;
    clearTimeout(retry);
    if (portable) {
      try {
        const query = route();
        const info = await nativeStatus(query);
        if (id !== request) return;
        validated = { request: query, info };
        native.value = info;
        speech.value = {
          locale: settings.sourceLocale,
          usesAnalyzer: true,
          authStatus: "authorized",
          whisperReady: false,
          localeOnDevice: ["ready", "checking"].includes(info.speech),
          speechAsset:
            info.speech === "downloadable"
              ? "supported"
              : info.speech === "ready"
                ? "installed"
                : "unavailable",
        };
        pack.value =
          info.translation === "ready"
            ? "installed"
            : info.translation === "downloadable"
              ? "supported"
              : "unavailable";
        if ((info.translation === "checking" || (preparing.value && !speechPreparing.value)) && apple.value)
          pollResources();
        if (
          (speechPreparing.value && info.speech === "ready") ||
          (!speechPreparing.value && info.translation === "ready")
        )
          resourceNote.value = "";
      } catch (e) {
        if (id === request) {
          native.value = undefined;
          speech.value = undefined;
          pack.value = undefined;
          report(e);
        }
      }
      return;
    }
    const pair = pairing();
    const [asr, translation] = await Promise.all([
      service.value
        ? undefined
        : invoke<SpeechStatus>("asr_status", {
            locale: pair.sourceLang,
            ...(whisper.value ? { whisperModel: settings.whisperModel } : {}),
          }).catch(() => undefined),
      apple.value
        ? invoke<NonNullable<typeof pack.value>>("apple_translation_status", pair).catch(
            () => "unavailable" as const,
          )
        : undefined,
    ]);
    if (id !== request) return;
    speech.value = asr;
    if (asr?.speechAsset === "downloading") pollResources();
    pack.value = translation;
  }
  watch(
    () => [
      settings.sourceLocale,
      settings.targetLang,
      settings.translateEngine,
      settings.asrMode,
      settings.whisperModel,
      settings.translateEnabled,
      settings.audioSource,
      ready.value,
    ],
    () => {
      resourceNote.value = "";
      native.value = undefined;
      speech.value = undefined;
      pack.value = undefined;
      if (ready.value) void checkResources(true);
    },
  );
  const refresh = () => void checkResources(true);
  const focus = () => {
    // Invalidate language hints without enumerating the whole OS inventory on each focus.
    inventoryRevision++;
    inventoryLoaded = false;
    void checkResources();
  };
  onMounted(() => {
    window.addEventListener("focus", focus);
    window.addEventListener(refreshEvent, refresh);
  });
  let inventoryRevision = 0;
  let inventoryLoaded = false;
  function enumerate() {
    if (portable || whisper.value || service.value || inventoryLoaded || disposed) return;
    inventoryLoaded = true;
    const revision = ++inventoryRevision;
    void invoke<{ locales: { id: string; onDevice: boolean }[] }>("asr_locales")
      .then((r) => {
        if (!disposed && revision === inventoryRevision)
          onDevice.value = new Map((r?.locales || []).map((x) => [x.id, x.onDevice]));
      })
      .catch(() => {
        if (revision === inventoryRevision) inventoryLoaded = false;
      });
  }
  onUnmounted(() => window.removeEventListener(refreshEvent, refresh));
  onUnmounted(() => window.removeEventListener("focus", focus));

  async function prepare(voice = false) {
    if (preparing.value) return;
    preparing.value = true;
    speechPreparing.value = voice;
    if (portable && !voice) pollResources();
    session.dismissError();
    try {
      if (portable) {
        if (!native.value) throw "本机服务没有响应，请重新检查语言资源。";
        if (voice) await call("downloadSpeech", route());
        else await prepareTranslation(route(), native.value);
        resourceNote.value = voice ? "请在系统中完成语音包安装。" : "请等待翻译包安装完成。";
      } else if (voice) {
        await invoke("prepare_apple_speech", { locale: settings.sourceLocale });
        inventoryLoaded = false;
        enumerate();
      } else await invoke("prepare_apple_translation", pairing());
    } catch (e) {
      report(e);
    } finally {
      preparing.value = false;
      await checkResources(true);
    }
  }

  async function checkForCapture(waitingForPermission: () => void) {
    await checkResources();
    // A native download notification can supersede the preflight while it awaits IPC.
    while (pending && !disposed) await pending;
    if (disposed) throw "窗口已关闭";
    if (portable && !native.value) throw "本机服务没有响应，请重新检查语言资源。";
    if (system.value && noSystem.value) throw "此设备暂不支持系统声音，请在声音来源中选择麦克风。";
    if (whisper.value && !speech.value?.whisperReady) throw "Whisper 模型未安装，请在引擎设置中下载。";
    if (!whisper.value && !service.value && speech.value?.localeOnDevice !== true)
      throw native.value?.speechHint || sourceName.value + "没有可用的本机识别资源，请先安装语音包。";
    if (legacyAuth.value) {
      if (speech.value?.authStatus === "restricted") throw "此设备限制了语音识别，可在设置中切换到 Whisper。";
      if (speech.value?.authStatus !== "notDetermined")
        throw "speech-permission-denied|请在「语音识别」中允许 VoxPerch。";
      waitingForPermission();
      try {
        await invoke("request_speech_authorization");
      } finally {
        await checkResources(true);
      }
      if (legacyAuth.value) throw "speech-permission-denied|尚未获得语音识别权限。";
    }
    if (apple.value && pack.value !== "installed")
      throw native.value?.translationHint || "翻译资源未就绪。请下载翻译包，或在字幕语言中选择仅转写。";
    return validated;
  }
  return {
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
    checkForCapture,
  };
}
