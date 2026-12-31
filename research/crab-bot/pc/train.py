import sys, json, random, time, torch; torch.set_num_threads(4)
from model import *
from transformers import AutoTokenizer, AutoModelForSequenceClassification, get_linear_schedule_with_warmup
form, epochs, lr, out = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), sys.argv[4]
random.seed(0); torch.manual_seed(0); rng = random.Random(0)
items = json.load(open("train_pc.json")); rng.shuffle(items); dev, items = items[:800], items[800:]
rows = []; pcs = []; ints = []
for x in items:
    s = link(x["reply"], x["computers"])
    # Which of two laptops is meant cannot be seen once names are replaced; code says so instead.
    if not (x["intent"] == "clarify" and ambiguous(s)):
        ints.append(("intent", *intent_pair(form, x["reply"], x["computers"], s), "intent:" + x["intent"]))
    if x["intent"] == "choice":
        for i, c in enumerate(x["computers"]):
            pcs.append(("pc", *pc_pair(form, x["reply"], x["computers"], s, i), "pc:" + x["labels"][c["name"]]))
def sample(v, n):
    v = sorted(set(v)); rng.shuffle(v); return v[:n]
# The polarity head is asked about every computer; keep the three answers in even shares.
pcs = [r for l in POL for r in sample([r for r in pcs if r[3] == "pc:" + l], 6000)]
ints = [r for l in INTENTS for r in sample([r for r in ints if r[3] == "intent:" + l], 1500)]
old = [(x["q"], Q[x["q"]], x["text"], f'{x["q"]}:{x["label"]}') for x in json.load(open("../work/train.json")) if x["q"] != "computers"]
# The three other questions are few beside the computers ones, so they are seen twice.
short = []
for x in json.load(open("train_short.json")):
    s = link(x["reply"], x["computers"])
    for i, c in enumerate(x["computers"]):
        short.append(("pc", *pc_pair(form, x["reply"], x["computers"], s, i), "pc:" + x["labels"][c["name"]]))
short = [r for l in POL for r in sample([r for r in short if r[3] == "pc:" + l], 3000)]
rows = pcs + short + ints + old * 2
# Second pass: the three other questions again, over a sample of the computers rows.
odev = []
if len(sys.argv) > 5:
    rng.shuffle(old); odev, old = old[:200], old[200:]
    rows = rng.sample(pcs + short, 7000) + rng.sample(ints, 2500) + old * 6
L = {l: i for i, l in enumerate(LABELS)}
repo = sys.argv[5] if len(sys.argv) > 5 else "BAAI/bge-small-en-v1.5"
tok = AutoTokenizer.from_pretrained(repo)
m = AutoModelForSequenceClassification.from_pretrained(repo, num_labels=len(LABELS), ignore_mismatched_sizes=True).float()
MAXLEN = 96 if form == "C" else 192
def enc(a, b): return tok(a, b, return_tensors="pt", padding=True, truncation=True, max_length=MAXLEN)
def logits(pairs): return m(**enc([p[0] for p in pairs], [p[1] for p in pairs])).logits
def ev():
    m.eval(); ok = {0: 0, 1: 0}
    with torch.no_grad():
        for x in dev:
            C = x["computers"]; s = link(x["reply"], C)
            l = logits([intent_pair(form, x["reply"], C, s)] + [pc_pair(form, x["reply"], C, s, i) for i in range(len(C))])
            intent = LABELS[VALID["intent"][int(l[0][VALID["intent"]].argmax())]].split(":")[1]
            labs = [POL[int(r[VALID["pc"]].argmax())] for r in l[1:]]
            for amb in (0, 1): ok[amb] += outcome(intent, labs, C, amb and ambiguous(s)) == gold(x)
        o = sum(VALID[r[0]][int(logits([(r[1], r[2])])[0][VALID[r[0]]].argmax())] == L[r[3]] for r in odev)
        if odev: print("dev other questions", o, "/", len(odev), flush=True)
    m.train(); return ok[0] / len(dev), ok[1] / len(dev)
opt = torch.optim.AdamW(m.parameters(), lr=lr, weight_decay=0.01)
steps = epochs * ((len(rows) + 31) // 32); sch = get_linear_schedule_with_warmup(opt, steps // 10, steps)
print("rows", len(rows), len(pcs), len(ints), len(old), flush=True)
m.train(); t0 = time.time(); best = 0
for e in range(epochs):
    rng.shuffle(rows)
    # Batches of like length, so little time goes into padding.
    rows.sort(key=lambda r: (len(r[1]) + len(r[2])) // 24 + rng.random())
    batches = [rows[i:i+32] for i in range(0, len(rows), 32)]; rng.shuffle(batches); total = 0
    for b in batches:
        lg = logits([(r[1], r[2]) for r in b]); mask = torch.full_like(lg, -1e9)
        for k, r in enumerate(b): mask[k, VALID[r[0]]] = 0
        loss = torch.nn.functional.cross_entropy(lg + mask, torch.tensor([L[r[3]] for r in b]))
        loss.backward(); torch.nn.utils.clip_grad_norm_(m.parameters(), 1); opt.step(); sch.step(); opt.zero_grad(); total += loss.item()
    d = ev(); print("epoch", e, total / len(batches), "dev (plain, ambiguity rule)", d, time.time() - t0, flush=True)
    if len(sys.argv) > 5 or max(d) >= best: best = max(d); m.save_pretrained(out); tok.save_pretrained(out)
json.dump({"labels": LABELS, "questions": {**Q, "computers": ASK}, "form": form}, open(out + "/labels.json", "w"))
