import { defineConfig } from "vite";
import { resolve } from "node:path";

// One HTML entry per window. A window label in Rust maps to the path below
// (see docs/ARCHITECTURE.md, "Windows"). Adding a window = one line here.
const root = resolve(import.meta.dirname, "src");

export default defineConfig({
  root,
  base: "./",
  clearScreen: false,
  build: {
    outDir: resolve(import.meta.dirname, "dist"),
    emptyOutDir: true,
    target: "es2022",
    rollupOptions: {
      input: {
        settings: resolve(root, "settings/index.html"),
        overlay: resolve(root, "modules/overlay/index.html"),
      },
    },
  },
});
