// Guards for the installer template (npm run test:installer, part of npm run check). Data was lost at an upgrade
// (2026-11-27) because the reinstall page ran the old uninstaller with its "remove my data" box and that deleted
// the folders for good. These checks read the NSIS sources as text: no installer or uninstaller is ever run.
//   1. PageLeaveReinstall always passes /UPDATE /P to the old uninstaller.
//   2. Nothing in the template or the hooks deletes the data folders with `RmDir /r` or `rd /s`: they go to the Recycle Bin.
//   3. The uninstall command itself is valid PowerShell (run against an empty profile folder: nothing is touched).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const root = join(import.meta.dirname, "..", "src-tauri");
const template = readFileSync(join(root, "installer", "installer.nsi"), "utf8");
const hooks = readFileSync(join(root, "installer-hooks.nsh"), "utf8");
const code = (s) => s.split("\n").filter((l) => !l.trim().startsWith(";")).join("\n");

/** The body of `Function PageLeaveReinstall` (up to its `FunctionEnd`). */
const reinstall = template.slice(template.indexOf("Function PageLeaveReinstall"), template.indexOf("FunctionEnd", template.indexOf("Function PageLeaveReinstall")));

test("the reinstall page always runs the old uninstaller with /UPDATE /P", () => {
  assert.match(code(reinstall), /StrCpy \$R1 "\$R1 \/UPDATE \/P"/);
  // not conditional on the installer's own mode any more
  assert.doesNotMatch(code(reinstall), /IfThen \$UpdateMode = 1 \$\{\|\} StrCpy \$R1/);
  assert.doesNotMatch(code(reinstall), /IfThen \$PassiveMode = 1 \$\{\|\} StrCpy \$R1/);
  // and it still runs the uninstaller after building the line
  assert.ok(code(reinstall).indexOf("/UPDATE /P") < code(reinstall).lastIndexOf("ExecWait '$R1' $0"));
});

test("no recursive delete targets the data folders; the hook uses the Recycle Bin", () => {
  for (const [name, text] of [["installer.nsi", code(template)], ["installer-hooks.nsh", code(hooks)]]) {
    for (const line of text.split("\n")) {
      if (!/\$LOCALAPPDATA|\$APPDATA|BUNDLEID|TrisprFlowLite/.test(line)) continue;
      assert.doesNotMatch(line, /RmDir\s+\/r/i, `${name}: ${line.trim()}`);
      assert.doesNotMatch(line, /\brd\s+\/s\b|\brmdir\s+\/s\b|Remove-Item|DeleteDirectory\([^)]*'DeleteDirectory'/i, `${name}: ${line.trim()}`);
    }
  }
  assert.doesNotMatch(code(template), /RmDir \/r "\$(LOCAL)?APPDATA\\\$\{BUNDLEID\}"/);
  const hook = code(hooks);
  assert.match(hook, /SendToRecycleBin/);
  assert.match(hook, /TrisprFlowLite/);
  assert.match(hook, /\$DeleteAppDataCheckboxState = 1/);
  assert.match(hook, /\$UpdateMode <> 1/, "the update gate stays");
  // never the user's own models folder
  assert.doesNotMatch(hook, /\$ModelsDir.*Delete/);
});

/** The `-Command "..."` text of the uninstall hook as PowerShell sees it (`$$` is NSIS for `$`). */
function psCommand(bundleId) {
  const m = /-Command "([^"]+)"`/.exec(hooks);
  assert.ok(m, "the hook has one PowerShell command");
  return m[1].replaceAll("$$", "$").replaceAll("${BUNDLEID}", bundleId);
}

export function runHook(profile) {
  const env = { ...process.env, LOCALAPPDATA: join(profile, "local"), APPDATA: join(profile, "roaming") };
  const exe = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  return spawnSync(exe, ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", psCommand("com.trispr.flow.lite")], { env, windowsHide: true, encoding: "utf8" });
}

test("the uninstall command is valid PowerShell and leaves a profile without our folders alone", { skip: process.platform !== "win32" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "tfl-installer-"));
  try {
    const r = runHook(dir);
    assert.equal(r.status, 0, r.stderr);
    assert.equal(r.stderr.trim(), "");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});


test("models page searches after it is shown, offers radios, and POSTINSTALL reads the setup exit code", () => {
  const h = code(hooks);
  assert.match(h, /NSD_CreateTimer\} ModelsSearchTick/);
  assert.match(h, /Searching for existing Whisper models/);
  assert.match(h, /Use the models found in \$ModelsFound/);
  assert.match(h, /Download a fresh copy \(about 1\.6 GB\)/);
  assert.match(h, /Function ModelsPageLeave[\s\S]*NSD_GetState\} \$ModelsRadioFound/);
  const post = h.slice(h.indexOf("NSIS_HOOK_POSTINSTALL"));
  assert.match(post, /--setup\$R1'\s+Pop \$0\s+[\s\S]*\$\{If\} \$0 != 0[\s\S]*StrCpy \$SetupFailed 1/);
  assert.match(code(template), /MUI_PAGE_CUSTOMFUNCTION_SHOW FinishShow/);
});
