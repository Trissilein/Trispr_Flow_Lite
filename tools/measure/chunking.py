"""CHUNKING: would working in chunks during a long dictation shorten the wait after release?
No product code: own whisper-server and llama-server, same requests as the app, a computed timeline.

usage: python chunking.py <out-dir> [my.wav ...]     without a WAV: German TTS dictations (voice Hedda)
env:   TFL_ENGINE_DIR, TFL_MODEL, TFL_REFINE_DIR, TFL_REFINE_MODEL (required unless the default fits),
       GGML_VK_VISIBLE_DEVICES (index of the dedicated GPU, see whisper-server --help),
       CHUNK_THRESHOLD_S=15 CHUNK_PAUSE_MS=500 CHUNK_MIN_S=10 BLOCK_MIN_CHARS=200

Whisper and llama run one after the other so each fits beside an installed app's servers; the timeline puts
every job on one GPU in turn (nothing overlaps), which is the pessimistic case."""
import array, difflib, importlib.util, json, math, os, random, re, socket, statistics, subprocess, sys, time, urllib.request, uuid, wave

H = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("wer", os.path.join(H, "dictations", "wer.py")); W = importlib.util.module_from_spec(spec); spec.loader.exec_module(W)
PROMPT = open(os.path.join(H, "dictations", "prompts", "b-minimal.txt"), encoding="utf-8").read().strip()
RATE, NOWIN = 16000, 0x08000000
ENV = os.environ.get
THRESHOLD = float(ENV("CHUNK_THRESHOLD_S", "15")); PAUSE = int(ENV("CHUNK_PAUSE_MS", "500")) / 1000
MIN_CHUNK = float(ENV("CHUNK_MIN_S", "10")); BLOCK_MIN = int(ENV("BLOCK_MIN_CHARS", "200"))
ENGINE = ENV("TFL_ENGINE_DIR", r"C:\Program Files\Trispr Flow Lite\engine")
MODEL = ENV("TFL_MODEL", r"C:\AIModels\ggml-large-v3-turbo-q8_0.bin")
LLAMA = ENV("TFL_REFINE_DIR", r"C:\AIModels\refinement-runtime\llama-server-vulkan\b12569")
LLM = ENV("TFL_REFINE_MODEL", r"C:\AIModels\refinement-models\refine-model-qwen3.5-4b\1\Qwen3.5-4B-Q4_K_M.gguf")

# (text, pause after it in seconds). Fragments split one sentence with a thinking pause.
S = [
    ("Ich wollte kurz den Stand zum nächsten Release zusammenfassen.", 0.9),
    ("Die Installation läuft inzwischen auf allen drei Geräten ohne Probleme durch,", 0.8),
    ("und auch die Modelle werden jetzt korrekt gefunden.", 0.7),
    ("Offen ist noch der Test auf einem ganz frischen Rechner.", 0.15),
    ("Parallel zu diesem Test möchte ich die Dokumentation überarbeiten.", 1.1),
    ("Das Meeting dazu verschieben wir auf Dienstag.", 0.7),
    ("Nein warte, auf Donnerstag, weil am Dienstag der Build noch nicht fertig ist.", 0.9),
    ("Außerdem müssen wir über die Wartezeit nach dem Loslassen der Taste sprechen.", 0.6),
    ("Bei kurzen Diktaten merkt man davon fast nichts,", 0.3),
    ("aber bei einem langen Absatz wartet man mehrere Sekunden.", 1.2),
    ("The player should understand the goal within the first ten seconds.", 0.6),
    ("Otherwise they leave, and we lose them before the first reward.", 1.0),
    ("Deshalb würde ich die Belohnung deutlich früher zeigen", 0.9),
    ("und den Call to Action größer machen.", 0.8),
    ("Bitte lösche dabei nicht die alten Messdaten, die brauchen wir noch für den Vergleich.", 0.5),
    ("Die Version null Komma neun soll Anfang Januar erscheinen.", 0.9),
    ("Wenn bis dahin etwas unklar ist, melde dich einfach bei mir.", 0.7),
    ("Danach schauen wir uns gemeinsam an, welche Punkte wir ins nächste Jahr verschieben.", 0.4),
]
CLIPS = {"tts-short": S[:4], "tts-30s": S[:8], "tts-60s": S[:15], "tts-120s": S + S[4:18]}
NOPAUSE = ("Ich wollte kurz sagen dass die Installation inzwischen auf allen Geräten durchläuft und die Modelle gefunden werden "
           "und dass wir jetzt nur noch den Test auf einem frischen Rechner brauchen und parallel dazu die Dokumentation "
           "überarbeiten sollten weil das Meeting am Donnerstag stattfindet und bis dahin alles fertig sein muss damit wir "
           "die neue Version Anfang Januar veröffentlichen können ohne die alten Messdaten zu verlieren die wir für den "
           "Vergleich noch brauchen und wenn etwas unklar ist meldest du dich einfach bei mir und wir schauen gemeinsam "
           "welche Punkte wir ins nächste Jahr verschieben und welche wir noch in diesem Monat erledigen")


def read_wav(path):
    with wave.open(path) as w:
        rate, ch, width, raw = w.getframerate(), w.getnchannels(), w.getsampwidth(), w.readframes(w.getnframes())
    if width != 2: sys.exit(f"{path}: 16-bit PCM WAV needed")
    a = array.array("h", raw)
    if ch > 1: a = array.array("h", (sum(a[i:i + ch]) // ch for i in range(0, len(a), ch)))
    if rate != RATE:  # linear interpolation: good enough for timing
        n, k = int(len(a) * RATE / rate), rate / RATE
        a = array.array("h", (int(a[int(i * k)] + (a[min(int(i * k) + 1, len(a) - 1)] - a[int(i * k)]) * (i * k % 1)) for i in range(n)))
    return a


def write_wav(path, a):
    with wave.open(path, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(RATE); w.writeframes(a.tobytes())


def loud(a):
    """Per 30 ms window: louder than -40 dBFS (the app's VOICED_RMS)."""
    n = RATE * 30 // 1000
    return [math.sqrt(sum(x * x for x in a[i:i + n]) / n) / 32768 > 0.01 for i in range(0, len(a) - n + 1, n)]


def make_tts(out):
    texts = {t for c in CLIPS.values() for t, _ in c} | {NOPAUSE}
    voice = lambda t: "Microsoft Zira Desktop" if t.split()[0] in ("The", "Otherwise") else "Microsoft Hedda Desktop"
    items = [{"text": t, "voice": voice(t), "path": os.path.join(out, f"s-{uuid.uuid4().hex[:8]}.wav")} for t in sorted(texts)]
    jobs = os.path.join(out, "tts.json"); json.dump(items, open(jobs, "w", encoding="utf-8"), ensure_ascii=False)
    ps = ("Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; "
          "$f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono); "
          f"foreach ($j in (Get-Content -Raw -Encoding UTF8 '{jobs}' | ConvertFrom-Json)) {{ $s.SelectVoice($j.voice); $s.SetOutputToWaveFile($j.path, $f); $s.Speak($j.text) }}; $s.Dispose()")
    subprocess.run(["powershell", "-NoProfile", "-Command", ps], check=True, creationflags=NOWIN)
    spoken = {}
    for it in items:
        a = read_wav(it["path"]); v = loud(a); n = RATE * 30 // 1000
        spoken[it["text"]] = a[v.index(True) * n:(len(v) - v[::-1].index(True)) * n]
        os.remove(it["path"])
    rnd = random.Random(7)
    noise = lambda sec: array.array("h", (int(rnd.gauss(0, 30)) for _ in range(int(sec * RATE))))  # about -60 dBFS
    clips = {}
    for name, parts in list(CLIPS.items()) + [("tts-nopause-30s", [(NOPAUSE, 0)])]:
        a = noise(0.3)
        for t, gap in parts:
            a += spoken[t]; a += noise(gap)
        path = os.path.join(out, name + ".wav"); write_wav(path, a)
        clips[name] = (path, " ".join(t for t, _ in parts))
    return clips


def pauses(a):
    """(start_s, end_s) of every silence of at least PAUSE after speech."""
    out, start, spoke = [], None, False
    for i, v in enumerate(loud(a)):
        t = i * 0.03
        if v:
            if start is not None and t - start >= PAUSE: out.append((start, t))
            start, spoke = None, True
        elif spoke and start is None:
            start = t
    return out


def chunks(a):
    """The plan's rule: nothing below THRESHOLD; then cut in the middle of a pause once the chunk holds MIN_CHUNK.
    At the threshold the passed pauses count: the latest one that keeps the first chunk under 28 s wins.
    Returns [(from_s, to_s, available_s)]."""
    end, last, out = len(a) / RATE, 0.0, []
    if end < THRESHOLD: return [(0.0, end, end)]
    cand = [(s + PAUSE / 2, s + PAUSE) for s, e in pauses(a)]  # (cut, known at)
    passed = [c for c in cand if c[1] <= THRESHOLD and c[0] <= 28]
    if passed:
        cut = passed[-1][0]; out.append((0.0, cut, THRESHOLD)); last = cut
    for cut, known in cand:
        if known <= THRESHOLD or cut - last < MIN_CHUNK: continue
        out.append((last, cut, known)); last = cut
    if end - last > 0.2: out.append((last, end, end))
    return out


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


class Server:
    def __init__(self, args, ready):
        si = subprocess.STARTUPINFO(); si.dwFlags |= subprocess.STARTF_USESHOWWINDOW; si.wShowWindow = 0
        self.p = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=NOWIN, startupinfo=si,
                                  cwd=os.path.dirname(args[0]))
        for _ in range(600):
            if self.p.poll() is not None: sys.exit(f"{os.path.basename(args[0])} exited with {self.p.returncode}")
            try: urllib.request.urlopen(ready, timeout=2); return
            except Exception: time.sleep(0.25)
        self.stop(); sys.exit("server did not start")

    def stop(self):
        self.p.terminate(); self.p.wait(10)


def transcribe(base, a, prompt=None):
    wav = os.path.join(os.environ["TEMP"], f"chunk-{os.getpid()}.wav"); write_wav(wav, a)
    data = open(wav, "rb").read(); os.remove(wav)
    b = "----tflchunk"
    body = f'--{b}\r\nContent-Disposition: form-data; name="file"; filename="audio.wav"\r\nContent-Type: audio/wav\r\n\r\n'.encode() + data + b"\r\n"
    fields = dict(response_format="json", language="auto", no_timestamps="true", temperature="0.0", temperature_inc="0.2", best_of="1", suppress_nst="true")
    if prompt: fields["prompt"] = prompt
    for k, v in fields.items():
        body += f'--{b}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
    body += f"--{b}--\r\n".encode()
    t = time.perf_counter()
    r = json.load(urllib.request.urlopen(urllib.request.Request(base + "/inference", body, {"Content-Type": f"multipart/form-data; boundary={b}"}), timeout=120))
    return " ".join(r["text"].split()), time.perf_counter() - t


def refine(port, key, text):
    if len(W.norm(text)) < 6: return text, 0.0  # guard::MIN_WORDS: the app does not ask
    body = {"messages": [{"role": "system", "content": PROMPT}, {"role": "user", "content": text}], "temperature": 0,
            "max_tokens": min(len(text) // 2 + 64, 1536), "stream": False, "chat_template_kwargs": {"enable_thinking": False}}
    def post(b):
        r = urllib.request.Request(f"http://127.0.0.1:{port}/v1/chat/completions", json.dumps(b).encode(), {"Content-Type": "application/json", "Authorization": f"Bearer {key}"})
        return json.load(urllib.request.urlopen(r, timeout=120))["choices"][0]["message"]["content"].strip()
    other = dict(body, messages=[body["messages"][0], {"role": "user", "content": "Ja."}], max_tokens=2)
    times = []
    for _ in range(3):  # median: one slow run (someone else on the GPU) does not count
        post(other)  # as in the app: only the system prompt is still cached
        t = time.perf_counter(); out = post(body); times.append(time.perf_counter() - t)
    return out, statistics.median(times)


def sentences(text):
    return [s for s in re.split(r"(?<=[.!?])\s+", text.strip()) if s]


def blocks(sents, target=BLOCK_MIN):
    out, cur = [], ""
    for s in sents:
        cur = f"{cur} {s}".strip()
        if len(cur) >= target: out.append(cur); cur = ""
    if cur: out.append(cur)
    return out


def guard_check(out_dir, pairs):
    """Verdicts of the app's own guard.rs, compiled beside a small stub. None when there is no rustc."""
    src = os.path.abspath(os.path.join(H, "..", "..", "src-tauri", "src"))
    core = open(os.path.join(src, "core", "mod.rs"), encoding="utf-8").read()
    lev = re.search(r"pub fn levenshtein.*?\n}\n", core, re.S).group(0)
    main = ("#![allow(dead_code)]\nmod core { " + lev + " }\nmod presets { #[derive(Clone, Copy)] pub enum Kind { Clean, Grammar, Rewrite } }\n"
            f'#[path = r"{os.path.join(src, "modules", "refinement", "guard.rs")}"]\nmod guard;\n'
            "fn main() { let mut s = String::new(); std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).unwrap();\n"
            "  for l in s.lines() { let (i, o) = l.split_once('\\t').unwrap(); println!(\"{}\", guard::check_for(presets::Kind::Clean, i, o).err().unwrap_or(\"ok\")); } }\n")
    rs, exe = os.path.join(out_dir, "guardcheck.rs"), os.path.join(out_dir, "guardcheck.exe")
    open(rs, "w", encoding="utf-8").write(main)
    try:
        subprocess.run(["rustc", "--edition", "2021", "-O", "-o", exe, rs], check=True, capture_output=True, creationflags=NOWIN)
    except (OSError, subprocess.CalledProcessError) as e:
        print("guard check skipped:", getattr(e, "stderr", e)); return None
    line = lambda s: " ".join(s.split())
    r = subprocess.run([exe], input="".join(f"{line(i)}\t{line(o)}\n" for i, o in pairs), capture_output=True, text=True, encoding="utf-8", creationflags=NOWIN)
    return r.stdout.split("\n")[:len(pairs)]


def timeline(jobs, release):
    """jobs: (available_s, duration_s) in order; one GPU, one at a time. Wait after release."""
    free = 0.0
    for at, dur in jobs: free = max(free, at) + dur
    return max(free - release, 0.0)


def main():
    out = os.path.abspath(sys.argv[1]); os.makedirs(out, exist_ok=True)
    clips = {os.path.splitext(os.path.basename(p))[0]: (os.path.abspath(p), None) for p in sys.argv[2:]} or make_tts(out)
    audio = {n: read_wav(p) for n, (p, _) in clips.items()}
    res = {n: dict(seconds=round(len(a) / RATE, 1), ref=clips[n][1], pauses=len(pauses(a))) for n, a in audio.items()}

    # ---- speech ----
    port, token = free_port(), uuid.uuid4().hex
    base = f"http://127.0.0.1:{port}/{token}"
    srv = Server([os.path.join(ENGINE, "whisper-server.exe"), "-m", MODEL, "--host", "127.0.0.1", "--port", str(port), "--request-path", f"/{token}"], base + "/")
    try:
        longest = max(audio.values(), key=len)
        transcribe(base, longest[:RATE * 3]); transcribe(base, longest[:RATE * 3])
        sweep = {}
        for sec in (2, 5, 10, 15, 20, 28, 35, 55, 90):
            if sec * RATE <= len(longest):
                sweep[sec] = round(statistics.median(transcribe(base, longest[:sec * RATE])[1] for _ in range(3)), 3)
        for n, a in audio.items():
            r = res[n]
            runs = [transcribe(base, a) for _ in range(3)]
            r["full_text"], r["full_s"] = runs[0][0], statistics.median(x[1] for x in runs)
            for mode in ("prompted", "bare"):
                prev, cs = "", []
                for f, t, at in chunks(a):
                    text, dur = transcribe(base, a[int(f * RATE):int(t * RATE)], prev[-200:] if mode == "prompted" else None)
                    cs.append(dict(from_s=round(f, 1), to_s=round(t, 1), at=at, s=dur, text=text)); prev = f"{prev} {text}".strip()
                r[mode] = cs
    finally:
        srv.stop()

    # ---- refinement ----
    port, key = free_port(), uuid.uuid4().hex
    srv = Server([os.path.join(LLAMA, "llama-server.exe"), "-m", LLM, "--host", "127.0.0.1", "--port", str(port), "--api-key", key,
                  "-c", "4096", "--parallel", "1", "-ngl", "99", "--reasoning-budget", "0", "--no-webui"], f"http://127.0.0.1:{port}/health")
    try:
        refine(port, key, "Das ist ein kurzer Satz zum Aufwärmen, ähm, des Modells.")
        for n, r in res.items():
            r["whole_out"], r["whole_s"] = refine(port, key, r["full_text"])
            # stage 1: the finished text in sentence blocks
            r["s1"] = [dict(inp=b, out=o, s=d) for b in blocks(sentences(r["full_text"])) for o, d in [refine(port, key, b)]]
            # stage 3: blocks as chunks arrive; the last sentence always waits for the next chunk
            pending, done, cs = [], [], r["prompted"]
            for i, c in enumerate(cs):
                pending += sentences(c["text"])
                last = i == len(cs) - 1
                ready = pending if last else pending[:-1]
                if ready and (last or len(" ".join(ready)) >= BLOCK_MIN):
                    inp = " ".join(ready); o, d = refine(port, key, inp)
                    done.append(dict(chunk=i, inp=inp, out=o, s=d)); pending = [] if last else pending[-1:]
            r["s3"] = done
    finally:
        srv.stop()

    # ---- numbers ----
    pairs = []
    for r in res.values():
        pairs += [(r["full_text"], r["whole_out"])] + [(b["inp"], b["out"]) for b in r["s1"] + r["s3"]]
    verdicts = guard_check(out, pairs)
    it = iter(verdicts or [])
    for r in res.values():
        r["guard_whole"] = next(it, "?")
        for b in r["s1"] + r["s3"]: b["guard"] = next(it, "?")
    rows = []
    for n, r in res.items():
        end, cs = r["seconds"], r["prompted"]
        long = end >= THRESHOLD
        base_wait = r["full_s"] + r["whole_s"]
        s1 = r["full_s"] + sum(b["s"] for b in r["s1"]) if long else base_wait
        stt = [(c["at"], c["s"]) for c in cs]
        s2 = timeline(stt, end) + r["whole_s"] if long else base_wait
        jobs = []
        for i, c in enumerate(cs):
            jobs.append((c["at"], c["s"]))
            jobs += [(c["at"], b["s"]) for b in r["s3"] if b["chunk"] == i]
        s3 = timeline(jobs, end) if long else base_wait
        ref = r["ref"] or r["full_text"]  # own WAV: compare with the single pass
        err = lambda text: "{}/{}".format(*W.wer(ref, text))
        kept = lambda bs: " ".join(b["out"] if b["guard"] == "ok" else b["inp"] for b in bs)
        rows.append(dict(clip=n, seconds=end, pauses=r["pauses"], chunks=len(cs), base=round(base_wait, 2), stage1=round(s1, 2),
                         stage2=round(s2, 2), stage3=round(s3, 2), gpu_single=round(base_wait, 2),
                         gpu_chunked=round(sum(c["s"] for c in cs) + sum(b["s"] for b in r["s3"]), 2),
                         err_single=err(r["full_text"]), err_prompted=err(" ".join(c["text"] for c in cs)),
                         err_bare=err(" ".join(c["text"] for c in r["bare"])), err_refined_whole=err(r["whole_out"] if r["guard_whole"] == "ok" else r["full_text"]),
                         err_refined_chunked=err(kept(r["s3"])),
                         rejected=f"{int(r['guard_whole'] != 'ok')} | {sum(b['guard'] != 'ok' for b in r['s1'])}/{len(r['s1'])} | {sum(b['guard'] != 'ok' for b in r['s3'])}/{len(r['s3'])}"))
    json.dump(dict(model=os.path.basename(MODEL), llm=os.path.basename(LLM), threshold=THRESHOLD, pause=PAUSE, min_chunk=MIN_CHUNK,
                   block_min=BLOCK_MIN, whisper_sweep=sweep, rows=rows, clips=res), open(os.path.join(out, "results.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print("whisper seconds by audio length:", sweep)
    print("| " + " | ".join(rows[0]) + " |")
    for row in rows: print("| " + " | ".join(str(v).replace("|", "/") for v in row.values()) + " |")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
