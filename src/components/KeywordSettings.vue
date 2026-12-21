<script setup lang="ts">
import { nextTick, ref, watch, computed } from "vue";
import { useSettingsStore } from "@/stores/settings";
import { normalizeKeywords } from "@/composables/captionKeywords";

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ editing: [value: boolean] }>();
const settings = useSettingsStore();
const options = { off: "关", gentle: "轻微", bold: "明显" } as const;
const editing = ref(false);
const draft = ref("");
const input = ref<HTMLTextAreaElement>();
const words = computed(() =>
  draft.value
    .split(/[,，、;；\n]+/)
    .map((s) => s.trim())
    .filter(Boolean),
);
const clean = computed(() => normalizeKeywords(words.value));
const error = computed(() => {
  if (words.value.some((s) => Array.from(s).length > 20)) return "每个词最多 20 个字。";
  if (new Set(words.value.map((s) => s.toLowerCase())).size > 12) return "最多保存 12 个词。";
  if (words.value.some((s) => !/[\p{L}\p{N}]/u.test(s))) return "词语中需要包含文字或数字。";
  return "";
});
function edit(value: boolean) {
  editing.value = value;
  emit("editing", value);
  if (value) {
    draft.value = settings.state.keywords.join("、");
    nextTick(() => input.value?.focus());
  }
}
watch(
  () => props.open,
  (shown) => {
    if (!shown) edit(false);
  },
);
function save() {
  if (error.value) return;
  settings.setKeywords(clean.value);
  if (clean.value.length && settings.state.keywordEffect === "off") settings.setKeywordEffect("gentle");
  edit(false);
}
</script>
<template>
  <div class="keyword-control">
    <span>重点词</span>
    <div class="strength" role="group" aria-label="重点词效果">
      <button
        type="button"
        v-for="(name, code) in options"
        :key="code"
        :aria-pressed="settings.state.keywordEffect === code"
        :data-testid="'effect-' + code"
        @click="settings.setKeywordEffect(code)"
      >
        {{ name }}
      </button>
    </div>
    <button
      type="button"
      class="manual"
      :aria-expanded="editing"
      data-testid="edit-keywords"
      @click="edit(!editing)"
    >
      自选词{{ settings.state.keywords.length ? " " + settings.state.keywords.length : "" }}
    </button>
  </div>
  <form v-if="editing" class="term-editor" @submit.prevent="save" @keydown.esc.stop.prevent="edit(false)">
    <label
      >优先突出这些词
      <textarea
        ref="input"
        v-model="draft"
        :spellcheck="false"
        rows="3"
        placeholder="人名、片名、专业术语…用逗号或换行分隔"
        aria-label="自选重点词"
        maxlength="600"
      ></textarea>
    </label>
    <small v-if="error" role="alert">{{ error }}</small>
    <small v-else>{{ clean.length }} / 12 · 仅保存在本机，清空并保存可移除</small>
    <div class="apply">
      <button type="button" @click="edit(false)">取消</button>
      <button type="submit" :disabled="!!error" data-testid="save-keywords">保存</button>
    </div>
  </form>
</template>
<style scoped>
.keyword-control,
.strength,
.apply {
  display: flex;
  align-items: center;
}
.keyword-control {
  min-height: 34px;
  justify-content: space-between;
  gap: 7px;
  color: #cfdeeb;
  margin-top: 6px;
  font-size: 13px;
}
.strength {
  padding: 2px 3px;
  border-radius: 8px;
  background: #0e1824;
  gap: 1px;
  flex: 1;
  max-width: 174px;
}
.strength button {
  flex: 1;
  border-radius: 6px;
  font-size: 12px;
  color: #abbccd;
  height: 25px;
}
.strength button[aria-pressed="true"] {
  background: #273c4e;
  color: var(--accent);
  font-weight: 550;
}
.manual {
  color: var(--accent);
  font-size: 12px;
  min-height: 28px;
  padding-inline: 4px;
}
.manual:hover,
.manual[aria-expanded="true"] {
  text-decoration: underline;
  text-underline-offset: 3px;
}
.term-editor {
  margin-block: 10px 5px;
}
.term-editor label {
  color: #daebf6;
  font-size: 13px;
}
textarea {
  display: block;
  width: 100%;
  border-radius: 8px;
  border: 1px solid var(--edge);
  background: #0d1723;
  padding: 8px;
  margin-block: 6px;
  font-size: 14px;
  user-select: text;
  resize: none;
}
small {
  font-size: 12px;
  color: #a4b9ca;
}
small[role="alert"] {
  color: #ffc788;
}
.apply {
  gap: 8px;
  justify-content: flex-end;
  margin-top: 11px;
}
.apply button {
  padding: 5px 15px;
  border-radius: 7px;
  border: 1px solid #35475b;
}
.apply button[type="submit"] {
  background: var(--accent);
  color: #102732;
}
</style>
