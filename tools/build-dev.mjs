// Release build of the dev exe (`npm run app`): `dev-paths` and its own app identifier, so it never shares the
// single-instance lock or the WebView2 folder with the installed app (tauri-build and generate_context read TAURI_CONFIG).
import { spawnSync } from 'node:child_process';

const env = { ...process.env, TAURI_CONFIG: JSON.stringify({ identifier: 'com.trispr.flow.lite.dev' }) };
const args = ['build', '--manifest-path', 'src-tauri/Cargo.toml', '--release', '--features', 'dev-paths', '-j', '4'];
process.exit(spawnSync('cargo', args, { env, stdio: 'inherit', windowsHide: true }).status ?? 1);
