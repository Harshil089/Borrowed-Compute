# Finds which computers each phrase of a reply means, from what the app knows about them
# (name, maker, laptop or desktop, Mac or Windows, graphics card, which is this one).
import re

def norm(s): return re.sub(r"['’]s\b", "s", s.lower().replace("’", "'"))
def words(s): return [(m.group(), m.start(), m.end()) for m in re.finditer(r"[a-z0-9\u00c0-\uffff]+", norm(s))]

def dist(a, b):
    """Edit distance with swapped neighbours counting once."""
    if abs(len(a) - len(b)) > 2: return 3
    d = [[i + j if not i * j else 0 for j in range(len(b) + 1)] for i in range(len(a) + 1)]
    for i in range(1, len(a) + 1):
        for j in range(1, len(b) + 1):
            d[i][j] = min(d[i-1][j] + 1, d[i][j-1] + 1, d[i-1][j-1] + (a[i-1] != b[j-1]))
            if i > 1 and j > 1 and a[i-1] == b[j-2] and a[i-2] == b[j-1]:
                d[i][j] = min(d[i][j], d[i-2][j-2] + 1)
    return d[-1][-1]

def near(w, t):
    if w == t: return True
    if any(c.isdigit() for c in w + t) or len(t) < 4 or w[:1] != t[:1] and len(t) < 6: return False
    return dist(w, t) <= (2 if len(t) >= 8 else 1)

# Words people use in passing, never read as the start of a name.
COMMON = {"work", "home", "game", "play", "main", "some", "that", "this", "only", "just", "make", "desk", "down", "back", "free", "fine", "good", "over", "side", "every", "other", "with", "them", "room", "down"}
# A misspelled name never takes these in: "no reception-pc" is not a typo of reception-pc.
JOINERS = {"no", "not", "n", "and", "or", "but", "except", "use", "only", "yes", "skip", "a", "the", "on", "is", "my"}

KIND = {"laptop": "laptop", "laptops": "laptop", "notebook": "laptop", "lappy": "laptop", "desktop": "desktop", "desktops": "desktop", "tower": "desktop"}
OS = {"mac": "mac", "macs": "mac", "macbook": "mac", "macbooks": "mac", "apple": "mac", "imac": "mac", "windows": "windows", "win": "windows"}
GPU = {"gpu", "gpus", "graphics"}
PLURAL = {"laptops", "desktops", "macs", "macbooks", "pcs", "computers", "machines", "ones", "boxes"}
NOUN = {"one", "ones", "computer", "computers", "machine", "machines", "pc", "pcs", "box", "boxes", "rig", "thing", "card"}
# Words that are part of many names and say nothing on their own.
STOP = {"the", "a", "my", "s", "of", "in", "on", "to", "and", "or", "pc", "not", "use", "no", "one", "this", "that", "it", "is"}

def is_(c, key, v):
    if key == "kind": return c["kind"] == v
    if key == "os": return c["os"] == v
    if key == "gpu": return c["gpu"]
    if key == "maker": return c["maker"].lower().split()[0] == v
    return c["this"]

def link(reply, comps):
    """Spans of the reply that mean computers: (start, end, set of indexes, plural, exact)."""
    ws = words(reply); toks = [w for w, _, _ in ws]; n = len(toks)
    names = [[w for w, _, _ in words(c["name"])] for c in comps]
    taken = [False] * n; spans = []
    # Whole names first, longest first, so "studio 2" is not read as "studio".
    for i in sorted(range(len(comps)), key=lambda i: -len("".join(names[i]))):
        t = "".join(names[i])
        for length in range(min(len(names[i]) + 1, n), 0, -1):
            for a in range(n - length + 1):
                if any(taken[a:a+length]): continue
                w = "".join(toks[a:a+length])
                others = ["".join(x) for j, x in enumerate(names) if j != i]
                if w == t or (not any(x in JOINERS and x not in names[i] for x in toks[a:a+length]) and near(w, t) and w not in others and not any(dist(w, o) <= dist(w, t) for o in others) and w not in OS and w not in KIND):
                    spans.append((a, a+length-1, {i}, False, True)); taken[a:a+length] = [True] * length
    # Parts of names: a word only some names have.
    a = 0
    while a < n:
        w = toks[a]; found = None
        if not taken[a] and w not in STOP and w not in KIND and w not in OS and w not in NOUN and len(w) > 1:
            found = {i for i, ts in enumerate(names) for t in ts if t not in STOP and t not in KIND and t not in OS and t not in NOUN and (near(w, t) or len(w) >= 3 and len(t) > len(w) and t.startswith(w) and (any(c.isdigit() for c in t) or len(w) >= 4 and w not in COMMON))}
        # "happy new year" is not the computer called new-tower.
        if found and w in ("new", "old", "big", "main") and not (a and toks[a-1] in ("the", "my", "that") or a + 1 < n and toks[a+1] in NOUN):
            found = None
        if found:
            spans.append((a, a, found, False, False)); taken[a] = True
        a += 1
    # Descriptions: a run of words such as "the windows laptop" narrows to what fits all.
    def desc(a):
        w = toks[a]
        for table, key in ((KIND, "kind"), (OS, "os")):
            for k, v in table.items():
                if w == k or len(k) >= 5 and near(w, k): return key, v
        if w in GPU: return "gpu", True
        if any(c["maker"].lower().split()[0] == w or len(w) > 3 and near(w, c["maker"].lower().split()[0]) for c in comps if c["maker"] != "custom build") and w not in OS: return "maker", next(c["maker"].lower().split()[0] for c in comps if near(w, c["maker"].lower().split()[0]))
        if w in ("this", "here", "local", "locally", "current") or w in ("thi", "tihs", "thsi", "htis"): return "this", True
        return None
    a = 0
    while a < n:
        d = None if taken[a] else desc(a)
        if not d:
            a += 1; continue
        b = a; ds = [d]
        while b + 1 < n and not taken[b+1]:
            e = desc(b+1)
            if e: ds.append(e)
            elif not (toks[b+1] in NOUN or toks[b+1] in ("with", "the", "a")): break
            b += 1
        while toks[b] in ("with", "the", "a"): b -= 1
        # "this is", "this time" and the like point at no computer.
        if ds == [("this", True)] and toks[a] == "this" and b == a and a + 1 < n and toks[a+1] not in ("and", "or", "only", "too", "as", "but", "pls", "please", "plus"):
            a += 1; continue
        # "for this one, ..." means this question, not this computer.
        if a and toks[a-1] == "for" and toks[a] == "this" and norm(reply)[ws[b][2]:ws[b][2]+1] == ",":
            a = b + 1; continue
        got = {i for i, c in enumerate(comps) if all(is_(c, k, v) for k, v in ds)}
        if ds[0] == ("this", True): got = {i for i, c in enumerate(comps) if c["this"]}
        plural = any(t in PLURAL for t in toks[a:b+1])
        if got: spans.append((a, b, got, plural, False)); taken[a:b+1] = [True] * (b - a + 1)
        a = b + 1
    # "the others", "the rest": everything not otherwise spoken of.
    named = set().union(*[s[2] for s in spans]) if spans else set()
    for a in range(n):
        if not taken[a] and (toks[a] in ("others", "rest", "other", "else", "remaining")):
            left = set(range(len(comps))) - named
            if not named: left = {i for i, c in enumerate(comps) if not c["this"]}
            if left: spans.append((a, a, left, True, False)); taken[a] = True
    spans.sort()
    return [(ws[a][1], ws[b][2], g, p, x) for a, b, g, p, x in spans]

def ambiguous(spans):
    """A singular phrase that fits several computers, none of which is named elsewhere."""
    sure = set().union(*[g for _, _, g, _, _ in spans if len(g) == 1] or [set()])
    return any(len(g) > 1 and not p and not g & sure for _, _, g, p, _ in spans)

def mark(reply, spans, target=None):
    """The reply with each phrase replaced by who it means, from `target`'s point of view."""
    s = norm(reply); out = ""; at = 0
    for a, b, g, p, _ in spans:
        w = "computer" if target is None else ("target" if target in g else "other")
        out += s[at:a] + w + ("s" if p else ""); at = b
    return out + s[at:]

def describe(c):
    return f'{c["kind"]} {c["os"]}' + (" gpu" if c["gpu"] else "") + (" this computer" if c["this"] else "")

def combine(labels, intent):
    """The computers to use, from what was said about each."""
    yes = [i for i, l in enumerate(labels) if l == "allowed"]
    return yes if yes and intent != "all" else [i for i, l in enumerate(labels) if l != "excluded"]
