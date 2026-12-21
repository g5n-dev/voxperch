<script setup lang="ts">
import { PhSpeakerHigh, PhMicrophone } from "@phosphor-icons/vue";
import { invoke } from "@/ports/bridge";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { AudioSourceKind } from "@/types";

const props = defineProps<{ running: boolean; busy: boolean; noSystem?: boolean }>();
const emit = defineEmits<{ busy: [boolean] }>();
const settings = useSettingsStore();
const session = useSessionStore();

async function pick(source: AudioSourceKind) {
  if (props.busy || settings.audioSource === source) return;
  session.dismissError();
  emit("busy", true);
  try {
    if (props.running) await invoke("set_audio_source", { source });
    settings.setAudioSource(source);
  } catch (e) {
    const [code, hint] = String(e).split("|");
    session.onError({ code: hint ? code : "audio-source-switch-failed", userHint: hint || code });
  } finally {
    emit("busy", false);
  }
}
</script>

<template>
  <div class="segment" aria-label="声音来源" role="group" data-testid="audio-source-picker">
    <button
      v-for="key in ['system', 'mic'] as const"
      :key="key"
      :disabled="busy || (noSystem && key === 'system')"
      :data-testid="'audio-source-' + key"
      :data-selected="settings.audioSource === key"
      :aria-pressed="settings.audioSource === key"
      @click="pick(key)"
    >
      <PhSpeakerHigh v-if="key === 'system'" size="17" /><PhMicrophone v-else size="17" />
      {{ key === "system" ? "系统声音" : "麦克风" }}
    </button>
  </div>
</template>
