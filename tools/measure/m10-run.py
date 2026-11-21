"""M10: refinement prompt x model on dictation text. temperature 0, own llama-server on port 8212.
usage: python m10-run.py [--text-only]
Input per clip NN: spikes/m3/txt/NN.main-turbo.txt, fallback dictations/ref/NN.txt (marked 'ref-input').
Target: ref/08.clean.txt for 08, else ref/NN.txt. WER is against the target, so a perfect refiner gives 0 on 01-07
(it must change nothing) and 0 on 08. Language drift is flagged by a rough English-word share.
No timings are valued. Without --text-only a running foreign llama-server/ollama/trispr-flow blocks the run."""
import glob, json, os, subprocess, sys, time, urllib.request, importlib.util
H = os.path.dirname(os.path.abspath(__file__)); R = os.path.abspath(os.path.join(H, "..", ".."))
LL = os.path.join(R, "spikes", "llama"); OUT = os.path.join(R, "spikes", "m10"); PORT = 8212
spec = importlib.util.spec_from_file_location("wer", os.path.join(H, "dictations", "wer.py")); W = importlib.util.module_from_spec(spec); spec.loader.exec_module(W)
textonly = "--text-only" in sys.argv
procs = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, text=True).stdout.lower()
foreign = [p for p in ("llama-server", "ollama", "trispr-flow", "whisper-server") if p in procs]
if foreign and not textonly:
    sys.exit(f"BLOCKED: foreign processes {foreign} (use --text-only for text results only)")
os.makedirs(OUT, exist_ok=True)
def rd(p): return open(p, encoding="utf-8").read().strip()
prompts = {os.path.basename(p)[:-4]: rd(p) for p in sorted(glob.glob(os.path.join(H, "dictations", "prompts", "*.txt")))}
models = sorted(glob.glob(os.path.join(LL, "models", "*.gguf")))
clips = []
for ref in sorted(glob.glob(os.path.join(H, "dictations", "ref", "[0-9][0-9].txt"))):
    n = os.path.basename(ref)[:2]; m3 = os.path.join(R, "spikes", "m3", "txt", f"{n}.main-turbo.txt")
    tgt = os.path.join(os.path.dirname(ref), "08.clean.txt") if n == "08" else ref
    clips.append((n, rd(m3) if os.path.exists(m3) else rd(ref), "m3" if os.path.exists(m3) else "ref-input", rd(tgt)))
def vram():
    o = subprocess.run(["nvidia-smi", "--query-gpu=memory.used,memory.total", "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout.split(",")
    return int(o[0]), int(o[1])
def post(body):
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    return json.load(urllib.request.urlopen(r, timeout=300))["choices"][0]["message"]["content"].strip()
EN = set("the a an and to of is we this that it for with be on in at you should understand goal within first seconds let's test next now let me explain second part which keeps low if does not help cut".split())
def en_share(s): w = W.norm(s); return round(sum(x in EN for x in w) / max(1, len(w)), 3)
rows = []; notes = [f"condition: {'--text-only, foreign processes running: ' + str(foreign) if textonly else 'strict, no foreign processes'}; vram before: {vram()} MiB used/total"]
for mp in models:
    name = os.path.basename(mp); need = os.path.getsize(mp) / 2**20 + 700; used, tot = vram()
    if tot - used < need:
        notes.append(f"SKIPPED {name}: needs about {need:.0f} MiB, free {tot-used}"); continue
    srv = subprocess.Popen([os.path.join(LL, "server", "llama-server.exe"), "-m", mp, "--host", "127.0.0.1", "--port", str(PORT), "-c", "4096", "--parallel", "1", "-ngl", "99", "--reasoning-budget", "0"],
                           stdout=open(os.path.join(OUT, f"server-{name}.log"), "w"), stderr=subprocess.STDOUT, creationflags=0x08000000)
    try:
        for _ in range(240):
            try: urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health", timeout=2); break
            except Exception: time.sleep(1)
        notes.append(f"{name}: vram loaded {vram()[0]} MiB")
        for pn, ps in prompts.items():
            for n, inp, src, tgt in clips:
                out = post({"messages": [{"role": "system", "content": ps}, {"role": "user", "content": inp}], "temperature": 0, "max_tokens": 600, "chat_template_kwargs": {"enable_thinking": False}})
                e, c = W.wer(tgt, out)
                rows.append(dict(model=name, prompt=pn, clip=n, input=src, wer=round(e / c, 3), en_share_in=en_share(inp), en_share_out=en_share(out), output=out))
                open(os.path.join(OUT, f"{n}.{name}.{pn}.txt"), "w", encoding="utf-8").write(out + "\n")
    finally:
        srv.terminate(); srv.wait()
json.dump(rows, open(os.path.join(OUT, "results.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
L = ["# M10 results", ""] + [f"- {x}" for x in notes] + ["", "WER against target (lower = closer). en+ = max abs change of English share out vs in (language drift if clearly > 0.05).", "",
     "| model | prompt | clips | mean WER | WER 08 | max en+ | input |", "|---|---|---|---|---|---|---|"]
for mp in sorted({(r["model"], r["prompt"]) for r in rows}):
    s = [r for r in rows if (r["model"], r["prompt"]) == mp]; r8 = [r["wer"] for r in s if r["clip"] == "08"]
    L.append(f"| {mp[0]} | {mp[1]} | {len(s)} | {sum(r['wer'] for r in s)/len(s):.3f} | {r8[0] if r8 else '-'} | {max(abs(r['en_share_out']-r['en_share_in']) for r in s):.3f} | {s[0]['input']} |")
open(os.path.join(OUT, "results.md"), "w", encoding="utf-8").write("\n".join(L) + "\n"); print("\n".join(L))
