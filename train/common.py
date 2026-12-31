import os, sys, json
H = os.path.expanduser("~/crab")
sys.path.insert(0, H + "/ref")
from linker import link, mark, ambiguous, describe
ASKS = {"": "What can I help with?", "use": "What do you want the model to do?", "priority": "Should answers come quickly, or be as good as possible?", "computers": "Which computers may I use?", "confirm": "Shall I apply this?"}
HEADS = {"topic": ["need", "setup", "why", "models", "run", "about", "greet", "thanks", "reset", "off_topic"],
         "use": ["chat", "code", "writing", "reasoning", "docs", "any", "none"],
         "priority": ["fast", "quality", "balanced", "many", "any", "none"],
         "confirm": ["yes", "no", "none"], "size": ["smaller", "bigger", "none"],
         "intent": ["choice", "all", "delegate", "question", "off_topic", "clarify"],
         "pc": ["allowed", "excluded", "not_mentioned"]}
LABELS = [f"{h}:{l}" for h, v in HEADS.items() for l in v]
UNDERSTAND = ["topic", "use", "priority", "confirm", "size"]
def lines(path):
    out = []
    for l in open(path):
        l = l.strip()
        if not l: continue
        try: r = json.loads(l)
        except Exception: continue
        if not isinstance(r.get("text"), str) or r.get("asked") not in ASKS: continue
        if any(r.get(h) not in HEADS[h] for h in UNDERSTAND): continue
        out.append(r)
    return out
