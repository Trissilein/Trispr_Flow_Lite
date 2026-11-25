import { defineConfig } from "vite";
import { existsSync, readdirSync } from "node:fs";
import { resolve } from "node:path";

// One HTML entry per window. A window label in Rust maps to the path below
// (see docs/ARCHITECTURE.md, "Windows"). Module windows need no line here:
// every `src/modules/<name>/window.html` becomes the entry `module-<name>`.
const root = resolve(import.meta.dirname, "src");
const modules = resolve(root, "modules");

const moduleWindows = Object.fromEntries(
  readdirSync(modules, { withFileTypes: true })
    .filter((d) => d.isDirectory() && existsSync(resolve(modules, d.name, "window.html")))
    .map((d) => [`module-${d.name}`, resolve(modules, d.name, "window.html")]),
);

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
        overlay: resolve(modules, "overlay/index.html"),
        ...moduleWindows,
      },
    },
  },
});
