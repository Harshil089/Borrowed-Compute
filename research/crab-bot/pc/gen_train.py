#!/usr/bin/env python3
"""Synthetic training data for the "Which computers may I use?" classifier.

Labels are correct by construction: every reply is built from a pattern whose
meaning is fixed, filled with references that are resolved against the computer
list before the sentence is written.
"""
import collections
import json
import os
import random
import re

R = random.Random(20261231)
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "train_pc.json")

# ---------------------------------------------------------------- names

PEOPLE = """Ana Ben Chloe Dmitri Elif Farah Gus Hana Ivan Jae Kofi Lena Mateo Nia Omar Priya Quinn Rafa Sana Tomas
Uma Viktor Wen Ximena Yusuf Zoe Arjun Bea Cyrus Dalia Emeka Freya Goran Hugo Ines Jonas Keiko Luca Mira Noor
Olek Pia Ravi Sofia Tariq Ulla Vera Wyatt Yara Zane Amara Bruno Celine Diego Esra Felix Greta Harsh Iris Joon
Kiran Lars Maya Nils Oksana Pavel Rosa Stellan Thandi Ugo Vida Willa Xavi Yen Zuri Dad Mom Grandpa""".split()
PETS = """Biscuit Mochi Pickle Waffles Nacho Pepper Luna Ziggy Tofu Bean Noodle Pudding Gizmo Maple Olive Rocco
Juniper Kiwi Sprout Mango Peanut Clover Bandit Pippin Muffin Dumpling Hazel Basil Otter Badger Falcon Yeti
Moose Panda Gecko Walrus Lynx Puffin Narwhal Ferret""".split()
ROOMS = """Kitchen Attic Basement Garage Den Office Bedroom Loft Lounge Porch Shed Nursery Hallway Library
Sunroom Cellar Workshop Upstairs Downstairs Studio Dorm Balcony""".split()
FOREIGN = """Sakura Yuki Kaze Hoshi Sol Luna-Nova Estrella Nube Trueno Montagne Ruisseau Etoile Blitz Donner
Zauber Fjord Skog Vinter Aurora Cielo Mare Fuego Shanti Megh Tara Akash Haneul Byeol Xingxing Yueliang
Bulan Bintang Nyota Simba Jua Volna Zvezda Gwiazda Orzel Deniz Yildiz Kumo Umi Sora Nimbu Chai""".split()
WORDS = """atlas nova orion zephyr quartz cobalt ember onyx raven comet pixel forge anvil beacon harbor summit
delta vector nimbus cinder flint granite hydra kestrel lumen mosaic nebula obsidian pylon quasar relay
sentinel tundra vertex willow yonder zenith bigboy beast potato brick toaster oldfaithful rocket thunder
shadow titan phoenix kraken golem mammoth sparrow meridian solstice bastion""".split()
ALNUM = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
MAKERS = ["Apple", "Dell", "Lenovo", "ASUS", "HP", "Acer", "MSI", "Framework", "custom build"]


def rand_str(n):
    return "".join(R.choice(ALNUM) for _ in range(n))


def syllables():
    return "".join(R.choice("bdfgklmnprstvz") + R.choice("aeiou") for _ in range(R.randint(2, 3)))


def make_name(c):
    apple, lap = c["maker"] == "Apple", c["kind"] == "laptop"
    style = R.choice(["person", "person", "pet", "pet", "room", "tag", "foreign", "foreign",
                      "random", "host", "word", "word", "made", "kindname"])
    if style == "person":
        p = R.choice(PEOPLE)
        if apple:
            thing = R.choice(["MacBook", "MacBook Pro", "MacBook Air"] if lap else ["iMac", "Mac mini", "Mac Studio"])
        else:
            thing = R.choice(["Laptop", "PC"] if lap else ["PC", "Tower", "Rig"])
        return f"{p}'s {thing}"
    if style == "pet":
        return R.choice(PETS)
    if style == "room":
        r = R.choice(ROOMS)
        return r if R.random() < .6 else r.lower() + "-" + R.choice(["pc", "box", "1", "machine"] if not apple else ["mac", "1", "box"])
    if style == "tag":
        return R.choice(["IT-", "ASSET-", "WS-", "PC-" if not apple else "MC-", "NB-" if lap else "DT-", "LAB-", "ENG-"]) + str(R.randint(100, 99999))
    if style == "foreign":
        return R.choice(FOREIGN)
    if style == "random":
        return rand_str(R.randint(5, 8)) if R.random() < .5 else syllables()
    if style == "host":
        if apple:
            return R.choice(PEOPLE).lower() + "s-" + ("mbp" if lap else "mini") + R.choice(["", ".local"])
        return ("LAPTOP-" if lap else "DESKTOP-") + rand_str(7)
    if style == "word":
        return R.choice(WORDS)
    if style == "made":
        return R.choice(WORDS) + R.choice(["-", "_", ""]) + str(R.randint(1, 99))
    pre = R.choice(["work", "old", "new", "gaming", "home", "spare", "school", "travel", "media"])
    post = R.choice(["laptop"] if lap else ["tower", "desktop", "rig"])
    return pre + R.choice(["-", " "]) + post


def make_computers(n=None):
    n = n or R.choices([2, 3, 4, 5, 6], [30, 30, 20, 12, 8])[0]
    cs = []
    theme_maker = R.choice(MAKERS) if R.random() < .2 else None
    for _ in range(n):
        maker = theme_maker if theme_maker and R.random() < .6 else R.choices(MAKERS, [28, 12, 11, 10, 9, 7, 7, 5, 11])[0]
        kind = "desktop" if maker == "custom build" and R.random() < .95 else R.choice(["laptop", "desktop"])
        cs.append({"name": "", "maker": maker, "kind": kind, "os": "mac" if maker == "Apple" else "windows",
                   "gpu": maker != "Apple" and R.random() < (.55 if kind == "desktop" else .3), "this": False})
    seen = []
    for c in cs:
        while True:
            nm = make_name(c)
            low = nm.lower()
            if all(low not in s and s not in low for s in seen):
                break
        c["name"] = nm
        seen.append(low)
    if R.random() < .12:  # near-identical names
        i, j = R.sample(range(n), 2)
        base = R.choice([r.lower() for r in ROOMS] + WORDS + PETS)
        a, b = R.choice([(base, base + "-2"), (base + "-1", base + "-2"), (base, base + "2"),
                         (base + "-a", base + "-b"), (base, base + "-old"), (base + " 1", base + " 2")])
        if all(base.lower() not in c["name"].lower() for k, c in enumerate(cs) if k not in (i, j)):
            cs[i]["name"], cs[j]["name"] = a, b
    cs[R.randrange(n)]["this"] = True
    return cs


# ---------------------------------------------------------------- references

class Ref:
    def __init__(self, ids, text, plural=False, subj=True):
        self.ids, self.text, self.plural, self.subj = frozenset(ids), text, plural, subj


def edit_distance(a, b):
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        cur = [i]
        for j, y in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[-1] + 1, prev[j - 1] + (x != y)))
        prev = cur
    return prev[-1]


def misspell(s):
    letters = [i for i in range(1, len(s)) if s[i].isalpha() and s[i - 1].isalpha()]
    if not letters:
        return s
    i = R.choice(letters)
    k = R.randrange(3)
    if k == 0:
        return s[:i] + s[i + 1:]
    if k == 1:
        return s[:i] + s[i] + s[i:]
    return s[:i - 1] + s[i] + s[i - 1] + s[i + 1:]


def name_refs(cs, i):
    name = cs[i]["name"]
    low = name.lower()
    others = [c["name"].lower() for k, c in enumerate(cs) if k != i]
    out = [Ref([i], name), Ref([i], name), Ref([i], name.lower())]
    if R.random() < .2:
        out.append(Ref([i], "the " + name + R.choice([" one", " machine", " computer"])))
    cands = []
    if "'s " in name:
        p = name.split("'s ")[0]
        cands += [p + "'s", p + "'s machine", p + "s computer", p + "'s one"]
    parts = re.split(r"[-_ .]", name)
    if len(parts) > 1 and len(parts[0]) >= 4 and parts[0].lower() not in (
            "desktop", "laptop", "work", "home", "asset", "mac", "gaming", "spare", "travel", "media", "school"):
        cands.append(parts[0])
    if len(parts) > 1 and len(parts[-1]) >= 4 and parts[-1].lower() not in (
            "desktop", "laptop", "tower", "local", "machine", "macbook", "imac", "mini", "studio"):
        cands.append(parts[-1])
    if len(name) >= 7 and " " not in name and "-" not in name:
        cands.append(name[:R.randint(4, len(name) - 2)])
    for s in cands:
        key = s.lower().split("'")[0].split()[0].rstrip("s") or s.lower()
        if all(key not in o for o in others):
            out.append(Ref([i], s))
    if len(name) >= 5:
        for _ in range(2):
            m = misspell(low)
            d = edit_distance(m, low)
            if m != low and all(edit_distance(m, o) >= d + 2 and m not in o for o in others):
                out.append(Ref([i], m))
    return out


def idx(cs, **kw):
    return [i for i, c in enumerate(cs) if all(c[k] == v for k, v in kw.items())]


KIND_WORDS = {"laptop": (["the laptop", "my laptop", "the notebook", "the lappy", "the portable one", "that laptop", "the laptop one"],
                         ["the laptops", "both laptops", "my laptops", "the notebooks"]),
              "desktop": (["the desktop", "my desktop", "the tower", "my tower", "that desktop", "the desktop one", "the desktop machine"],
                          ["the desktops", "both desktops", "my desktops", "the towers"])}
OS_WORDS = {"mac": (["the mac", "my mac", "the apple one", "the mac one", "the macos machine", "that mac"],
                    ["the macs", "both macs", "my macs", "the apple machines", "the apple ones"]),
            "windows": (["the windows box", "the windows one", "the windows machine", "my windows pc", "the win machine", "the windows computer"],
                        ["the windows boxes", "the windows machines", "both windows pcs", "the windows ones", "my windows computers"])}


def group_refs(cs):
    """Every descriptive phrase with the full set of computers it fits."""
    groups = []  # (ids, singular phrases, plural phrases)
    for k, (s, p) in KIND_WORDS.items():
        groups.append((idx(cs, kind=k), s, p))
    for o, (s, p) in OS_WORDS.items():
        groups.append((idx(cs, os=o), s, p))
    for m in MAKERS:
        if m == "Apple":
            continue
        ids = idx(cs, maker=m)
        if m == "custom build":
            groups.append((ids, ["the custom build", "the one i built", "my custom pc", "the homebuilt one", "the self-built machine"],
                           ["the custom builds", "the ones i built"]))
        else:
            w = m.lower()
            groups.append((ids, [f"the {w}", f"my {w}", f"the {w} one", f"the {m}", f"the {w} machine", f"that {w}"],
                           [f"the {w}s", f"both {w}s", f"the {w} machines", f"the {w} ones"]))
    for o in ("mac", "windows"):
        for k in ("laptop", "desktop"):
            w = "mac" if o == "mac" else "windows"
            groups.append((idx(cs, os=o, kind=k), [f"the {w} {k}", f"my {w} {k}"], [f"the {w} {k}s", f"both {w} {k}s"]))
    groups.append((idx(cs, maker="Apple", kind="laptop"), ["the macbook", "my macbook"], ["the macbooks", "both macbooks"]))
    for m in ("Dell", "Lenovo", "ASUS", "HP", "Acer", "MSI", "Framework"):
        for k in ("laptop", "desktop"):
            w = m.lower()
            groups.append((idx(cs, maker=m, kind=k), [f"the {w} {k}"], [f"the {w} {k}s"]))
    gpu = idx(cs, gpu=True)
    groups.append((gpu, ["the one with the gpu", "the one with a graphics card", "the gpu machine", "the gpu box",
                         "the one with the video card", "the one that has a gpu", "the graphics card one", "whichever has the gpu"],
                   ["the ones with gpus", "the gpu machines", "the ones with graphics cards", "everything with a gpu"]))
    if len(gpu) >= 1:
        groups.append((idx(cs, gpu=False), ["the one without a gpu", "the one with no graphics card"],
                       ["the ones without gpus", "the ones with no graphics card"]))
    return groups


def this_refs(cs):
    i = next(i for i, c in enumerate(cs) if c["this"])
    c = cs[i]
    out = [Ref([i], t) for t in ["this one", "this computer", "this machine", "the one i'm on", "the one im typing on",
                                 "the computer i'm using", "the one in front of me", "my current machine"]]
    out += [Ref([i], t, subj=False) for t in ["here", "local", "just here", "the local one"] if t != "just here"]
    out.append(Ref([i], "this " + c["kind"]))
    if c["os"] == "mac":
        out.append(Ref([i], "this mac"))
    else:
        out.append(Ref([i], R.choice(["this windows box", "this windows machine", "this pc"])))
    return out


def all_refs(cs):
    """Unambiguous references, bucketed so no way of referring dominates."""
    n = len(cs)
    b = {"name": [], "group": [], "this": this_refs(cs), "other": []}
    for i in range(n):
        b["name"] += name_refs(cs, i)
    for ids, s, p in group_refs(cs):
        if len(ids) == 1:
            b["group"].append(Ref(ids, R.choice(s)))
        elif len(ids) >= 2:
            ps = [x for x in p if len(ids) == 2 or not x.startswith("both ")]
            x = R.choice(ps)
            b["group"].append(Ref(ids, x, plural=not x.startswith("everything")))
    rest = [i for i, c in enumerate(cs) if not c["this"]]
    if n == 2:
        b["other"] += [Ref(rest, t) for t in ["the other one", "the other computer", "the other machine", "my other one"]]
    else:
        b["other"] += [Ref(rest, t, plural=True) for t in ["the other ones", "the others", "the other computers", "all the other machines", "my other machines"]]
    return b


def pick(buckets, avoid=frozenset(), subj=False):
    for _ in range(60):
        key = R.choices(["name", "group", "this", "other"], [48, 33, 13, 6])[0]
        if not buckets[key]:
            continue
        r = R.choice(buckets[key])
        if r.ids & avoid or (subj and not r.subj) or len(r.ids) >= buckets["n"]:
            continue
        return r
    return None


def ambiguous_refs(cs):
    out = []
    for ids, s, p in group_refs(cs):
        if len(ids) >= 2:
            out += [Ref(ids, R.choice(s))]
    if len(cs) >= 3:
        rest = [i for i, c in enumerate(cs) if not c["this"]]
        out.append(Ref(rest, R.choice(["the other one", "the other computer", "the other machine"])))
    # a shared stem that is nobody's full name
    stems = collections.defaultdict(list)
    for i, c in enumerate(cs):
        m = re.match(r"^(.*?)[- ]?(1|2|a|b)$", c["name"])
        if m and c["name"][len(m.group(1)):len(m.group(1)) + 1] in ("-", " "):
            stems[m.group(1)].append(i)
    names = {c["name"].lower() for c in cs}
    for stem, ids in stems.items():
        if len(ids) >= 2 and stem.lower() not in names:
            out += [Ref(ids, stem), Ref(ids, "the " + stem + " one")] * 4
    return out


# ---------------------------------------------------------------- patterns
# {A}/{B} are references, {is:A} etc. agree with their number.

def lines(s):
    return [x.strip() for x in s.strip().split("\n") if x.strip()]


ONLY = lines("""
only {A}
just {A}
{A} only
only use {A}
just use {A}
use only {A}
use {A} only
{A} and nothing else
use {A} and nothing else
just {A}, nothing else
{A}, that's it
{A} and that's all
stick to {A}
stick with {A} only
keep it to {A}
keep everything on {A}
limit yourself to {A}
restrict it to {A}
you can only use {A}
you may only use {A}
only {A} is allowed
nothing but {A}
use nothing but {A}
exclusively {A}
{A} exclusively
solely {A}
i only want you using {A}
i only want {A} used
i'd like just {A}
only {A} please, leave everything else alone
just {A}. leave the rest alone
{A}, not anything else
{A} and no other computer
no other computers, just {A}
everything should run on {A} alone
run it all on {A} and only there
the only one you can touch is {A}
the only thing you may use is {A}
only thing allowed: {A}
don't use anything but {A}
don't use anything except {A}
don't touch anything other than {A}
nothing except {A}
none of them except {A}
none but {A}
all off limits except {A}
everything is off limits apart from {A}
leave everything alone apart from {A}
you're limited to {A}
confine it to {A}
let's keep this to {A}
i'd rather it was just {A}
just let it run on {A}, no others
{A} is the only one i want in this
only give it {A}
""")

EXCEPT = lines("""
everything except {X}
all except {X}
all but {X}
everything but {X}
all of them except {X}
all of them but {X}
use everything except {X}
use all but {X}
use them all apart from {X}
anything except {X}
anything but {X}
any of them besides {X}
everything besides {X}
everything other than {X}
all of them, just not {X}
all of them minus {X}
everything minus {X}
use all of them but leave {X} out
use everything, but not {X}
use all of them, not {X} though
you can use everything apart from {X}
everything is fine except {X}
they're all fair game except {X}
all good except {X}
whatever you like except {X}
take all of them but skip {X}
skip {X}, use the rest
skip {X} and use everything else
leave {X} out, the rest are fine
not {X}, but all the others are ok
not {X}. everything else is yours
don't use {X}, use the rest
keep {X} out of it, everything else is fine
{X} {is:X} off limits, the rest are fair game
{X} {is:X} busy, use all the others
{X} {is:X} in the shop so use the rest
my brother is on {X}, everything else is free
i need {X} for work, take the rest
all the computers except {X}
every computer but {X}
every machine apart from {X}
use each of them except {X}
except {X}, use everything
apart from {X}, go wild
other than {X}, anything goes
besides {X}, use what you want
save {X}, use everything
exclude {X} and include all else
everyone but {X}
leave {X} alone and have the rest
you can have all of them; {X} {is:X} the exception
""")

BARE = lines("""
{A}
{A}
{A} please
use {A}
use {A}
you can use {A}
you may use {A}
go ahead and use {A}
{A} is fine
{A} works
{A} is good to go
{A} is free
{A} {is:A} available
{A} {is:A} free right now
let's use {A}
lets go with {A}
go with {A}
i'll say {A}
put it on {A}
run it on {A}
run things on {A}
have at {A}
{A} can help
{A} can be used
you have my permission for {A}
i'm happy for you to use {A}
feel free to use {A}
{A} would be good
{A} for sure
definitely {A}
yes, {A}
yeah {A}
ok use {A}
add {A}
count {A} in
include {A}
{A} is all yours
take {A}
{A}, go for it
try {A}
i pick {A}
my choice is {A}
i choose {A}
{A} should be fine to use
nobody's using {A}, help yourself
{A} {is:A} just sitting there, use it
sure, {A}
""")

NOT = lines("""
not {X}
not {X} please
don't use {X}
do not use {X}
dont touch {X}
leave {X} alone
leave {X} out
leave {X} out of this
keep off {X}
stay off {X}
stay away from {X}
hands off {X}
avoid {X}
skip {X}
exclude {X}
no {X}
never {X}
never use {X}
anything you do, don't run it on {X}
{X} {is:X} off limits
{X} {is:X} out
{X} {is:X} not an option
{X} {is:X} not available
{X} {is:X} unavailable today
{X} {is:X} busy
{X} {is:X} busy rendering
{X} {is:X} busy compiling something
{X} {is:X} in the middle of a video export
{X} {is:X} in the shop
{X} {is:X} at the repair place
{X} {is:X} broken
{X} {is:X} dying, let it rest
{X} {is:X} switched off and staying off
{X} {is:X} running low on battery, leave it be
{X} {is:X} overheating lately
{X} {is:X} for work only
{X} {is:X} my work property, can't run stuff on it
{X} {is:X} not mine
{X} {is:X} borrowed, so better not
my brother is on {X}
my sister is using {X} right now
my roommate is gaming on {X}
the kids are on {X}
my partner needs {X} today
i'm using {X} for a call, so no
i need {X} for something else
i'm taking {X} with me
someone else has {X} this week
i lent {X} to a friend
{X} {is:X} too slow, don't bother
{X} can't be used
you can't use {X}
you're not allowed on {X}
i don't want {X} involved
i'd rather you didn't use {X}
please keep {X} out
better not {X}
not on {X}
nothing on {X}
count {X} out
take {X} off the list
""")

BOTH = lines("""
use {A}, not {X}
use {A} but not {X}
{A}, not {X}
{A} but not {X}
{A} yes, {X} no
yes to {A}, no to {X}
not {X}, use {A}
not {X}. {A} instead
don't use {X}, use {A}
don't touch {X} but {A} is fine
leave {X} alone and use {A}
skip {X} and take {A}
{X} no, {A} yes
use {A} instead of {X}
use {A} rather than {X}
{A} over {X}, and i mean leave {X} alone
you can use {A} but stay off {X}
{A} {is:A} fine, {X} {is:X} off limits
{A} {is:A} free, {X} {is:X} busy
{X} {is:X} busy so use {A}
{X} {is:X} busy rendering, {A} {is:A} free
{X} {is:X} in the shop, use {A}
{X} {is:X} broken. {A} works though
my brother is on {X}, use {A}
the kids have {X}, you can have {A}
i need {X} for gaming tonight so run it on {A}
since {X} {is:X} at work with me, go with {A}
{X} {is:X} too old, {A} would be better
keep {X} out of it; {A} can help
include {A}, exclude {X}
add {A} and remove {X}
{A} in, {X} out
allow {A}, block {X}
go with {A} and forget {X}
never {X}, always {A}
anywhere on {A} is ok, nothing on {X}
""")

ALL = lines("""
all of them
all
all of em
use all of them
you can use all of them
use everything
everything
everything is fine
everything you've got
every one of them
every computer
every machine
all computers
all my computers
all of my machines
use whatever's there, all of it
use every last one
the whole lot
the lot
use the lot
all of the above
each and every one
all are fine
they're all fine
they are all free
they're all fair game
any and all of them
go wild, use them all
use them all
take them all
you have access to all of them
feel free to use all of them
all of them are yours
yes all of them
yep, all
include all of them
put all of them to work
i want every computer working on this
throw everything at it
the more the better, use all
full fleet
max out, all machines
no restrictions, use them all
none are off limits
nothing is off limits
there's no computer you can't use
don't leave any out
every single device
all devices
the whole bunch
combine all of them
""")
ALL2 = lines("""
both
both of them
use both
both are fine
both computers
both machines
you can use both
the two of them
use the pair
both please
""")

DELEGATE = lines("""
you choose
you pick
you decide
your call
up to you
it's up to you
dealer's choice
whatever you think
whatever you think is best
whatever works
whatever's best
whichever you like
whichever is fastest
whichever makes sense
pick for me
choose for me
decide for me
you know best
i don't care
i dont mind
doesn't matter to me
no preference
i have no preference
either way is fine by me
i'm not sure
im not sure
not sure honestly
no idea
i don't know
idk
dunno
beats me
hard to say, you decide
i'll leave it to you
leaving it in your hands
go with your recommendation
what you recommend is fine
do what you think is right
surprise me
i trust you
i trust your judgment
you're the expert
pick the best one
pick the best setup
use your judgement
whatever gives the best results
whatever is easiest
i couldn't tell you
can't decide
i'm undecided
meh, anything
i'm easy
don't mind either way
let the app figure it out
automatic is fine
just do the sensible thing
default is fine
go with the default
you figure it out
no strong feelings
i haven't a clue about this stuff
""")

QUESTION = lines("""
what do you mean?
which computers can you see?
why do you need to know?
what will you do with them?
will this slow my computer down?
does it matter which one i pick?
which one would you recommend?
which is the fastest?
what's the difference between them?
do they need to be on?
do they have to be plugged in?
is my data safe?
will my files be copied over?
can i change this later?
what happens if one goes to sleep?
how many can i choose?
does a gpu help?
do i need a graphics card for this?
how much memory will it take?
is it going to drain the battery?
can windows and mac work together?
what's {Q} used for?
can {Q} handle it?
is {Q} fast enough?
is {Q} any good for this?
would {Q} be a problem?
do you have access to {Q} already?
is {Q} connected?
is {Q} online right now?
how powerful is {Q}?
does {Q} have enough memory?
what would happen if i added {Q}?
should i include {Q}?
do you think {Q} is worth adding?
why is {Q} on the list?
what is {Q}?
which one is {Q} again?
will it wake {Q} up?
if i use {Q} can i still work on it?
could {Q} overheat?
are you asking about all of them?
what are my options?
can you list them again?
what's this for?
how does this work exactly?
do you mean for running the models?
what counts as a computer here?
is it free?
does it need internet?
who else can see what i run?
how long will it take?
can i just try one first?
wait, what's a lender?
sorry, can you explain?
huh?
what?
use them for what exactly?
if i say all, what happens?
would two be better than one?
is there a downside to using more?
""")

OFFTOPIC = lines("""
what's the weather like today
tell me a joke
i love your logo
my cat just walked on the keyboard
how do i change the theme to dark mode
what time is it
can you write me a poem
remind me to buy milk
i'm hungry
hello
hi there
good morning
thanks!
lol
asdfgh
test
testing 123
who made this app
what's 17 times 23
i need help with my taxes
book me a flight to lisbon
how do i cancel my subscription
play some music
did you watch the game last night
my printer isn't working
the wifi password is on the fridge
i just got a new chair
can you summarize this article for me
what is the capital of peru
the dishwasher is making a weird noise
never gonna give you up
brb
one sec, someone's at the door
ugh, long day
how are you
you're pretty cool
is pineapple on pizza ok
i should water the plants
translate hello into french
qwerty
....
send an email to my boss
what's a good recipe for dinner
i forgot my password
the font is too small
can you open my downloads folder
happy new year
my dog ate my homework
what model are you
show me pictures of otters
how tall is mount everest
""")

# Changed minds. Retracted choices count as excluded.
SWITCH = lines("""
use {X}... actually no, use {A}
use {X}. no wait, not that, {A}
{X}. actually no, {A}
{X} - scratch that, not {X}, {A}
i was going to say {X} but no, {A}
let's do {X}. hmm, on second thought leave {X} out and use {A}
use {X}, or rather don't, use {A} instead
{X}... nah, not {X}. {A}
put it on {X}. sorry, i meant {A}, not {X}
{X} is fine. oh wait, it's busy. {A} then
{X}, no, forget {X}, go with {A}
use {X} -- correction: {A}, not {X}
my first thought was {X} but keep off it, {A} instead
not {A}... no, i mean the opposite: not {X}, {A} is fine
don't use {A}. actually {A} is fine, it's {X} you shouldn't touch
""")
SWITCH_ONLY = lines("""
only {X}... actually no, only {A}
just {X}. wait, make that just {A}
only {X}. scratch that, only {A}
just {X}, no sorry, just {A}
i said {X} only but change it to {A} only
""")
RETRACT = lines("""
use {X}... actually no
{X}. actually, don't
you can use {X}. wait, no you can't
i was going to say {X} but better not
{X}, hmm, no, not that one
let's use {X}. on second thought, leave it out
{X} is fine... scratch that, keep off it
""")
RESTORE = lines("""
not {A}... actually {A} is fine
don't use {A}. wait, it's free now, go ahead
leave {A} alone. no, never mind, you can use it
{A} is busy. oh, it just finished, so use it
i was going to say not {A}, but sure, use it
""")
DOUBLE = lines("""
use {A}, actually not {A}, {X}, no wait, {A} after all and not {X}
{A}. no, {X}. no no, {A} was right, leave {X} out
not {X}, well ok {X}, no, definitely not {X}. {A} instead
""")

CONTRA = lines("""
use {A} but don't use {A}
{A}, but not {A}
only {A} and also don't touch {A}
{A} yes and {A} no
never use {A}. make sure you use {A}
everything except {A}, but definitely include {A}
all of them but none of them
use everything and use nothing
use only {A}. use only {B}
only {A}, and only {B}, one not both, i mean only each
{A} only, but also {B} only
leave {A} out but it has to run on {A}
i want {A} excluded and included
use {A}, keep off {A}
""")
CONTRA_PLAIN = {"all of them but none of them", "use everything and use nothing"}

OPEN = ["", "", "", "", "", "ok ", "okay, ", "hmm, ", "um ", "uh ", "so ", "well, ", "oh, ", "alright, ", "honestly, ",
        "hey, ", "right, ", "let's see, ", "hmm let me think... ", "good question. ", "ok so ", "for this one, ", "i think ",
        "if possible, ", "today ", "for now, "]
CLOSE = ["", "", "", "", "", "", ".", "!", " please", " thanks", " thank you", " for now", " i think", " today", " ok?",
         " if that's alright", " :)", " tbh", " pls", " thx", ", cheers", " for this", " at the moment", "..."]
ASIDE = ["", "", "", "", "", "", "", "", "", " (i'll be back later)", ". that should do it", ". sound good?",
         ". thanks for asking", ", if that makes sense", ". go ahead whenever"]
PROTECT = {"except", "besides"}


def typo_text(s):
    def fix(m):
        w = m.group(0)
        if len(w) >= 5 and w.lower() not in PROTECT and R.random() < .12:
            return misspell(w)
        return w
    return re.sub(r"[A-Za-z]+", fix, s)


def render(pattern, refs, typos, case):
    """Typos go into pattern words only, never into a reference."""
    pre, post = R.choice(OPEN), R.choice(CLOSE) if R.random() < .7 else R.choice(ASIDE)
    text = pre + pattern + post
    if pattern.endswith("?"):
        text = pre + pattern + R.choice(["", "", " just curious", " asking before i answer"])
        if R.random() < .25:
            text = text.replace("?", "")
    text = re.sub(r"\{([ABXQ])\} is\b", r"{\1} {is:\1}", text)
    for k, r in refs.items():
        text = text.replace("{is:%s}" % k, "are" if r.plural else "is")
    pieces = re.split(r"(\{[ABXQ]\})", text)
    out = ""
    for p in pieces:
        if re.fullmatch(r"\{[ABXQ]\}", p):
            out += refs[p[1]].text
        else:
            out += typo_text(p) if typos else p
    if any(r.plural for r in refs.values()):
        out = re.sub(r"\buse it\b", "use them", out)
        out = out.replace("it's busy", "they're busy").replace("keep off it", "keep off them").replace("leave it", "leave them")
    if case < .35:
        out = out.lower()
    elif case < .65:
        out = out[:1].upper() + out[1:]
    elif case < .68:
        out = out.upper()
    if R.random() < .05:
        out = out.replace("'", "")
    return out.strip()


# ---------------------------------------------------------------- items

def item(cs, reply, intent, allowed=(), excluded=()):
    labels = {c["name"]: "allowed" if i in allowed else "excluded" if i in excluded else "not_mentioned"
              for i, c in enumerate(cs)}
    use = []
    if intent in ("choice", "all"):
        ids = sorted(allowed) if allowed else [i for i in range(len(cs)) if i not in excluded]
        use = sorted(cs[i]["name"] for i in ids)
    return {"computers": cs, "reply": reply, "intent": intent, "labels": labels, "use": use}


def computers_for_refs():
    cs = make_computers()
    b = all_refs(cs)
    b["n"] = len(cs)
    return cs, b


ELSEWHERE = re.compile(r"brother|sister|roommate|kids|partner|taking|someone else|lent|in the shop|repair|switched off|broken|at work")


def gen_choice():
    cs, b = computers_for_refs()
    n = len(cs)
    everyone = set(range(n))
    form = R.choices(["only", "except", "bare", "not", "both", "switch", "switch_only", "retract", "restore", "double"],
                     [17, 15, 17, 18, 16, 8, 3, 2, 2, 2])[0]
    typos, case = R.random() < .35, R.random()
    pool = {"only": ONLY, "except": EXCEPT, "bare": BARE, "not": NOT, "both": BOTH, "switch": SWITCH,
            "switch_only": SWITCH_ONLY, "retract": RETRACT, "restore": RESTORE, "double": DOUBLE}[form]
    pat = R.choice(pool)

    def one(key, avoid=frozenset()):
        subj = "{is:%s}" % key in pat or re.search(r"\{%s\} (can|should|would|works|for)" % key, pat) is not None
        first = pick(b, avoid, subj)
        if first is None:
            return None
        # sometimes name two or three computers in one breath
        if R.random() < .2 and n >= 3:
            refs = [first]
            used = set(avoid) | first.ids
            for _ in range(2 if R.random() < .2 else 1):
                r = pick(b, frozenset(used), subj)
                if r is None or r.plural or len(used | r.ids) >= n:
                    break
                refs.append(r)
                used |= r.ids
            if len(refs) > 1:
                joiner = R.choice([" and ", " and ", " & ", " plus ", " and also "])
                text = ", ".join(x.text for x in refs[:-1]) + joiner + refs[-1].text
                return Ref(set().union(*(x.ids for x in refs)), text, plural=True, subj=all(x.subj for x in refs))
        return first

    if form in ("only", "bare", "restore"):
        a = one("A")
        if a is None:
            return None
        allowed, excluded = set(a.ids), everyone - a.ids if form == "only" else set()
        refs = {"A": a}
    elif form in ("except", "not", "retract"):
        x = one("X")
        if x is None:
            return None
        excluded, allowed = set(x.ids), everyone - x.ids if form == "except" else set()
        refs = {"X": x}
    else:
        x = one("X")
        if x is None:
            return None
        a = one("A", x.ids)
        if a is None or a.ids & x.ids:
            return None
        allowed = set(a.ids)
        excluded = everyone - a.ids if form == "switch_only" else set(x.ids)
        refs = {"A": a, "X": x}
    # nobody says a relative is on the very computer they are typing on
    here = next(i for i, c in enumerate(cs) if c["this"])
    if "X" in refs and here in refs["X"].ids and ELSEWHERE.search(pat):
        return None
    return item(cs, render(pat, refs, typos, case), "choice", allowed, excluded)


def gen_all():
    cs = make_computers()
    pat = R.choice(ALL2 if len(cs) == 2 and R.random() < .5 else ALL)
    return item(cs, render(pat, {}, R.random() < .35, R.random()), "all", set(range(len(cs))))


def gen_plain(intent, pool):
    def f():
        cs, b = computers_for_refs()
        pat = R.choice(pool)
        refs = {}
        if "{Q}" in pat:
            q = pick(b)
            while q is None or q.plural or not q.subj:
                q = pick(b)
            refs["Q"] = q
        return item(cs, render(pat, refs, R.random() < .3, R.random()), intent)
    return f


def gen_clarify():
    cs, b = computers_for_refs()
    typos, case = R.random() < .3, R.random()
    if R.random() < .27:
        pat = R.choice(CONTRA)
        refs = {}
        if pat not in CONTRA_PLAIN:
            a = pick(b, subj=True)
            if a is None or a.plural:
                return None
            refs["A"] = a
            if "{B}" in pat:
                c = pick(b, a.ids, subj=True)
                if c is None or c.plural:
                    return None
                refs["B"] = c
        return item(cs, render(pat, refs, typos, case), "clarify")
    amb = ambiguous_refs(cs)
    if not amb:
        return None
    r = R.choice(amb)
    pool, key = R.choice([(ONLY, "A"), (BARE, "A"), (BARE, "A"), (NOT, "X"), (NOT, "X"), (EXCEPT, "X")])
    return item(cs, render(R.choice(pool), {key: r}, typos, case), "clarify")


def main():
    plan = [(gen_choice, 9800), (gen_clarify, 1600), (gen_all, 700), (gen_plain("delegate", DELEGATE), 700),
            (gen_plain("question", QUESTION), 700), (gen_plain("off_topic", OFFTOPIC), 500)]
    items, seen = [], set()
    for gen, count in plan:
        made = 0
        while made < count:
            it = gen()
            if it is None:
                continue
            key = (it["reply"].lower(), it["intent"])
            if key in seen:
                continue
            seen.add(key)
            items.append(it)
            made += 1
    R.shuffle(items)

    for it in items:
        names = [c["name"] for c in it["computers"]]
        assert 2 <= len(names) <= 6 and len({x.lower() for x in names}) == len(names)
        assert sum(c["this"] for c in it["computers"]) == 1
        assert set(it["labels"]) == set(names)
        assert "{" not in it["reply"]

    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(items, f, ensure_ascii=False)
    print("items", len(items))
    print("intents", dict(collections.Counter(i["intent"] for i in items)))
    print("computers per item", dict(sorted(collections.Counter(len(i["computers"]) for i in items).items())))
    print("labels", dict(collections.Counter(v for i in items for v in i["labels"].values())))
    print("patterns", sum(map(len, [ONLY, EXCEPT, BARE, NOT, BOTH, ALL, ALL2, DELEGATE, QUESTION, OFFTOPIC,
                                    SWITCH, SWITCH_ONLY, RETRACT, RESTORE, DOUBLE, CONTRA])))


if __name__ == "__main__":
    main()
