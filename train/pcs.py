"""pcs.py MODELDIR : the two research computers tests, outcome accuracy, int8, as the app runs it."""
import sys, json, time, numpy as np, onnxruntime as ort
from tokenizers import Tokenizer
from common import *
from model import outcome, gold
d = sys.argv[1]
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
for name, path in (("test 1", "pc/test_pc.json"), ("test 2", "pc2/test_pc2.json")):
    te = json.load(open(H + "/ref/research/crab-bot/" + path)); ok = acted = sure = sok = 0; lat = []
    for x in te:
        C = x["computers"]; t = time.perf_counter(); sp = link(x["reply"], C)
        intent, conf = best(run(ASKS["computers"], mark(x["reply"], sp)), "intent")
        ps = [best(run(f"target {describe(c)}", mark(x["reply"], sp, i)), "pc") for i, c in enumerate(C)]
        lat.append((time.perf_counter() - t) * 1000)
        if intent in ("choice", "all"): conf = min([conf] + [p[1] for p in ps])
        got = outcome(intent, [p[0] for p in ps], C, ambiguous(sp))
        ok += got == gold(x)
        if conf >= .9: sure += 1; sok += got == gold(x); acted += got[0] == "choice" and got != gold(x)
    print(f"{name}: outcome {ok}/{len(te)} = {ok/len(te):.1%}; sure(>=0.9) {sure}, right {sok}, acted on a wrong choice {acted}; p50 {np.percentile(lat,50):.0f} ms p95 {np.percentile(lat,95):.0f} ms")
