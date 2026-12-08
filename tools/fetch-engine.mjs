// Puts the speech engine (whisper.cpp Vulkan build) where the installer ships it from:
// src-tauri/resources/engine/ (tauri.conf.json `bundle.resources`, next to the exe as `engine\`).
//
// Why: the manifest points at a private GitHub release, so a fresh install could not download the engine.
// The installer carries it instead; the download stays the update path.
//
// The zip comes from the release named in components/manifest.json (component `whisper-vulkan`) through an
// authenticated `gh` (locally: `gh auth login`; CI: GH_TOKEN). Size and sha256 of the zip and of every file inside
// are checked against the manifest; nothing is unpacked into the folder before that. A folder that already
// matches is left alone (no network). Usage: node tools/fetch-engine.mjs [--force]
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const dest = join(root, 'src-tauri', 'resources', 'engine');
const ID = 'whisper-vulkan';

const sha256 = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const fail = (msg) => {
  console.error(`fetch-engine: ${msg}`);
  process.exit(1);
};

/** Every file of the pack in `dir` has the size and sha256 of the manifest. */
function matches(dir, contents) {
  return contents.every((f) => {
    const p = join(dir, f.name);
    return existsSync(p) && statSync(p).size === f.size && sha256(p) === f.sha256;
  });
}

const manifest = JSON.parse(readFileSync(join(root, 'components', 'manifest.json'), 'utf8'));
const engine = manifest.components.find((c) => c.id === ID);
if (!engine) fail(`components/manifest.json has no component ${ID}`);
const [zip] = engine.files;
const contents = engine.contents ?? [];
if (!zip || contents.length === 0) fail(`${ID} needs a file and its contents in the manifest`);

if (!process.argv.includes('--force') && matches(dest, contents)) {
  console.log(`fetch-engine: ${dest} already holds ${ID} ${engine.version}; nothing to do.`);
  process.exit(0);
}

const url = zip.url.match(/^https:\/\/github\.com\/([^/]+\/[^/]+)\/releases\/download\/([^/]+)\/([^/]+)$/);
if (!url) fail(`${zip.url} is not a GitHub release asset URL`);
const [, repo, tag, asset] = url;

const work = mkdtempSync(join(tmpdir(), 'tfl-engine-'));
try {
  console.log(`fetch-engine: gh release download ${tag} (${asset}) from ${repo}`);
  const got = spawnSync('gh', ['release', 'download', tag, '-R', repo, '-p', asset, '--dir', work, '--clobber'], {
    stdio: 'inherit',
    windowsHide: true,
  });
  if (got.error) fail(`cannot run gh (${got.error.message}). Install the GitHub CLI and run "gh auth login", or set GH_TOKEN.`);
  if (got.status !== 0) fail(`gh release download failed (exit ${got.status}). Is gh logged in with access to ${repo}?`);

  const file = join(work, basename(asset));
  if (!existsSync(file)) fail(`gh did not write ${file}`);
  if (statSync(file).size !== zip.size) fail(`${asset}: size ${statSync(file).size}, manifest says ${zip.size}`);
  if (sha256(file) !== zip.sha256) fail(`${asset}: sha256 does not match the manifest`);

  // bsdtar (System32) unpacks zip; the `tar` first on the PATH may be GNU tar (Git for Windows), which cannot.
  const tar = process.platform === 'win32' ? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'tar.exe') : 'bsdtar';
  const out = join(work, 'unpacked');
  mkdirSync(out);
  const un = spawnSync(tar, ['-xf', file, '-C', out], { stdio: 'inherit', windowsHide: true });
  if (un.error || un.status !== 0) fail(`cannot unpack ${asset} (${un.error?.message ?? `exit ${un.status}`})`);
  if (!matches(out, contents)) fail(`${asset}: a file inside does not match the manifest's contents`);

  // Replace the folder but keep what git tracks in it (.gitkeep).
  mkdirSync(dest, { recursive: true });
  for (const name of readdirSync(dest)) if (name !== '.gitkeep') rmSync(join(dest, name), { recursive: true, force: true });
  for (const f of contents) cpSync(join(out, f.name), join(dest, f.name));
  console.log(`fetch-engine: ${contents.length} files of ${ID} ${engine.version} are in ${dest}`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
