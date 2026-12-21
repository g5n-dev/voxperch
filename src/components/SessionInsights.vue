<script setup lang="ts">
import {
  PhBookmarkSimple,
  PhCaretRight,
  PhCheckSquare,
  PhCalendarBlank,
  PhX,
  PhNotebook,
} from "@phosphor-icons/vue";
import type { Appointment } from "@/notes/extract";
defineProps<{ marks: string[]; tasks: string[]; events: Appointment[]; demo: boolean; enabled: boolean }>();
const emit = defineEmits<{ close: []; open: [] }>();
</script>
<template>
  <aside class="sheet insights">
    <h2>
      {{ demo ? "会议演示" : "随听笔记"
      }}<button title="关闭" aria-label="关闭随听笔记" @click="emit('close')"><PhX size="18" /></button>
    </h2>
    <div class="inner">
      <section>
        <h3>
          <PhBookmarkSimple />我标记的重点 <small>{{ marks.length }}</small>
        </h3>
        <div class="empty" v-if="!marks.length">双击粒子、点书签或按 M，记下最近一句完整字幕。</div>
        <div v-for="(text, i) in marks" :key="i" class="entry">{{ text }}</div>
      </section>
      <section v-if="tasks.length">
        <h3><PhCheckSquare />待办</h3>
        <div class="entry" v-for="t in tasks" :key="t">{{ t }}</div>
      </section>
      <section v-if="events.length">
        <h3><PhCalendarBlank />日程候选</h3>
        <div v-for="(e, i) in events" :key="i" class="entry">
          {{ e.title }}<time>{{ e.date }} · {{ e.clock }}</time>
        </div>
      </section>
    </div>
    <p>
      {{
        demo
          ? "静音演示，不录音、不保存，也不写入日历。"
          : enabled
            ? "本机从原句预览待办和日程。停止字幕后生成纪要。"
            : "自动整理已关闭，停止时只保留标记的原句。"
      }}
    </p>
    <button v-if="!demo" class="more" @click="emit('open')">
      <PhNotebook size="16" />打开会议纪要<PhCaretRight size="13" />
    </button>
  </aside>
</template>
<style scoped>
.insights {
  display: flex;
  flex-direction: column;
  min-height: 0;
  padding: 15px 17px;
  text-align: left;
}
.inner {
  display: grid;
  grid-auto-rows: max-content;
  gap: 10px;
  min-height: min(80px, 100%);
  overflow: auto;
  scrollbar-width: thin;
  user-select: text;
}
h3,
.more {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--accent);
  font-size: 13px;
}
h3 small {
  margin-left: auto;
}
h2 button {
  display: grid;
  place-items: center;
  height: 26px;
  width: 26px;
}
.entry,
.empty {
  font-size: 13px;
  line-height: 1.6;
  margin-top: 5px;
  overflow-wrap: anywhere;
}
.empty,
time {
  color: var(--subtle);
}
time {
  display: block;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.more {
  margin-top: 10px;
  padding: 8px;
  justify-content: center;
  border-radius: 9px;
  background: #92e6ea10;
}
@media (max-width: 679px), (max-height: 599px) {
  .insights {
    padding: 12px 15px;
  }
  .inner {
    flex: none;
    min-height: auto;
    overflow: visible;
  }
}
</style>
