import { createPinia } from "pinia";
import { createApp } from "vue";

import OverlayView from "@/views/OverlayView.vue";
import "@/styles/global.css";

// 悬浮字幕窗入口：窗口 label = overlay（tauri.conf.json 无装饰/置顶/透明）。
createApp(OverlayView).use(createPinia()).mount("#app");
