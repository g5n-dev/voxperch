import { fileURLToPath, URL } from "node:url";

import vue from "@vitejs/plugin-vue";
import tailwindcss from "@tailwindcss/vite";
// vitest 4 起需从 vitest/config 导入 defineConfig 以获得 test 字段类型（vitest 3 依赖模块增强的方式已移除）
import { defineConfig } from "vitest/config";

// 双入口构建：overlay（悬浮字幕）与 settings（设置窗）各自挂载对应视图。
// Tauri 侧窗口 webview_url 使用 {entry}.html，Vite 多页输入与之一一对应。
export default defineConfig({
  plugins: [vue(), tailwindcss()],
  clearScreen: false,
  envPrefix: ["VITE_", "TAURI_ENV_*"],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  server: {
    port: 1421,
    strictPort: true,
  },
  build: {
    target: "safari16",
    rollupOptions: {
      input: {
        overlay: fileURLToPath(new URL("./overlay.html", import.meta.url)),
        settings: fileURLToPath(new URL("./settings.html", import.meta.url)),
      },
    },
  },
  test: {
    environment: "jsdom",
    // Node 25's empty global localStorage shadows jsdom's per-window implementation.
    execArgv: process.allowedNodeEnvironmentFlags.has("--no-experimental-webstorage")
      ? ["--no-experimental-webstorage"]
      : [],
    include: ["src/**/*.spec.ts"],
  },
});
