# Inputs with the Python int8 results, for checking a port.
import json
from run import *
from others import one, T
lg = onnx("crab_int8.onnx", "ft_D", threads=1)
text = []
for q in Q:
    for x in [t for t in T if t["q"] == q][::7][:7]:
        label, conf = one(q, x["text"]); text.append({"head": q, "question": Q[q], "text": x["text"], "label": label, "confidence": round(conf, 4)})
def case(reply, C):
    s = link(reply, C); passes = [intent_pair("C", reply, C, s)] + [pc_pair("C", reply, C, s, i) for i in range(len(C))]
    l = lg(passes); o, labs, conf = computers(lg, {"reply": reply, "computers": C})
    out = []
    for k, (a, b) in enumerate(passes):
        head = "intent" if k == 0 else "pc"; p = probs(l[k][VALID[head]]); i = int(p.argmax())
        out.append({"head": head, "text_a": a, "text_b": b, "label": LABELS[VALID[head][i]].split(":")[1], "confidence": round(float(p[i]), 4)})
    return {"reply": reply, "computers": C, "spans": [{"start_char": a, "end_char": b, "computers": sorted(g), "plural": p} for a, b, g, p, _ in s], "ambiguous": ambiguous(s), "passes": out, "outcome": {"intent": o[0], "use": o[1]}, "confidence": round(conf, 4)}
def c(name, maker, kind, os, gpu=False, this=False): return dict(name=name, maker=maker, kind=kind, os=os, gpu=gpu, this=this)
A = [c("Priya's XPS", "Dell", "laptop", "windows", True, True), c("studio", "Apple", "desktop", "mac"), c("studio-2", "Apple", "desktop", "mac")]
B = [c("reception-pc", "Dell", "desktop", "windows", False, True), c("Mei's MacBook Air", "Apple", "laptop", "mac"), c("Mei-Tower", "custom build", "desktop", "windows", True)]
replies = ["only studio 2", "not the studio", "the dell and studoi pls", "everything except this one", "the macs, not the rest", "use the windows laptop", "priyas only", "you pick", "which is faster?", "all of them"]
more = ["no reception-pc", "Mei-Tower only", "the laptop", "not this one", "the one with the graphics card", "both desktops", "reception-pc n mei-tower", "dnot use mei tower", "the mac is busy, use the rest", "for this one, the mac"]
json.dump({"text_questions": text, "computers": [case(r, A) for r in replies] + [case(r, B) for r in more]}, open("parity.json", "w"), indent=1)

# The linker alone, on awkward inputs.
L = ["only studio 2", "not the studio", "studio-2 no", "the dell and studoi pls", "everything except this one", "for this one, the mac", "this is for work, use the gpu one", "priya's only", "the others", "no reception-pc", "reception-pc no", "mei tower only", "the msi laptop", "skip the windows box", "happy new year", "new tower only", "evrything xcept gaming pc", "both macs", "use the laptop", "the pc", "mac n pc pls", "the graphics card one", "except the other two", "studio and studio-2"]
out = json.load(open("parity.json")); out["linker"] = []
for C in (A, B):
    for r in L:
        s = link(r, C)
        out["linker"].append({"reply": r, "computers": C, "normalized": norm(r), "spans": [{"start_char": a, "end_char": b, "computers": sorted(g), "plural": p} for a, b, g, p, _ in s], "ambiguous": ambiguous(s), "intent_text": mark(r, s), "pc_texts": [mark(r, s, i) for i in range(len(C))]})
json.dump(out, open("parity.json", "w"), indent=1)
