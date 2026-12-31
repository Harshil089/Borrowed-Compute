import json, time, random, collections, resource, sys
from run import *
model, tokdir = sys.argv[1], "ft_D"
lg = onnx(model, tokdir)
train = json.load(open("train_pc.json"))
seen = {c["name"].lower() for x in train for c in x["computers"]}
def score(items, tag):
    R = []; lat = []
    for x in items:
        t = time.perf_counter(); o, labs, conf = computers(lg, x); lat.append((time.perf_counter() - t) * 1000)
        R.append({**x, "got": o, "labs": labs, "conf": conf, "ok": o == gold(x), "acted_wrong": o[0] == "choice" and o != gold(x)})
    lat.sort()
    def f(rs): return f"{sum(r['ok'] for r in rs)}/{len(rs)}"
    print(f"== {tag}: outcome {f(R)}, acted on a wrong choice {sum(r['acted_wrong'] for r in R)}, p50 {lat[len(lat)//2]:.1f} ms p95 {lat[int(len(lat)*.95)]:.1f} ms")
    return R, f
if __name__ == "__main__":
    te = json.load(open("test_pc.json")); R, f = score(te, "test, any names")
    unseen = [r for r in R if not any(c["name"].lower() in seen for c in r["computers"])]
    print("no name seen in training:", f(unseen))
    pc = [(r["labs"][c], r["labels"][c]) for r in R if r["intent"] == "choice" for c in r["labels"]]
    print("per computer:", sum(a == b for a, b in pc), "/", len(pc))
    for l in POL: print("  gold", l, sum(a == b == l for a, b in pc), "/", sum(b == l for a, b in pc))
    print("by category:", {k: f([r for r in R if r["category"] == k]) for k in sorted({r["category"] for r in R})})
    print("by computers:", {n: f([r for r in R if len(r["computers"]) == n]) for n in range(2, 7)})
    print("by gold intent:", {k: f([r for r in R if r["intent"] == k]) for k in INTENTS})
    json.dump(R, open("res_test.json", "w"))
    rng = random.Random(0); its = json.load(open("train_pc.json")); rng.shuffle(its); D, _ = score(its[:800], "dev (held-out generated)")
    for t in (0, .7, .9, .95, .99):
        for tag, rs in (("dev", D), ("test", R)):
            k = [r for r in rs if r["conf"] >= t]
            print(f"conf>={t} {tag}: answered {len(k)}/{len(rs)} right {sum(r['ok'] for r in k)} acted wrong {sum(r['acted_wrong'] for r in k)}")
    # The first test's 60 computers replies, with their three names.
    three = [{"name":"Gaming PC","maker":"custom build","kind":"desktop","os":"windows","gpu":True,"this":False},{"name":"MacBook","maker":"Apple","kind":"laptop","os":"mac","gpu":False,"this":False},{"name":"This computer","maker":"Dell","kind":"laptop","os":"windows","gpu":False,"this":True}]
    old = [x for x in json.load(open("../test.json")) if x["q"] == "computers"]
    old = [{"reply": x["text"], "computers": three, "intent": "choice" if isinstance(x["gold"], list) else x["gold"], "use": x["gold"] if isinstance(x["gold"], list) else []} for x in old]
    for x in old:
        if x["intent"] == "choice" and len(x["use"]) == 3: x["use"] = sorted(x["use"])
    O, f = score(old, "first test's computers replies"); json.dump(O, open("res_old.json", "w"))
    import baseline
    print("code alone, no model:", sum(baseline.predict(x) == gold(x) for x in te), "/", len(te))
