# Code alone: the linker plus a negation word in the same clause. Says what the model adds.
import re
from model import *
NEG = r"\b(not|no|dont|don't|without|except|but|leave|skip|avoid|exclude|busy|off|minus|broken)\b"
def predict(x):
    C = x["computers"]; s = link(x["reply"], C); m = mark(x["reply"], s)
    labs = ["not_mentioned"] * len(C); flip = 0
    parts = re.split(r"[,.;]| but | and | though | because ", m); k = 0
    for p in parts:
        neg = re.search(NEG, p)
        for _ in re.findall(r"computers?", p):
            if k < len(s):
                for i in s[k][2]: labs[i] = "excluded" if neg else "allowed"
                k += 1
    if ambiguous(s): intent = "clarify"
    elif s: intent = "choice"
    elif m.strip().endswith("?"): intent = "question"
    elif re.search(r"\b(all|every|everything|any)\b", m): intent = "all"
    elif re.search(r"you (choose|pick|decide)|up to you|idk|dont (know|care)|whatever", m): intent = "delegate"
    else: intent = "clarify"
    return outcome(intent, labs, C, False)
