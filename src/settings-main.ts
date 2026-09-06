import { createPinia } from "pinia";
import { createApp } from "vue";

import SettingsView from "@/views/SettingsView.vue";
import "@/styles/global.css";

// 设置窗入口：窗口 label = settings（标准窗体，按需从托盘打开）。
createApp(SettingsView).use(createPinia()).mount("#app");
