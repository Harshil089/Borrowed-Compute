# Messages to "Hermit", a small helper bot in a desktop app
The app (Sidle) runs AI models across the user's own computers (Mac/Windows), and runs a code project
(build/test) on another of their computers. Computers are paired with a code; models are downloaded
when started. Hermit is a corner chat: it helps choose a model and computers, or where to run a
project. Users type freely: any opening message, questions, several facts at once, corrections,
typos, lowercase, slang, broken or Indian/non-native English, very short or long rambling messages.

Write each example as one JSON object per line (JSONL):
{"asked":"","text":"...","topic":"need","use":"code","priority":"fast","confirm":"none","size":"none","computers":2,"ram_gb":24,"gpu":null,"os":[]}

asked = what Hermit had just asked: "" (nothing / opening message), "use" ("What do you want the model
to do?"), "priority" ("Should answers come quickly, or be as good as possible?"), "computers"
("Which computers may I use?"), "confirm" ("Shall I apply this?").

topic (exactly one):
 need      = says what they want, their hardware, answers Hermit's question, asks for a model recommendation
 setup     = how to install / set up / pair / connect / start using it, something not connecting
 why       = asks why Hermit suggested something / why it needs something / explain the choice
 models    = asks about models themselves (which exist, what is Qwen, what does 8B mean, is model X good)
 run       = wants to run / build / test a code project, or asks where to run it (writing code with a model is NOT run: that is need + use code)
 about     = asks what Hermit can do, who it is, privacy, cost, offline, is data sent anywhere
 greet     = only a greeting / small talk opener
 thanks    = only thanks / closing
 reset     = start over, forget what I said, clear
 off_topic = unrelated to all of this
use: what the MODEL is for: chat (general talk/questions), code, writing (essays, emails, translation,
 editing), reasoning (maths, logic, analysis, study), docs (long documents/PDFs/reports), any
 (explicitly "you pick"/"anything"/"not sure" about use), none (not said).
priority: fast (speed matters most), quality (best answers, willing to wait), balanced (explicitly
 both / middle), many (many people or requests at once), any ("you pick"/don't care about speed vs
 quality), none (not said). Read negation and corrections: "speed isnt important, i want it accurate"
 = quality; "it doesn't need to be smart, just snappy" = fast; "fast... no actually the best one" = quality.
confirm: yes (agrees/go ahead), no (declines/stop/don't), none. "no, make it quality" = no + quality.
size: smaller (wants smaller/lighter model or less download), bigger (wants bigger/more powerful model), none.
computers: how many computers they say they have/want to use (int or null). ram_gb: memory per computer
in GB if said (int or null). gpu: true/false if a graphics card is stated or denied, else null.
os: list from "mac","windows" mentioned about their computers.
Facts apply to what the CURRENT message says. Some users call the bot "Hermit" ("hey hermit ...",
"hermit which model", "thx hermit") - do this in about 12% of examples.
