import sys,json,os,random,torch; 
os.environ["NEEDLE_TELEMETRY"]="0"
from common import *; import needle
Q={"use":"What do you want the model to do?","priority":"Should answers come quickly, or be as good as possible?","computers":"Which computers may I use?","download":"This needs a 5 GB download on each computer. OK?"}
DESC={"use":{"chat":"chatting and general questions","code":"help writing or fixing code","writing":"writing, summarizing or translating text","reasoning":"maths, analysis or hard problems","run_job":"running their own project's build, tests or script"},
"priority":{"fast":"quick answers","quality":"best answers even if slow","balanced":"a balance of speed and quality"},
"download":{"yes":"agrees to the download","no":"refuses the download","smaller":"wants a smaller download"}}
S={"delegate":"asks you to decide","question":"asks a question back","off_topic":"talks about something unrelated","clarify":"contradictory or unclear"}
def schema(n,d,p={}): return {"name":n,"description":d,"parameters":{"type":"object","properties":p,"required":list(p)}}
def tools(q):
    sp=[schema("answer_"+k,"The user "+v) for k,v in S.items()]
    if q=="computers":
        return sp+[schema("answer_choice","The user says which computers may or may not be used",{
          "gaming_pc":{"type":"boolean","description":"may the Gaming PC desktop be used"},
          "macbook":{"type":"boolean","description":"may the MacBook be used"},
          "this_computer":{"type":"boolean","description":"may this computer, the Windows laptop, be used"}})]
    return sp+[schema("answer_"+k,("The user " if q=="download" else "The user wants ")+v) for k,v in DESC[q].items()]
agents={}; cur=[None]; CONF={}; NOCALL=[0]
def predict(q,text):
    if cur[0]!=q:
        for a in agents.values(): a.close()
        agents.clear(); agents[q]=needle.Needle(tools=tools(q),generation=GEN,stateless=True,auto_date=False); cur[0]=q
    r=agents[q].complete(text,max_new_tokens=128); CONF[text]=r.get("confidence")
    try: c=r["function_calls"][0]; n=c["name"][7:]; a=c.get("arguments",{})
    except Exception: NOCALL[0]+=1; return "no_call"
    if n!="choice": return n
    return sorted(x for x,k in zip(ALL,["gaming_pc","macbook","this_computer"]) if a.get(k)) or "clarify"
GEN=int(sys.argv[1])
import common
_l=common.load
common.load=lambda: sorted(_l(),key=lambda x:x["q"])
run("needle%d"%GEN,predict)
d=json.load(open(f"res_needle{GEN}.json"))
for x in d["items"]: x["conf"]=CONF[x["text"]]
d["no_call"]=NOCALL[0]
json.dump(d,open(f"res_needle{GEN}.json","w")); print("no_call",NOCALL[0])
