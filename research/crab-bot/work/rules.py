import re
from exemplars import ALL
def t(x): return " "+re.sub(r"[^a-z0-9' ]+"," ",x.lower()).strip()+" "
def has(s,*p): return any(re.search(r,s) for r in p)
def shared(raw,s):
    if raw.strip().endswith("?") or has(s,r"^ (what|why|how|which|can you|does|is it|will|wait what)\b"): return "question"
    if has(s,r"you (choose|pick|decide)",r"up to you",r"\bidk\b",r"don'?t (know|care|mind)",r"no idea",r"not sure",r"whatever",r"surprise me",r"no preference",r"(doesn'?t|does not) matter"): return "delegate"
    return None
W = {
 "use":{"code":r"\b(cod(e|ing)|program|bug|rust|python|javascript|function|debug|dev)","writing":r"\b(writ|email|summar|translat|essay|grammar|draft|blog|notes|proofread|edit)","reasoning":r"\b(math|logic|proof|analy|reason|physics|calculat|problem)","run_job":r"\b(run|build|compile|test|train|benchmark|cargo|npm|script|server)","chat":r"\b(chat|talk|question|general|ask|random|stuff|company)"},
 "priority":{"fast":r"\b(fast|quick|speed|snappy|instant|latency|asap|hurry)","quality":r"\b(quality|best|accura|good|right|smart|careful|correct|take your time)","balanced":r"\b(balance|both|middle|between|mix|reasonabl)"},
 "download":{"smaller":r"\b(smaller|too big|lighter|less than|under \d|max \d|only .*(gb|gig)|half)","no":r"\b(no|nope|don'?t|not now|cancel|stop|rather not|later|hold)\b","yes":r"\b(yes|yeah|yep|sure|ok|okay|fine|go ahead|do it|go for|sounds good|alright)\b"},
}
DEV = {"Gaming PC":r"(gaming|desktop|tower|gpu|rig|\bpc\b)","MacBook":r"(mac\b|macbook|apple)","This computer":r"(this (one|computer|laptop|machine|pc)|\bhere\b|local|windows|my laptop)"}
NEG = r"\b(not|no|don'?t|without|except|but|leave|skip|avoid|exclude|never|nothing|isn'?t|can'?t)\b"
def computers(raw,s):
    inc,exc=set(),set()
    for clause in re.split(r"[,.;]| but | and | though | because | however |actually",raw.lower()):
        c=t(clause); neg=has(c,NEG,r"\b(busy|off|broken|dead|dying|hot|loud|screaming)\b")
        for d,p in DEV.items():
            if has(c,p): (exc if neg else inc).add(d)
    if inc or exc:
        allowed = (inc or set(ALL)) - exc
        if has(s,r"\b(all|every|everything)\b") : allowed=set(ALL)-exc
        return sorted(allowed) if allowed else "clarify"
    if has(s,r"\b(all|every|everything|any)\b",r"\bgo wild\b"): return ALL
    return None
def predict(q,raw):
    s=t(raw)
    if q=="computers":
        r=computers(raw,s)
        if r is not None and not raw.strip().endswith("?"): return r
        return shared(raw,s) or "clarify"
    sh=shared(raw,s)
    if sh: return sh
    hits=[k for k,p in W[q].items() if has(s,p)]
    if q=="download" and hits: return hits[0]
    if q=="priority" and {"fast","quality"}<=set(hits): return "balanced" if "balanced" in hits else "clarify"
    return hits[0] if len(hits)==1 else "clarify"
