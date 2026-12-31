# One encoder for every question. Forms of the computers question:
#   C (linked): code replaces each phrase that means a computer, the model judges the sentence.
#   A (plain): the model reads names and descriptions itself.
import json, random
from linker import *
Q = {"use":"What do you want the model to do?","priority":"Should answers come quickly, or be as good as possible?","download":"This needs a 5 GB download on each computer. OK?"}
ASK = "Which computers may I use?"
INTENTS = ["choice","all","delegate","question","off_topic","clarify"]
POL = ["allowed","excluded","not_mentioned"]
OLD = {"use":["chat","code","writing","reasoning","run_job"],"priority":["fast","quality","balanced"],"download":["yes","no","smaller"]}
SHARED = ["delegate","question","off_topic","clarify"]
LABELS = [f"{q}:{l}" for q,v in OLD.items() for l in v+SHARED] + [f"intent:{l}" for l in INTENTS] + [f"pc:{l}" for l in POL]
VALID = {h:[i for i,l in enumerate(LABELS) if l.startswith(h+":")] for h in ["use","priority","download","intent","pc"]}

def plain(c): return f'{c["name"]}, {c["maker"]} {describe(c)}'
def intent_pair(form, reply, comps, spans):
    return (ASK, mark(reply, spans) if form == "C" else reply)
def pc_pair(form, reply, comps, spans, i):
    if form == "C": return (f"target {describe(comps[i])}", mark(reply, spans, i))
    others = "; ".join(plain(c) for j, c in enumerate(comps) if j != i)
    return (f"target: {plain(comps[i])}. others: {others}", reply)

def outcome(intent, labels, comps, amb):
    """What the app would do: the intent, and for a choice the names to use."""
    if amb: intent = "clarify"
    if intent not in ("choice","all"): return intent, []
    if intent == "choice" and all(l == "not_mentioned" for l in labels): return "clarify", []
    use = combine(labels, intent)
    return ("choice", sorted(comps[i]["name"] for i in use)) if use else ("clarify", [])

def gold(x):
    return (x["intent"], []) if x["intent"] not in ("choice","all") else ("choice", sorted(x["use"]))
