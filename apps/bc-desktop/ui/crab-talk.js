// Hermit's side of the conversation: it remembers what was said, asks only for what it is
// missing, and writes each reply here from facts. Nothing it says is invented: sizes come
// from the planner's list, fits from the planner, speeds only from measured computers. It
// changes nothing itself; it returns an action for crab.js to do once the person agrees.
// No page: everything it needs from the app is handed in, so tests can hand in their own.

(() => {
const read = typeof module !== "undefined" ? require("./crab-read.js").read : window.crabRead;

// Of the memory in a computer that is not here to be measured, what is taken as free.
const FREE_SHARE = 0.75;

// The planner's names for the models Hermit suggests, largest first, with what people call them.
const NAMES = {
  "llama-3.3-70b": "Llama 3.3 70B",
  "qwen3.6-35b-a3b": "Qwen3.6 35B",
  "qwen3.6-35b-a3b-q3": "Qwen3.6 35B (3-bit)",
  "qwen3.8-27b": "Qwen3.8 27B",
  "qwen3.5-9b": "Qwen3.5 9B",
  "qwen3-8b": "Qwen3 8B",
  "qwen3.5-4b": "Qwen3.5 4B",
  "qwen3.5-2b": "Qwen3.5 2B",
  "qwen3.5-0.8b": "Qwen3.5 0.8B",
  "qwen2.5-72b": "Qwen2.5 72B",
  "qwen2.5-32b": "Qwen2.5 32B",
  "hermes-3-405b": "Hermes 3 405B",
};
const SMALL = ["qwen3.5-4b", "qwen3.5-2b", "qwen3.5-0.8b"];
// What is tried for each wish, first that fits.
const WISH = {
  balanced: ["qwen3.6-35b-a3b", "qwen3.6-35b-a3b-q3", "qwen3.5-9b", ...SMALL],
  good: ["qwen3.8-27b", "qwen3.6-35b-a3b-q3", "qwen3.5-9b", ...SMALL],
  fast: SMALL,
  many: ["qwen3-8b", ...SMALL],
};
// "Bigger" and "smaller" walk this.
const BY_SIZE = ["llama-3.3-70b", "qwen3.6-35b-a3b", "qwen3.6-35b-a3b-q3", "qwen3.8-27b", "qwen3.5-9b", "qwen3-8b", "qwen3.5-4b", "qwen3.5-2b", "qwen3.5-0.8b"];

const USE = { chat: "chatting", code: "writing code", docs: "long documents", reasoning: "harder questions" };
const WHY_WISH = { balanced: "a balance of speed and quality", good: "the best answers", fast: "quick replies", many: "many requests at once" };

const gb = (n) => `${n < 10 ? Number(n.toFixed(1)) : Math.round(n * 10) / 10} GB`;
const andList = (a) => (a.length < 2 ? a.join("") : `${a.slice(0, -1).join(", ")} and ${a[a.length - 1]}`);

function describe(list) {
  if (list.every((x) => x === list[0])) return list.length === 1 ? `${/^(8|11|18|8\d)$/.test(list[0]) ? "an" : "a"} ${list[0]} GB computer` : `${list.length} computers with ${list[0]} GB each`;
  return `computers with ${andList(list.map((x) => `${x} GB`))}`;
}

const freshFacts = () => ({ use: null, matters: null, hw: null, exclude: null, model: null, limit: null, alone: false, run: false });

function create(env) {
  let facts = freshFacts();
  // What was last asked or offered: "" | "use" | "ram" | "confirm" | "nav" | "what".
  let asked = "";
  let proposal = null;
  let nav = null;
  let past = [];
  let applied = false;
  let asks = {};
  let misses = 0;
  let turn = 0;
  let settingUp = false;

  // A different wording each time, the same for the same conversation.
  const vary = (...ways) => ways[turn % ways.length];

  const others = () => env.computers().filter((p) => !p.local);

  function reset() {
    facts = freshFacts();
    asked = "";
    proposal = null;
    nav = null;
    past = [];
    applied = false;
    asks = {};
    misses = 0;
  }

  const ask = (what, text) => {
    asked = what;
    asks[what] = (asks[what] || 0) + 1;
    return { text };
  };

  const offer = (to, text) => {
    nav = to;
    asked = "nav";
    return { text };
  };

  // ---- Setting up, as the app really does it ----

  const PAIRING = "Install Sidle on the other computer. When it asks where your account lives, give it the code under the + beside Run on (or pick this computer from its network list), and sign in with the same account. Turn on Lend this device there, then press Pair here and type the code it shows on that computer.";

  function setupSteps() {
    const paired = others();
    if (!paired.length) return offer("pair", `${PAIRING} ${vary("Say “show me” and I'll open the first step.", "Want me to open the first step? Just say “show me”.")}`);
    const off = paired.filter((p) => !p.online);
    if (off.length === paired.length) return offer("pair", `${andList(off.map((p) => p.name))} ${off.length === 1 ? "is" : "are"} paired but not answering. Open Sidle there and turn on Lend this device.`);
    if (proposal?.kind === "mesh" && !applied) {
      asked = "confirm";
      return { text: "Your computers are ready. Say “yes” and I'll fill in the Mesh page; then you press Start there." };
    }
    return offer("mesh", `${andList(paired.map((p) => p.name))} ${paired.length === 1 ? "is" : "are"} paired already. Next: pick a model on the Mesh page and press Start. Tell me what it's for and I'll pick one, or say “show me”.`);
  }

  // What to do after a model was sized for computers that were only described.
  function nextFor(count) {
    if (count < 2 || settingUp) return "";
    return others().length ? "Say “use my computers” and I'll check the paired ones for real." : "First the computers need pairing; ask me how.";
  }

  // ---- Choosing a model ----

  const wish = () => facts.matters || "balanced";
  const nameOf = (model) => NAMES[model] || model;

  // The models worth trying, in order, and whether "bigger" or "smaller" was asked. A step
  // is only one if the size really changes.
  async function candidates(size) {
    if (facts.model) return [facts.model];
    if (size === "biggest") return BY_SIZE;
    if (size && proposal?.model) {
      const at = BY_SIZE.indexOf(proposal.model);
      if (at >= 0) {
        const sizes = new Map((await env.fits([])).map((f) => [f.name, f.gb]));
        const from = sizes.get(proposal.model);
        const smaller = size === "smaller";
        return (smaller ? BY_SIZE.slice(at + 1) : BY_SIZE.slice(0, at).reverse()).filter((m) => (smaller ? sizes.get(m) < from * 0.85 : sizes.get(m) > from * 1.1));
      }
    }
    return WISH[wish()];
  }

  const assumed = () => {
    const said = [];
    if (facts.use) said.push(`for ${USE[facts.use]}`);
    if (facts.matters && facts.matters !== "balanced") said.push(`leaning to ${WHY_WISH[facts.matters]}`);
    return said.join(", ");
  };

  // Said once: what would make the pick better.
  const missing = () => {
    if (facts.use || facts.matters || asks.missing) return "";
    asks.missing = 1;
    return "Tell me what it's for, or whether speed or quality matters more, and I'll adjust.";
  };

  // For computers the person described.
  async function sizeDescribed(size) {
    const hw = facts.hw;
    // "Two computers", and two are here: measure those and ask nothing.
    if (!hw.list && hw.count && others().filter((p) => p.ready).length + 1 === hw.count) {
      facts.hw = null;
      return sizePaired(size);
    }
    if (!hw.list) {
      return [ask("ram", hw.count === 1 ? "How much memory (RAM) does it have?" : hw.count ? `How much memory (RAM) does each of the ${hw.count} have?` : "How much memory (RAM) do they have? The graphics card's memory doesn't count toward what fits.")];
    }
    const list = hw.list;
    const free = list.map((x) => x * FREE_SHARE);
    const fits = await env.fits(free);
    const by = new Map(fits.map((f) => [f.name, f]));
    const room = (m) => by.get(m)?.needs && (!facts.limit || by.get(m).gb <= facts.limit);
    const tried = await candidates(size);
    const model = tried.find(room);
    const assume = `I assume about three quarters of the memory is free (${andList([...new Set(free)].map((x) => gb(x)))}${new Set(free).size === 1 && free.length > 1 ? " on each" : ""}).`;
    if (!model) {
      if (size && proposal) {
        const next = tried.map((m) => by.get(m)).find(Boolean);
        return [{ text: size === "bigger" ? `Nothing bigger on my list fits ${describe(list)}${next ? `: ${nameOf(next.name)} is ${gb(next.gb)}` : ""}. ${nameOf(proposal.model)} stays my pick.` : `${nameOf(proposal.model)} is already the smallest I'd suggest.` }];
      }
      proposal = null;
      const smallest = by.get("qwen3.5-0.8b");
      return [{ text: facts.limit ? `Nothing on my list is under ${gb(facts.limit)} and worth running there. The smallest is ${gb(smallest.gb)}.` : `Nothing on my list fits ${describe(list)}. The smallest model is ${gb(smallest.gb)}. ${assume}` }];
    }
    const fit = by.get(model);
    const split = fit.needs > 1
      ? `It needs ${fit.needs === list.length ? (list.length === 2 ? "both of them" : `all ${list.length}`) : `${fit.needs} of them`} together`
      : list.length > 1 ? "One of them can hold it" : "It fits on it";
    if (size) facts.model = model;
    proposal = { kind: "link", model, url: fit.url, gb: fit.gb, needs: fit.needs, list, fits };
    applied = false;
    asked = "confirm";
    const why = assumed();
    const lines = [
      `${vary("For", "With", "On")} ${describe(list)}, ${vary("I'd run", "my pick is", "go with")} ${nameOf(model)} (${gb(fit.gb)})${why ? `, ${why}` : ""}. ${split}. ${assume}`,
    ];
    if (hw.gpu) lines.push("A graphics card makes it faster, but what fits is decided by the computer's RAM.");
    if (hw.assumedOne) lines.push("I took that as one computer; tell me if there are more.");
    const next = [nextFor(fit.needs), missing()].filter(Boolean).join(" ");
    if (next) lines.push(next);
    return [{ text: lines.join(" ") }, { text: vary("Want it filled in on the Mesh page? Nothing downloads until you press Start.", "Shall I put it in the Mesh page's model box? Nothing downloads until you press Start."), proposal: true }];
  }

  // For the computers that are really here.
  async function sizePaired(size) {
    await env.measure();
    const mesh = env.mesh();
    if (mesh.locked) return [offer("mesh", "A model is being served, so I change nothing now. Press Stop on the Mesh page first. Say “show me” to go there.")];
    const pcs = env.computers();
    if (!pcs.find((p) => p.local)?.measured) return [ask("what", "I couldn't measure this computer just now. Ask me again in a moment, or tell me how much memory it has.")];
    const rest = pcs.filter((p) => !p.local);
    const left = new Set(facts.exclude || []);
    const silent = rest.filter((p) => !left.has(p.id) && !p.ready);
    const take = facts.alone ? [] : rest.filter((p) => !left.has(p.id) && p.ready);
    let chosen = null;
    let plan = null;
    for (const model of await candidates(size)) {
      const got = await env.plan(model, wish() === "many", take.map((p) => p.id));
      if (got.pipelines.length && (!facts.limit || got.gb <= facts.limit)) {
        chosen = model;
        plan = got;
        break;
      }
    }
    if (!chosen) {
      if (size && proposal) return [{ text: size === "bigger" ? `Nothing bigger on my list fits these computers right now, so ${nameOf(proposal.model)} stays.` : `${nameOf(proposal.model)} is already the smallest I'd suggest.` }];
      proposal = null;
      return [{ text: facts.model ? `${nameOf(facts.model)} doesn't fit in the memory free right now${take.length ? "" : " on this computer"}. Close some programs, pair another computer, or let me pick a smaller one.` : "Nothing on my list fits in the memory free right now. Close some programs or pair another computer, then ask again." }];
    }
    if (size) facts.model = chosen;
    const throughput = wish() === "many";
    const byHand = rest.some((p) => left.has(p.id)) || !!facts.alone && rest.length > 0;
    proposal = {
      kind: "mesh", model: chosen, plan, gb: plan.gb, throughput, byHand,
      ids: take.map((p) => p.id), me: pcs.find((p) => p.local).id,
      theirs: take.filter((p) => p.shared).map((p) => p.name),
      left: rest.filter((p) => left.has(p.id)).map((p) => p.name),
    };
    applied = false;
    asked = "confirm";
    const on = plan.pipelines.flatMap((x) => x.stages).map((s) => s.device);
    const who = [...new Set(on)];
    const why = assumed();
    const lines = [`${vary("I'd run", "My pick is", "Go with")} ${nameOf(chosen)} (${gb(plan.gb)})${why ? ` ${why}` : ""} on ${andList(who.map((n) => (n === "This computer" ? "this computer" : n)))}, from the memory they have free now.`];
    const excluded = rest.filter((p) => left.has(p.id)).map((p) => p.name);
    if (excluded.length) lines.push(`I left out ${andList(excluded)}, as you asked.`);
    if (!rest.length) lines.push("Only this computer is here; pair another and I can go bigger.");
    else if (silent.length) lines.push(`${andList(silent.map((p) => p.name))} ${silent.length === 1 ? "isn't" : "aren't"} answering, so I planned without ${silent.length === 1 ? "it" : "them"}.`);
    const miss = missing();
    if (miss) lines.push(miss);
    return [{ text: lines.join(" ") }, { text: vary("Should I fill it in? Nothing starts until you press Start.", "Say “yes” or press Apply to fill it in. Starting stays with you."), proposal: true }];
  }

  async function recommend(size, mine) {
    // Nothing is known at all: one question, once.
    if (!size && !facts.hw && !facts.model && !facts.use && !facts.matters && !facts.limit && !facts.alone && !facts.exclude && !asks.use && !mine) {
      return [ask("use", `${vary("Sure.", "Happy to.", "Let's find one.")} What will you use it for? You can also just tell me what computers you have, like “two with 16 GB”.`)];
    }
    return facts.hw ? sizeDescribed(size) : sizePaired(size);
  }

  // "Can I run the 70B?"
  async function fitQuestion(model) {
    const name = nameOf(model);
    if (facts.hw?.list) {
      const fits = await env.fits(facts.hw.list.map((x) => x * FREE_SHARE));
      const f = fits.find((x) => x.name === model);
      if (!f) return [{ text: `I don't know ${name}'s size. Paste its link on the Mesh page and the planner reads the real one.` }];
      if (!f.needs) return [{ text: `No. ${name} is ${gb(f.gb)}, too big for ${describe(facts.hw.list)} with about three quarters of the memory free. Ask me for one that fits.` }];
      return [{ text: `Yes. ${name} is ${gb(f.gb)} and fits ${describe(facts.hw.list)}${f.needs > 1 ? `, spread over ${f.needs}` : ""}, if about three quarters of the memory is free. Say “use it” and I'll fill it in.` }, propose(model, f, facts.hw.list)];
    }
    await env.measure();
    const pcs = env.computers();
    const take = pcs.filter((p) => !p.local && p.ready);
    const plan = await env.plan(model, false, take.map((p) => p.id));
    if (!plan.pipelines.length) return [ask("what", `Not right now. ${name} is ${gb(plan.gb)}, more than ${take.length ? "your computers have" : "this computer has"} free. If you're planning new ones, tell me their memory.`)];
    facts.model = model;
    return sizePaired();
  }

  function propose(model, f, list) {
    proposal = { kind: "link", model, url: f.url, gb: f.gb, needs: f.needs, list };
    applied = false;
    asked = "confirm";
    return { text: "Should I put it in the Mesh page's model box? Nothing downloads until you press Start.", proposal: true };
  }

  // ---- Where to run a project ----

  async function suggestRun(named) {
    const { folder, selected, macs } = env.project();
    if (!folder) return [offer("run-page", "Choose the project folder on New run first, then ask me again. Say “show me” and I'll take you there.")];
    const ready = macs.filter((m) => m.paired && m.online);
    if (!ready.length) return [offer("pair", `No paired computer is online to run it. ${others().length ? "Open Sidle on one and turn on Lend this device." : "Ask me how to pair one."}`)];
    const { only, kind } = await env.needs(folder);
    const fit = ready.filter((m) => !only || m.kind === only);
    const system = only === "mac" ? "Mac" : "PC";
    if (!fit.length) return [{ text: `This project needs a ${system}, and none is paired and online.` }];
    const best = fit.find((m) => named.includes(m.name)) || fit.find((m) => m.name === selected) || fit.find((m) => m.nearby) || fit[0];
    const why = only ? `This ${kind} project needs a ${system}. ` : "";
    if (best.name === selected) {
      proposal = null;
      asked = "";
      return [{ text: `${why}${best.name} is already selected, and it's online. Press Run when you're ready.` }];
    }
    proposal = { kind: "run", name: best.name, was: selected };
    applied = false;
    asked = "confirm";
    return [{ text: `${why}I'd run it on ${best.name}: it's paired and online${best.nearby ? ", on this network" : ""}. Should I select it? Your command stays as it is.`, proposal: true }];
  }

  // ---- Other things people ask ----

  function why() {
    if (!proposal || proposal.kind === "run") return { text: proposal ? `${proposal.name} is paired and online, which is what a run needs.` : "Ask me for a model first and I'll say why I picked it." };
    const name = nameOf(proposal.model);
    if (proposal.kind === "link") {
      const bigger = BY_SIZE.slice(0, Math.max(0, BY_SIZE.indexOf(proposal.model))).reverse().map((m) => proposal.fits?.find((f) => f.name === m)).find(Boolean);
      const usable = proposal.list.map((x) => x * FREE_SHARE);
      const pinned = facts.model === proposal.model ? "it's the one you steered to" : `it's the first on my list for ${WHY_WISH[wish()]} that fits`;
      return { text: `${name} is ${gb(proposal.gb)}, and ${pinned} with about ${andList([...new Set(usable)].map(gb))} free${usable.length > 1 ? " on each computer" : ""}. ${bigger ? (bigger.needs ? `${nameOf(bigger.name)} (${gb(bigger.gb)}) also fits; say “bigger” if you want it.` : `The next one up, ${nameOf(bigger.name)} (${gb(bigger.gb)}), doesn't fit.`) : ""}`.trim() };
    }
    return { text: `${name} is ${gb(proposal.gb)}: the first model for ${WHY_WISH[wish()]} that the planner can fit in the memory free right now.` };
  }

  function speed() {
    if (proposal?.kind === "mesh") {
      const p = proposal.plan.pipelines[0];
      return { text: `The planner estimates about ${Math.round(p.token_ms)} ms a token for ${nameOf(proposal.model)}, from what these computers measured. You see the real speed once it runs.` };
    }
    return { text: "I only give speeds from computers that have been measured. Pair them and ask for a model, and I'll give the planner's estimate." };
  }

  function list() {
    return { text: "I choose among Llama 3.3 70B, Qwen3.6 35B, Qwen3.8 27B, Qwen3.5 9B, Qwen3 8B and smaller Qwen3.5 ones down to 0.8B. The Mesh page can also run other GGUF models from a link. Ask “can I run the 70B?” to check one." };
  }

  function status() {
    const pcs = env.computers();
    const rest = pcs.filter((p) => !p.local);
    if (!rest.length) return { text: "Only this computer so far. Ask me how to add another." };
    const line = rest.map((p) => `${p.name} (${p.online ? (p.freeGb ? `${gb(p.freeGb)} free` : "online") : "offline"})`);
    return { text: `This computer and ${andList(line)}.` };
  }

  function topic(name) {
    switch (name) {
      case "greet": return { text: vary("Hi. What are you trying to do?", "Hello. Want a model picked, help setting up, or a place to run a project?") };
      case "thanks": return { text: vary("You're welcome.", "Any time.", "Glad to help.") };
      case "about": return { text: "I'm Hermit. I can pick a model for your computers, or for ones you describe, explain how to set them up, and suggest where to run a project. I never start, stop or pair anything." };
      case "privacy": return { text: "I run on this computer, and what you type to me stays here. A model you start is downloaded from its web address into memory, and in a mesh every computer taking part can see what passes through it." };
      case "share": return { text: "To let someone without your account run jobs here: Settings, under Sharing, turn on Share this device and create an invite. They paste it under + beside Run on. For them to use it in a Mesh, also turn on Let guests use this device in their Mesh." };
      case "act": return offer("mesh", "I don't start, stop, pair or approve anything; those stay with you. Start and Stop are on the Mesh page, and Pair is beside the computer under Run on. Say “show me” for Mesh.");
      case "hf": return offer("mesh", "On the Mesh page, paste a GGUF model's Hugging Face page or file link, or press Connect Hugging Face to search by name. Say “show me” to go there.");
      case "speed": return speed();
      case "why": return why();
      case "list": return list();
      case "status": return status();
      case "setup": return setupSteps();
      case "trouble": return { text: "Check that Sidle is open on the other computer, signed in to the same account, with Lend this device on. Press Pair here, then type the code this computer shows into the request under This device over there. Three wrong codes drop the request; press Pair again." };
      case "oom": return { text: "Then it needs a smaller model or more memory. Say “smaller”, close some programs, or add a computer and ask me again." };
      case "os": return { text: "Sidle runs on Mac and Windows, and either can borrow from the other. I don't know of a version for anything else." };
      case "after": return { text: "Yes only fills in the page. Nothing downloads or starts until you press Start, and “undo” puts it back." };
      default: return null;
    }
  }

  // "How much memory for the 70B?"
  async function howMuch(model) {
    const f = (await env.fits([])).find((x) => x.name === model);
    if (!f) return { text: `I don't know ${nameOf(model)}'s size. Paste its link on the Mesh page and the planner reads it.` };
    // The planner fills 85% of what is free.
    const total = Math.ceil(f.gb / (FREE_SHARE * 0.85));
    return { text: `${nameOf(model)} is ${gb(f.gb)}. I'd want about ${total} GB of memory in total, across one computer or several, assuming three quarters of it is free. Tell me what you have and I'll check.` };
  }

  // ---- A turn ----

  // The text model's reading, where it is sure, fills what the words alone did not say.
  function merge(r, model) {
    if (!model) return r;
    const sure = (x) => (x?.sure ? x.label : null);
    // Where the words already say what is being asked, the model does not add wishes.
    const settled = r.topic || r.yes || r.no || r.reset || r.undo;
    const worded = r.use || r.matters || r.hw || r.size || r.model || r.exclude || r.include || r.run;
    const off = !worded && sure(model.topic) === "off_topic";
    const use = settled || off ? null : sure(model.use), priority = settled || off ? null : sure(model.priority), about = sure(model.topic), confirm = sure(model.confirm), size = sure(model.size);
    // It only adds what nobody has said: it never changes a wish already stated, and
    // "balanced" is what happens anyway.
    if (["chat", "code", "docs", "reasoning", "writing"].includes(use) && (!facts.use || asked === "use")) r.use ||= use === "writing" ? "chat" : use;
    if (use === "run_job" || about === "run") r.run ||= !r.wantsModel && !r.hw;
    if (["fast", "quality", "many"].includes(priority) && !facts.matters) r.matters ||= priority === "quality" ? "good" : priority;
    if (use === "any" || use === "delegate" || priority === "any" || priority === "delegate") r.any = true;
    // Words that already ask for something are not turned into a question by the model.
    if (!r.topic && !r.run && !worded) {
      if (["setup", "why", "about", "greet", "thanks"].includes(about)) r.topic = about;
      else if (about === "models") r.wantsModel = true;
      else if (about === "need") r.wantsModel ||= !!(r.use || r.matters || r.hw);
    }
    // Forgetting cannot be taken back, so only a short message that asks nothing else does it.
    if (about === "reset" && !worded && r.t.length < 30) r.reset = true;
    if (asked === "confirm" || asked === "nav") {
      if (confirm === "yes" && !r.no && !r.size && !r.hw && r.t.length < 40) r.yes = true;
      if (confirm === "no" && !r.yes) r.no = true;
    }
    if (size === "smaller" || size === "bigger") r.size ||= size;
    const c = model.computers;
    if (c?.sure && c.mentioned && ["choice", "all"].includes(c.intent) && !r.hw && !r.exclude && !r.include) {
      const pcs = env.computers();
      const used = new Set(c.used.map((i) => pcs[i]?.id));
      r.include = pcs.filter((p) => !p.local && used.has(p.id)).map((p) => p.id);
      r.exclude = pcs.filter((p) => !p.local && !used.has(p.id)).map((p) => p.id);
    }
    return r;
  }

  const save = () => past.push({ facts: structuredClone(facts), proposal, asked, asks: { ...asks } });

  async function say(text, model = null) {
    turn++;
    const computers = env.computers();
    let r = read(text, { computers, known: facts.hw, asked: asked === "ram" && !facts.hw?.count ? "ram" : asked === "count" ? "count" : asked });
    r = merge(r, model);
    const out = (...messages) => ({ messages: messages.flat() });
    if (!r.t) return out();

    if (r.reset) {
      reset();
      return { messages: [{ text: "Forgotten. What do you need?" }], action: "reset" };
    }
    if (r.undo) {
      if (applied) {
        applied = false;
        return { messages: [{ text: "Undone. The page is as it was." }], action: "undo" };
      }
      const before = past.pop();
      if (!before) return out({ text: "There's nothing to undo yet." });
      ({ facts, proposal, asked, asks } = before);
      return out({ text: proposal ? `Back to ${proposal.kind === "run" ? proposal.name : nameOf(proposal.model)}.` : "Taken back." }, proposal ? { text: "Say “yes” to fill it in.", proposal: true } : []);
    }

    if (r.chore) {
      misses = 0;
      return out({ text: "I only help choose and set up models. The Agent page is where a running model does that kind of work." });
    }
    if (r.topic === "need" && r.model) {
      misses = 0;
      return out(await howMuch(r.model));
    }
    if (r.topic === "need") r.topic = null, r.wantsModel = true;
    // "How do I use my two computers together?" is about setting up; sizes can come after.
    if (r.topic === "setup" && r.hw && !r.hw.list && !r.wantsModel) {
      save();
      facts.hw = { ...r.hw };
      misses = 0;
      const steps = setupSteps();
      return out(steps, { text: "Tell me how much memory each has and I'll pick a model for them." }, (asked = "ram") && []);
    }

    const changes = r.hw || r.use || r.matters || r.size || r.model || r.limit || r.alone || r.exclude || r.include || r.run || r.mine;
    if (asked === "nav" && (r.yes || r.show)) {
      asked = "";
      return { messages: [{ text: "Here you go." }], action: `nav:${nav}` };
    }
    if (r.show && !changes) {
      const to = proposal?.kind === "run" || facts.run ? "run-page" : others().length ? "mesh" : "pair";
      return { messages: [{ text: "Here you go." }], action: `nav:${to}` };
    }
    // "Sure" to "what's it for?" leaves the choice to Hermit.
    if (r.yes && asked === "use") r.any = true;
    if (r.yes && !changes && asked !== "use") {
      misses = 0;
      if (proposal && asked === "confirm") {
        asked = "";
        applied = true;
        const done = proposal.kind === "run" ? `${proposal.name} is selected. Press Run when you want it.` : "Filled in. Press Start on the Mesh page when you want it.";
        return { messages: [{ text: `${done} Say “undo” to put it back.` }], action: "apply", done };
      }
      return out({ text: applied ? "Already filled in. The last step is yours." : "Yes to what? Tell me what you need." });
    }
    if (r.no && !changes) {
      misses = 0;
      const was = asked;
      asked = "";
      return out({ text: was === "confirm" ? "Left as it was. Tell me what to change: the size, speed or quality, or which computers." : was === "nav" ? "All right. Anything else?" : "All right. Tell me what you need." });
    }
    // A wish about a model or computers, not a question about Sidle.
    if (r.avoidsThis) return out({ text: "This computer always takes part: the model is served from it." });

    const answering = (asked === "use" && (r.any || r.use || r.matters)) || (asked === "ram" && r.hw);
    const wants = r.wantsModel || r.hw || r.use || r.matters || r.size || r.model || r.limit || r.alone || r.exclude || r.include || r.mine || answering;

    // Questions about things, with nothing new to size.
    if (r.topic && !r.hw && !r.size && !answering && !(r.topic === "setup" && r.run) && !(r.topic === "why" && r.matters && !proposal)) {
      misses = 0;
      // "How do I set up two 24 GB machines" is sized first; a bare "which models" is not.
      if (r.topic === "setup" || r.topic !== "greet" || !wants) {
        const answer = topic(r.topic);
        if (answer) return out(answer);
      }
    }

    if (changes || wants || r.topic) save();
    if (r.mine) {
      facts.hw = null;
      facts.model = null;
    }
    if (r.hw) {
      facts.hw = { ...r.hw };
      facts.model = null;
      facts.run = false;
    }
    if (r.use) facts.use = r.use;
    if (r.matters) {
      if (r.matters !== facts.matters) facts.model = null;
      facts.matters = r.matters;
    }
    if (r.any && asked === "use") asks.use = 1;
    if (r.model) facts.model = r.model;
    if (r.size) facts.model = null;
    if (r.alone || r.exclude || r.include || r.limit) facts.model = r.model || null;
    if (r.limit) facts.limit = r.limit;
    if (r.alone) facts.alone = true;
    if (r.exclude) {
      facts.exclude = r.exclude;
      facts.alone = false;
    } else if (r.include) {
      facts.exclude = (facts.exclude || []).filter((id) => !r.include.includes(id));
      facts.alone = false;
    }

    const named = (r.named || []).map((id) => computers.find((p) => p.id === id)?.name).filter(Boolean);
    if (r.run || (facts.run && !r.wantsModel && !r.hw && !r.model && named.length)) {
      facts.run = true;
      misses = 0;
      return out(await suggestRun(named));
    }
    if (r.family && !r.model && !["qwen", "llama", "hermes"].includes(r.family)) {
      misses = 0;
      return out({ text: `I don't pick ${r.family} models. If one has a GGUF file this engine can run, paste its link on the Mesh page and the planner sizes it.` });
    }
    if (r.model && (r.fitQuestion || !facts.hw)) {
      misses = 0;
      return out(await fitQuestion(r.model));
    }
    if (wants || answering) {
      misses = 0;
      facts.run = false;
      settingUp = r.topic === "setup";
      const messages = await recommend(r.size, r.mine);
      if (r.topic === "setup") messages.push(setupSteps());
      return out(messages);
    }

    // Nothing understood. Say so once, then be plain about what works.
    misses++;
    if (asked === "use" && misses === 1) return out({ text: "I didn't catch that. Chatting, writing code, long documents? Or say “you pick”." });
    if (asked === "confirm") return out({ text: `${vary("I didn't catch that.", "That one's outside what I know.")} Say “yes” to fill it in, “no” to leave it, or tell me what to change.`, proposal: true });
    if (asked === "ram") return out({ text: "I need the memory as a number, like “16 GB”." });
    return out({ text: misses > 1 ? "I'm only good with models, computers and where to run things. Try “how do I set it up” or “a model for two 16 GB laptops”." : vary("I can't help with that one. I know models, your computers, and setting Sidle up.", "That's outside what I know. Ask me about models, computers or setting up.") });
  }

  return {
    say,
    reset,
    // What Apply does, and what it is, for the view.
    proposal: () => proposal,
    asked: () => (asked === "use" ? "use" : asked === "confirm" ? "confirm" : ""),
    applied() {
      applied = true;
      asked = "";
    },
    undone() {
      applied = false;
    },
    name: (model) => nameOf(model),
    facts: () => facts,
  };
}

if (typeof module !== "undefined") module.exports = { create, NAMES, BY_SIZE, WISH };
else window.crabTalk = { create, NAMES };
})();
