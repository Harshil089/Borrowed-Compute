"""Template training messages for Hermit's understanding heads; labels are right by construction."""
import json, random, os
R = random.Random(20270101)
def c(*a): return R.choice(a)
def maybe(p, s): return s if R.random() < p else ""

THING = ["model", "llm", "ai", "one", "assistant", "bot"]
USE = {
 "chat": ["chatting", "just chatting", "general questions", "everyday questions", "talking to it", "casual conversation", "asking random things", "a personal assistant", "brainstorming with it", "general stuff", "q and a", "daily use"],
 "code": ["coding", "writing code", "programming", "python scripts", "rust", "debugging", "fixing bugs", "code review", "my react app", "autocomplete for code", "sql queries", "unit tests", "refactoring", "leetcode help", "shell scripts", "game dev code", "embedded c"],
 "writing": ["writing", "writing emails", "blog posts", "my essays", "translation", "translating to hindi", "proofreading", "editing my drafts", "cover letters", "stories", "poetry", "marketing copy", "fixing my grammar", "rewording things", "social media captions", "my novel"],
 "reasoning": ["math", "maths problems", "logic puzzles", "analysing data", "analysis", "physics homework", "studying", "step by step reasoning", "planning and thinking things through", "solving hard problems", "statistics", "exam prep", "research thinking"],
 "docs": ["long documents", "reading pdfs", "summarising reports", "summarizing contracts", "research papers", "going through big files of text", "legal documents", "meeting transcripts", "my textbook chapters", "200 page manuals", "asking about my pdf", "long reports"],
}
USE_F = ["for {u}", "i want it for {u}", "mainly {u}", "{u}", "its for {u}", "i need help with {u}", "i do a lot of {u}", "to help me with {u}", "i'll be using it for {u}", "mostly {u}", "good at {u}", "something for {u}", "my work is {u}", "i want to do {u}", "use case is {u}", "purpose: {u}", "i need it for {u}", "need {u} help"]
USE_N = ["not for {o}, for {u}", "no {o}, just {u}", "forget {o}, i meant {u}", "actually {u} instead of {o}", "not {o}. {u}.", "i said {o} but really its {u}", "{u}, not {o}"]
PRI = {
 "fast": ["fast", "speed", "quick answers", "i want it fast", "speed matters most", "snappy replies", "low latency please", "i hate waiting", "answers should come instantly", "it has to respond quickly", "no lag", "speed over quality", "quick is better than perfect", "i dont need it perfect just quick", "something that replies right away", "i cant wait long for answers", "make it zippy", "faster one", "i care about speed", "quickness", "doesnt need to be smart just quick", "it shouldnt make me wait", "rapid responses", "tokens per second matters", "i am impatient"],
 "quality": ["best quality", "quality", "accuracy matters most", "i want the best answers", "smartest possible", "as good as it can be", "i dont mind waiting", "slow is fine if its right", "take your time but be correct", "quality over speed", "the most capable one", "it must be accurate", "i can wait for good answers", "speed is not important", "i dont care how slow", "correctness first", "the most intelligent", "no hallucinations, speed doesnt matter", "better answers", "i prefer it smart even if slow", "highest quality", "make it really good", "overnight is fine as long as its right", "i want it clever"],
 "balanced": ["balanced", "a balance of speed and quality", "something in between", "both matter", "fast but still good", "good but not too slow", "middle ground", "a mix of speed and accuracy", "reasonably quick and reasonably smart", "not the fastest not the best, in the middle", "both equally", "decent speed and decent answers", "bit of both"],
 "many": ["many requests at once", "lots of users at the same time", "my whole team will use it", "serve 10 people", "parallel requests", "batch processing thousands of items", "several people at once", "high throughput", "multiple conversations at the same time", "for the whole office", "running lots of jobs concurrently", "my classmates will all hit it together"],
}
PRI_F = ["{p}", "{p}", "and {p}", "{p} please", "i think {p}", "{p} for me", "priority is {p}", "what matters: {p}", "also {p}", "{p} tbh"]
PRI_N = [("fast", "speed isnt important, i want it accurate", "quality"), ("", "i dont care about speed, give me the best one", "quality"), ("", "it doesnt need to be smart, just snappy", "fast"), ("", "quality is not a concern, make it fast", "fast"), ("", "fast... no actually the best one", "quality"), ("", "i was going to say best but go quick", "fast"), ("", "not fast, good", "quality"), ("", "not the biggest, the quickest", "fast"), ("", "dont care if its slow as long as its right", "quality"), ("", "i dont want to wait, quality can be lower", "fast"), ("", "speed doesnt matter at all", "quality"), ("", "no need for top quality, need speed", "fast"), ("", "dont make it fast, make it correct", "quality"), ("", "neither one over the other, balance it", "balanced")]
ANY = ["you pick", "you decide", "idk", "not sure", "whatever you think", "anything is fine", "up to you", "no preference", "surprise me", "dealers choice", "i dont mind", "you choose", "whatever works", "no idea tbh", "you know better", "any", "doesnt matter", "as you wish", "u tell me"]

NOUNS = ["computers", "machines", "pcs", "laptops", "macs", "systems", "devices", "boxes", "windows pcs", "macbooks", "desktops"]
NUM = {1: ["one", "1", "a single", "only one"], 2: ["two", "2", "a couple of", "both my"], 3: ["three", "3"], 4: ["four", "4"], 5: ["five", "5"], 6: ["six", "6"]}
def hardware():
    n = R.choice([1, 2, 2, 2, 3, 3, 4, 5, 6]); g = R.choice([4, 8, 8, 16, 16, 24, 32, 36, 48, 64, 96, 128])
    noun = c(*NOUNS)
    if n == 1: noun = noun.rstrip("s") if noun != "boxes" else "box"
    num = c(*NUM[n]); ram = f"{g}{c('gb', ' gb', 'GB', ' gigs', 'g', ' GB')}"; word = c("ram", "rams", "memory", "RAM", "of ram", "unified memory")
    return c(f"i have {num} {noun} with {ram} {word}", f"{num} {noun} of {ram} {word}", f"{num} {noun}, {ram} each", f"my {noun} have {ram}", f"we got {num} {noun} {ram} each",
             f"i have {num} {noun}", f"there are {num} {noun} here", f"{ram} {word}", f"{num} x {ram}", f"on {num} {noun}", f"i own a {c('mac','windows pc','gaming pc','macbook','laptop')} with {ram}",
             f"a {c('rtx 4070','rtx 3060','4090','nvidia gpu','graphics card')} and {ram} {word}", f"no gpu, just {ram}", f"a mac and a windows pc", f"{num} {noun} on the same wifi")
ASKM = ["i want a {t}", "i need a {t}", "which {t} should i use", "suggest a {t}", "recommend me a {t}", "what {t} fits", "can you pick a {t}", "help me choose a {t}", "i want your {t} that will fit well", "find me a {t}", "looking for a {t}", "set me up with a {t}", "give me a {t}", "what can i run", "what is the best setup", "which one for me", "i want to run a {t} locally", "can my computers run a good {t}"]

TOPIC = {
 "setup": ["how can i set it up", "how do i set this up", "how do i start", "how to install on the other computer", "how do i pair my {d}", "how do i connect my {d}", "my {d} is not showing up", "it says not connected", "where do i enter the code", "how do i add another computer", "what do i do first", "setup steps?", "walk me through setup", "how to begin", "pairing not working", "how do i use this app", "how to link two computers", "the other pc cant be found", "do i need to install it on both", "how do i invite my friends computer", "where is the pairing code", "how do i turn on lending", "guide me", "how do i get started with this", "nothing happens when i press start, how do i fix", "how do i make the {d} join", "steps to connect", "can you help me set it up", "how to configure", "im new here what now", "device not found on network", "what are the next steps to get it working", "how does the download start", "how do i stop the server", "how do i use it from vscode", "how do i download the model"],
 "why": ["why", "why that one", "why this model", "why not a bigger one", "why do you suggest that", "explain your choice", "whats the reason", "why do i need two computers", "why is it so big", "how did you decide that", "why not the 14b", "why leave out my laptop", "but why", "why does it need 16gb", "can you explain why", "what makes that better", "on what basis", "reason for picking this?", "why would that be faster", "how come", "why the small one though", "why not use everything", "justify that", "why is it so slow", "why does it need a download"],
 "models": ["what models are there", "which models do you have", "list the models", "what is qwen", "whats the difference between 4b and 8b", "what does 8B mean", "is qwen3 good", "can it run llama", "do you support gemma", "what is a token", "how big is the 14b", "which is the smartest model", "what is quantization", "are these open source models", "can i use my own gguf", "can i paste a hugging face link", "is deepseek available", "how good is qwen compared to chatgpt", "what are layers", "what model am i using", "show me the options", "which models can do images", "whats a gguf file", "tell me about the models", "what does Q4 mean"],
 "run": ["i want to run my tests on the other computer", "where should i run this project", "build my project on the pc", "can you run my code on the mac", "where to run this", "i want to compile on the windows machine", "run my script somewhere else", "my build is slow, run it on the other one", "which computer should build this", "i need to test this on windows", "train my small ml model on the desktop", "run npm run dev on the other pc", "offload the build", "can i execute this repo remotely", "run the unit tests there", "i want to run a job", "pick a computer for my cargo build", "start my dev server on the other machine", "compile my app on the other laptop", "run this folder on my gaming pc"],
 "about": ["what can you do", "who are you", "what are you", "are you an ai", "is my data sent anywhere", "is this private", "does it work offline", "is it free", "how much does it cost", "do you store my chats", "what is sidle", "are you chatgpt", "do you need internet", "is it safe", "can my friend see my prompts", "who made you", "what is this app for", "help", "what can i ask you", "do you send my files to a server", "is there a subscription", "will you start things on your own", "can you pair computers for me", "do you run in the cloud", "are you running on my computer"],
 "greet": ["hi", "hello", "hey", "yo", "good morning", "good evening", "hiya", "hello there", "hey how are you", "sup", "namaste", "hi there", "heyy", "hola", "whats up", "morning", "helo", "hii", "greetings", "how are you doing"],
 "thanks": ["thanks", "thank you", "thx", "ty", "thanks a lot", "great thanks", "that was helpful", "cheers", "awesome thank you", "perfect, thanks", "bye", "see you", "appreciate it", "nice one thanks", "cool thanks bye", "thank you so much", "got it thanks", "ok bye"],
 "reset": ["start over", "reset", "forget that", "lets start again", "clear everything", "begin again", "scrap all of it", "forget what i said", "restart the chat", "new question", "from the beginning please", "undo all, start fresh", "wipe this conversation", "cancel everything and start again", "never mind all that, restart"],
 "off_topic": ["what is the weather today", "tell me a joke", "who won the match", "what should i eat", "my dog ate a sock", "i am bored", "what is the capital of france", "play some music", "set an alarm", "how to make pasta", "do you like movies", "what is 2+2", "recommend a phone", "my wifi bill is too high", "book me a flight", "i love you", "who is the president", "sing a song", "how tall is everest", "my boss is annoying", "asdfgh", "qwerty lol", "can you order pizza", "what time is it", "give me stock tips", "fix my car", "how do i lose weight", "translate hello to french", "write me a poem about rain", "solve 45*12", "write python code to sort a list"],
}
DEV = ["mac", "pc", "laptop", "desktop", "windows pc", "macbook", "other computer", "second machine"]
YES = ["yes", "yeah", "yep", "sure", "ok", "okay", "go ahead", "do it", "apply", "apply it", "sounds good", "looks good", "fine", "perfect", "yes please", "haan", "yup", "confirm", "lets do it", "correct", "that works", "please proceed", "k", "alright", "go for it", "y", "absolutely", "sure why not", "yes do that", "ok apply", "good, set it"]
NO = ["no", "nope", "nah", "no thanks", "dont", "stop", "cancel", "not now", "wait", "dont apply", "no dont do that", "not that", "i dont like it", "no way", "hold on", "leave it", "not yet", "n", "negative", "rather not", "no leave it as it is", "nahi", "that is not what i want", "nope dont change anything"]
SMALL = ["something smaller", "smaller model", "too big", "thats too much to download", "a lighter one", "can you pick a smaller one", "less gb please", "i dont have that much space", "tiny one", "reduce the size", "go smaller", "my internet is slow, smaller", "that download is huge", "need a smaller download", "lighter pls", "can it be under 5 gb", "not so heavy"]
BIG = ["bigger model", "something bigger", "a larger one", "i can handle bigger", "go bigger", "use a more powerful model", "too small, bigger one", "i have space for a bigger one", "upgrade the size", "heavier model is fine", "can we do the 14b instead", "beefier one"]

ASKED = ["", "use", "priority", "computers", "confirm"]
def row(asked, text, **kw):
    r = {"asked": asked, "text": text, "topic": "need", "use": "none", "priority": "none", "confirm": "none", "size": "none"}; r.update(kw); return r
def use_clause():
    u = c(*USE); w = c(*USE[u])
    if R.random() < .08:
        o = c(*[k for k in USE if k != u]); return c(*USE_N).format(u=w, o=c(*USE[o])), u
    return c(*USE_F).format(u=w), u
def pri_clause():
    if R.random() < .15:
        _, t, p = c(*PRI_N); return t, p
    p = R.choice(["fast", "fast", "quality", "quality", "balanced", "many"]); return c(*PRI_F).format(p=c(*PRI[p])), p
def join(parts):
    R.shuffle(parts); out = parts[0]
    for p in parts[1:]: out += c(", ", " and ", ". ", " ", " , ", " but ", " also ", "; ") + p
    return out
def facts():
    k = R.random(); asked = R.choice(["", "", "", "use", "priority", "computers"])
    parts, kw = [], {}
    u = R.random() < .6; p = R.random() < .55; h = R.random() < .5
    if not (u or p or h): u = True
    if u: t, kw["use"] = use_clause(); parts.append(t)
    if p: t, kw["priority"] = pri_clause(); parts.append(t)
    if h: parts.append(hardware())
    if R.random() < .35: parts.insert(0, c(*ASKM).format(t=c(*THING)))
    text = join(parts) if R.random() < .5 else " ".join(parts) if R.random() < .3 else ", ".join(parts)
    return row(asked, text, **kw)
def noise(s):
    if R.random() < .1: s = c("so ", "um ", "well ", "ok so ", "actually ", "hmm ", "basically ", "bro ", "sir ", "hi, ", "hey, ") + s
    if R.random() < .08: s += c(" pls", " please", " thanks", " lol", " tbh", " ?", " bro", " yaar", " :)", "!!")
    if R.random() < .07: s = c("hermit ", "hey hermit ", "hermit, ", "hi hermit ") + s
    elif R.random() < .04: s += c(" hermit", ", hermit")
    if R.random() < .18:
        w = s.split()
        for _ in range(R.choice([1, 1, 2])):
            k = R.randrange(len(w)); x = w[k]
            if len(x) > 3:
                j = R.randrange(1, len(x) - 1); w[k] = c(x[:j] + x[j+1:], x[:j] + x[j+1] + x[j] + x[j+2:], x[:j] + x[j] + x[j:])
        s = " ".join(w)
    if R.random() < .15: s = s.replace("'", "")
    if R.random() < .05:  # typed in a hurry: vowels dropped, short forms
        sh = {"you": "u", "for": "4", "please": "plz", "model": "modl", "need": "nid", "want": "wnt", "computers": "comps", "how": "hw", "to": "2", "fast": "fst", "coding": "codin", "what": "wat", "with": "wid", "the": "d"}
        s = " ".join(sh.get(x, "".join(ch for i, ch in enumerate(x) if i == 0 or ch not in "aeiou" or R.random() < .5) if len(x) > 4 and x.isalpha() else x) for x in s.split())
    r = R.random()
    return s.capitalize() if r < .15 else s
def make(n):
    out = []
    while len(out) < n:
        k = R.random()
        if k < .42: r = facts()
        elif k < .70:
            t = c("setup", "setup", "why", "why", "models", "models", "run", "run", "about", "about", "greet", "thanks", "reset", "off_topic", "off_topic", "off_topic")
            s = c(*TOPIC[t]).format(d=c(*DEV))
            if t in ("greet", "thanks", "reset"): asked = c(*ASKED)
            else: asked = c("", "", "", c(*ASKED))
            if t == "why": asked = c("", "confirm", "confirm", "confirm", "priority", "computers")
            if R.random() < .08: s = c("hey ", "one question, ", "quick question: ", "before that, ", "wait, ") + s
            r = row(asked, s, topic=t)
        elif k < .76:
            r = row(c("use", "priority", "computers", ""), c(*ANY))
            if r["asked"] == "use": r["use"] = "any"
            elif r["asked"] == "priority": r["priority"] = "any"
            elif r["asked"] == "": r["text"] = c("you pick the model", "you decide the model", "just choose for me", "pick whatever is best for my computers", "i dont know which model, you choose", "anything that works"); r["use"] = "any"
            if r["asked"] == "" and R.random() < .5: r["priority"] = "any"
        elif k < .78:
            r = row(c("", "use", "priority"), c("dont care about speed or quality", "speed or quality, either is fine", "any speed is ok, you choose", "you decide between fast and good"), priority="any")
        elif k < .88:
            yes = R.random() < .5; s = c(*(YES if yes else NO)); r = row(c("confirm", "confirm", "confirm", "", "computers"), s, confirm="yes" if yes else "no")
            if R.random() < .18:
                if R.random() < .6:
                    p = c("fast", "quality", "balanced"); r["text"] = s + c(", ", ", make it ", ", i want ") + c(*PRI[p]); r["priority"] = p
                else:
                    u = c(*USE); r["text"] = s + c(", its for ", ", i meant ", ", ") + c(*USE[u]); r["use"] = u
        elif k < .95:
            small = R.random() < .6; r = row(c("confirm", "confirm", ""), c(*(SMALL if small else BIG)), size="smaller" if small else "bigger")
            if R.random() < .2: r["text"] = "no, " + r["text"]; r["confirm"] = "no"
        else:
            r = row(c("", "computers"), c(*ASKM).format(t=c(*THING)) + maybe(.5, c(" for me", " for my computers", " that fits", " for this laptop")))
            if R.random() < .5: r["text"] = hardware()
        r["text"] = noise(r["text"])
        out.append(r)
    return out
if __name__ == "__main__":
    out = make(30000)
    with open(os.path.expanduser("~/crab/data/gen.jsonl"), "w") as f:
        for r in out: f.write(json.dumps(r) + "\n")
    for r in out[:15]: print(r)
