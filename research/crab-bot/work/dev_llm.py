import sys,random
exec(open("run_llm.py").read().replace("\nrun(name,predict)",""))
random.seed(5); ok=n=0
for q in LABELS:
    for l,v in {**LABELS[q],**SHARED}.items():
        for t in random.sample(v,2): ok+=predict(q,t)==l; n+=1
print("DEV",FEW,ok,n)
