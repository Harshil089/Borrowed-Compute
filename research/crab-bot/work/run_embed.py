# Embedding + logistic regression on the exemplars. computers = device-mention rules decide
# which computers, the classifier decides what kind of answer it is (hybrid).
import sys, numpy as np
from common import *; import rules
from sklearn.linear_model import LogisticRegression
import torch; torch.set_num_threads(4)
name,repo,hybrid=sys.argv[1],sys.argv[2],int(sys.argv[3])
if "potion" in repo:
    from model2vec import StaticModel
    m=StaticModel.from_pretrained(repo); enc=lambda x: np.asarray(m.encode(x))
else:
    from sentence_transformers import SentenceTransformer
    m=SentenceTransformer(repo,device="cpu"); enc=lambda x: m.encode(x,normalize_embeddings=True)
def fit(data):
    X=[];y=[]
    for k,v in data.items(): X+=v;y+=[k]*len(v)
    return LogisticRegression(C=30,max_iter=3000,class_weight="balanced").fit(enc(X),y)
heads={q:fit({**LABELS[q],**SHARED}) for q in LABELS}
heads["computers"]=fit({**COMPUTERS,**SHARED})
def predict(q,text):
    v=enc([text]); h=heads[q]; p=h.predict_proba(v)[0]; lab=h.classes_[p.argmax()]
    if q!="computers": return str(lab)
    if lab=="all": ans=ALL
    elif lab in SHARED: ans=str(lab)
    else: ans=sorted(lab.split("|"))
    if hybrid:
        r=rules.computers(text,rules.t(text))
        if lab in ("question","off_topic"): return str(lab)
        if r is not None: return r
    return ans
run(name+("_hybrid" if hybrid else ""), predict)
