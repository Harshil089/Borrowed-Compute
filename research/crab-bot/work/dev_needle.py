import random,needle,warnings; warnings.filterwarnings("ignore")
exec(open("run_needle.py").read().split("def tool(q)")[0].replace("from common import *; import needle","from exemplars import *"))
random.seed(0)
dev=[(q,t,l) for q in LABELS for l,v in {**LABELS[q],**SHARED}.items() for t in random.sample(v,3)]
def schema(name,desc,props={}): return {"name":name,"description":desc,"parameters":{"type":"object","properties":props}}
def variants(q):
    d={**DESC[q],**S}
    yield "one tool per label",[schema(f"answer_{k}",f"The user {v}" if q=="download" or k in S else f"The user wants {v}") for k,v in d.items()],lambda c:c["name"][7:]
    yield "one enum tool",[schema("record_answer",f'Record the reply to "{Q[q]}"',{"choice":{"type":"string","enum":list(d)}})],lambda c:c["arguments"].get("choice")
for i,vn in enumerate(["one tool per label","one enum tool"]):
  for tmpl in ["{t}",'{q} User: {t}']:
    ok=n=no=0
    for q in LABELS:
        _,tools,get=list(variants(q))[i]
        a=needle.Needle(tools=tools,generation=2,stateless=True,auto_date=False)
        for qq,t,l in dev:
            if qq!=q: continue
            r=a.complete(tmpl.format(t=t,q=Q[q]),max_new_tokens=128); n+=1
            try: ok+=get(r["function_calls"][0])==l
            except Exception: no+=1
        a.close()
    print(vn,tmpl,ok,n,"nocall",no,flush=True)
