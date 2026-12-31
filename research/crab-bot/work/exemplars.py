# Written before the test set was read. SHARED labels apply to every question.
SHARED = {
 "delegate": ["you choose","up to you","whatever you think is best","i don't know, pick for me","no idea","not sure, you decide","surprise me","dealer's choice","i trust you","either is fine by me","idk man","doesn't matter to me","do what makes sense","no preference"],
 "question": ["what's the difference?","what do you mean?","why are you asking?","which would you recommend and why?","how long would that take?","can you explain the options?","what happens if i say no?","is that going to cost money?","wait, what is this for?","does it matter?","how big is it exactly?","will it slow my computer down?","what computers do you see?"],
 "off_topic": ["what's the weather like today","i had pizza for lunch","tell me a joke","my cat just jumped on the keyboard","how do i change the dark mode","did you see the game last night","hello there","who made you","asdfghjkl","remind me to call mom","the printer is broken again","you're cute, little crab"],
 "clarify": ["yes but also no","fast but take as long as you like","use it, but don't use it","everything and nothing","both, neither, i can't tell","maybe? actually no. well, yes?","hmm the thing from before","i want the opposite of that but also that","it depends","sort of","hmm","the other one"],
}
LABELS = {
 "use": {
  "chat": ["just chatting","general questions","a chatbot to talk to","ask it random stuff","everyday questions like a search buddy","something to bounce ideas off","keep me company","trivia and advice"],
  "code": ["help me write code","fixing bugs in my rust project","a coding assistant","python scripts","explain this function to me","autocomplete while programming","review my pull requests","web dev help"],
  "writing": ["draft emails","summarize long documents","fix my grammar","translate into spanish","help with my essay","rewrite this so it sounds nicer","blog posts","meeting notes into a summary"],
  "reasoning": ["math homework","solve hard logic problems","analyse data and draw conclusions","proofs","work through a complicated decision step by step","physics questions","deep analysis","financial calculations"],
  "run_job": ["run my tests","build my project","execute train.py on the other machine","cargo build is too slow here","npm run build","compile it on the mac","run the benchmark script","start my dev server"],
 },
 "priority": {
  "fast": ["speed matters","as quick as possible","i hate waiting","snappy responses","fast please","low latency","don't make me wait","quick and dirty is fine","good enough but instant"],
  "quality": ["best answers possible","accuracy over speed","i can wait if it's better","quality","take your time","it has to be right","the smartest one you've got","slow is fine","don't care how long"],
  "balanced": ["a bit of both","middle ground","balanced","reasonably fast and reasonably good","not too slow, not too dumb","somewhere in between","fifty fifty","decent quality without crawling"],
 },
 "download": {
  "yes": ["yes","sure go ahead","ok","yep that's fine","do it","sounds good","my internet is fast, no problem","fine by me, download it","alright","go for it"],
  "no": ["no","don't download","not now","nope","i'd rather not","cancel","no way, i'm on mobile data","stop","hold off for now","not today"],
  "smaller": ["something smaller please","that's too big","under 2 gb","is there a lighter one","i only have 3 gigs free, pick a smaller model","max 1gb","half that size would be ok","yes but only if it's smaller"],
 },
}
# computers: what the answer says about devices; ALL three names plus the shared labels.
ALL = ["Gaming PC","MacBook","This computer"]
COMPUTERS = {
 "all": ["all of them","use everything","any of them","go wild, all my machines","sure, every computer","all three are fine"],
 "Gaming PC": ["just the gaming pc","only the desktop with the gpu","use my tower","the big rig only"],
 "MacBook": ["only the macbook","just my mac","the apple laptop","use the mac and nothing else"],
 "This computer": ["only this one","keep it on this computer","just here, locally","nothing else, this laptop"],
 "Gaming PC|MacBook": ["not this one, use the others","the mac and the gaming pc","leave this laptop alone","anything but this computer"],
 "Gaming PC|This computer": ["not the macbook","this one and the desktop","leave the mac out","skip my macbook"],
 "MacBook|This computer": ["not the gaming pc","this one and the mac","the two laptops","my kid is gaming on the desktop, leave it"],
}
