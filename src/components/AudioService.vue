<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { PhCaretDown } from "@phosphor-icons/vue";
import { invoke } from "@/ports/bridge";
import { useSettingsStore } from "@/stores/settings";
import type { AudioService } from "@/types";

const props = defineProps<{ locked: boolean }>();
const settings = useSettingsStore();
const open = ref(false);
const active = computed(() => settings.audioService);
const endpoint = ref(settings.state.audioEndpoint);
const model = ref(settings.state.audioModel);
const key = ref("");
const error = ref("");
const busy = ref(false);
const confirming = ref(false);

function close() {
  open.value = false;
  key.value = "";
  confirming.value = false;
  error.value = "";
}
watch(() => settings.asrMode, close);
watch(
  () => props.locked,
  (locked) => {
    if (locked) close();
  },
);
watch([endpoint, model, key], () => {
  confirming.value = false;
  error.value = "";
});

const destination = computed(() => {
  try {
    const base = endpoint.value.trim().replace(/\/+$/, "");
    if (!base || /[?#@\\\s]/.test(base)) return;
    const address = new URL(base);
    if (
      address.protocol !== "https:" &&
      !(address.protocol === "http:" && ["localhost", "127.0.0.1", "[::1]"].includes(address.hostname))
    )
      return;
    const normalized = address.href.replace(/\/+$/, "");
    return normalized.endsWith("/audio/transcriptions") ? normalized : normalized + "/audio/transcriptions";
  } catch {
    return;
  }
});
async function apply() {
  if (busy.value || props.locked) return;
  if (!destination.value) {
    error.value = "请填写 HTTPS 地址。本机服务可使用 http://127.0.0.1:端口/v1。";
    return;
  }
  if (
    !/^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$/.test(model.value.trim()) ||
    /\/\/|\.\.|[/:]$/.test(model.value.trim())
  ) {
    error.value = "请检查模型名称。";
    return;
  }
  if (!confirming.value) {
    confirming.value = true;
    return;
  }
  busy.value = true;
  try {
    const info = await invoke<AudioService>("enable_audio_service", {
      endpoint: destination.value,
      model: model.value.trim(),
      key: key.value.trim(),
      confirmed: true,
    });
    settings.enableAudioService(info);
    endpoint.value = info.endpoint;
    model.value = info.model;
    close();
  } catch (e) {
    error.value = String(e);
    confirming.value = false;
  } finally {
    busy.value = false;
  }
}
</script>
<template>
  <div class="engine-row audio-service">
    <div class="service-title">
      <label>
        <input
          type="radio"
          name="asr"
          data-testid="asr-service"
          :checked="!!active"
          :disabled="locked || busy"
          @click.prevent="open = true"
        />
        自定义转写服务
        <small>{{
          active ? active.model + " · " + active.endpoint.split("/")[2] : "发送有声片段，仅本次运行有效"
        }}</small>
      </label>
      <button
        type="button"
        :aria-expanded="open"
        :disabled="locked || busy"
        @click="open ? close() : (open = true)"
      >
        {{ open ? "收起" : "配置" }}<PhCaretDown :size="13" />
      </button>
    </div>
    <form v-if="open" @submit.prevent="apply" @keydown.esc.stop="close" autocomplete="off">
      <label class="url-field"
        >服务地址
        <input
          v-model="endpoint"
          data-testid="audio-endpoint"
          placeholder="https://example.com/v1"
          maxlength="2048"
          :disabled="busy"
          spellcheck="false"
        />
      </label>
      <label
        >音频模型
        <input
          v-model="model"
          data-testid="audio-model"
          placeholder="whisper-1"
          maxlength="128"
          :disabled="busy"
          spellcheck="false"
        />
      </label>
      <label
        >API Key
        <input
          v-model="key"
          type="password"
          data-testid="audio-key"
          autocomplete="new-password"
          placeholder="无需密钥可留空"
          maxlength="4096"
          :disabled="busy"
        />
      </label>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
      <p v-if="confirming" role="alert" class="confirm" data-testid="audio-confirm">
        开始字幕后，所选音源的有声片段（可含音乐、提示音和环境声）会发送至 <b>{{ destination }}</b
        >，使用 {{ model }} 转写。服务方可能留存音频或收费。请确认有权分享这些声音。
      </p>
      <p v-else>
        兼容 /audio/transcriptions
        接口，可填写基础地址或完整接口。只保存地址和模型名，密钥仅在本次运行中使用。
      </p>
      <div class="buttons">
        <button type="button" :disabled="busy" @click="close">取消</button>
        <button type="submit" :disabled="busy || locked" data-testid="apply-audio-service">
          {{ confirming ? "确认发送音频并启用" : "检查配置" }}
        </button>
      </div>
    </form>
  </div>
</template>

<style scoped src="../styles/engine-picker.css"></style>
<style scoped>
.audio-service {
  display: block;
  border-top: 0;
  border-radius: 0 0 12px 12px;
}
.service-title {
  display: flex;
  align-items: center;
  gap: 10px;
}
.audio-service form {
  display: grid;
  grid-template-columns: minmax(0, 1.6fr) minmax(0, 1fr) minmax(0, 1fr);
  gap: 10px 12px;
  margin: 4px 0 0 26px;
  padding-bottom: 14px;
  font-size: 12px;
  color: var(--subtle);
}
.engine-row form label {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  padding: 0;
  gap: 4px;
  font-size: 12px;
}
.engine-row form input {
  width: 100%;
  min-width: 0;
  height: 34px;
  padding-inline: 9px;
  color: var(--ink);
  font-size: 13px;
  background: #10161e;
  border: 1px solid #35485a;
  border-radius: 7px;
  cursor: text;
}
form p,
.buttons {
  grid-column: 1/-1;
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.confirm,
.error {
  color: #ffd3a1;
}
.buttons {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.buttons button[type="submit"] {
  background: var(--accent);
  color: #092336;
}
[aria-expanded="true"] svg {
  transform: rotate(180deg);
}
@container (max-width: 620px) {
  .audio-service form {
    grid-template-columns: 1fr 1fr;
    margin-left: 0;
  }
  .url-field {
    grid-column: 1/-1;
  }
}
</style>
