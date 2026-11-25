# Security delta audit 0.7.0

Date: 2026-11-25. Scope: everything after the review of 2026-11-23 (`git log 95fde61..HEAD`, 0.4.0 to 0.7.0), audited at commit `2daf415` (HEAD of `build/mvp-1`). The fixes and accepted risks in [STATUS.md](STATUS.md) "Security notes for a release" are not repeated here. Code was only read; the proofs below that ran something ran small test programs in a scratch folder, never the app and never `%LOCALAPPDATA%\TrisprFlowLite`.

Rule for every finding: a program that already runs under the user's account is an accepted risk, so it counts here only when it crosses into something that account could not do on its own (administrator rights, other accounts, other PCs, or data the user did not mean to lose).

## Summary

| ID | Severity | What | Blocks a public release |
|---|---|---|---|
| SEC7-1 | medium | Uninstall "remove my data" follows junctions and symlinks: it deletes what a link inside the data folder points to | yes (3-line fix) |
| SEC7-2 | medium | Release workflow: the update signing key and a write token are readable by every build script and npm/cargo dependency | no, but fix before the first signed release (the key cannot be swapped later) |
| SEC7-3 | low | Engine pack workflow: write token in the environment of the third-party build; whisper.cpp is fetched by a movable tag | no |
| SEC7-4 | low | History: `.bad-*` copies outlive Delete, Clear and the retention; first-name month files survive "Delete month" until they are loaded | no (one line in the release notes) |
| SEC7-I | info | Checked and found sound: self-updater, DPAPI, history paths, version delete, autostart, menu hooks, action pinning, manifest flow | no |

Open leftovers from STATUS (I1, I2, IPv6, `module_call`): none is a real risk today; see the last section.

`npm run audit`: exit 0. npm: 0 vulnerabilities. cargo audit (552 crates, 1,568 advisories): 0 vulnerabilities, 6 allowed warnings: unmaintained `chrono` 0.4.45 (RUSTSEC-2026-0543), `proc-macro-error` 1.0.4 (RUSTSEC-2024-0370), `zbus_names` 4.3.5, `zvariant` 5.15.1, `zvariant_derive` 5.15.1 (RUSTSEC-2026-0371, -0370, -0372), unsound `glib` 0.18 (RUSTSEC-2024-0429; GTK stack, Linux only, not compiled for Windows).

## SEC7-1: uninstall data removal follows links (medium)

- **Status: fixed 2026-11-25.** `installer-hooks.nsh` now runs `nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rd /s /q "$LOCALAPPDATA\TrisprFlowLite"'` (no console window). Proof with the hook file itself in a test installer (NSIS 3.13, run hidden with `/S`, test folders only): a junction inside the folder: the folder is gone, the target's file survives; the folder itself a junction: the junction is gone, the target's file survives; control with the old `RmDir /r`: the target's file was deleted. Not tested: a directory symlink (`mklink /D` needs administrator rights on this PC, Developer Mode is off); the audit's earlier run showed `rd /s` leaves a symlink's target alone as well. Tauri's own two `RmDir /r` lines (WebView2 profile) are unchanged, to be reported to Tauri.
- File: `src-tauri/installer-hooks.nsh:8` (`RmDir /r "$LOCALAPPDATA\TrisprFlowLite"`); the same applies to Tauri's own template lines `RmDir /r "$APPDATA\${BUNDLEID}"` and `RmDir /r "$LOCALAPPDATA\${BUNDLEID}"` that run just before the hook.
- Proof (NSIS 3.13, the copy `tauri build` uses from `%LOCALAPPDATA%\tauri\NSIS`, a test script with only `RmDir /r "<folder>"`, run hidden with `/S`): a junction inside the folder pointing to a second folder: the second folder's files were deleted. The same with a directory symlink. With the folder itself being a junction: the target's files were deleted. `cmd /c rd /s /q` on the same three layouts removed only the link; the target's file stayed.
- Scenario 1 (no attacker, data loss): a user links a subfolder of `%LOCALAPPDATA%\TrisprFlowLite` (for example the models) to a shared model store on another drive so several tools share the 1.6 to 5.7 GB files. Uninstall with "Also remove my history, vocabulary, settings and models" ticked empties the shared store.
- Scenario 2 (rights gain): installed for all users, the uninstaller runs as administrator. A program under the user's account (accepted risk on its own) puts a junction `%LOCALAPPDATA%\TrisprFlowLite\x` pointing to a protected folder and waits; when the user uninstalls with the box ticked, the administrator process deletes that folder's contents. That crosses from user to administrator, which the accepted risk does not cover. Needs the per-machine install and the ticked box.
- Minimal fix (replaces line 8; `nsExec` runs the command without a console; `rd /s` removes a link, never what it points to):

```nsis
    nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rd /s /q "$LOCALAPPDATA\TrisprFlowLite"'
    Pop $0
```

  For Tauri's two folders (WebView2 profile, a link there is unlikely) the same two lines can go into an `NSIS_HOOK_PREUNINSTALL` under the same `${If}`, but that hook runs before the "app is running" check; simpler to report it to Tauri and leave it.
- Blocks a public release: yes. The fix is three lines, and the box promises to remove "my" data, not a linked drive.

## SEC7-2: signing key and write token reachable by every build step (medium)

- **Status: fixed 2026-11-25** (the line numbers below are those of the audited commit). `release.yml`: checkout with `persist-credentials: false`; `npm run bundle` runs without key and token; a separate step "Sign the update package" gets only the two key secrets and runs `npx --no-install tauri signer sign --app-version <version> <installer>`; the job token reaches only the last step. Proof: that step's `run` block, extracted from the workflow file, signed a dummy file named like the installer with a throw-away key pair; the `.sig` has the minisign four-line layout and the trusted comment `timestamp:... file:... version:0.7.0`. Not run on GitHub; not yet installed by an app (RELEASING.md step 11 is the real test). Residual: build and signing are still one job, so build code that already runs could in theory prepare the signing step (`GITHUB_ENV`, `GITHUB_PATH`, files in `node_modules`); a second job for signing that gets the installer as an artifact closes that and is not done. `bundle:release` and `tauri.release.conf.json` stay for local use (`package.json` was not in scope).
- File: `.github/workflows/release.yml:69-73` (the key and its password are in the environment of `npm run bundle:release`, which runs `npm run build` with Vite and its plugins and `cargo build` with every crate's `build.rs` and proc macros); `.github/workflows/release.yml:27` (`actions/checkout` keeps the job token, `contents: write`, in `.git/config` for every later step, including `npm ci` install scripts).
- Scenario: one compromised npm package or crate version (a supply chain attack; the lockfiles limit it to versions already pinned, they do not exclude it) reads `TAURI_SIGNING_PRIVATE_KEY` and its password while the release builds and sends them out. Whoever holds them and gets a release file to a user (or the GitHub account) signs updates that every installed copy accepts. The public key is inside every exe, so the key cannot be replaced without an update that the attacker can sign as well. The persisted token additionally lets the same code push to unprotected branches or change release assets during the run.
- Minimal fix: build without the key, sign afterwards in a step that has only the key (the CLI 2.12.4 has `tauri signer sign --app-version`, which writes the version that `requireSignedVersion` checks):

```yaml
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          persist-credentials: false
      # ...
      - name: Build the installer
        run: npm run bundle            # no key in this step
      - name: Sign the update package
        shell: pwsh
        run: npx tauri signer sign --app-version $env:GITHUB_REF_NAME.TrimStart("v") "src-tauri/target/installer/release/bundle/nsis/Trispr Flow Lite_$($env:GITHUB_REF_NAME.TrimStart('v'))_x64-setup.exe"
        env:
          TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}
          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD }}
```

  Check once that the `.sig` written this way verifies in the app (the trusted comment must carry `version:`), then drop `tauri.release.conf.json` and `bundle:release`.
- Blocks a public release: no. Do it before the first signed release, because a key that leaked once can never be withdrawn from the installed copies.

## SEC7-3: engine pack workflow (low)

- **Status: fixed 2026-11-25.** `engine-pack.yml`: `GH_TOKEN` moved from the job to the first step (`gh release view`) and the last step (`gh release create`); new input `whisper_commit` (40 hex characters, default `d1be6fde11ac6e0407606b4e42fe72d34add8037` = commit of `v1.9.5`, peeled from the annotated tag object `d2a764c6...`); the step "Get whisper.cpp" checks with `git ls-remote` that the tag still points at that commit, then `git init` + `git fetch --depth 1 <commit>` + checkout, and compares `rev-parse HEAD`. Proof: that step's `run` block, extracted from the workflow file, ran against GitHub with the real commit (checked out `d1be6fde...`, exit 0) and with the tag object's SHA as a stand-in for a moved tag (stopped with "Tag v1.9.5 points at ... now, expected ...", exit 1); all PowerShell blocks of both workflows parse; YAML parses; the `GH_TOKEN` env exists only on those two steps. Not run on GitHub.
- File: `.github/workflows/engine-pack.yml:40` (`GH_TOKEN` with `contents: write` is set for the whole job, so the Vulkan SDK installer, whisper.cpp's CMake scripts and the compiler run with it); `engine-pack.yml:68` (`git clone --branch $env:WHISPER_TAG`, a tag can be moved upstream; the commit is recorded only after the fact).
- Scenario: a compromised or moved whisper.cpp tag. Its build code is shipped to users anyway (the engine pack), so the extra damage is small: with the token it can also replace assets of this repository's releases (the unsigned installer that new users download by hand and its `.sha256` next to it) or push to an unprotected branch. Installed apps are not affected: the engine pack is accepted only with the sha256 compiled into the exe (`components/manifest.json`, `include_str!`), and app updates only with the signature.
- Minimal fix: move `GH_TOKEN: ${{ github.token }}` from the job `env` to the first and the last step (2 lines moved). Optional: a second input `whisper_commit` and `if ((git -C C:\w\s rev-parse HEAD) -ne $env:WHISPER_COMMIT) { throw }`.
- Blocks a public release: no.

## SEC7-4: history copies that deleting does not reach (low)

- **Status: fixed 2026-11-25.** `store.rs`: `delete_month` (so also `clear` and `prune`) calls `remove_leftovers`, which removes the first-name file `YYYY-MM.jsonl`, every `.bad-*` copy and a `.tmp` of that month. Test `delete_month_removes_copies_tmp_and_old_name` (red without the call, green with it; a neighbouring month stays).
- File: `src-tauri/src/modules/history/store.rs:337-352` (`keep_aside` writes `<file>.bad-<ms>`), `store.rs:761-771` (`delete_month` removes only the month file with the new name), `store.rs:774-783` (`clear`), `store.rs:666-672` (`prune` for the retention). `.tmp` leftovers of a failed rewrite are not removed either.
- Scenario: the user deletes an entry, a month or everything, or the retention removes old months; a `.bad-*` copy made earlier (when lines did not decrypt) still holds those dictations. It is DPAPI-encrypted for the same account like the main file (a plain copy needs a file that mixes plain lines with lines that do not decrypt, which no released version writes), so this is not a new reader, only a deletion that is less complete than the button says. Second case, only on PCs that ran a development build between `6b28683` and `1ebef27` (never released): a month file with the first name `2026-11.jsonl` that is still in the backlog survives "Delete month" and "Clear" and comes back at the next start.
- Minimal fix: in `delete_month`, after `put`, remove `dir.join(format!("{month}.jsonl"))` and every file in `dir` whose name starts with the month file's name and contains `.bad-` (about 8 lines); `clear` then covers all. Or one sentence in the accepted risk: "Delete and Clear do not remove `.bad-` copies; delete them by hand."
- Blocks a public release: no.

## SEC7-I: checked and sound (info)

- Self-updater (`src-tauri/src/modules/updater/selfupdate.rs`, `tauri.conf.json:17-28`): `tauri-plugin-updater` 2.14.1 reads `requireSignedVersion` (real key, `config.rs:135`); after the minisign check it compares the version in the signed trusted comment with the version `latest.json` announces, so an old signed installer cannot be paired with a higher version number. The Tauri CLI 2.12.4 that builds the release writes that `version:` field (string in the CLI binary). Downgrades are refused (`allowDowngrades` not set, the default comparator is "newer only"). HTTPS only (no `dangerous*` options), the plugin's commands are granted to no window (capabilities), the UI never sends a URL (the `Update` stays in Rust memory), `TFL_UPDATER_ENDPOINT` works only in a `dev-paths` build, and such a build refuses to install. After the download the plugin verifies the bytes, writes the installer to the user's temp folder and starts it with `/P /UPDATE`; the NSIS uninstall in update mode keeps the data (`$UpdateMode`). The window between writing and starting the installer is open only to the same account (accepted risk). The placeholder public key is caught by `release.yml:39` before a release is built; a local `npm run bundle` with the placeholder can check but never install. Whoever controls the GitHub account can withhold updates (an old `latest.json`) but not push unsigned code.
- History DPAPI (`src-tauri/src/core/platform/windows.rs:148-190`): `CRYPTPROTECT_UI_FORBIDDEN`, output freed with `LocalFree`, empty output treated as an error, never a plain fallback (`store.rs:76-81`). No extra entropy: every program of the account can decrypt (already the accepted risk).
- `delete_month` path traversal from `module_call` args: disproved. `is_month` (`store.rs:361-369`) accepts exactly `YYYY-MM` with digits and month 1 to 12 before any path is built.
- `remove_version` from the Updates view: disproved. `checked_dir` (`install.rs:203-212`) requires `safe_name` for id and version and a canonical path inside the components folder with a self-test marker.
- Plain history migration: the single `history.jsonl` is split into encrypted month files and removed only after all are written (`store.rs:555-608`); no plain backup is made. Bytes left on the disk are the existing accepted risk.
- Autostart (`src-tauri/src/core/platform/mod.rs:128-136`, `windows.rs:586-641`): `HKCU\...\Run` value `"Trispr Flow Lite"` holds the exe path in double quotes (a Windows path cannot contain `"`), per user, no administrator rights; Tauri's uninstaller deletes exactly this value (`DeleteRegValue HKCU "...\Run" "${PRODUCTNAME}"`, not in update mode).
- Overlay quick menu hooks (`windows.rs:660-728`): low-level mouse and keyboard hooks only while the menu is open, only Esc is swallowed, nothing is recorded. Some virus scanners score `WH_KEYBOARD_LL` as keylogger-like, together with the missing code signature; a false positive, not a risk.
- Workflows: every action is pinned by commit SHA; `workflow_dispatch` input and tag name reach `run:` only through environment variables, and `whisper_tag` is checked with `^v\d+\.\d+\.\d+$`; the Vulkan SDK installer is pinned by sha256; `ci.yml` uses `pull_request` (not `pull_request_target`) with a read token; releases are drafts that the owner publishes by hand; the engine pack release is a pre-release, so `releases/latest/download/latest.json` keeps pointing to the app release.
- `components/manifest.json`: the model URLs are pinned to commits; the manifest is compiled into the exe, so a replaced asset on GitHub or Hugging Face is refused by size and sha256. `release.yml:40-43` stops a release while the engine pack is unavailable or still has the old pack's checksum.

## Open leftovers from STATUS

| Item | Real risk | Why | Minimal fix |
|---|---|---|---|
| I1 CR/LF in multipart fields | no | `prompt` cannot contain CR/LF: every term goes through `vocab::words::clean` (`split_whitespace`, `words.rs:21-23`), the only `engine_prompt` source. `language` is not checked (`engine.rs:680-707`), but it comes only from the user's own settings, and the request goes to our own child below its random path. | `settings.rs:99`: also set `language` to `"auto"` unless it is 2 to 8 ASCII letters (2 lines). |
| I2 `app.log` size | no (and STATUS is out of date) | `logging.rs:9, 61-62`: at start an `app.log` over 1 MiB becomes `app.old.log`, so at most about 2 MiB plus one run. Only a run of weeks without a restart grows it further; dictated text never goes to the log. | Correct the STATUS sentence. Optional: the same size check every 1,000 lines in the write path. |
| IPv6 in the port-owner check | no | The app always connects to the literal `127.0.0.1`. Measured on this PC: a dual-stack listener on `[::]` appears only in the IPv6 table, but a specific bind on `127.0.0.1` with the same port still succeeds and receives the connections (5 of 5). If our child cannot bind, the IPv4 table shows no owner and `owns_port` (`child.rs:37-40`) answers false, so the check fails closed. | None needed. |
| `module_call` not narrowed per window | no (defence in depth only) | The overlay, the overlay grid and the history window can call any module method (for example history `clear` or `export` to any path, or `app_install`). That needs script running in one of our windows: there is no `innerHTML` or similar sink in `src/`, and the CSP allows scripts only from the app itself. | `app.rs:561`: take `window: tauri::WebviewWindow` and refuse when `window.label()` is `overlay` or `module-overlay-grid` and `module != "overlay"`, or is `module-history` and `module != "history"` (about 5 lines). |
