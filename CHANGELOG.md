# Changelog

All user-visible changes. Newest first.

## Unreleased

## 0.9.1 (2026-12-23)

- Refinement answers 2 to 3 times faster with the same text; a text it changes a lot takes as long as before.
- When refinement misses its deadline twice without a success in between (for example while a game fills the graphics memory), it pauses for two minutes and the spoken text is pasted at once. Before, short dictations in between kept this from ever happening.

## 0.9.0 (2026-12-23)

- New optional switch "Process long dictations while you speak" (General page, off by default): dictations over about 20 seconds are transcribed and refined at your pauses, so the text appears sooner after you release the key. Uses a bit more GPU.
- With the switch on, refinement checks long texts in blocks: one rejected part no longer discards the refinement of the whole dictation.

## 0.8.10 (2026-12-23)

- Dictations over 30 seconds no longer lose words where Whisper moves from one 30-second window to the next.

## 0.8.9 (2026-12-23)

- Refinement waits longer for longer dictations (2.5 s plus 6 ms per character, at most 15 s) instead of keeping the raw text after a fixed 2.5 s.

## 0.8.8 (2026-12-21)

- Dictating with the focus on the desktop or the taskbar holds the text (yellow) even when Windows gives no focused element there; before, such a moment counted as unknown and pasted. The log now records the focus class and how long the check took for every paste ("paste: focus ... in N ms").

## 0.8.7 (2026-12-18)

- A development build's first start now also copies the installed app's model choice and the speech models it found (`components\state.json`), so it uses the same files and no longer shows the welcome and downloads the model again. Only the JSON is copied, never model or engine files.

## 0.8.6 (2026-12-18)

- The settings navigation is grouped under three headings. Dictation: General, Microphone, Hands-free (now a page of its own, no longer a fold in Microphone), Feedback. Text: Vocabulary, Refinement. System: Engine, Storage, Appearance, About and updates. History stays at the bottom and still opens its own window. The headings are buttons that fold their group with a short animation; groups start folded except the one holding the open section, and a folded group is highlighted while it holds the open section.
- Engine now holds both model lists, speech model and refinement model (a fold each); Refinement keeps only its own settings.
- About and updates gathers the version check (Check for updates), the Engine pack and Runtime pack lines, Last error, and two folds: Memory (video and app memory, Free memory; moved from the footer strip of the settings window) and Legal. The tray entry "Check for updates" and the overlay error click land there.

## 0.8.5 (2026-12-10)

- The overlay's settings section is now called "Feedback" and has three folds: Look (style, opacity, show when idle, move, colours), Alerts (alert style, flash colour and duration) and Tone. The recording tone gets volume (10 to 100 %), pitch (low, mid, high) and length (60 to 250 ms); each change plays the sample. The defaults sound as before.

## 0.8.4 (2026-12-10)

- A short beep marks every take: rising when it starts, falling when it ends (the old app's tone, played by the overlay's page through Web Audio, so it has its own volume entry in the mixer; no audio file). Hands-free and module takes get it too. Overlay setting "Recording tone", on by default; switching it on plays the sample.

## 0.8.3 (2026-12-08)

- After the refinement download nothing more needs a click: its runtime and model switch in as soon as no dictation runs (they waited for the speech engine to stop, which they never use). If setup still has to finish, the card says "Downloaded. Finishing setup when dictation is idle." with "Finish now", instead of a fake "Download (1 MB)".
- Sizes under 1 MB read "<1 MB"; nothing with no size is listed as a download.

## 0.8.2 (2026-12-08)

- Welcome: the steps are numbered and get a green check once used (hotkey changed or pressed, refinement switched, the microphone bar moved, input device opened). Done with steps left asks once whether to keep them as they are ("Keep and finish").

## 0.8.1 (2026-12-08)

- Switching Refinement on now downloads everything it needs, the 2.7 GB model included, without a second click on Setup. The switch names the size. A switch made while the startup check runs is no longer lost.
- When setup becomes needed or a download starts, the window shows the Setup page (not while the Welcome card is open).
- The Setup card keeps one steady sentence while it downloads instead of a half-empty one, and its buttons line up.
- Storage, In use: the Status column names what runs (for example "whisper.cpp 1.9.5", "large-v3-turbo", "llama.cpp b12569") and shows it in green when it is there and working.
- On a PC with two graphics cards the speech engine and refinement run on the dedicated one (it was the integrated one, and refinement split itself across both; on a test notebook refinement got about four times faster).
- The refinement error no longer says "Set server_dir": it says refinement is not set up yet and downloads on the Setup page.

## 0.8.0 (2026-12-08)

- The installer now ships the speech engine. A fresh install no longer depends on downloading it, so the first dictation works without a visit to the settings (the engine download failed for everyone while the release repository is private).
- Installer: the models page shows a searching message, then offers to use models found on the PC (chosen by default) or to download a fresh copy. If setup fails during the install, the finish page says the app finishes it on its Setup page.
- Without a speech engine the hotkey no longer records into nothing: the overlay says "Speech engine missing. Click to set up." and the click opens Setup. The tray says "setup needed", and the header shows "Whisper missing" before a take. The app checks the engine at start and after settings change instead of on the first take.
- Setup is a clear call to action: an accent card, a download button that names what is missing and its size, a dot on the Setup tab, one short pulse when it appears.
- Setup and Check and repair report one result per component and turn red only when dictation cannot work. A download that is gone for good (HTTP 401, 403, 404) says where to get the file and where to put it; busy servers and lost connections still say to try again.
- Storage: Choose folder opens in the current models folder, a model file can be picked directly, and a folder with valid models is used at once. A missing component reads "Not installed", the shipped engine "included".

## 0.7.30 (2026-12-04)

- Shorter setting descriptions: Alert style, Flash colour and duration, Accent, Vocabulary learning, Live transcript (help, text size and colour), the model note on first start, Start on key press, Language, Wait up to, Longest recording and Models folder now say in one or two short sentences what you see or set and what it is for.

## 0.7.29 (2026-12-04)

- The Flash colour setting text now says what the flash is for instead of describing defaults.
- The refinement server restarts after two time-outs in a row instead of three. When Windows has pushed the model out of video memory (a game was using it) refinement stays slow until it is loaded again; a restart loads it back. Not proven as the cause of the slowdown seen on 2026-12-04, but the speed went from 18 to 160 tokens per second after a reload.

## 0.7.28 (2026-12-04)

- Dictating with WoW in front now ends 1.5 seconds after you stop speaking instead of 4. When the library reports the key as released the instant it is pressed (which it does only in WoW), the app knows the release will never be seen and uses the shorter wait. In other programs the 4-second safety net is unchanged.
- The figures at the top right are labelled: Whisper 517 ms · Refine 2.1 s. They are the averages of the last 20 dictations (transcription and refinement only, not the wait after you let go of the key); a refinement that times out counts with about 2.5 s, which keeps the average from moving much.

## 0.7.27 (2026-12-04)

- An unconfirmed paste (a program such as WoW ignored Ctrl+V) now leaves the dictated text on the clipboard instead of restoring your old clipboard, so you can press Ctrl+V yourself. The message is shorter: Not confirmed. Press Ctrl+V yourself; the text is on the clipboard. The text is also in History. Your previous clipboard content is given up in this case only.

## 0.7.26 (2026-12-04)

- Fixed: a push-to-talk take whose key release the app never saw (the key is held but neither Windows polling nor the hook report the release) kept recording, and the next dictations merged into it. Now 4 seconds of quiet after you spoke end the take, like a release. A microphone too quiet to register as speech is unaffected; hands-free and toggle takes are untouched. A pause of more than 4 seconds while you hold the key now ends the take too.

## 0.7.25 (2026-12-04)

- Fixed: the paste confirmation of 0.7.24 never switched on (the clipboard call that promises the text later returns NULL on success, and that was read as a failure), so every paste fell back to the old way without a check. It now works as described for 0.7.24.
- The log (debug) now says which window was in front when the hook saw the push-to-talk key go up. Two takes can still merge when WoW is in front; this is for finding out why.

## 0.7.24 (2026-12-04)

- New: the app now notices a paste that did not arrive. The text goes on the clipboard as a promise that is only filled in when a program asks for it (what Ctrl+V does); if nobody asks within 0.6 s, the overlay and the header say "Paste not confirmed. The text is in History; Ctrl+Alt+V pastes it again." and a sound plays whatever the Alert style is (the overlay is invisible over a fullscreen game). The History entry is marked not pasted, with the reason. Your own clipboard still comes back as before.
- Known weakness: a clipboard manager that reads every new text at once makes a lost paste look confirmed. If the promise cannot be set up, the text is put on the clipboard at once as in 0.7.23 and counts as pasted.
- Not tried in WoW or another real program by the developers: only tests with a fake clipboard.

## 0.7.23 (2026-12-04)

- Fixed (probable cause, not yet proven): a push-to-talk take could keep recording after you let go of the key, so the next take was swallowed and both ended up as one entry. The release hook ignored key-ups that another program sends for you (Stream Dock, Sunshine, G Hub, PowerToys); it now counts them. The log (debug) shows whether the hook saw the key up and whether it was injected.

## 0.7.22 (2026-12-04)

- Fixed: the screen flash could show the faint lines of the Move overlay grid for a moment after you had used Move overlay. The grid window now switches its lines off when move mode ends, before it is hidden, and a flash always clears them; only the tint is drawn.
- The screen flash colour can be changed: Overlay > Flash options > Flash colour (default the soft amber; white is allowed because you choose it). The flash stays under 30 % opaque and never repeats within a second, so it cannot strobe, whatever the colour.
- The screen flash duration can be chosen: 100, 150 (default), 250, 400 or 600 ms. Both settings sit in a closed fold under Alert style and are greyed out for Off, Bar flash and Sound. Changing one plays the flash once.
- Not seen on a real monitor by the developers: checked as a page (DOM state, screenshots of the window page) and by tests.

## 0.7.21 (2026-12-04)

- New setting Overlay > Alert style: how the app tells you that something needs you when you are not looking at the screen. Off, Bar flash (as before, the default), Sound, Screen flash, or Screen flash and sound. It fires once for: a paste held back, a dictation waiting for a text field, the "Repeated words cut" note, and an error of the microphone, the transcription or the paste. Not for a dropped take, the time limit (it has its own sound) or a refused setting.
- The screen flash is one soft amber blink of about 150 ms over the monitor with the mouse cursor, never white, at most once a second. It lets clicks through, takes no focus and has no taskbar button. It cannot show over a game in exclusive fullscreen (borderless windowed is fine); the sound works there. Choosing a style plays it once as a sample.
- Not seen on a real screen by the developers: the flash was only checked as a page and by tests.

## 0.7.20 (2026-12-04)

- Long takes no longer lose their end to a stuck speech engine. Whisper could loop on one sentence and repeat it dozens of times, which swallowed the rest of the speech (seen once: a 136 s take, the last 40 % lost). The engine now lets Whisper retry a failing passage at a higher temperature by itself. If the text still loops, the take is transcribed once more; if that loops too, the repeated words are cut down to one and the overlay says "Repeated words cut, part may be missing". History keeps the cut text and a "Repeats" step in the details.
- Only a real loop counts: the same words five times in a row and at least ten words in all. "No no no" or "very very good" stay as spoken.
- Tested only with made-up transcripts so far; no recording that really loops was available.

## 0.7.19 (2026-12-03)

- A PC without the Microsoft Visual C++ runtime now gets a plain message ("The speech engine cannot start: the Microsoft Visual C++ runtime is missing") with a "Get the runtime" button that opens Microsoft's download page in the browser. The refinement runtime says the same.
- No graphics driver with Vulkan: "No graphics driver with Vulkan found. Install the driver of your graphics card (NVIDIA, AMD, Intel), then restart the app."
- Before a download over 200 MB the app checks the free space of the models folder and says how much is needed and where to choose another folder.
- A speech engine file removed by a virus scanner now names Check and repair under Storage.
- Not tested on a clean PC yet: the exit code and the missing-library messages are covered by tests with fake values.

## 0.7.18 (2026-12-02)

- When a dictation waits for a text field or is held back, the card or meter now flashes three times so you notice the call to action.

## 0.7.17 (2026-11-29)

- Games: Ctrl+V is sent like the old Trispr Flow did (V by scan code, 20 ms hold), and the push-to-talk key is released by an own keyboard hook that exists only while a take records. Before, the hold ended at once in some games (many "too short" takes) and Ctrl+V was ignored. Not tested in a game by the developers.
- The log no longer lists every hotkey press (debug level only).

## 0.7.16 (2026-11-29)

- Hands-free: the pause that ends a take is 1.5 s (was 0.9 s), so a short thinking pause no longer cuts a sentence.
- Dictations pasted one after another into the same window within 30 s are separated by a space.
- The log records hotkey press and release and the paste (window class, keys sent), to find why games drop input.

## 0.7.15 (2026-11-28)

- Settings, Dictation: a closed fold "When there is no text field" holds the paste switch, a new "Wait up to" choice (5, 10, 20 or 30 seconds; default 10, was a fixed 20) and the Paste last dictation hotkey. Closed, it shows the state, e.g. "On · 10 s · Ctrl+Alt+V". The overlay countdown follows the chosen wait.

## 0.7.14 (2026-11-28)

- The version number shows in the header strip of every window.

## 0.7.13 (2026-11-28)

- Paste when no text field has focus: before pasting, the app asks Windows what has the focus. On a button, the desktop, the taskbar or a read-only page it sends nothing and leaves your clipboard alone; the overlay says "No text field · Ctrl+Alt+V pastes it" with the first words of the dictation, and History shows "Held". Where the app cannot tell (games, some Qt programs) it pastes as before.
- New hotkey "Paste last dictation" (default Ctrl+Alt+V, Settings, Dictation) pastes your last dictation where the cursor is now; the tray item of the same name waits for the next text field and pastes there.
- New setting "Paste when a text field gets focus" (off by default): a dictation that found no text field waits up to 20 seconds for the next one and pastes there once; never into a password field or this app's own windows. The overlay counts down ("Waiting for a text field · 14 s · Esc cancels"), and says "Pasted into <window>" when it did. Esc, a new dictation or the timeout ends the wait.

## 0.7.12 (2026-11-27)

- Storage: under Models folder a table "In use" shows, for the speech engine, the speech model, the refinement runtime and the refinement model, the path really used (links and junctions resolved to their target, e.g. `… → D:\AIModels\…`), where it comes from (models folder, found, own path, development path) and whether it is there. Every path under Advanced says "In use: <path>". The empty line under Check and repair is gone.

## 0.7.11 (2026-11-27)

- Settings: new section "Storage" with every folder in one place: data folder, models folder (Choose folder, Check and repair), export folder for History exports, backups (where, how many), log folder, settings export and import, and under Advanced your own engine, speech model, refinement runtime and refinement model paths. Engine and Refinement now show only the model choice and status, About only version, last error and legal; the Setup page links to Storage; the History window shows the export folder and no longer chooses it.
- Models folder: the result of looking into a folder is a table, one row per component (status found, installed, kept where it is, or download with its size; and the exact path where it is or will go, with a note when a new subfolder is made) plus a summary ("Nothing to download" or "2 downloads, 69 MB"). Switching folders keeps what is installed in the previous one in use instead of downloading it again; "Copy into this folder" copies it over (checksums verified, the old files stay). The old Check and repair line no longer stays under a new result.
- Development builds (`npm run app`, `trispr-flow-lite-dev.exe`) keep their data in `%LOCALAPPDATA%TrisprFlowLite-dev` with their own app identifier, so an installed release and its uninstaller never touch them and both run side by side; the first start copies settings, history and logs from the installed app (never moves them).
- Data safety: installing a new version over an old one never opens the old uninstaller's "remove my data" box any more (it deleted a user's history and settings after an upgrade); "Also remove my history, settings and downloaded models" now moves the folders to the Recycle Bin instead of deleting them.
- A backup of your settings and history is made when the app starts (and before Check and repair and the installer's setup step) in `%LOCALAPPDATA%\TrisprFlowLite.backup`; the newest 5 are kept.
- The installer's setup step no longer rewrites settings.json (only the models folder, and not at all while the app runs), so it cannot overwrite your vocabulary.
- History: if the history folder disappears while the app runs, it is made again with all months from memory. New: History, "Import…" (an export in JSON, merged without duplicates).
- Settings, Storage: "Export settings" and "Import settings" (all settings and your vocabulary as one file; import shows what is inside and asks before it applies).

## 0.7.10 (2026-11-27)

- Installer: the "Whisper models folder" page pre-selects the folder where you already keep Whisper models (a quick look at a short list of places: the default folder, the old Trispr Flow, `AIModels` and `models` on local drives, `.cache\whisper`, `GIT\*\models`; never a full disk scan or a network drive) and says "Found <model> in <folder>."; after Browse it checks the chosen folder and its subfolders and says what is found there or that about 1.6 GB will be downloaded. New hidden command `--find-models`.

## 0.7.9 (2026-11-27)

- The clipboard comes back after pasting when it held a file or a path copied in Explorer.
- Installer: the "Whisper models folder" page now comes after the install location (Welcome, Licence, Install location, Whisper models folder, Install, Finish) instead of before Welcome; done with a copy of Tauri's NSIS template (`src-tauri/installer/installer.nsi`, one added line).

## 0.7.8 (2026-11-27)

- Setup, rebuilt: the installer has a first page "Models folder" (the default is filled in, most people click Next) and afterwards downloads the speech engine and the speech model itself, with progress in its details view and checksums verified; no network or a failed download never fails the installation, the app finishes it from its Setup page.
- Models folder: the engine and the models are kept in one folder you can choose (in the installer, or later under Setup or About, "Choose folder"), one subfolder each. A folder you choose is searched first (a few levels deep, local drives only): models and the engine pack you already have are recognised by size and checksum, whatever they are called, and used where they are; only what is missing is downloaded, the old folder is never touched. Components of an earlier install in the default folder keep working without a download.
- Setup page: appears only while something is missing (the speech engine, the speech model, and with refinement on its runtime and model), disappears when complete and is back when something goes missing.
- About: "Check and repair" (also reachable when Setup is hidden) checks every component's files against their checksums and runs the engine test, downloads again what fails and shows the cause with "Open log folder" when it still fails. It never touches settings, history or vocabulary.
- The log (`app.log`) names source and target of every component action: downloaded, found, left in place, removed, checked.
- Uninstall with "remove my data" never deletes a models folder you chose.
- Cancelling a download is no longer shown as an error.

- Setup and errors: the setup card names only what is missing (an installed model no longer reads "engine and model"); a failed download stays visible with its cause in plain words, "Try again" and "Open Engine settings"; the settings open on Setup at every start until setup is complete, and the tray offers "Download speech engine (15 MB)" meanwhile. Clicking the red overlay opens the settings (Setup, or About), and About shows one fix next to the last error (Open setup, Restart engine and Open log folder, or the section that fixes it).

## 0.7.7 (2026-11-27)

- About: new "Legal" section with privacy, your responsibility for other people's speech, no warranty, and links to the licence and third-party notices.

## 0.7.6 (2026-11-25)

- Installer: shows the MIT licence on a page (skipped for updates) and puts `LICENSE`, `README.md` and `THIRD_PARTY_NOTICES.md` next to the program.
- Refinement models: Qwen3.5 4B (default) and Gemma 4 E2B (faster, half the video memory), both measured; the untested Qwen3.5 2B and 9B are gone from the list.

## 0.7.4 (2026-11-25)

- Updates: the section is one row: "Trispr Flow Lite <version>", a status chip ("✓ Up to date", "↑ <version> available", "– No release yet", "⚠ Check failed", details in the tooltip), "Install and restart" when a newer app is there, and "Check now". The rows for speech model, speech engine, refinement model and refinement runtime are gone from it.
- Engine: a line "Engine pack" (what is installed, status chip, "Open folder" for a folder of your own) and the "Speech model" list (Download, Use, Delete) now sit in the Engine section; Refinement has the same: "Runtime pack" and the "Refinement model" list.
- The speech engine and the refinement runtime always run the build that comes with the app: no version lists, no "Use" or "Delete" for versions, no picking another build. If an earlier version had you pick another build, the app goes back to the shipped one. Version folders already on your disk are left alone.
- Updates: the "Download (2.7 GB)" button is gone; the refinement model downloads with "Download" in the Refinement model list.

## 0.7.3 (2026-11-25)

- Updates: the speech engine (whisper.cpp) and the refinement runtime (llama.cpp) now come only with app updates. "Check now" and the tray entry check only the app; the lists of newer upstream builds and "Install" for them are gone. Versions you installed earlier stay listed with "Use" and "Delete", and the build that comes with the app is always there to go back to.
- Updates: every row (app, speech model, speech engine, refinement model, refinement runtime) shows one status chip in the same column: "✓ Up to date", "↑ <version> available" (blue, the app only), "– Pinned", "⚠ Check failed" (amber, details in the tooltip) or "– No release yet". The top line reads "Checked HH:MM" and adds "· update available" only when the app has one. Update messages are no longer red.

## 0.7.2 (2026-11-25)

- Updates: no published app release now shows "No app release published yet" in the App row instead of a red "Check failed" at the top.
- Updates: the llama.cpp build list offers only builds at least 7 days old, the newest per week, five at most (the tested and installed builds stay listed).
- Overlay: "Move overlay" shows the move grid at once (about 20 ms instead of 0.6 s or more); the grid window is now prepared hidden when the overlay starts.

## 0.7.1 (2026-11-25)

- Internal: smaller code, no behaviour change.
- Uninstall with "remove my data" no longer follows junctions or symlinks.
- Deleting a history month or all history also removes the backup copies of unreadable lines.

## 0.7.0 (2026-11-25)

### Added

- History, "Storage…": the months on disk with size and a Delete (asks first), "Open folder", and "Keep dictations for" (3 months, 12 months or forever; default 12 months). Removing old dictations no longer means editing one big file.
- Settings, Engine, Updates: the app updates itself. "Check now" (and the tray entry) also looks at the GitHub releases and shows "App x.y.z available" with "Install and restart". It asks only when you click, never at the start or on a timer; the update package is signed with our key and the app refuses one it cannot verify. The installer is not code signed. Release steps for the owner: `docs/RELEASING.md`; workflows `engine-pack.yml` (speech engine pack, built from a whisper.cpp tag) and `release.yml` (installer, signed update, draft release).

### Changed

- The model download links in the manifest name a Hugging Face commit instead of the `main` branch (sizes and checksums unchanged, compared with Hugging Face's own metadata), so a changed upstream file cannot reach the app unnoticed.
- History is stored as one file per month (`history\history-2026-11-November.jsonl` in the data folder, same encryption, month by UTC time). The old single `history.jsonl` is split once at the next start and removed only after every month file is written; if anything fails it stays as it is. Deleting a dictation rewrites only its month.
- History keeps whole months, no longer the last 2,000 dictations: this month and the 12 before it by default (3 months or forever in the Storage panel). Older month files are deleted when the app starts, or when you change the setting (after asking). The old `max_entries` setting is ignored.
- `README.md` for end users; `THIRD_PARTY_NOTICES.md` checked against what the build links and downloads (generated list: `docs/THIRD_PARTY_CRATES.md`).

## 0.6.0 (2026-11-25)

### Security

- History is encrypted on disk with Windows DPAPI (your account only, one line per dictation). An existing plain `history.jsonl` is encrypted once at the next start; lines that cannot be decrypted are kept in `history.jsonl.bad-<time>`. Exports stay plain text.

### Added

- Uninstaller: a box "Also remove my history, vocabulary, settings and models" (off by default; a silent uninstall keeps your data, so a reinstall keeps the learned vocabulary).
- Settings, Dictation: a "Start with Windows" switch (off by default; turning it off removes the start entry).
- `LICENSE` (MIT); `THIRD_PARTY_NOTICES.md` lists every direct dependency.

### Changed

- Refinement presets: the "Kind" select is now "Answer check" (Strict: same words, Grammar fixes allowed, Free rewrite) and says that the prompt is always used; the kind only sets how strictly the answer is checked.
- Developer builds: `dev-paths` is no longer a default Cargo feature; `npm run app` adds it, `npm run check` covers both variants.

## 0.5.3 (2026-11-24)

### Changed

- Updates: the speech model and refinement model tables (Download, Use, Delete, Open folder) sit inside their expanders; the separate model list at the top of Engine is gone.
- Microphone: the "Never miss a word" text is one line and names the configured pre-roll length.

### Fixed

- Fold headers: clicking the "?" help mark no longer opens or closes the fold.
- Overlay card, move mode: both side edges resize the card, and it grows and shrinks evenly to the left and right, so its centre stays where you put it (the window's own sizing border only drew an outline and grew to one side, so the card jumped on Done). Dragging near the pink centre line now snaps by the card's centre at its current width.

## 0.5.2 (2026-11-24)

### Fixed

- Updates: the tray entry "Check for updates" opens the settings at Engine, Updates and runs the check there. The status line keeps the result ("Checked 11:52 · all current", "2 updates available" or "Check failed: reason"), and "Checking…" stays for at least 400 ms instead of flashing.

### Changed

- Updates: speech model, speech engine, refinement model and refinement runtime are each an expander; the version lists with Install, Use and Delete sit inside their component instead of below.

## 0.5.1 (2026-11-24)

### Fixed

- Tray: the right-click menu opens just above the tray icon instead of at the pointer, so its lower part can no longer end up behind the taskbar. Esc or a click elsewhere closes it even when Windows does not give the app the focus, and the focus goes back to where it was.

## 0.5.0 (2026-11-24)

Follows the owner's test of 0.4.0 on 2026-11-24. Nothing was released as 0.5.0 yet.

### Added

- Overlay: right-click the card for a quick menu: Hands-free, Live transcript and Refinement on or off, Microphone boost (off, +6, +12, +18 dB), Move or resize, History, Settings. A native menu, always opaque; Esc or a click elsewhere closes it, and it does not take the focus from the app you type in. The card shows at full opacity while the menu is open or the pointer is on it.
- Overlay: the plain card's width can be set in move mode by dragging its right edge (160 to 480 px), like the live card's. Until then it fits its text.
- A take that ends at the longest-recording limit plays the system exclamation sound once and shows "Time limit reached, take pasted" in the overlay, header and tray (the take is still transcribed and pasted). The "Longest recording" help text says it applies to every mode and that the sound plays.
- Updates: a version list for the refinement runtime and the speech engine (version, date, size, In use / Installed / Available, "latest", "tested build"). "Install" on a llama.cpp release found by "Check now" downloads its Windows Vulkan zip, unpacks it into its own folder and runs the self-test; it switches nothing. "Use" switches to an installed version (not during a dictation; a running refinement runtime is stopped), and a version picked this way is not replaced by an automatic update. "Delete" (second click) removes one version, never the one in use. Several runtime versions stay side by side. whisper.cpp publishes no Windows Vulkan build, so the speech engine's list is information only. Older `state.json` files load unchanged; a previous runtime version still on disk shows as installed.
- Updates: "Check now" looks up the newest whisper.cpp and llama.cpp releases on GitHub (only on the click, one request each, nothing downloaded or installed) and shows "Up to date" or "Newer version available: <tag> (<date>)" per component, or why it could not check. It keeps its result with the time of the check. Models are pinned and not checked online.

### Changed

- Decision of the owner (2026-11-24): components can now be installed from the upstream GitHub releases, not only from versions merged into our manifest. This applies to the refinement runtime (llama.cpp); several versions are kept side by side; trust is GitHub's digest (size and sha256 of the release asset) plus our self-test, and nothing is used before you click "Use". This replaces "install only manifest versions".
- Microphone mode names: "Never miss a word" (was "Always open"; says how many seconds are kept in memory and that nothing is saved or sent before the key press) and "Start on key press" (was "Only while talking"). Behaviour unchanged. The Hands-free texts use the new names.
- Updates: four rows show what runs (speech model, speech engine with its whisper.cpp version, refinement model, refinement runtime with its llama.cpp build) in the style of the footer, with "Open folder" as a small action for a file of your own; the explanatory paragraphs are gone. "Check now" shows "Checking..." first.

### Fixed

- Overlay opacity: the idle card now follows the slider (about half of it, at least 20 %); before, it stayed at 50 % whatever the slider said. An active card stays at 60 % or more, as before.
- Overlay: the time-limit note shows as a neutral "Time limit reached, take pasted", not as a red "Recording error".
- Refinement: in an installer build (without the developer paths) an installed runtime is now found at the start. The updater, which answers for installed components, starts before the modules that ask it (`Module::init_order`); before, "Refinement runtime not found" showed at the start although it was installed, and `TFL_REFINE_WAIT` did not load the model (the first take found it). Self-test, isolated data folder: refinement stage "timeout" after 2.5 s before, "unchanged" after 0.2 s.

### Security

- A refinement runtime from GitHub is accepted only after HTTPS (every redirect hop checked), the size and sha256 that GitHub's release page reports for the asset, and our self-test; it is used only after your click on "Use". This trusts the ggml-org/llama.cpp project and its GitHub releases: a release is not reviewed by us, and the self-test shows that it starts and answers, not what else it does. The tested build that came with the app stays installable to go back to. The version lists send only a component id and a version; the app looks the download up itself (the page never sends a path or URL).
- The overlay menu is built and answered in Rust. The overlay page still may call only `get_settings` and `module_call`; a picked item passes a fixed whitelist (three module switches and four boost steps) before it reaches the settings. Mouse and keyboard hooks exist only while the menu is open.

## 0.4.0 (2026-11-23)

Nothing was released as 0.3.0 or 0.4.0; this section is the state of the build at the end of 2026-11-23.

### Added

- Model picker: the list is anchored under its dropdown (right edges aligned, grows leftwards, flips or scrolls when short of room, follows scroll and resize, closes on outside click and Esc). Popovers get their own lighter surface token `--pop` with shadow.
- Model picker: "Delete" for a downloaded model that is not in use (asks for a second click; only files the app downloaded; command `delete`).
- Model picker: a model served by a file of your own reads "On this PC" and offers "Open folder" (Explorer shows its folder, you delete it yourself; the app never deletes outside its components folder; command `reveal`).
- "Free memory" (command `free_memory`): stops the speech engine and the refinement runtime between dictations so their graphics memory is free; the next dictation starts them again. Refused while a dictation runs. Returns the same figures as `system_stats`.
- Footer strip in the settings and history windows: video memory, this app's video memory, app memory and a "Free memory" button. Read when the window gets focus, after each dictation and after the button; no timer.
- Refinement: a preset kind "Grammar" for presets that correct words (das to dass). "Clean" still keeps every spoken word as spoken.
- Settings and History windows get a size range (settings 720 x 480 to 1280 x 960, History 480 x 400 to 1280 x 960; no maximise button).
- Self-test: `--selftest <wav> --free` (what "Free memory" does, plus one more take); the updater's self-tests also run against the real servers.

### Changed

- Model picker (speech and refinement): the rows are a table with fixed columns (name and note, size, state, one action, Source and Delete). Download for models not on the PC, Use for installed ones, nothing for the one in use.
- Footer: an instrument strip with three separated readings (video memory, this app's video memory, app memory), muted labels and monospace values.
- "History" in the navigation is an amber outlined button with an arrow, so it reads as the entry that opens a window.
- Folds with a switch in their title (Hands-free, Live transcript, Updates) always show their options; switched off they are greyed out and disabled instead of empty.
- Overlay section: the live text options (width, size, colour) sit in the Live transcript fold; "Colours" holds the accent and the refinement pulse colour.
- Refinement, "Runtime and model files": shows what runs now (runtime build, model file and where it comes from: default, picked in Engine, own path).
- Engine: the picker rows carry the file name of the model in use; each path is changed in one place (speech engine and model under Engine, Advanced; refinement runtime and model under Refinement) and shown read-only with a link elsewhere; the Memory row is gone (see the footer). The refinement runtime state (Running, Starting, Stopped) shows with the same dot as the speech engine.
- Updates: explained (what a component is, "Your own folder", "Not needed", "Check now"), one row per component with name, state and action.
- Settings window content fills the width with an even 26 px margin instead of sticking left at 640 px.
- Flow line: a refinement that ran and changed nothing shows "Unchanged" instead of "Raw". "Raw" means refinement did not run, was rejected, failed or took too long. The result tag no longer says "Unchanged" when another stage changed the text or failed.
- A window opened later (History) shows the last dictation's flow and result in its header at once, like the settings window, instead of "No dictation yet".
- Overlay: moving the opacity, live text or pulse sliders shows a preview of the overlay as it looks while recording for about a second instead of opening move mode.
- Overlay move mode: Done is the accent button and always fully opaque, whatever the opacity setting; the frame text too. The overlay moves with its content visible (also with "Show window contents while dragging" off in Windows) and snaps to the monitor's centre line while you drag (held within 2 % of it); a fine grid (40 px) with a pink centre line covers the monitor; a thin frame with corner handles and one toolbar (grip, label, Done); a click on the grid ends move mode like Done.
- Overlay: the dot grows around its centre, which is the overlay's anchor, instead of upwards from a fixed bottom edge (the live text line sits under the largest dot as before); the working ring is centred on the same point.
- Overlay: it looks for the mouse cursor every 250 ms (was once a second) while a take records and while the idle marker is on screen, so it follows the cursor to another monitor without a noticeable delay. With the marker hidden and no take running there is still no timer.
- Privacy: the dictated text, while it sits on the clipboard for the paste, is marked "do not record" (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` 0, `CanUploadToCloudClipboard` 0). Windows clipboard history (Win+V), Cloud Clipboard and clipboard managers no longer keep your dictations. Your own clipboard content comes back after the paste as before.

### Fixed

- Refinement: a clean preset (Minimal, Copy words) no longer lets the model "correct" a spoken word into a look-alike, which hit English words in German sentences ("refinen" became "refinieren", "forwarde" became "fordere"), also when the model moved other words in the same step ("gestern den Kollegen" became "dem Kollegen gestern"; the spelling rule compares the words, not their places). Such a result is discarded and the dictation keeps its words.
- Refinement finds an installed runtime and model without any setting being written, also when the module is switched on after the download, a model path cleared in settings, or a runtime whose self-test has no model yet (it waits instead of failing). A changed idle time reaches the running speech engine and refinement runtime. A refinement or vocabulary stage that crashes no longer stays skipped until restart. A failed refinement request of an older start no longer stops a newer one.
- Updater: the setup card downloads only what it names (the 2.7 GB refinement model waits for the Download in Updates); a refinement pick no longer stops the speech engine; cancelled downloads leave no parts behind; Delete looks at what is really in use, removes files before the state and takes the download part along; the runtime is accepted only when our own process still lives after its health answer; a double click in the model list no longer starts two actions, Delete repaints with the current list, a middle click on Source opens the browser.
- Overlay: it puts itself back on top of other always-on-top windows (a video player, a borderless game, another tool's overlay) every time it appears, is placed or looks at the cursor, without taking focus.
- Overlay: the interactive idle card and move mode lost the tool-window style when they appeared, so the card showed up in Alt+Tab. It is restored on every show.
- Overlay: moving itself to another monitor no longer holds the next cursor look back for 1.5 s. A window move by the system (monitor asleep or unplugged, resolution or DPI change, remote desktop) no longer overwrites the saved position, which is stored only when you drop the overlay; a take that starts while you drag no longer lets the pointer move the recording overlay; a very quick click no longer leaves a drag half open; the opacity you try with the slider no longer sticks to later samples when it is not saved; resizing the live card no longer moves its saved position; the monitor list is read again when a drag starts.
- Esc no longer stays registered system-wide after a take that ended within milliseconds; an unclosed `*` or `[` in dictation ("the * operator") no longer deletes the rest of the text; recording a new hotkey no longer risks leaving the hotkeys off.
- "Free memory" shows the refinement runtime stopped at once; the error under it clears on the next reading. The microphone test no longer doubles its level loop after quick blur and focus, and a new take no longer inherits the previous take's time limit.
- `--selftest` no longer writes settings or History.

### Security

- The speech engine answers only below a random request path that is new at every start (`--request-path`, 128 bits from the Windows generator). Before, any program on this PC could reach it on a fixed port, make it load another model through `/load` or use it for its own audio; the old URLs now answer 404. Dictation speed is unchanged.
- While the speech engine or the refinement runtime loads its model, another program could take the engine's port and answer first; the app now trusts a server only when its own child process is the one listening on that port (Windows' TCP table), and sends nothing to anything else. The updater's self-test checks the same.
- Every window may call only the commands it uses (an app permission manifest and one capability per window; `core:default` is gone). Before, the overlay, its click grid and History could call all commands, for example change settings or open folders, if a page ever ran foreign script.
- Network and device paths (`\\host\share`, `\\?\`, `\\.\`, also with `//`) are refused for the engine and runtime folders, model files, "Open folder" and the History export target. Opening such a path made Windows connect to another machine with your credentials.
- `dxgi.dll` (video memory in the footer) is loaded from the Windows System32 folder only, not by bare name.
- Without a refinement runtime set or installed (and in builds without `dev-paths`) the app no longer falls back to a relative `llama-server.exe`; it reports "Refinement runtime not found" instead.
- Developer overrides (`TFL_ENGINE_DIR`, `TFL_MODEL`, `TFL_REFINE_DIR`, `TFL_REFINE_MODEL`, `TFL_WINDOW_POS`, `TFL_DATA_DIR`, `TFL_OVERLAY_TEST`) work only in debug builds and builds with the `dev-paths` feature; in a release for others they are off whatever the environment says.
- Dependency: `cookie` 0.18.2 to 0.18.3 (RUSTSEC-2026-0594, not reachable in this app). `npm run audit` passes again, which CI's audit step needs.

### Removed

- CUDA option (decided by the owner): the opt-in checkbox, the CUDA pack entry in the component list, the graphics card, driver and compute capability checks and the loading of `nvcuda.dll`. Only the check for a Vulkan driver stays. An old `state.json` with an opt-in still loads.
- Import of presets and of vocabulary from the old Trispr Flow (the sections "Import from Trispr Flow", the `import` commands and the one-time seeding of the old five presets). Presets, terms and corrections you already imported stay as they are.
- From the updater, none of it was ever switched on: the remote manifest with minisign signature and replay protection (the manifest built into the exe is the only source; the minisign-verify dependency is gone), the `rollback` command (a failed self-test still keeps the active version) and status fields the settings window never read. An old `state.json` still loads.
- Commands `list_input_devices` (`list_input_devices_detailed` stays) and `open_settings` (nothing called it).
- Migrations of 0.2.0 overlay positions (a missing position falls back to the default) and of the pre-0.2.0 first-run marker; no release wrote either.

## 0.3.0 (2026-11-23)

### Added

- Microphone boost (`mic_gain_db`, -12 to +24 dB, default 0): raises or lowers the input before everything else, so the level meter, the microphone test and what Whisper hears all follow it. Samples that would go past full scale are clipped and counted in the log.
- Theme: follow Windows, light or dark (Settings, Appearance).
- Overlay: one opacity setting for card, dot and bar (20 to 100 %, default 90 %).
- Overlay move mode: a centre line; near the middle it turns solid and the overlay snaps to the centre.
- Refinement: "New preset" creates an own preset.
- Overlay: live text options for dot and bar, in one closed fold shown only while Live transcript is on: width (240 to 800 px), size (11 to 16 px) and colour.
- Overlay: pulse colour for dot and bar while refining (default: the accent colour).
- Engine: model picker for the speech model (Whisper large-v3 turbo, turbo q8, small, tiny) and the refinement model (Qwen3.5 4B, 2B, 9B). Each entry shows size, state, Use or Download and a link to its source page. Nothing downloads without the click; a pick takes effect with the next dictation; an own file under Advanced still wins.

### Changed

- Overlay pulse and working dot run on the Web Animations API, so they also move when Windows "Animation effects" is off (reduced motion shows a fade there); no frame loop runs for them.
- Overlay idle marker: a fixed 20 % opacity, whatever the opacity setting. The card never drops below 60 % while active and 50 % when idle.
- Overlay card is anchored by its middle and grows both ways, so it snaps to the centre line.
- Overlay idle marker follows the mouse cursor to another monitor: one look per second, only while the idle marker is on screen. Nothing runs when it is hidden.
- The overlay window takes theme and accent colour like the settings window.
- Overlay meter moves smoothly: 40 level updates a second while recording, animated per frame, faster rise and fall; the level shows the loudest moment since the last update instead of a random 10 ms slice.
- Overlay dot grows upwards from a fixed bottom edge, so the live text line under it stays put; the text line sits on a small capsule that reads on light backgrounds.
- Refinement: only Minimal and Copy words are built in. Wording, Summary, Action items, Technical specs and LLM prompt become your own presets: editable, deletable, kind changeable. The preset list shows the active preset on top and Edit, Delete or Copy per row.
- Header strip: one row with state, the flow of the last dictation with a short reason and the average times. The Customize menu and the memory figures are gone; video memory and RAM show in the Engine section with Refresh.
- Settings: Hands-free sits under Microphone and Live transcript under Overlay; History is the last navigation entry and opens its window. Less-used options sit in closed folds; hints are one line with a "?" for more.
- Settings: one button style, one tag style, clearer control borders.
- History: entries grouped by day; a refinement that was rejected, failed or timed out but still pasted the raw text reads "Raw pasted" instead of an alarm; one word diff in the detail.
- Error texts of the refinement runtime start, the history and vocabulary imports and the updater name the cause in English instead of the system's (German) text.

- History has its own window (tray: History, or "Open history" in Settings): list with status, the refined text next to Whisper's original, the words that changed, and the steps with times and models. Search, copy, delete, clear all.
- History export: today, yesterday, last 7 days, last 30 days or everything, as Markdown, text or JSON, with or without the original.
- History also keeps dictations that were not pasted (cancelled, dropped, failed), marked as such. Older entries still show.
- Refinement: presets to choose from. Clean presets keep what you said and are checked for it; rewrite presets may change everything and are only checked for empty, chat-like or runaway answers.
- Refinement: your own presets: make a copy of any preset, then rename, edit, change its kind or delete it. A custom prompt from an earlier version becomes one of them.
- Refinement: "Import from Trispr Flow" takes over your presets, edited built-in presets and custom prompt (as rewrite presets, nothing twice) and sets the active preset when it is clear which one it was.
- Refinement: rewrite presets wait up to 6 s for the model (clean ones 2.5 s).
- Header strip in the settings and history windows: state, input level, average transcription and refinement time, dictations, optional video and app memory; choose what shows with "Customize".
- Flow line under the header: Record, Whisper, Rules, Vocabulary, Refinement, Output with the result of the last dictation (Raw, Refined, Cancelled, Dropped, Failed) and the reason for every bypass, rejection, timeout or failure in the tooltip.
- Engine section lists what runs: whisper.cpp version and backend, running state and port, speech model, refinement runtime and model; folder and file paths moved under "Advanced".
- Updates: "Uses your own folder" now shows the real path with "Open folder" and "Change…", and a sentence says why "Check now" finds nothing new yet.
- Live transcript: the "Last dictation" cost line is gone (the header shows the transcription time).
- Overlay follows the mouse lazily: it is placed on the monitor under the cursor whenever it appears (at the latest when you press the key), and checked once a second while you dictate. Nothing runs while it is idle, except the idle marker's own look at the cursor (see above). The dot and bar are limited to half the monitor width.
- Overlay dot and bar use the old app's sizes (dot 16 to 128 px, bar 20 to 700 px by 13 px) and its level curve and smoothing, half transparent.
- Settings window: navigation on the left, one section at a time instead of one long page. Modules have their own section with the switch on top; Updates sits in Engine.
- Hotkey recording reads the key by keyboard layout: on a German keyboard the Y key is shown and registered as Y. Keys that depend on the layout (umlauts, #, <) are refused with a message.
- Engine folder and model file: Browse button for the Windows dialog and a Save button inside the field (also Enter); the field shows "Saved" and no longer saves while typing.
- Overlay follows the mouse cursor to the monitor it is on, also during a dictation. Its position is stored as one spot relative to the monitor, so it sits at the same place on every monitor; an earlier position is converted automatically.
- Overlay style: Card (as before), Dot or Bar (a half-transparent meter without a capsule that follows your voice, rings while transcribing, a pulse while refining, a grey line for live text and short messages). The old Layout choice is gone: the card shows live text whenever the Live transcript module is on.
- Overlay settings: style, show when idle, move overlay. "Reset position" is removed.
- Tray menu: Settings comes first, then module windows and module entries, Quit last.
- Installer: choose "all users" (Program Files, one administrator prompt) or "only me" (no administrator rights needed for that choice on a standard account); the folder can still be changed. The exe sits in the root of the install folder. Before, it was current user only.
- `npm run bundle` builds into `src-tauri/target/installer` and no longer overwrites the developer test exe in `target/release`.

### Security

- The updater ignores developer overrides (`TFL_MANIFEST`, `TFL_UPDATER_AUTO`, `file://` and local HTTP) in release builds; only the built-in or a signed HTTPS manifest counts.
- Every redirect of a component download must stay on HTTPS.

### Fixed

- Model picker: "Use" during a dictation is refused ("Dictation is running; try again when it is done") instead of switching the model between the live text and the final text of one dictation.
- Model picker: a background update check no longer puts the previous model choice back when it saves its result; every write to the component state is one step under one lock.
- Refinement: with 40 own presets already, the old preset that was active is still put in (one over the limit) instead of falling back to Minimal.
- Microphone boost: clipping inside the pre-roll (the audio kept before you pressed the key) is counted in the log line, not only clipping after the press.
- A local server (speech engine, refinement runtime, component self-test) that finds no free port now fails at once with "No free local port for the server" instead of starting on port 0 and waiting 90 to 120 seconds.
- Engine folder and model file: a path that does not exist, a folder without whisper-server.exe or a file that is not a .bin model is refused with a message instead of being saved and silently ignored.
- Error messages from Windows and the network library no longer appear in German or as raw system text; the app shows a short English sentence and keeps the original in the log.
- Engine and data paths are shown without "..".
- The refinement runtime restarts at its next use after a broken answer (for example after a graphics driver update), not only after three failures; the dictation still gets the unrefined text.
- The speech engine restarts itself when it stops answering, for example after a graphics driver update; the dictation is transcribed again instead of being lost.
- A damaged components state file no longer deletes installed components; it is kept as `state.json.bad` and rebuilt.
- A tampered state file can no longer point the speech engine at a folder outside the components folder.
- A component switch that fails half way keeps the previous version active and retries later.
- A model path in settings that no longer exists no longer fails the engine's self-test.

## 0.2.0 (2026-11-21)

First complete build: dictation core plus all modules of PLAN steps 1 to 10.

### Added

- Updates: the app installs the speech engine and model from a pinned component list (resumable download, sha256 check, self-test, switch while idle, automatic rollback) and shows one status line in settings. Downloads over 200 MB start only when you click Download, also when a module that needs them is switched on; a component that is already on this PC is used instead of downloaded.
- Installer: one per-user setup program for Windows (English, no extra pages); it brings no engine or model, the app downloads them.
- Start with Windows (setting `autostart`, off by default).
- The settings window opens by itself on the first start; the microphone check shows the level without holding a key.

- Tray app that starts without a window and uses no CPU while idle. Tray menu: status, settings, quit.
- Push-to-talk (`Ctrl+Alt+D`, hold) and hands-free toggle (`Ctrl+Alt+Shift+D`). Presses under 250 ms are ignored.
- Two microphone modes: always open with 1.5 s pre-roll (default), or open on key press. Both keep recording 300 ms after release.
- Local transcription through `whisper-server`, started on the first key press and stopped after 5 minutes without use.
- Cleanup of every transcript: spacing, capitalisation, removal of Whisper's noise tags and invented filler on silence.
- Paste into the active window; the previous clipboard content comes back afterwards.
- Settings file with defaults, tolerant of old or broken files.
- `--selftest <wav>` prints the transcript and timings as JSON; `--quit` ends a running instance.
- Esc while recording discards the take; Esc works normally the rest of the time.
- A take ends by itself after 5 minutes (`max_take_s`), so a forgotten hands-free take does not record for hours.
- The settings window opens centred on the monitor under the mouse pointer.
- A hotkey that another program holds is refused with a message naming it; the previous hotkeys stay active.

- Hands-free mode (off by default): starts a dictation when you speak and ends it after a pause. One setting: sensitivity. Needs the microphone mode Always open. The toggle key also ends a hands-free take.
- Refinement module (off by default): cleans dictated text with a local llama-server model; results that translate or rewrite are discarded.
- Overlay: a small indicator that never takes focus shows recording with the microphone level, transcribing, refining and short messages; drag it where you want it, the position is kept.
- Settings window: all settings on one page, grouped into dictation, microphone and modules, with hotkey recording that checks whether a combination is free.
- History: every dictation is kept on this PC (up to 2000), searchable in settings, with copy, delete, clear all and export to Markdown, text or JSON.
- Vocabulary module (off by default): your terms bias the recognizer, correction pairs fix words after each dictation, opt-in learning suggests corrections for you to accept or reject, one-click import of the old app's terms. Corrections run before refinement and do not show "refining".
- Live transcript (optional, off by default): the overlay shows the recognized text while you speak. The speech engine is asked about once a second with the same model, only during a recording; the pasted text is not delayed, and the preview switches itself off on a PC that is too slow. The preview includes the words spoken just before the key press and uses your vocabulary terms.
- Overlay: live transcript layout, Cancelled message, two-line errors.
- Modules can add entries to the tray menu; the tray tooltip shows the current state or the last error.

### Changed

- Refinement: results that drop a negation, change a number, lose a name or noun, or turn "sie" into "Sie" are discarded and the raw text is pasted. Words inside a spoken correction ("nein warte") may still be removed.
- Engine and model paths the updater installs are no longer written into your settings; your own paths still win.

### Fixed

- Hands-free: switching the module on and off while the microphone is in push-to-talk mode no longer leaves a listener thread behind.
- History: a dictation that could not be written to disk stays in the list, is saved with the next dictation, and the History section shows a notice.
- Live transcript: switching the module off during a take clears the preview in the overlay; no preview text appears after the take ended.
- Learning from typing: a slow start of the keyboard hook can no longer leave a global hook installed.
- Logs: error messages from the refinement server and the live preview no longer carry reply text; the core's debug log no longer contains dictated text.
- Switching refinement on no longer starts its 2.7 GB download without asking.

- A hands-free take of rustling or breathing is no longer pasted as "You" or similar filler.
- The last dictation is no longer missing from the history when the app is closed right after it.
- A module switch in settings.json that is not on or off is refused with a message instead of being stored.

- Two dictations within a third of a second no longer leave the first dictated text on the clipboard instead of your own content.
- A clipboard that could not be read completely is no longer emptied after the paste; the dictated text stays instead.
- A microphone that fails during a recording now reports an error instead of transcribing a cut-off take.
- Settings that could not be saved no longer appear saved until the next restart.
