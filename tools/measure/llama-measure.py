"""llama-server measurement for the technical check (M4, M11).

Router mode: cold start, warm latency, VRAM, model swap, idle sleep.
Expects next to this file, or in the folder named by LLAMA_DIR:
  server/llama-server.exe   unpacked llama.cpp win-cpu-x64 and win-vulkan-x64 archives
  models/*.gguf             one or more models
Run: python llama-measure.py --device Vulkan0 -c 4096 --parallel 1
Close every other GPU app first.
"""
import json, os, subprocess, sys, time, urllib.request

HERE = os.environ.get("LLAMA_DIR") or os.path.dirname(os.path.abspath(__file__))
PORT = 8211
BASE = f"http://127.0.0.1:{PORT}"
SLEEP_S = 20

SYSTEM = (
    "You clean up dictated text. Fix punctuation, capitalisation and obvious speech-recognition "
    "errors. Remove filler words and self-corrections. Keep the language of each sentence as "
    "spoken (German stays German, English stays English, mixed stays mixed). Do not add, answer "
    "or explain anything. Output only the cleaned text."
)
SAMPLES = [
    "also ähm ich wollte nur kurz sagen dass wir das meeting auf donnerstag verschieben müssen weil der build noch nicht durch ist",
    "can you please check the pull request ähm ich glaube da ist noch ein bug im installer drin and then merge it",
    "wir nehmen llama server statt olama also nein ollama meine ich und vulkan ist der standard cuda ist optional",
    "so the release is planned for next week no wait the week after and we still need the changelog",
    "schreib bitte eine mail an lukas betreff trisper flow lite der technik check ist fast fertig",
]


def vram():
    out = subprocess.run(
        ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
        capture_output=True, text=True).stdout.strip()
    return int(out.splitlines()[0])


def call(path, body=None, method=None, timeout=300):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode() or "{}")


def chat(model, text):
    t = time.perf_counter()
    r = call("/v1/chat/completions", {
        "model": model, "temperature": 0, "max_tokens": 200,
        "chat_template_kwargs": {"enable_thinking": False},
        "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": text}],
    })
    dt = time.perf_counter() - t
    msg = r["choices"][0]["message"]
    return dt, (msg.get("content") or "").strip(), r.get("usage", {}), bool(msg.get("reasoning_content"))


def main():
    extra = sys.argv[1:]
    base_vram = vram()
    print(f"VRAM before server start: {base_vram} MiB")
    log = open(os.path.join(HERE, "server.log"), "w")
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        [os.path.join(HERE, "server", "llama-server.exe"), "--models-dir", os.path.join(HERE, "models"),
         "--models-max", "1", "--sleep-idle-seconds", str(SLEEP_S), "--host", "127.0.0.1",
         "--port", str(PORT), "--reasoning-budget", "0", "--no-mmproj", *extra],
        stdout=log, stderr=subprocess.STDOUT)
    try:
        for _ in range(120):
            try:
                call("/health", timeout=2); break
            except Exception:
                time.sleep(0.25)
        print(f"router ready after {time.perf_counter() - t0:.2f} s, VRAM {vram()} MiB")
        models = [m["id"] for m in call("/v1/models")["data"]]
        print("models:", models)
        for m in models:
            print(f"\n=== {m}")
            dt, out, usage, reasoning = chat(m, SAMPLES[0])
            print(f"cold request (includes model load): {dt:.2f} s, VRAM {vram()} MiB (+{vram() - base_vram})")
            warm = []
            for s in SAMPLES:
                dt, out, usage, reasoning = chat(m, s)
                warm.append(dt)
                print(f"  {dt:.2f} s  out_tokens={usage.get('completion_tokens')} reasoning={reasoning}\n    in : {s}\n    out: {out}")
            print(f"warm: min {min(warm):.2f} s, max {max(warm):.2f} s")
        print(f"\nidle: waiting {SLEEP_S + 8} s for sleep")
        time.sleep(SLEEP_S + 8)
        print(f"VRAM after idle sleep: {vram()} MiB (+{vram() - base_vram})")
        dt, out, usage, _ = chat(models[-1], SAMPLES[1])
        print(f"first request after sleep: {dt:.2f} s, VRAM {vram()} MiB")
        if len(models) > 1:
            dt, out, usage, _ = chat(models[0], SAMPLES[1])
            print(f"swap back to {models[0]}: {dt:.2f} s, VRAM {vram()} MiB (+{vram() - base_vram})")
    finally:
        proc.terminate()
        try:
            proc.wait(10)
        except Exception:
            proc.kill()
        time.sleep(2)
        print(f"VRAM after server exit: {vram()} MiB")


if __name__ == "__main__":
    main()
