import json, random, time, sys, gzip, torch
torch.set_num_threads(4)
from common import *
from transformers import AutoTokenizer, AutoModelForSequenceClassification, get_linear_schedule_with_warmup
epochs, lr, out = int(sys.argv[1]), float(sys.argv[2]), sys.argv[3]
start = sys.argv[4] if len(sys.argv) > 4 else None
rng = random.Random(0); random.seed(0); torch.manual_seed(0)
LI = {l: i for i, l in enumerate(LABELS)}
def urow(r):  # (first, second, {head: label}) ; a head left out is not learned from this row
    return (ASKS[r["asked"]], r["text"], {h: r[h] for h in UNDERSTAND if r.get(h) is not None})
gen = lines(H + "/data/gen.jsonl"); rng.shuffle(gen)
hand = lines(H + "/data/a.jsonl") + lines(H + "/data/b.jsonl"); rng.shuffle(hand)
dev, hand = hand[:300], hand[300:]
seen = {r["text"].lower() for r in dev}
hand += [r for r in lines(H + "/data/c.jsonl") if r["text"].lower() not in seen] if start else []
rows = [urow(r) for r in gen[:10000 if start else 18000]] + [urow(r) for r in hand] * 5
# The first research set: only the heads it says something about.
W = H + "/ref/research/crab-bot"
for x in json.load(open(W + "/work/train.json")):
    q, l = x["q"], x["label"]
    if q == "computers": continue
    t = {}
    if q in ("use", "priority"):
        key = q
        if l == "run_job": t = {"topic": "run", "use": "none"}
        elif l == "off_topic": t = {"topic": "off_topic", "use": "none", "priority": "none"}
        elif l == "question": t = {"use": "none", "priority": "none"}
        elif l == "clarify": t = {key: "none"}
        elif l == "delegate": t = {key: "any"}
        else: t = {"topic": "need", key: l}
    else:
        if l in ("yes", "no"): t = {"topic": "need", "confirm": l, "size": "none"}
        elif l == "smaller": t = {"topic": "need", "size": "smaller"}
        else: continue
        key = "confirm"
    rows.append((ASKS[key], x["text"], t))
# The computers question, as before, with other facts said around some of the replies.
items = json.load(gzip.open(W + "/pc/train_pc.json.gz")); rng.shuffle(items)
pcdev, items = items[:400], items[400:]
short = json.load(gzip.open(W + "/pc/train_short.json.gz"))
extra = [r["text"] for r in gen if r["topic"] == "need" and (r["use"] != "none" or r["priority"] != "none") and len(r["text"]) < 60]
def around(x):
    if rng.random() > .25: return x
    e = rng.choice(extra); s = x["reply"]
    s = rng.choice([f"{e}, {s}", f"{s}. {e}", f"{s} and {e}", f"hermit {s}", f"{s} hermit", f"{e}. {s}"])
    return {**x, "reply": s[:200]}
pcs, ints = [], []
for x in items:
    x = around(x); s = link(x["reply"], x["computers"])
    if not (x["intent"] == "clarify" and ambiguous(s)): ints.append((ASKS["computers"], mark(x["reply"], s), {"intent": x["intent"]}))
    if x["intent"] == "choice":
        for i, c in enumerate(x["computers"]):
            pcs.append((f"target {describe(c)}", mark(x["reply"], s, i), {"pc": x["labels"][c["name"]]}))
sh = []
for x in short:
    x = around(x); s = link(x["reply"], x["computers"])
    for i, c in enumerate(x["computers"]):
        sh.append((f"target {describe(c)}", mark(x["reply"], s, i), {"pc": x["labels"][c["name"]]}))
def shares(v, key, labels, n):
    got = []
    for l in labels:
        r = sorted({(a, b, tuple(t.items())) for a, b, t in v if t[key] == l}); rng.shuffle(r); got += [(a, b, dict(t)) for a, b, t in r[:n]]
    return got
rows += shares(pcs, "pc", HEADS["pc"], 6000 if start else 4500) + shares(sh, "pc", HEADS["pc"], 3000 if start else 2000) + shares(ints, "intent", HEADS["intent"], 1500 if start else 1100)
print("rows", len(rows), "hand", len(hand), "dev", len(dev), flush=True)
repo = "BAAI/bge-small-en-v1.5"
tok = AutoTokenizer.from_pretrained(repo)
m = AutoModelForSequenceClassification.from_pretrained(start or repo, num_labels=len(LABELS)).float()
cols = {h: [LI[f"{h}:{l}"] for l in v] for h, v in HEADS.items()}
def logits(b): return m(**tok([r[0] for r in b], [r[1] for r in b], return_tensors="pt", padding=True, truncation=True, max_length=96)).logits
def loss_of(b):
    lg = logits(b); total = 0; n = 0
    for h, col in cols.items():
        at = [k for k, r in enumerate(b) if h in r[2]]
        if not at: continue
        gold = torch.tensor([HEADS[h].index(b[k][2][h]) for k in at])
        total = total + torch.nn.functional.cross_entropy(lg[at][:, col], gold, reduction="sum"); n += len(at)
    return total / len(b)
def ev():
    m.eval(); ok = {h: 0 for h in UNDERSTAND}
    with torch.no_grad():
        for i in range(0, len(dev), 32):
            b = dev[i:i+32]; lg = logits([urow(r) for r in b])
            for h in UNDERSTAND:
                p = lg[:, cols[h]].argmax(1).tolist(); ok[h] += sum(HEADS[h][j] == r[h] for j, r in zip(p, b))
        good = 0
        for x in pcdev:
            s = link(x["reply"], x["computers"])
            if x["intent"] != "choice": continue
            lg = logits([(f"target {describe(c)}", mark(x["reply"], s, i)) for i, c in enumerate(x["computers"])])
            good += [HEADS["pc"][j] for j in lg[:, cols["pc"]].argmax(1).tolist()] == [x["labels"][c["name"]] for c in x["computers"]]
    m.train(); return {h: round(v / len(dev), 3) for h, v in ok.items()} | {"pc_all": round(good / sum(x["intent"] == "choice" for x in pcdev), 3)}
opt = torch.optim.AdamW(m.parameters(), lr=lr, weight_decay=0.01)
steps = epochs * ((len(rows) + 31) // 32); sch = get_linear_schedule_with_warmup(opt, steps // 10, steps)
m.train(); t0 = time.time()
for e in range(epochs):
    rng.shuffle(rows)
    rows.sort(key=lambda r: (len(r[0]) + len(r[1])) // 24 + rng.random())
    batches = [rows[i:i+32] for i in range(0, len(rows), 32)]; rng.shuffle(batches); total = 0
    for k, b in enumerate(batches):
        loss = loss_of(b); loss.backward(); torch.nn.utils.clip_grad_norm_(m.parameters(), 1); opt.step(); sch.step(); opt.zero_grad(); total += loss.item()
        if k % 200 == 199: print("e", e, k, total / (k + 1), int(time.time() - t0), flush=True)
    print("epoch", e, total / len(batches), ev(), int(time.time() - t0), flush=True)
    m.save_pretrained(out); tok.save_pretrained(out)
json.dump({"labels": LABELS, "questions": ASKS}, open(out + "/labels.json", "w"))
