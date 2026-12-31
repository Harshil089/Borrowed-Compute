import json,sys,numpy as np,onnxruntime as ort
from tokenizers import Tokenizer
from common import *
L=json.load(open("ft_ft_bge/labels.json")); labels,Q=L["labels"],L["Q"]
valid={q:[i for i,l in enumerate(labels) if l.startswith(q+":")] for q in Q}
tok=Tokenizer.from_file("ft_ft_bge/tokenizer.json"); tok.enable_truncation(96); tok.no_padding()
name,path=sys.argv[1],sys.argv[2]
o=ort.SessionOptions(); o.intra_op_num_threads=int(sys.argv[3])
s=ort.InferenceSession(path,o,providers=["CPUExecutionProvider"])
CONF={}
def predict(q,text):
    e=tok.encode(Q[q],text)
    f={"input_ids":[e.ids],"attention_mask":[e.attention_mask],"token_type_ids":[e.type_ids]}
    l=s.run(None,{k:np.array(v,dtype=np.int64) for k,v in f.items()})[0][0][valid[q]]
    p=np.exp(l-l.max()); p/=p.sum(); i=int(p.argmax()); CONF[(q,text)]=float(p[i]); a=labels[valid[q][i]].split(":",1)[1]
    if q=="computers":
        if a=="all": return ALL
        if a not in SHARED: return sorted(a.split("|"))
    return a
run(name,predict,{"base_mb_note":"python+onnxruntime+tokenizers only"})
d=json.load(open(f"res_{name}.json"))
for x in d["items"]: x["conf"]=CONF[(x["q"],x["text"])]
# dev: the 300 training rows held out, for picking the ask-again threshold
import random
tr=json.load(open("train.json")); random.Random(1).shuffle(tr); dev=[]
for x in tr[:300]:
    p=predict(x["q"],x["text"]); g=x["label"]
    if x["q"]=="computers": g=ALL if g=="all" else g if g in SHARED else sorted(g.split("|"))
    dev.append({"ok":norm(p)==g,"conf":CONF[(x["q"],x["text"])]})
d["dev"]=dev; json.dump(d,open(f"res_{name}.json","w"))
