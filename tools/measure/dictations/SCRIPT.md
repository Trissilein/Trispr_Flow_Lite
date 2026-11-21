# Dictation script for M3 and M10

Read each text aloud in your normal dictation voice, at normal speed. Each takes 20 to 30 seconds. Read exactly what is written. For numbers, say them as words (the reference has digits). Text 08 has fillers and self-corrections on purpose: say "ähm", "äh" and the corrections as written.

The game may run while you record. Text results stay valid. Timings do not, and these runs take none.

## Record, convert, run (5 lines)

1. Record with the Windows Sound Recorder (Win+S, "Sprachrekorder"), one recording per text. Or with ffmpeg: `ffmpeg -f dshow -i audio="<your mic name>" -t 40 spikes/dictations/NN.wav` (list devices: `ffmpeg -list_devices true -f dshow -i dummy`).
2. Save as `spikes/dictations/NN.wav` or `NN.m4a`, with NN = 01 to 08 as numbered below. Sound Recorder saves `.m4a` under Documents\Sound recordings: copy the files over and rename them.
3. No manual conversion needed. `m3-run.sh` converts everything to 16 kHz mono WAV with the local ffmpeg (`C:\Program Files\ffmpeg\bin`) into `spikes/m3/wav16/`.
4. Run: `bash tools/measure/m3-run.sh` (all present recordings). Dry run on `jfk.wav`: `bash tools/measure/m3-run.sh --dry`.
5. Result: `spikes/m3/results.md` and `results.json`, plus raw transcripts in `spikes/m3/txt/`. Missing recordings are skipped and listed.

The reference files are `tools/measure/dictations/ref/NN.txt` (exact wording). `ref/08.clean.txt` is the wanted refined output of text 08 (for M10).

WER normalisation (both sides): Unicode NFC, lower case, `-` becomes a space, punctuation removed, `.` `,` `:` between digits become a space, then split on whitespace. Plain word-level edit distance. Whisper output with `-nt`, no refinement. Digits against spelled-out numbers count as errors, so the references use digits where Whisper normally writes digits.

## 01. Pure German

Guten Morgen zusammen. Ich fasse kurz zusammen, wo wir stehen. Die Planung für das nächste Quartal ist im Grunde abgeschlossen, und wir haben uns darauf geeinigt, zuerst die Spielbalance zu überarbeiten, bevor wir neue Inhalte anfangen. Das Team braucht dafür ungefähr drei Wochen. Danach schauen wir gemeinsam, ob der Zeitplan für die großen Neuerungen noch haltbar ist, oder ob wir etwas verschieben müssen.

## 02. German with English product and tool terms

Ich habe heute den Pull Request für das neue Tutorial gemerged. Der Build auf dem Staging Server läuft noch, aber die Unit Tests sind grün. Bitte schaut euch im Confluence die Seite zum Onboarding Flow an, da habe ich das Game Design Document aktualisiert. Wenn ihr Feedback habt, schreibt es einfach als Kommentar in den Jira Ticket oder postet es im Slack Channel.

## 03. Sentence switch DE/EN

Wir müssen den Core Loop vereinfachen. The player should understand the goal within the first ten seconds, sonst steigen sie aus. Ich würde die Belohnung früher zeigen und den Call to Action größer machen. Let's test this with the next playable, und dann vergleichen wir die Retention nach dem ersten Tag.

## 04. Numbers and dates

Das Meeting verschieben wir auf Donnerstag, den 26. November, um 14:30 Uhr. Die Version 2.4 soll am 3. Dezember erscheinen. Wir rechnen mit etwa 1200 neuen Nutzern pro Tag und einem Budget von 45000 Euro für die ersten vier Wochen. Die Ticketnummer dazu ist 5127, bitte verlinkt sie in der Besprechung.

## 05. Proper names

Bitte schickt die Unterlagen an Lukas Hänsel und an Jan-Erik. Das Projekt heißt Nordlicht 2030, und die Schnittstelle zum Studio in Bremen betreut Frau Berger. Für das Minigame nutzen wir Godot, und die Texte kommen aus dem Confluence der Abteilung. Falls Lindholm noch Fragen hat, melde ich mich direkt bei denen.

## 06. Sentence switch DE/EN, tech talk

So, das war der erste Teil. Now let me explain the second part. Die Engine rendert alles in einem Pass, which keeps the frame time low. Auf schwächeren Handys müssen wir allerdings die Auflösung reduzieren. If that does not help, we cut the shadows. Das entscheiden wir aber erst nach dem Performance Test.

## 07. German with English terms, process talk

Ich möchte kurz über den Release Plan sprechen. Zuerst brauchen wir den Feature Freeze, dann folgt der Bugfix Sprint, und am Ende steht der Rollout in drei Stufen. Wichtig ist, dass der Hotfix Branch sauber bleibt. Wenn der Rollback nötig wird, muss er in unter zehn Minuten klappen. Das üben wir vorher einmal komplett durch.

## 08. Fillers and self-correction (M10)

Also ähm ich wollte kurz sagen, dass wir das Update, ähm, nächste Woche, nein warte, übernächste Woche veröffentlichen. Äh, das liegt daran, dass der Build noch nicht durch ist, also, ja, genau. Und dann brauchen wir noch, ähm, den Changelog, nein, die Release Notes, die müssen vorher fertig sein.

