// Copies the finished build output into the flat folder <repo>/out/.
// Usage: node tools/collect-out.mjs app | bundle
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const outDir = join(root, 'out');
const { version } = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));

const installerName = `Trispr Flow Lite_${version}_x64-setup.exe`;
const jobs = {
  app: {
    source: join(root, 'src-tauri', 'target', 'release', 'trispr-flow-lite.exe'),
    name: 'trispr-flow-lite-dev.exe',
    hint: 'Run "npm run app" first.',
  },
  bundle: {
    source: join(root, 'src-tauri', 'target', 'installer', 'release', 'bundle', 'nsis', installerName),
    name: installerName,
    hint: 'Run "npm run bundle" first.',
  },
};

const mode = process.argv[2];
const job = jobs[mode];
if (!job) {
  console.error(`collect-out: unknown mode "${mode ?? ''}". Use "app" or "bundle".`);
  process.exit(2);
}

if (!existsSync(job.source) || !statSync(job.source).isFile()) {
  console.error(`collect-out: source file missing: ${job.source}`);
  console.error(`collect-out: ${job.hint}`);
  process.exit(1);
}

mkdirSync(outDir, { recursive: true });
const target = join(outDir, job.name);

// Old copies a running exe was moved aside to (see below); they go once nothing runs them.
for (const name of readdirSync(outDir).filter((n) => n.startsWith(`${job.name}.old-`))) {
  try { rmSync(join(outDir, name)); } catch { /* still running */ }
}
try {
  copyFileSync(job.source, target);
} catch (err) {
  // A running exe cannot be overwritten, but Windows lets it be renamed: move it aside, then copy.
  try {
    renameSync(target, `${target}.old-${Date.now()}`);
    copyFileSync(job.source, target);
    console.log('collect-out: the old exe is still running; it keeps running until you restart it');
  } catch {
    console.error(`collect-out: could not write ${target}: ${err.message}`);
    console.error('collect-out: is the old file still running or open in another program?');
    process.exit(1);
  }
}

if (mode === 'bundle') {
  // Keep exactly one installer in out/: remove installers of other versions after the copy succeeded.
  const stale = readdirSync(outDir).filter(
    (name) => /^Trispr Flow Lite_.+_x64-setup\.exe$/.test(name) && name !== basename(target),
  );
  for (const name of stale) {
    rmSync(join(outDir, name));
    console.log(`collect-out: removed older installer ${join(outDir, name)}`);
  }

  // Optional hand-out folder (TFL_DIST_DIR): <dir>/<version>/ with the installer and SHA256.txt,
  // older version folders removed so only the current installer is handed out.
  const dist = process.env.TFL_DIST_DIR;
  if (dist) {
    const versionDir = join(dist, version);
    mkdirSync(versionDir, { recursive: true });
    copyFileSync(target, join(versionDir, installerName));
    const sha = createHash('sha256').update(readFileSync(target)).digest('hex');
    writeFileSync(join(versionDir, 'SHA256.txt'), `${sha}  ${installerName}\n`);
    for (const name of readdirSync(dist).filter((n) => /^\d+\.\d+\.\d+$/.test(n) && n !== version)) {
      rmSync(join(dist, name), { recursive: true });
      console.log(`collect-out: removed older hand-out ${join(dist, name)}`);
    }
    console.log(`collect-out: hand-out ${versionDir}`);
  }
}

console.log(`collect-out: ${target}`);
