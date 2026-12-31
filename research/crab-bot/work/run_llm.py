import sys,json
from common import *
from llama_cpp import Llama, LlamaGrammar
name,path=sys.argv[1],sys.argv[2]
llm=Llama(model_path=path,n_ctx=2048,n_threads=4,n_threads_batch=4,verbose=False)
Q={"use":"What do you want the model to do?","priority":"Should answers come quickly, or be as good as possible?","computers":"Which computers may I use?","download":"This needs a 5 GB download on each computer. OK?"}
DESC={"use":{"chat":"chatting and general questions","code":"writing or fixing code","writing":"writing, summarizing or translating text","reasoning":"maths, analysis, hard problems","run_job":"running their own project's build, tests or script"},
"priority":{"fast":"quick answers","quality":"best answers even if slow","balanced":"a balance of speed and quality"},
"download":{"yes":"agrees to the download","no":"refuses","smaller":"wants a smaller download or sets a size limit"}}
S={"delegate":"asks you to decide, does not care or is unsure","question":"asks a question back","off_topic":"unrelated to the question","clarify":"self-contradictory or too ambiguous to act on"}
def grammar(q):
    if q=="computers":
        return 'root ::= ' + ' | '.join('"%s"'%k for k in S) + ' | "use:" list\nlist ::= "A" | "B" | "C" | "AB" | "AC" | "BC" | "ABC"'
    return 'root ::= '+' | '.join('"%s"'%k for k in {**DESC[q],**S})
G={q:LlamaGrammar.from_string(grammar(q),verbose=False) for q in Q}
def system(q):
    s=f'A setup assistant asked the user: "{Q[q]}"\nClassify the reply. '
    if q=="computers":
        s+="The computers are A = Gaming PC (desktop with graphics card), B = MacBook, C = This computer (the Windows laptop they type on). If the reply says which may be used, answer use: followed by the letters of the ALLOWED ones (excluding any they rule out), e.g. use:AB. Otherwise answer one of:\n"
        d=S
    else: s+="Answer with exactly one label:\n"; d={**DESC[q],**S}
    return s+"\n".join(f"- {k}: {v}" for k,v in d.items())
import random
FEW=int(sys.argv[3]) if len(sys.argv)>3 else 0
def shots(q):
    rng=random.Random(2); d=COMPUTERS if q=="computers" else LABELS[q]; out=""
    for k,v in {**d,**SHARED}.items():
        if q=="computers" and k not in SHARED: k="use:"+("ABC" if k=="all" else "".join("ABC"[ALL.index(n)] for n in sorted(k.split("|"))))
        for e in rng.sample(v,2 if FEW==2 else 1): out+=f"\nReply: {e} -> {k}"
    return "\nExamples:"+out
def predict(q,text):
    tail=" /no_think" if "qwen3" in path.lower() else ""
    p=f"<|im_start|>system\n{system(q)+(shots(q) if FEW else "")}<|im_end|>\n<|im_start|>user\nReply: {text}{tail}<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
    o=llm(p,max_tokens=6,temperature=0,grammar=G[q],stop=["<|im_end|>"])["choices"][0]["text"].strip()
    if o.startswith("use:"): return sorted(ALL["ABC".index(c)] for c in o[4:])
    return o
run(name,predict)
