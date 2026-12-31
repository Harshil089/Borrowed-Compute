import json, time, resource, os, sys
from exemplars import *
def load(): 
    d=json.load(open(os.path.join(os.path.dirname(__file__),"..","test.json")))
    return d["items"] if isinstance(d,dict) else d
def norm(g): return sorted(g) if isinstance(g,list) else g
def rss():
    for l in open("/proc/self/status"):
        if l.startswith("VmRSS"): return int(l.split()[1])/1024
def peak(): return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss/1024
def run(name, predict, extra=None):
    items=load(); out=[]; lat=[]
    predict(items[0]["q"],"hello")  # warm up
    for it in items:
        t0=time.perf_counter(); p=norm(predict(it["q"],it["text"])); lat.append((time.perf_counter()-t0)*1000)
        out.append({**it,"gold":norm(it["gold"]),"pred":p})
    lat.sort()
    res={"name":name,"p50_ms":lat[len(lat)//2],"p95_ms":lat[int(len(lat)*.95)],"peak_mb":peak(),**(extra or {}),"items":out}
    json.dump(res,open(f"res_{name}.json","w"))
    ok=sum(x["gold"]==x["pred"] for x in out)
    print(f"{name}: {ok}/{len(out)} p50 {res['p50_ms']:.1f}ms p95 {res['p95_ms']:.1f}ms peak {res['peak_mb']:.0f}MB")
