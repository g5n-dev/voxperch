<script setup lang="ts">
import { ref, watch } from "vue";
import { PhArrowUpRight, PhShieldCheck, PhSpinnerGap } from "@phosphor-icons/vue";
import { invoke } from "@/ports/bridge";
import { permissionNames, permissionPath, type PermissionKind } from "@/composables/permissions";

const props = defineProps<{ kind: PermissionKind; detailed?: boolean }>();
const busy = ref(false);
const failed = ref(false);
watch(
  () => props.kind,
  () => (failed.value = false),
);

async function open() {
  if (busy.value) return;
  const kind = props.kind;
  busy.value = true;
  failed.value = false;
  try {
    await invoke("open_permission_guide", { kind });
  } catch {
    if (props.kind === kind) failed.value = true;
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <span class="permission">
    <button
      type="button"
      :disabled="busy"
      :data-testid="'permission-' + kind"
      :title="permissionPath(kind)"
      :aria-label="'打开' + permissionNames[kind] + '权限设置'"
      @click="open"
    >
      <PhSpinnerGap v-if="busy" class="spinner" size="15" />
      <PhShieldCheck v-else-if="!detailed" size="16" />
      {{ detailed ? permissionNames[kind] : "权限引导" }}
      <PhArrowUpRight size="13" weight="bold" />
    </button>
    <small v-if="failed" role="status">请手动前往{{ permissionPath(kind) }}</small>
  </span>
</template>

<style scoped>
.permission {
  display: inline-flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 5px;
  min-width: 0;
}
.console .permission button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  min-height: 32px;
  padding: 5px 10px;
  color: var(--accent);
  font-size: 13px;
  font-weight: 550;
  background: #71dbe810;
  border: 1px solid #85e1ef35;
  border-radius: 9px;
}
.console .permission button:hover {
  color: #dcfbff;
  border-color: #86e1ec75;
  background: #71dbe820;
}
.permission small {
  max-width: 22em;
  font-size: 12px;
  color: #ffdda9;
  white-space: normal;
  overflow-wrap: anywhere;
}
.source-sheet .permission {
  margin-top: 10px;
  border-top: 1px solid #ccdff11a;
  width: 100%;
  padding-top: 5px;
}
.source-sheet .permission button {
  width: 100%;
  padding: 5px 4px 0;
  background: transparent;
  border: 0;
  justify-content: flex-start;
  gap: 9px;
}
.source-sheet .permission button svg:last-child {
  margin-left: auto;
}
.message .permission {
  flex-shrink: 0;
}
.message .permission button {
  color: #ffddbd;
  border-color: #ffdbb54a;
  background: #ffd8a40c;
}
@media (pointer: coarse) {
  .console .permission button {
    min-height: 42px;
  }
}
</style>
