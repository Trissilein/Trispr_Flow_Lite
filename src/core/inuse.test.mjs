// Run: node --test src/core   (Node 24 strips the types of inuse.ts itself)
import { test } from "node:test";
import assert from "node:assert/strict";
import { shown, sourceText, statusName, useLine } from "./inuse.ts";

const p = (extra = {}) => ({ label: "x", path: "D:\\AIModels\\speech\\m.bin", real: null, source: "provided", present: true, ...extra });

test("source: a module's answer is the models folder only inside it", () => {
  assert.equal(sourceText(p(), "D:\\AIModels"), "models folder");
  assert.equal(sourceText(p(), "d:/aimodels/"), "models folder", "case, slashes and a trailing one do not matter");
  assert.equal(sourceText(p({ path: "D:\\AIModels2\\m.bin" }), "D:\\AIModels"), "found", "a folder with the same start is another folder");
  assert.equal(sourceText(p({ path: "E:\\old\\m.bin" }), "D:\\AIModels"), "found");
  assert.equal(sourceText(p(), ""), "found");
  assert.equal(sourceText(p({ source: "own" }), "D:\\AIModels"), "own path");
  assert.equal(sourceText(p({ source: "dev" }), "D:\\AIModels"), "development path");
  assert.equal(sourceText(p({ source: "bundled" }), "D:\AIModels"), "included");
  assert.equal(sourceText(p({ source: "dev", present: false }), "D:\\AIModels"), "-", "a dev path that is not there is no source");
});

test("shown: the real target follows an arrow, only when there is one", () => {
  assert.equal(shown(p()), "D:\\AIModels\\speech\\m.bin");
  assert.equal(shown(p({ path: "C:\\spikes\\llama", real: "D:\\AIModels\\llama" })), "C:\\spikes\\llama \u2192 D:\\AIModels\\llama");
  assert.equal(shown(p({ path: null })), "none");
});

test("useLine: path, missing, nothing, off", () => {
  assert.equal(useLine(p()), "In use: D:\\AIModels\\speech\\m.bin");
  assert.equal(useLine(p({ present: false })), "In use: D:\\AIModels\\speech\\m.bin (missing)");
  assert.equal(useLine(p({ path: null, present: false })), "Nothing found or installed");
  assert.equal(useLine(undefined), "Off");
});

test("statusName: model file, engine with version, runtime folder, missing", () => {
  const at = (path) => p({ path });
  assert.equal(statusName(at("D:/M/ggml-large-v3-turbo.bin")), "large-v3-turbo");
  assert.equal(statusName(at("D:/M/Qwen3.5-4B-Q4_K_M.gguf")), "Qwen3.5-4B-Q4_K_M");
  assert.equal(statusName(at("D:/M/whisper//"), "v1.8.2 (tested build)", true), "whisper.cpp v1.8.2");
  assert.equal(statusName(at("D:/M/whisper"), "unknown", true), "whisper");
  assert.equal(statusName(at("D:/M/llama/b12569")), "llama.cpp b12569");
  assert.equal(statusName(at("D:/M/other")), "other");
  assert.equal(statusName(p({ present: false })), "Not installed");
});
