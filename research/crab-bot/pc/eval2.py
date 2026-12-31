import json
from eval import *
import eval as E
E.seen |= {c["name"].lower() for x in json.load(open("train_short.json")) for c in x["computers"]}
for tag, path in (("SECOND test (fresh)", "../pc2/test_pc2.json"),):
    te = json.load(open(path)); R, f = score(te, tag)
    unseen = [r for r in R if not any(c["name"].lower() in E.seen for c in r["computers"])]
    print("no name seen in training:", f(unseen))
    pc = [(r["labs"][c], r["labels"][c]) for r in R if r["intent"] == "choice" for c in r["labels"]]
    print("per computer:", sum(a == b for a, b in pc), "/", len(pc))
    print("by category:", {k: f([r for r in R if r["category"] == k]) for k in sorted({r["category"] for r in R})})
    print("short (<=6 words):", f([r for r in R if len(r["reply"].split()) <= 6]), "longer:", f([r for r in R if len(r["reply"].split()) > 6]))
    for t in (.9, .95):
        k = [r for r in R if r["conf"] >= t]; print(f"conf>={t}: answered {len(k)}/{len(R)} right {sum(r['ok'] for r in k)} acted wrong {sum(r['acted_wrong'] for r in k)}")
    import baseline
    print("code alone:", sum(baseline.predict(x) == gold(x) for x in te), "/", len(te))
    json.dump(R, open("res_test2.json", "w"))
