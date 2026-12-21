import config from "./vite.config";
import { defineConfig } from "vite";

export default defineConfig({
  ...config,
  base: "./",
  define: { "import.meta.env.VITE_PORTABLE": "true" },
  build: { outDir: "dist-portable", target: "chrome105" },
});
