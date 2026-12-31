import json,re,collections
ASK={"delegate","question","off_topic","clarify","no_call"}
tr=json.load(open("train.json")); n=lambda s:re.sub(r"\W+","",s.lower()); seen={n(x["text"]) for x in tr}
for name in ["rules","potion8m_hybrid","bge_hybrid","bge","ft_minilm","ft_deberta","onnx_int8","onnx_fp32","nli_xsmall","needle2","needle2_enum","qwen3_06b","qwen35_2b"]:
    d=json.load(open(f"res_{name}.json")); it=d["items"]
    ok=lambda x:x["pred"]==x["gold"]
    act=lambda x:isinstance(x["pred"],list) or x["pred"] not in ASK|{"delegate"}
    wrong=sum(act(x) and not ok(x) for x in it)
    fresh=[x for x in it if n(x["text"]) not in seen]
    q={k:f"{sum(ok(x) for x in it if x['q']==k)}/{sum(x['q']==k for x in it)}" for k in ["use","priority","computers","download"]}
    cat={k:f"{sum(ok(x) for x in it if x['category']==k)}/{sum(x['category']==k for x in it)}" for k in sorted({x['category'] for x in it})}
    print(f"{name}: {sum(map(ok,it))} wrong_action={wrong} nooverlap={sum(map(ok,fresh))}/{len(fresh)} {q} {cat}")
d=json.load(open("res_onnx_int8.json"))
for t in [0,0.5,0.7,0.8,0.9,0.95,0.98]:
    for key,it in (("dev",d["dev"]),("test",d["items"])):
        ok=lambda x: x["ok"] if key=="dev" else x["pred"]==x["gold"]
        c=[x for x in it if x["conf"]>=t]
        extra=""
        if key=="test": extra=f"wrong_action_above={sum(not ok(x) and (isinstance(x['pred'],list) or x['pred'] not in ASK) for x in c)}"
        print(t,key,f"covered {len(c)}/{len(it)} right {sum(map(ok,c))} {extra}")
print("--- int8 failures")
for x in d["items"]:
    if x["pred"]!=x["gold"]: print(x["q"],x["category"],repr(x["text"]),"gold",x["gold"],"pred",x["pred"],round(x["conf"],2))
