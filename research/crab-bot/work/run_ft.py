import sys,random,torch,json,time,numpy as np; torch.set_num_threads(4)
from common import *; import rules
from transformers import AutoTokenizer, AutoModelForSequenceClassification, get_linear_schedule_with_warmup
name,repo=sys.argv[1],sys.argv[2]; epochs=int(sys.argv[3]); lr=float(sys.argv[4])
random.seed(0); torch.manual_seed(0)
Q={"use":"What do you want the model to do?","priority":"Should answers come quickly, or be as good as possible?","computers":"Which computers may I use?","download":"This needs a 5 GB download on each computer. OK?"}
tr=json.load(open("train.json")); random.Random(1).shuffle(tr); dev,tr=tr[:300],tr[300:]
def lab(x): return x["q"]+":"+x["label"]
labels=sorted({lab(x) for x in tr+dev}); L={l:i for i,l in enumerate(labels)}
valid={q:[i for l,i in L.items() if l.startswith(q+":")] for q in Q}
tok=AutoTokenizer.from_pretrained(repo)
m=AutoModelForSequenceClassification.from_pretrained(repo,num_labels=len(labels),ignore_mismatched_sizes=True).float()
def enc(qs,ts): return tok([Q[q] for q in qs],ts,return_tensors="pt",padding=True,truncation=True,max_length=96)
opt=torch.optim.AdamW(m.parameters(),lr=lr,weight_decay=0.01)
steps=epochs*((len(tr)+31)//32); sch=get_linear_schedule_with_warmup(opt,steps//10,steps)
m.train(); t0=time.time()
for e in range(epochs):
    random.shuffle(tr)
    for i in range(0,len(tr),32):
        b=tr[i:i+32]; logits=m(**enc([x["q"] for x in b],[x["text"] for x in b])).logits
        mask=torch.full_like(logits,-1e9)
        for r,x in enumerate(b): mask[r,valid[x["q"]]]=0
        loss=torch.nn.functional.cross_entropy(logits+mask,torch.tensor([L[lab(x)] for x in b]))
        loss.backward(); torch.nn.utils.clip_grad_norm_(m.parameters(),1); opt.step(); sch.step(); opt.zero_grad()
    m.eval()
    with torch.no_grad(): ok=sum(valid[x["q"]][int(m(**enc([x["q"]],[x["text"]])).logits[0][valid[x["q"]]].argmax())]==L[lab(x)] for x in dev)
    m.train(); print("epoch",e,loss.item(),"dev",ok/len(dev),time.time()-t0,flush=True)
m.eval(); m.save_pretrained(f"ft_{name}"); tok.save_pretrained(f"ft_{name}")
json.dump({"labels":labels,"Q":Q},open(f"ft_{name}/labels.json","w"))
CONF={}
def predict(q,text):
    with torch.no_grad(): l=m(**enc([q],[text])).logits[0][valid[q]]
    p=l.softmax(-1); i=int(p.argmax()); a=labels[valid[q][i]].split(":",1)[1]; CONF[text]=float(p[i])
    if q=="computers":
        if a=="all": return ALL
        if a not in SHARED: return sorted(a.split("|"))
    return a
run(name,predict,{"params":sum(p.numel() for p in m.parameters()),"train_s":time.time()-t0})
d=json.load(open(f"res_{name}.json"))
for x in d["items"]: x["conf"]=CONF[x["text"]]
json.dump(d,open(f"res_{name}.json","w"))
