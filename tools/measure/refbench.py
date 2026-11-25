"""REFBENCH: refinement models x built-in presets (Minimal = prompts/b-minimal, Copy words = prompts/e-copy-words),
same request as the app (temperature 0, thinking off, max_tokens as config::max_tokens for Clean), own llama-server.
usage: python refbench.py <tag> [model.gguf ...]      -> spikes/refbench/<tag>/
Per model: cold (process start -> /health -> first request), quality (8 ref texts x 2 presets, 1 run),
speed (3 more passes over the 8 texts with Minimal), VRAM before/loaded (nvidia-smi), RAM of the server process
(working set, private bytes), request after idle sleep (--sleep-idle-seconds 10), guard verdict via
spikes/refbench/target/release/guardcheck.exe (the app's guard.rs, kind Clean). All processes hidden."""
import glob, json, os, statistics, subprocess, sys, time, urllib.request, importlib.util
H = os.path.dirname(os.path.abspath(__file__)); R = os.path.abspath(os.path.join(H, "..", ".."))
LL = os.path.join(R, "spikes", "llama"); PORT = 8231; NOWIN = 0x08000000
tag = sys.argv[1]; OUT = os.path.join(R, "spikes", "refbench", tag); os.makedirs(OUT, exist_ok=True)
spec = importlib.util.spec_from_file_location("wer", os.path.join(H, "dictations", "wer.py")); W = importlib.util.module_from_spec(spec); spec.loader.exec_module(W)
def rd(p): return open(p, encoding="utf-8").read().strip()
PROMPTS = {"Minimal": rd(os.path.join(H, "dictations", "prompts", "b-minimal.txt")), "Copy words": rd(os.path.join(H, "dictations", "prompts", "e-copy-words.txt"))}
clips = []
for ref in sorted(glob.glob(os.path.join(H, "dictations", "ref", "[0-9][0-9].txt"))):
    n = os.path.basename(ref)[:2]; tgt = os.path.join(os.path.dirname(ref), "08.clean.txt") if n == "08" else ref
    clips.append((n, rd(ref), rd(tgt)))
models = [os.path.abspath(a) for a in sys.argv[2:]] or sorted(glob.glob(os.path.join(LL, "models", "*.gguf")))
EN = set("the a an and to of is we this that it for with be on in at you should understand goal within first seconds let's test next now let me explain second part which keeps low if does not help cut".split())
def en_share(s): w = W.norm(s); return round(sum(x in EN for x in w) / max(1, len(w)), 3)
def run(cmd, **kw): return subprocess.run(cmd, capture_output=True, text=True, creationflags=NOWIN, **kw).stdout
def smi():
    o = run(["nvidia-smi", "--query-gpu=memory.used,memory.total,utilization.gpu", "--format=csv,noheader,nounits"]).split(",")
    return int(o[0]), int(o[1]), int(o[2])
def ram(pid):
    o = run(["powershell", "-NoProfile", "-Command", f"$p=Get-Process -Id {pid}; '{{0}} {{1}}' -f [int]($p.WorkingSet64/1MB),[int]($p.PrivateMemorySize64/1MB)"]).split()
    return dict(working_set_mib=int(o[0]), private_mib=int(o[1]))
def max_tokens(text): return min(len(text) // 2 + 64, 1536)
def post(system, user):
    body = {"messages": [{"role": "system", "content": system}, {"role": "user", "content": user}], "temperature": 0, "max_tokens": max_tokens(user), "stream": False, "chat_template_kwargs": {"enable_thinking": False}}
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    t = time.perf_counter(); j = json.load(urllib.request.urlopen(r, timeout=300)); dt = time.perf_counter() - t
    return j["choices"][0]["message"]["content"].strip(), dt, j.get("usage", {}), j.get("timings", {})
def procs(): return run(["tasklist", "/fo", "csv", "/nh"]).lower()
pl = procs(); others = [p for p in ("llama-server", "trispr-flow", "whisper-server", "ollama") if p in pl]
res = dict(tag=tag, foreign_processes=others, gpu_before=smi(), models={})
print("foreign:", others, "gpu used/total/util before:", res["gpu_before"], flush=True)
for mp in models:
    name = os.path.basename(mp); m = dict(size_mib=round(os.path.getsize(mp) / 2**20, 1), vram_before=smi())
    srv_log = open(os.path.join(OUT, f"server-{name}.log"), "w")
    si = subprocess.STARTUPINFO(); si.dwFlags |= subprocess.STARTF_USESHOWWINDOW; si.wShowWindow = 0
    t0 = time.perf_counter()
    srv = subprocess.Popen([os.path.join(LL, "server", "llama-server.exe"), "-m", mp, "--host", "127.0.0.1", "--port", str(PORT), "-c", "4096", "--parallel", "1", "-ngl", "99", "--reasoning-budget", "0", "--no-webui", "--sleep-idle-seconds", "10"],
                           stdout=srv_log, stderr=subprocess.STDOUT, creationflags=NOWIN, startupinfo=si)
    m["pid"] = srv.pid
    try:
        for _ in range(400):
            try: urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health", timeout=2); break
            except Exception: time.sleep(0.25)
        m["cold_health_s"] = round(time.perf_counter() - t0, 2)
        o, dt, u, tm = post(PROMPTS["Minimal"], clips[2][1])  # text 03
        m["cold_first_request_s"] = round(dt, 2); m["cold_total_s"] = round(time.perf_counter() - t0, 2)
        quality = []
        for pn, ps in PROMPTS.items():
            for n, inp, tgt in clips:
                out, dt, u, tm = post(ps, inp); e, c = W.wer(tgt, out)
                quality.append(dict(model=name, preset=pn, clip=n, input=inp, output=out, latency_s=round(dt, 3), out_tokens=u.get("completion_tokens"),
                                    prompt_tokens=u.get("prompt_tokens"), tok_s=round(tm.get("predicted_per_second", 0), 1), wer=round(e / c, 3),
                                    en_in=en_share(inp), en_out=en_share(out), words_in=len(W.norm(inp)), words_out=len(W.norm(out))))
        speed = {n: [] for n, _, _ in clips}
        for _ in range(3):
            for n, inp, _t in clips:
                speed[n].append(round(post(PROMPTS["Minimal"], inp)[1], 3))
        m["speed_minimal_by_clip"] = speed
        allw = [x for v in speed.values() for x in v]
        m["warm_median_s"] = round(statistics.median(allw), 3); m["warm_min_s"] = min(allw); m["warm_max_s"] = max(allw)
        m["warm_median_clip03_s"] = round(statistics.median(speed["03"]), 3)
        m["quality_latency_median_s"] = round(statistics.median(q["latency_s"] for q in quality), 3)
        m["vram_loaded"] = smi(); m["vram_delta_mib"] = m["vram_loaded"][0] - m["vram_before"][0]
        m["ram_loaded"] = ram(srv.pid)
        # idle sleep: wait past 10 s, then one request (text 03, Minimal)
        time.sleep(14)
        m["vram_asleep"] = smi(); m["ram_asleep"] = ram(srv.pid)
        t = time.perf_counter(); post(PROMPTS["Minimal"], clips[2][1]); m["after_idle_first_request_s"] = round(time.perf_counter() - t, 2)
        gi = [dict(id=i, input=q["input"], output=q["output"]) for i, q in enumerate(quality)]
        g = json.loads(subprocess.run([os.path.join(R, "spikes", "refbench", "target", "release", "guardcheck.exe")], input=json.dumps(gi), capture_output=True, text=True, encoding="utf-8", creationflags=NOWIN).stdout)
        for q, v in zip(quality, g): q["guard_pass"] = v["pass"]; q["guard_reason"] = v["reason"]
        m["quality"] = quality
    finally:
        srv.terminate(); srv.wait(); srv_log.close()
    res["models"][name] = m
    print(name, {k: v for k, v in m.items() if k not in ("quality", "speed_minimal_by_clip")}, flush=True)
    time.sleep(3)
json.dump(res, open(os.path.join(OUT, "results.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
