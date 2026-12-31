"""parity.py MODELDIR OLD_PARITY OUT TEST.jsonl : what Python says, for the Rust port to match."""
import sys, json, numpy as np, onnxruntime as ort
from tokenizers import Tokenizer
from common import *
from model import outcome
d, old, out, test = sys.argv[1:5]
tok = Tokenizer.from_file(d + "/tokenizer.json"); tok.enable_truncation(96); tok.no_padding()
o = ort.SessionOptions(); o.intra_op_num_threads = 2
s = ort.InferenceSession(d + "/model.onnx", o, providers=["CPUExecutionProvider"])
labels = json.load(open(d + "/labels.json"))["labels"]
def run(a, b):
    e = tok.encode(a, b)
    return s.run(None, {k: np.array([v], np.int64) for k, v in (("input_ids", e.ids), ("attention_mask", e.attention_mask), ("token_type_ids", e.type_ids))})[0][0]
def best(lg, head):
    ix = [i for i, l in enumerate(labels) if l.startswith(head + ":")]; p = np.exp(lg[ix] - lg[ix].max()); p /= p.sum(); k = int(p.argmax())
    return labels[ix[k]].split(":")[1], round(float(p[k]), 4)
def understood(asked, text):
    lg = run(ASKS[asked], text)
    return {"asked": asked, "text": text, **{h: dict(zip(("label", "confidence"), best(lg, h))) for h in UNDERSTAND}}
photo = [("", "how can i set it up"), ("", "I want your a model that will fit well for 2 machines of 24gb rams")]
rows = [(r["asked"], r["text"]) for r in lines(test)][::9]
was = json.load(open(old))
comps = []
for x in was["computers"]:
    C = x["computers"]; sp = link(x["reply"], C)
    intent, conf = best(run(ASKS["computers"], mark(x["reply"], sp)), "intent")
    ps = [best(run(f"target {describe(c)}", mark(x["reply"], sp, i)), "pc") for i, c in enumerate(C)]
    if intent in ("choice", "all"): conf = min([conf] + [p[1] for p in ps])
    got, names = outcome(intent, [p[0] for p in ps], C, ambiguous(sp))
    comps.append({"computers": C, "reply": x["reply"], "confidence": conf, "outcome": {"intent": got, "use": names} if got == "choice" else {"intent": got}})
json.dump({"understood": [understood(a, t) for a, t in photo + rows], "computers": comps, "linker": was["linker"]}, open(out, "w"), indent=1)
