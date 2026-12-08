# Releasing

How a version reaches users, and what only the owner can do. Written 2026-11-25. Nothing here has run yet: the two workflows (`.github/workflows/engine-pack.yml`, `release.yml`) were checked for syntax and their steps were run by hand on the home PC (see "What was checked"), but never on GitHub. Windows minutes cost double while the repository is private, so every step that runs a workflow comes after step 1.

Steps marked **owner** need your GitHub account, your terminal or your decision. No agent may do them; never paste a key or password into a chat.

## Where things live

| What | Where | Who writes it |
|---|---|---|
| Installer, `latest.json`, update signature | GitHub release `vX.Y.Z` of `Trissilein/Trispr_Flow_Lite` (the "latest" release) | `release.yml` |
| Speech engine pack (whisper-server, Vulkan) | GitHub pre-release `engine-whisper-vulkan-vX.Y.Z` (never "latest") | `engine-pack.yml` |
| Models | Hugging Face, URLs pinned to a commit in `components/manifest.json` | by hand, when a model changes |
| llama.cpp runtime | the llama.cpp releases, pinned by checksum in the manifest | by hand |
| What the app trusts | the public key in `src-tauri/tauri.conf.json` (updates), the sizes and sha256 in the embedded manifest (engine, models, runtime) | you |

The app looks for a new version only when you click "Check now" in Settings, Engine, Updates (or the tray entry "Check for updates"): one request to `https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest/download/latest.json`. Nothing runs at the start or on a timer.

## One-time setup

1. **Owner: make the repository public.** GitHub, Settings, General, Danger Zone, "Change visibility". Look through the history first for anything private (keys, tokens, paths, names). Merge `build/mvp-1` into `main` before or right after, and let CI pass on `main` once.
2. **Owner: check Actions.** Settings, Actions, General: Actions allowed. The workflows ask for the permissions they need (`contents: write` to create draft releases); the repository default can stay "read".
3. **Owner: create the update signing key and the two secrets, in your own terminal.**

   ```powershell
   npm run tauri signer generate -- -w "$env:USERPROFILE\.tauri\trispr-flow-lite.key"
   ```

   It asks for a password. Write down both the key file and the password in your password manager. If either is lost, installed apps can never accept an update again (they trust only this key; users would have to install by hand once). Then set the secrets (GitHub CLI, logged in as you):

   ```powershell
   Get-Content -Raw "$env:USERPROFILE\.tauri\trispr-flow-lite.key" | gh secret set TAURI_SIGNING_PRIVATE_KEY
   Read-Host "Key password" -MaskInput | gh secret set TAURI_KEY_PASSWORD   # GitHub refused the longer name TAURI_SIGNING_PRIVATE_KEY_PASSWORD with HTTP 500 after the repo was recreated (2026-11-25)
   ```
4. **Owner (or an agent, the key is public): paste the public key.** Open `trispr-flow-lite.key.pub`, copy its whole content (one line) and replace the placeholder `REPLACE_WITH_UPDATER_PUBLIC_KEY ...` in `src-tauri/tauri.conf.json`, `plugins.updater.pubkey`. Commit. `release.yml` stops with an error while the placeholder is there.

## Publish the speech engine pack (once, and again for a new whisper.cpp)

whisper.cpp publishes no Windows Vulkan binary, so we build it.

5. **Owner: run the workflow** (it needs your account; it takes about 10 minutes):

   ```powershell
   gh workflow run engine-pack.yml -f whisper_tag=v1.9.5 -f whisper_commit=d1be6fde11ac6e0407606b4e42fe72d34add8037
   gh run watch
   ```

   The build fetches whisper.cpp by that commit and stops if the tag no longer points at it. For another version, resolve the commit yourself and look at what changed upstream first: `git ls-remote https://github.com/ggml-org/whisper.cpp 'refs/tags/v1.9.5^{}'` (the line with `^{}` is the commit; v1.9.5 is `d1be6fde...`). The job token is given only to the first and the last step, not to the Vulkan SDK installer, CMake or the compiler.
   It installs the Vulkan SDK 1.4.363.0 (pinned by sha256), builds whisper.cpp with the same flags as the tested pack (MSVC, AVX2/FMA/F16C/BMI2, no OpenMP, shared libraries), starts `whisper-server --help` as a smoke test, zips the six files plus the whisper.cpp licence, and creates the **draft pre-release** `engine-whisper-vulkan-v1.9.5` with `whisper-vulkan-win64.zip` and `manifest-snippet.json`. The snippet is also printed in the run summary.
6. **Owner: try the pack before anyone else gets it.** A draft's files cannot be downloaded without your login, so download it (`gh release download engine-whisper-vulkan-v1.9.5 -p whisper-vulkan-win64.zip`), unpack it into a folder and set `TFL_ENGINE_DIR` to it for a `npm run app` build, or put the zip's `file://` URL into a copy of the manifest and start the dev exe with `TFL_MANIFEST`. Dictate once on a PC with a GPU. The runner has none, so the workflow only proves that the server starts.
7. **Owner: publish it, then flip the manifest.** Edit the draft on GitHub and click "Publish release" (it stays a pre-release; leave it so, see below). Then, in `components/manifest.json`, component `whisper-vulkan`: replace `version`, `min_safe_version`, `files`, `contents`, `upstream` and `build` with the content of `manifest-snippet.json`, and **remove `"available": false`** (or set it to `true`). Commit, merge to `main`. `release.yml` refuses to run while `available` is false or the old checksum is still there.
7a. **Owner: run the runtime pack workflow** (about 2 minutes, nothing is compiled). The refinement runtime (`llama-server-vulkan`) is the upstream llama.cpp zip, which needs the VC++ runtime but ships none; this workflow makes our own copy with the three DLLs added:
   ```
   gh workflow run runtime-pack.yml -f llama_tag=b12569 -f upstream_sha256=ab6f201bb8a4ce4d4c80bf198126793e54a9ea5e37865acd9bf190c9a8f4e9d7
   ```
   It downloads `llama-b12569-bin-win-vulkan-x64.zip`, stops if its sha256 differs from the pinned one (the value now in the manifest), copies the three DLLs from the runner's MSVC redist folder (same code as the engine pack), starts `llama-server --version` as a smoke test, zips everything with the upstream licence files, and creates the **draft pre-release** `runtime-llama-vulkan-b12569` with `llama-vulkan-win64.zip` and `manifest-snippet.json`. Same checks as step 6: download the draft, try it with a real refinement on a PC with a GPU, then publish it (stays a pre-release).
7b. **Owner: flip the manifest for the runtime.** In `components/manifest.json`, component `llama-server-vulkan`: replace `version`, `min_safe_version`, `files`, `contents` and `upstream` with the content of that `manifest-snippet.json`; keep `requires`, `provides` and `selftest` as they are. Commit, merge to `main`. Not run on GitHub yet.

Why a pre-release: GitHub's "latest release" is what `releases/latest/download/latest.json` follows. An engine release that became "latest" would break app updates. A pre-release can never be "latest". Do not untick "pre-release" on the engine release.

## Release the app

8. Raise the version in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json` (the same number), give `CHANGELOG.md` a section `## X.Y.Z (date)` (its text becomes the update notes), run `npm run check`, merge to `main`.
9. **Owner: tag and push.** This starts `release.yml` (about 25 minutes):

   ```powershell
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

   The workflow checks that tag, the three version fields, the public key, the engine pack and the changelog fit together, builds the installer without the developer paths and without your key or the job token (so no npm or cargo build script can read them), then signs the installer in a separate step that holds only the key (`tauri signer sign --app-version X.Y.Z`, writes `<installer>.sig`), and creates the **draft release** `vX.Y.Z` with `Trispr-Flow-Lite_X.Y.Z_x64-setup.exe`, its `.sig` and `.sha256`, and `latest.json`.
10. **Owner: look at the draft, then publish.** Download the installer and try it on a clean Windows 11 PC or VM (install, the setup card downloads the engine and the model, dictate, uninstall with and without "also remove my data"). Check that `latest.json` names the installer by its URL and carries a signature. Click "Publish release". From this moment every app that clicks "Check now" is offered the version. A check afterwards: `curl -sL https://github.com/Trissilein/Trispr_Flow_Lite/releases/latest/download/latest.json`.
11. **Owner: after the first release with the updater, test an update once.** Install the first version, publish the second, click "Check now" and "Install and restart" in the installed app. Two things only this test can show: that the passive installer replaces the running app and starts it again, and that the signature check with `requireSignedVersion` accepts what `tauri signer sign --app-version` wrote (the format is the same as what `tauri build` writes: see "What was checked", but only this test runs it against the app). If the second fails on GitHub, set `requireSignedVersion` to `false` in `tauri.conf.json` and release again.

## What was checked, and what not (2026-11-25)

- `engine-pack.yml` and `release.yml`: YAML syntax (`yaml-lint`), every PowerShell step parses. Not run on GitHub.
- The engine recipe: built on the home PC from the `v1.9.5` tag with the same flags and the same Vulkan SDK (MSVC 19.52, 100 seconds). It produced exactly the six files of the old pack; `whisper-server` with `ggml-tiny.bin` transcribed `jfk.wav` correctly on the RTX 5070 Ti through Vulkan. The workflow's "collect, smoke test, hash" step was run on that output and printed the snippet. The silent install of the Vulkan SDK on the runner (`--accept-licenses --default-answer --confirm-command install`) was not run: it is the way llama.cpp's own CI installs it, and the installer file's sha256 was checked against LunarG's published value by downloading it.
- The pack carries the VC++ runtime (`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`, copied from the runner's MSVC redist folder next to `whisper-server.exe` and listed in `contents`); it still needs the system Vulkan loader. This copy step has not run yet (the workflow was not run after the change). The old six-file pack, already referenced by the manifest, has no runtime. The app itself imports only the UCRT.
- The signed installer: `npm run bundle:release` on the home PC with a throw-away key pair (public key swapped in with a second `--config`; the placeholder in `tauri.conf.json` is rejected by the CLI on purpose) produced the installer and its `.sig`; the signature's trusted comment names `version:0.6.0`, which is what `requireSignedVersion` compares. The plain `npm run bundle` still needs no key. `latest.json` was generated from a dummy signature by `tools/ci/latest-json.mjs` (notes come from the CHANGELOG section). The installer was not run.
- The signing step of `release.yml` (SEC7-2, 2026-11-25): its `run` block was extracted from the workflow file and run on a dummy file with a throw-away key (`TAURI_SIGNING_PRIVATE_KEY` as the key text, password in the second variable). It wrote `<file>.sig`; decoded, the trusted comment reads `timestamp:... file:Trispr Flow Lite_0.7.0_x64-setup.exe version:0.7.0`, the same four-line minisign layout that `tauri build` wrote in the 0.6.0 check above. Not run on GitHub, and a signature made this way was not yet installed by an app.
- Ordinary windows cannot call the plugin: from the settings window, `plugin:updater|check` and `plugin:updater|download_and_install` are refused ("not allowed").
- The app's update check was run against a local mock server (`TFL_UPDATER_ENDPOINT`, debug build): no request at the start, one request per "Check now", row "App 0.7.0 available" with "Install and restart"; the install button is refused in a development build. The download, the signature check and the installer run were not tried against a real release.

## If something goes wrong

- A bad release was published: edit it on GitHub and set it back to draft (or delete it). `latest` then points at the release before it. Apps that already installed it need a newer version.
- The engine pack is wrong: delete the draft or release, fix, run step 5 again; the manifest of an app that shipped with the old checksum refuses the new file, so a manifest fix needs an app release.
- The update key is lost or leaked: generate a new pair and ship it with a normal installer (users install by hand once); remove the old secrets.
