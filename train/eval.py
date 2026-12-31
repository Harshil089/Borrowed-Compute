"""eval.py v1|v2 MODELDIR TEST.jsonl : the int8 file, one pair a call, 2 threads, as the app runs it."""
import sys, json, time, collections, numpy as np, onnxruntime as ort
from tokenizers import Tokenizer
from common import *
kind, d, test = sys.argv[1], sys.argv[2], sys.argv[3]
tok = Tokenizer.from_file(d + "/tokenizer.json"); tok.enable_truncation(96); tok.no_padding()
o = ort.SessionOptions(); o.intra_op_num_threads = 2
s = ort.InferenceSession(d + "/model.onnx", o, providers=["CPUExecutionProvider"])
labels = json.load(open(d + "/labels.json"))["labels"]
def run(a, b):
    e = tok.encode(a, b)
    return s.run(None, {k: np.array([v], np.int64) for k, v in (("input_ids", e.ids), ("attention_mask", e.attention_mask), ("token_type_ids", e.type_ids))})[0][0]
def best(lg, head):
    ix = [i for i, l in enumerate(labels) if l.startswith(head + ":")]; p = np.exp(lg[ix] - lg[ix].max()); p /= p.sum(); k = int(p.argmax())
    return labels[ix[k]].split(":")[1], float(p[k])
MAP = {"run_job": "none", "off_topic": "none", "question": "none", "clarify": "none", "delegate": "any"}
def v1(r):
    """The old model, asked as the old app asked it; what it cannot say is 'none'."""
    out, lat = {}, 0
    for h, q in (("use", ASKS["use"]), ("priority", ASKS["priority"])):
        if r["asked"] in ("", h):
            t = time.perf_counter(); l, c = best(run(q, r["text"]), h); lat += time.perf_counter() - t
            out[h] = (MAP.get(l, l), c)
        else: out[h] = ("none", 1.0)
    if r["asked"] in ("confirm", ""):
        l, c = best(run("This needs a 5 GB download on each computer. OK?", r["text"]), "download")
        out["confirm"] = (l if l in ("yes", "no") else "none", c); out["size"] = ("smaller" if l == "smaller" else "none", c)
    else: out["confirm"] = out["size"] = ("none", 1.0)
    out["topic"] = ("-", 0)
    return out, lat
def v2(r):
    t = time.perf_counter(); lg = run(ASKS[r["asked"]], r["text"]); lat = time.perf_counter() - t
    return {h: best(lg, h) for h in UNDERSTAND}, lat
rows = lines(test); res = []; lats = []
for r in rows:
    out, lat = (v1 if kind == "v1" else v2)(r); res.append((r, out)); lats.append(lat * 1000)
print(f"{len(rows)} messages; latency per message p50 {np.percentile(lats,50):.1f} ms, p95 {np.percentile(lats,95):.1f} ms")
for h in UNDERSTAND:
    if kind == "v1" and h == "topic": print("topic: the old model has no such answer"); continue
    n = len(res); ok = sum(o[h][0] == r[h] for r, o in res)
    said = [(r, o) for r, o in res if r[h] != "none"]; ns = sum(o[h][0] == r[h] for r, o in said)
    k = [(r, o) for r, o in res if o[h][1] >= .7]
    false = sum(o[h][0] not in ("none", r[h]) and o[h][1] >= .7 for r, o in res)
    print(f"{h}: all {ok}/{n} = {ok/n:.1%}" + (f"; when stated {ns}/{len(said)} = {ns/max(len(said),1):.1%}" if h != "topic" else "") + f"; sure(>=0.7) {len(k)}/{n}, right of those {sum(o[h][0]==r[h] for r,o in k)/max(len(k),1):.1%}" + (f"; sure but wrong value {false}" if h != "topic" else ""))
if kind == "v2":
    print("all five heads right:", f"{sum(all(o[h][0]==r[h] for h in UNDERSTAND) for r,o in res)/len(res):.1%}")
if len(sys.argv) > 4:
    with open(sys.argv[4], "w") as f:
        for r, o in res:
            bad = {h: (r[h], o[h][0], round(o[h][1], 2)) for h in UNDERSTAND if o[h][0] != r[h] and not (kind == "v1" and h == "topic")}
            if bad: f.write(json.dumps({"asked": r["asked"], "text": r["text"], "wrong": bad}) + "\n")
