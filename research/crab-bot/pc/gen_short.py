# Short replies ("no X", "X n Y"), which the first training set barely had.
import json, random
from linker import link, norm
rng = random.Random(7)
base = json.load(open("train_pc.json"))
ONE = {"yes": ["{a}", "{a} only", "only {a}", "just {a}", "{a} pls", "use {a}", "{a} please", "{a} is fine", "{a} yes", "go with {a}", "{a} will do", "{a} for this"],
       "no": ["no {a}", "not {a}", "{a} no", "skip {a}", "leave {a}", "without {a}", "dont use {a}", "do not use {a}", "not on {a}", "{a} off", "no {a} pls", "{a} is busy", "{a} is rendering", "gaming on {a}", "{a} is off", "{a} cant", "keep {a} out of it"],
       "but": ["all but {a}", "except {a}", "everything but {a}", "everything except {a}", "anything but {a}", "all except {a}", "every one save {a}", "any but {a}", "all but not {a}", "use the others, not {a}", "{a} stays out, rest fine"]}
TWO = {"yy": ["{a} {b}", "{a}, {b}", "{a} and {b}", "{a} n {b}", "{a} + {b}", "{a} & {b}", "{a} and {b} only", "only {a} and {b}", "use {a} and {b}", "{a} or {b}"],
       "nn": ["no {a} or {b}", "not {a} and not {b}", "neither {a} nor {b}", "skip {a} and {b}"],
       "bb": ["all but {a} and {b}", "except {a} and {b}", "everything but {a}, {b}"],
       "ny": ["no {a}, {b} yes", "not {a}, use {b}", "{b} not {a}", "{a} no {b} yes"]}
def refs(C, i):
    c = C[i]; out = [c["name"]] * 6
    mk = c["maker"].split()[0].lower()
    for key, word in (("kind", c["kind"]), ("os", "mac" if c["os"] == "mac" else "windows one")):
        if sum(x[key] == c[key] for x in C) == 1: out.append("the " + word)
    if c["maker"] != "custom build" and mk != "apple" and sum(x["maker"] == c["maker"] for x in C) == 1: out.append("the " + mk)
    if c["this"]: out += ["this one", "this pc", "this computer"]
    return out
def noisy(s):
    if rng.random() < 0.15:
        ws = s.split(); k = rng.randrange(len(ws)); w = ws[k]
        if len(w) > 3:
            j = rng.randrange(1, len(w) - 1); w = rng.choice([w[:j] + w[j+1:], w[:j] + w[j+1] + w[j] + w[j+2:], w[:j] + w[j] + w[j:]]); ws[k] = w
        s = " ".join(ws)
    return s.lower() if rng.random() < 0.7 else s
out = []
while len(out) < 7000:
    C = rng.choice(base)["computers"]; i, j = rng.sample(range(len(C)), 2)
    two = rng.random() < 0.3
    kind = rng.choice(list(TWO if two else ONE)); t = rng.choice((TWO if two else ONE)[kind])
    a, b = rng.choice(refs(C, i)), rng.choice(refs(C, j))
    named = {i: {"yes": "allowed", "no": "excluded", "but": "excluded", "yy": "allowed", "nn": "excluded", "bb": "excluded", "ny": "excluded"}[kind]}
    if two: named[j] = {"yy": "allowed", "nn": "excluded", "bb": "excluded", "ny": "allowed"}[kind]
    rest = "not_mentioned"
    if "only" in t or t.startswith("just "): rest = "excluded"
    if kind in ("but", "bb"): rest = "allowed"
    reply = noisy(t.format(a=a, b=b))
    labels = {c["name"]: named.get(k, rest) for k, c in enumerate(C)}
    use = [n for n, l in labels.items() if l == "allowed"] or [n for n, l in labels.items() if l != "excluded"]
    if not use: continue
    out.append({"computers": C, "reply": reply, "intent": "choice", "labels": labels, "use": sorted(use)})
json.dump(out, open("train_short.json", "w"))
