import sys,random,torch; torch.set_num_threads(4)
exec(open("run_nli.py").read().split("def predict")[0])
from exemplars import *
random.seed(0)
dev=[(q,t,l) for q in LABELS for l,v in {**LABELS[q],**SHARED}.items() for t in random.sample(v,4)]
Ht={**S}
for tmpl in ["{t}", 'The person answered: "{t}"', 'Asked "{q}", the person answered: "{t}"']:
  for special in [True,False]:
    ok=n=0
    for q,t,l in dev:
        h={**H[q],**(S if special else {})}
        if not special and l in S: continue
        s=ent(tmpl.format(t=t,q=Q[q]),list(h.values())); ok+=list(h)[max(range(len(s)),key=s.__getitem__)]==l; n+=1
    print(tmpl,special,ok,n)
