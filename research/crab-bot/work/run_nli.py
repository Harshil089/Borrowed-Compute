import sys, torch; torch.set_num_threads(4)
from common import *
from transformers import AutoTokenizer, AutoModelForSequenceClassification
name,repo=sys.argv[1],sys.argv[2]
tok=AutoTokenizer.from_pretrained(repo); m=AutoModelForSequenceClassification.from_pretrained(repo).float().eval()
lab={v.lower():k for k,v in m.config.id2label.items()}; E=lab.get("entailment",0)
Q={"use":"What do you want the model to do?","priority":"Should answers come quickly, or be as good as possible?","computers":"Which computers may I use?","download":"This needs a 5 GB download on each computer. OK?"}
H={"use":{"chat":"The person wants to chat and ask general questions.","code":"The person wants help writing code.","writing":"The person wants help with writing, summarizing or translating text.","reasoning":"The person wants help with maths, analysis or hard problems.","run_job":"The person wants to run their own project's build, tests or script."},
 "priority":{"fast":"The person wants quick answers.","quality":"The person wants the best possible answers, even if slow.","balanced":"The person wants a balance of speed and quality."},
 "download":{"yes":"The person agrees to the download.","no":"The person refuses the download.","smaller":"The person wants a smaller download."}}
S={"delegate":"The person asks the assistant to decide for them.","question":"The person is asking a question back.","off_topic":"The person is talking about something unrelated.","clarify":"The person's answer is contradictory or unclear."}
def ent(premise,hyps):
    b=tok([premise]*len(hyps),hyps,return_tensors="pt",padding=True,truncation=True)
    with torch.no_grad(): l=m(**b).logits
    p=l.softmax(-1)[:,E]; return p.tolist()
def predict(q,text):
    premise=text
    if q=="computers":
        keys=list(S); special=dict(zip(keys,ent(premise,list(S.values()))))
        names={"Gaming PC":"the Gaming PC","MacBook":"the MacBook","This computer":"this computer, the laptop they are typing on,"}
        per=ent(premise,[f"The person allows using {v}." for v in names.values()])
        best=max(special,key=special.get)
        if special[best]>0.9 and best in ("question","off_topic","delegate"): return best
        a=[n for n,p in zip(names,per) if p>0.5]
        return sorted(a) if a else max(special,key=special.get)
    h={**H[q],**S}; s=ent(premise,list(h.values())); return list(h)[max(range(len(s)),key=s.__getitem__)]
run(name,predict,{"params":sum(p.numel() for p in m.parameters())})
