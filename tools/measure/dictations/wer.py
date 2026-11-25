"""Word error rate for M3. usage: wer.py <out-dir> <label>=<model> ...  (reads <out-dir>/jobs.json)"""
import json, re, sys, unicodedata

def norm(s):
    s = unicodedata.normalize("NFC", s).lower().replace("-", " ")
    s = re.sub(r"(?<=\d)[.,:](?=\d)", " ", s)
    s = re.sub(r"[^\w\s]|_", "", s)
    return s.split()

def wer(ref, hyp):
    r, h = norm(ref), norm(hyp)
    d = list(range(len(h) + 1))
    for i in range(1, len(r) + 1):
        p, d[0] = d[0], i
        for j in range(1, len(h) + 1):
            p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (r[i - 1] != h[j - 1]))
    return d[len(h)], len(r)

def main():
    out = sys.argv[1]
    jobs = json.load(open(f"{out}/jobs.json", encoding="utf-8"))
    rows = []
    for j in jobs:
        hyp = open(j["hyp"], encoding="utf-8").read()
        e, n = wer(open(j["ref"], encoding="utf-8").read(), hyp)
        rows.append({"clip": j["clip"], "model": j["model"], "errors": e, "ref_words": n, "wer": round(e / n, 4), "text": hyp.strip()})
    json.dump(rows, open(f"{out}/results.json", "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    lines = ["| clip | model | errors | ref words | WER |", "|---|---|---|---|---|"]
    tot = {}
    for r in rows:
        lines.append(f"| {r['clip']} | {r['model']} | {r['errors']} | {r['ref_words']} | {r['wer']:.3f} |")
        t = tot.setdefault(r["model"], [0, 0]); t[0] += r["errors"]; t[1] += r["ref_words"]
    lines += ["", "| model | total errors | total words | WER |", "|---|---|---|---|"]
    lines += [f"| {m} | {e} | {n} | {e/n:.3f} |" for m, (e, n) in tot.items()]
    open(f"{out}/results.md", "w", encoding="utf-8").write("\n".join(lines) + "\n")
    print("\n".join(lines))

if __name__ == "__main__":
    main()
