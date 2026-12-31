// The crab: a bot in the corner of the window that asks a few questions, then suggests a
// model and the computers for it, or where to run a project. It only reads until Apply,
// and it never starts, stops or pairs anything. Its sentences are fixed. A typed message
// is read by a small model on this computer (crab.rs), with crab-read.js's keywords for
// what the model is not asked and until it is here. Own scope, like mesh.js.

(() => {
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

// Its own drawing, one colour, on a pixel grid like the computers' (pixel.js).
const CRAB = [
  ".##..........##.",
  "#..#........#..#",
  "#.##........##.#",
  ".###........###.",
  "..##..####..##..",
  "...##########...",
  "...##.####.##...",
  "...##########...",
  "....########....",
  "..#..........#..",
  ".#..#......#..#.",
  "....#......#....",
];
const crab = `<svg class="crab-px" viewBox="0 0 16 12" aria-hidden="true"><path d="${CRAB.map((r, y) => [...r].map((c, x) => (c === "#" ? `M${x} ${y}h1v1h-1z` : "")).join("")).join("")}"/></svg>`;

// The models the crab chooses between, largest first: open Qwen3 files in 4 bits.
const MODELS = ["14B", "8B", "4B", "1.7B", "0.6B"].map((size) => ({
  name: `Qwen3 ${size}`,
  link: `https://huggingface.co/unsloth/Qwen3-${size}-GGUF`,
}));

const USE = { chat: "Chatting", code: "Writing code", docs: "Long documents" };
const MATTERS = { fast: "Quicker replies", good: "Better answers", many: "Many requests at once" };
// Only ever typed: there is no button for it.
const BALANCED = "A balance of speed and quality";

const fresh = () => ({ turns: [], answers: {}, at: "start", phase: "asking", say: "", choices: null, misses: 0, plan: null, problem: null });
let S = fresh();
// The newest thing being worked out; answers to older ones are dropped.
let asked = 0;
let undo = null;
// Where the text model stands: absent, downloading, ready or failed.
let model = { state: "absent" };
// Messages are read one at a time, in the order sent.
let reading = Promise.resolve();

const computers = () => window.meshCrab.snapshot().pcs;

function question(at) {
  if (at === "start") return { q: "What should I help choose?", c: [["mesh", "A model for my computers"], ["run", "Where to run this project"]] };
  if (at === "use") return { q: "What will you use the model for?", c: Object.entries(USE) };
  if (at === "matters") return { q: "What matters most?", c: Object.entries(MATTERS) };
  const others = computers().filter((p) => !p.local);
  return { q: "Which computers may take part?", c: [["all", "All that can help"], ...others.map((p) => [`not:${p.id}`, `Leave out ${p.name}`])] };
}

// ---- Working out a suggestion ----

// Asks what is still unknown, and once nothing is, works out what to suggest.
function next() {
  S.say = "";
  S.choices = null;
  S.plan = null;
  S.problem = null;
  S.phase = "asking";
  const a = S.answers;
  if (!a.start) return void (S.at = "start");
  if (a.start === "run") return void suggestRun();
  if (!a.use) return void (S.at = "use");
  if (!a.matters) return void (S.at = "matters");
  // Alone, there is nothing to choose between.
  if (!a.exclude && computers().some((p) => !p.local)) return void (S.at = "who");
  suggestModel();
}

function problem(text, choices, bad = false) {
  S.phase = "problem";
  S.problem = { text, choices, bad };
  render();
}

async function suggestModel() {
  const mine = ++asked;
  S.phase = "working";
  render();
  try {
    await window.meshCrab.measure();
    if (mine !== asked) return;
    const { pcs, locked } = window.meshCrab.snapshot();
    const a = S.answers;
    if (locked) return problem("A model is being served. I change nothing while it runs.", [["show", "Show what is running"]]);
    if (!pcs.find((p) => p.local)?.row) return problem("I could not measure this computer. Nothing was changed.", [["again", "Try again"], ["byhand", "Set it up by hand"]], true);
    const others = pcs.filter((p) => !p.local);
    if (!others.length && !a.alone) return problem("Only this computer is here. I can pick a model that fits it, or you can pair another first.", [["alone", "Pick one for this computer"], ["pair", "Pair a computer"]]);
    const left = new Set(a.exclude || []);
    const silent = others.filter((p) => !left.has(p.id) && (!p.online || p.row?.error || !p.row?.engine));
    if (silent.length && !a.without) {
      return problem(`${silent.map((p) => p.name).join(", ")} cannot take part now. I can plan without, or look again.`, [["without", "Plan without"], ["again", "Look again"]]);
    }
    const take = others.filter((p) => !left.has(p.id) && p.online && p.row?.engine && !p.row.error);
    const first = a.matters === "good" ? 0 : a.matters === "fast" ? 2 : 1;
    for (const model of MODELS.slice(first)) {
      const plan = await invoke("mesh_plan", { model: model.link, throughput: a.matters === "many", devices: take.map((p) => p.id), useAnyway: window.meshCrab.snapshot().anyway });
      if (mine !== asked) return;
      if (!plan.pipelines.length) continue;
      const byHand = others.some((p) => left.has(p.id));
      const theirs = take.filter((p) => p.row.shared).map((p) => p.name);
      S.plan = { kind: "mesh", model, plan, theirs, throughput: a.matters === "many", ids: take.map((p) => p.id), byHand, left: others.filter((p) => left.has(p.id)).map((p) => p.name), me: pcs.find((p) => p.local).id };
      S.phase = "proposal";
      return render();
    }
    problem("No model on my list fits in the memory free right now. Close some programs, or pair another computer.", [["again", "Measure again"]]);
  } catch (e) {
    if (mine !== asked) return;
    problem(`The plan failed: ${e}. Nothing was changed.`, [["again", "Try again"], ["byhand", "Set it up by hand"]], true);
  }
}

async function suggestRun() {
  const mine = ++asked;
  S.phase = "working";
  render();
  try {
    const { folder, selected, macs } = window.runCrab.snapshot();
    if (!folder) return problem("Choose the project folder on New run first, then ask me again.", [["run-page", "Show New run"], ["again", "Try again"]]);
    const ready = macs.filter((m) => m.paired && m.online);
    if (!ready.length) return problem("No paired computer is online to run on.", [["again", "Look again"], ["run-page", "Show New run"]]);
    // What a folder can do differs between systems: what only one can run goes there.
    const [mac, pc] = await Promise.all(["mac", "windows"].map((kind) => invoke("project_info", { folder, kind })));
    if (mine !== asked) return;
    const only = mac.detected && !pc.detected ? "mac" : pc.detected && !mac.detected ? "windows" : null;
    const fit = ready.filter((m) => !only || m.kind === only);
    if (!fit.length) return problem(`This project needs a ${only === "mac" ? "Mac" : "PC"}, and none is paired and online.`, [["again", "Look again"]]);
    const best = fit.find((m) => m.name === selected) || fit.find((m) => m.nearby) || fit[0];
    const why = [only ? `This ${(mac.detected || pc.detected).kind} project needs a ${only === "mac" ? "Mac" : "PC"}.` : "", `${best.name} is paired and online${best.nearby ? ", on this network" : ""}.`].filter(Boolean).join(" ");
    S.plan = { kind: "run", name: best.name, was: selected, why };
    S.phase = "proposal";
    render();
  } catch (e) {
    if (mine !== asked) return;
    problem(`I could not read the project: ${e}`, [["again", "Try again"]], true);
  }
}

// ---- What was said ----

function answer(value, label) {
  if (value === "byhand") { close(); window.lendUI.showPage("mesh"); $("mesh-model").focus(); return; }
  if (value === "show") { close(); window.lendUI.showPage("mesh"); return; }
  if (value === "pair") { close(); $("add-open").click(); return; }
  if (value === "run-page") { close(); window.lendUI.showRun(); return; }
  S.turns.push({ q: S.phase === "problem" ? S.problem.text : S.say ? "" : question(S.at).q, a: label });
  S.misses = 0;
  const a = S.answers;
  if (value === "again") delete a.without;
  else if (value === "without") a.without = true;
  else if (value === "alone") a.alone = true;
  else if (value === "all") a.exclude = [];
  else if (value.startsWith("not:")) a.exclude = [value.slice(4)];
  else if (MATTERS[value]) { a.start ||= "mesh"; a.matters = value; }
  else if (USE[value]) a.use = value;
  else a.start = value;
  next();
  render();
}

// ---- What a typed message means ----

// The computers as the model knows them: it matches a reply's words against these.
const described = () => computers().map((p) => {
  const is = p.row && !p.row.error ? p.row : p.face;
  const os = p.kind === "windows" || is?.os === "windows" ? "windows" : "mac";
  return { id: p.id, name: p.name, maker: is?.maker || "", kind: is?.desktop ? "desktop" : "laptop", os, gpu: os !== "mac" && !!p.row?.gpu, this: !!p.local };
});

const USE_OF = { chat: "chat", writing: "chat", reasoning: "chat", code: "code" };
const MATTERS_OF = { fast: "fast", quality: "good", balanced: "balanced" };
const UNSURE = "I am not sure what you meant. Pick an answer below, or say it another way.";

// The model's reading in the shape of crabRead's, keeping what only keywords tell (long
// documents, many requests at once). Below its threshold the model counts for nothing.
function judged(got, said, list, at) {
  const answers = { ...got?.answers };
  delete answers.include;
  delete answers.exclude;
  let note = "";
  const c = said.computers;
  const about = c && (at === "who" || c.mentioned);
  if (about) {
    const others = list.filter((p) => !p.this);
    if (c.sure && ["choice", "all", "delegate"].includes(c.intent)) {
      const used = c.intent === "delegate" ? others : c.used.map((i) => list[i]).filter((p) => !p.this);
      answers.include = used.map((p) => p.id);
      answers.exclude = others.filter((p) => !used.includes(p)).map((p) => p.id);
    } else note = "I am not sure which computers you mean, so I left them as they were.";
  }
  // A sentence about computers is not also read for what it was not asked.
  const aside = about && at !== "use" && at !== "matters";
  const use = !aside && said.use?.sure ? said.use.label : null;
  const priority = !aside && said.priority?.sure ? said.priority.label : null;
  if (use === "run_job") answers.start = "run";
  else if (USE_OF[use] && answers.use !== "docs") answers.use = USE_OF[use];
  else if (use === "off_topic" || use === "question") delete answers.use;
  if (MATTERS_OF[priority] && answers.matters !== "many") answers.matters = MATTERS_OF[priority];
  else if (priority === "off_topic" || priority === "question") delete answers.matters;
  if (at === "use" && use === "delegate") answers.use = "chat";
  if (at === "matters" && priority === "delegate") answers.matters = "balanced";
  if (at === "start" && use === "delegate") answers.start = "mesh";
  if (Object.keys(answers).length) return { answers, note };
  if (note) return { say: "I am not sure which computers you mean. Say it another way, or name them." };
  if (got?.unsure) return got;
  const head = at === "matters" ? said.priority : said.use;
  if (head?.sure && head.label === "question") return { say: "Pick an answer below, or tell me in your own words what you want." };
  if (head?.sure && head.label === "off_topic") return null;
  return at && at !== "start" ? { say: UNSURE } : null;
}

async function understand(text, at) {
  if (computers().some((p) => !p.local && p.online && !p.row) || !computers().length) await window.meshCrab.measure();
  const got = window.crabRead(text, computers());
  // Greetings and the like have their reply already.
  if (model.state !== "ready" || got?.say) return got;
  const asked = { use: "use", start: "use", matters: "priority", who: "computers" }[at] || "";
  const list = described();
  const said = await invoke("crab_read", { asked, reply: text, computers: list }).catch(() => null);
  return said ? judged(got, said, list, at) : got;
}

// What the crab understood, said back so a wrong reading shows.
function understood(found) {
  const names = (ids) => ids.map((id) => computers().find((p) => p.id === id)?.name).filter(Boolean).join(", ");
  return [found.start === "run" && "Where to run this project", USE[found.use], found.matters === "balanced" ? BALANCED : MATTERS[found.matters], found.exclude?.length && `Leave out ${names(found.exclude)}`, found.include?.length && !found.exclude?.length && `Use ${names(found.include)}`].filter(Boolean).join(" · ");
}

function type(text) {
  if (!text.trim()) return;
  const asking = S.phase === "asking";
  const turn = { q: asking && !S.say ? question(S.at).q : "", a: text };
  const chat = S;
  S.turns.push(turn);
  render();
  reading = reading.then(async () => {
    const at = chat.phase === "asking" ? chat.at : "";
    const got = await understand(text, at);
    // Start over, or "Not what I meant" on an earlier message, took this one away.
    if (chat !== S || !S.turns.includes(turn)) return;
    place(turn, got);
    render();
  }).catch(() => {});
}

function place(turn, got) {
  S.choices = null;
  if (!got) {
    S.misses++;
    S.say = S.misses > 1 ? "I still can't place that. The page's own controls do everything I do." : "I can't answer that. I can choose a model, choose computers, or choose where to run a project.";
    S.choices = S.misses > 1 ? [["byhand", "Set it up by hand"]] : null;
  } else if (got.say) {
    S.say = got.say;
  } else if (got.unsure) {
    S.say = "Did you mean one of these?";
    S.choices = got.unsure;
  } else {
    turn.before = { ...S.answers };
    turn.read = understood(got.answers);
    const { include, exclude, ...rest } = got.answers;
    Object.assign(S.answers, rest);
    S.answers.start = rest.start || (S.answers.start === "run" && !rest.use && !rest.matters && !exclude && !include ? "run" : "mesh");
    if (exclude) S.answers.exclude = exclude;
    else if (include) S.answers.exclude = (S.answers.exclude || []).filter((id) => !include.includes(id));
    delete S.answers.without;
    S.misses = 0;
    next();
    if (got.note) S.say = got.note;
  }
}

// "Not what I meant": back to how things were before that message.
function unread(i) {
  S.answers = S.turns[i].before;
  S.turns.splice(i);
  asked++;
  next();
  render();
}

// ---- The suggestion: what would change, from what to what ----

function changes() {
  const p = S.plan;
  const row = (k, was, now, sub = "", same = false) => `<div class="crab-change${same ? " same" : ""}"><dt>${k}</dt><dd>${was ? `<s>${esc(was)}</s>` : ""}${esc(now)}${sub ? `<small>${esc(sub)}</small>` : ""}</dd></div>`;
  if (p.kind === "run") {
    const moves = p.was !== p.name;
    return `<dl class="crab-changes">${row("Run on", moves ? p.was : "", moves ? p.name : `${p.name}, unchanged`, "", !moves)}${row("Command", "", "Unchanged", "", true)}</dl>`;
  }
  const now = window.meshCrab.snapshot();
  const goal = p.throughput ? "Many requests" : "One conversation";
  const wiring = p.byHand ? "Manual" : "Interconnected";
  const line = p.plan.pipelines[0];
  const layers = p.plan.pipelines.flatMap((x) => x.stages).map((s) => `${s.device} ${s.end - s.start}`).join(" · ");
  const out = [p.left.length ? `${p.left.join(", ")} left out.` : "", p.plan.unused.length ? `${p.plan.unused.join(", ")} would rest.` : "", p.theirs.length ? `Conversations pass through ${p.theirs.join(", ")}, which someone else owns.` : ""].filter(Boolean).join(" ");
  const goalSame = (now.goal === "throughput") === p.throughput, wiringSame = (now.wiring === "manual") === p.byHand;
  return `<dl class="crab-changes">
    ${row("Model", now.model, `${p.model.name}, ${p.plan.gb.toFixed(1)} GB`, "Nothing downloads until you press Start.")}
    ${row("Plan for", goalSame ? "" : now.goal === "throughput" ? "Many requests" : "One conversation", goalSame ? `${goal}, unchanged` : goal, "", goalSame)}
    ${row("Connections", wiringSame ? "" : now.wiring === "manual" ? "Manual" : "Interconnected", wiringSame ? `${wiring}, unchanged` : wiring, "", wiringSame)}
    ${row("Layers", "", layers, out)}
    ${row("Speed", "", `About ${Math.round(line.token_ms)} ms a token`, "The planner's estimate from what each computer measured.")}
  </dl>`;
}

// The fields a suggestion would change, marked on the page itself.
function mark() {
  document.querySelectorAll(".will-change").forEach((e) => e.classList.remove("will-change"));
  if (!isOpen() || S.phase !== "proposal" || S.plan.kind !== "mesh") return;
  const now = window.meshCrab.snapshot();
  $("mesh-model").classList.add("will-change");
  if ((now.goal === "throughput") !== S.plan.throughput) document.querySelector("[data-goal]").parentElement.classList.add("will-change");
  if ((now.wiring === "manual") !== S.plan.byHand) document.querySelector("[data-wiring]").parentElement.classList.add("will-change");
}

async function apply() {
  const p = S.plan;
  if (p.kind === "run") {
    const was = p.was;
    await window.runCrab.select(p.name);
    undo = was && was !== p.name ? () => window.runCrab.select(was) : null;
    finish(`${p.name} is selected. Press Run when you want it.`);
  } else {
    const before = window.meshCrab.snapshot();
    if (before.locked) return suggestModel();
    window.lendUI.showPage("mesh");
    window.meshCrab.set({ model: p.model.link, goal: p.throughput ? "throughput" : "latency", wiring: p.byHand ? "manual" : "auto", cables: p.byHand ? p.ids.map((id) => [p.me, id]) : before.cables });
    undo = () => { window.lendUI.showPage("mesh"); window.meshCrab.set(before); };
    finish("Filled in. Press Start when you want it.");
  }
}

// The chat folds into its icon, so the button to press shows.
function finish(said) {
  S.turns.push({ q: said, a: "" });
  S.phase = "asking";
  S.answers = {};
  S.at = "start";
  S.plan = null;
  close();
  note.innerHTML = `<span>${esc(said)}</span>${undo ? '<button class="link" data-act="undo">Undo</button>' : ""}`;
  note.classList.remove("hidden");
}

// ---- The window ----

const root = document.createElement("aside");
root.className = "crab-chat hidden";
root.setAttribute("role", "dialog");
root.setAttribute("aria-label", "Chat with the crab");
root.innerHTML = `
  <div class="crab-head">${crab}<h2 class="heading">Crab</h2><button class="link" data-act="restart">Start over</button><button class="icon-btn" data-act="close" aria-label="Close the chat"><svg class="icon"><use href="#i-x"/></svg></button></div>
  <div class="crab-log" role="log" aria-live="polite"></div>
  <div class="crab-foot">
    <form><input type="text" aria-label="Message the crab" placeholder="Message the crab" autocomplete="off" spellcheck="false" maxlength="300"><button>Send</button></form>
    <p>Runs on this computer. It chooses; it never starts, stops or pairs.</p>
    <p class="crab-model hidden"></p>
  </div>`;
const note = document.createElement("div");
note.className = "crab-note hidden";
note.setAttribute("role", "status");
const icon = document.createElement("button");
icon.className = "crab-icon";
icon.setAttribute("aria-label", "Chat with the crab");
icon.setAttribute("aria-expanded", "false");
icon.title = `Chat with the crab (${window.motion.mod}J)`;
icon.innerHTML = crab;
$("app-view").append(root, note, icon);
const log = root.querySelector(".crab-log");
const input = root.querySelector("input");

const isOpen = () => !root.classList.contains("hidden");

// Says why a message is being read by keywords, while it is.
function modelState(to) {
  model = to;
  const line = root.querySelector(".crab-model");
  const why = to.state === "downloading" ? `Getting the text model, ${to.percent}%. Until then I read by keywords.` : to.state === "failed" ? "The text model could not be downloaded, so I read by keywords. I try again when you reopen me." : "";
  line.textContent = why;
  line.title = to.why || "";
  line.classList.toggle("hidden", !why);
}
listen("crab-model", (event) => modelState(event.payload));

function render() {
  const focused = log.contains(document.activeElement);
  const bot = (text) => `<div class="m bot">${esc(text)}</div>`;
  const chips = (list) => `<div class="crab-choices">${list.map(([v, l]) => `<button data-pick="${esc(v)}">${esc(l)}</button>`).join("")}</div>`;
  let html = bot("Hi. I help choose a model and the computers for it, or where to run a project. Pick an answer or type your own.");
  html += S.turns.map((t, i) => `${t.q ? bot(t.q) : ""}${t.a ? `<div class="m me">${esc(t.a)}</div>` : ""}${t.read ? `<div class="m read">Read as: ${esc(t.read)}<button class="link" data-unread="${i}">Not what I meant</button></div>` : ""}`).join("");
  let now = "";
  if (S.phase === "working") now = `<div class="m bot"><span class="spinner"></span> ${S.answers.start === "run" ? "Looking at the project…" : "Measuring your computers…"}</div>`;
  else if (S.phase === "problem") now = `${S.say ? bot(S.say) : ""}<div class="${S.problem.bad ? "banner bad" : "m bot"}">${esc(S.problem.text)}</div>${chips(S.problem.choices)}`;
  else if (S.phase === "proposal") now = `${S.say ? bot(S.say) : ""}${bot(S.plan.kind === "run" ? S.plan.why : "This is what would change.")}${changes()}<div class="crab-choices">${S.plan.kind === "run" && S.plan.was === S.plan.name ? "" : '<button class="primary" data-act="apply">Apply</button>'}<button data-act="restart">Start over</button></div>`;
  else if (S.say) now = `${bot(S.say)}${S.say.startsWith("Did you mean") ? chips(S.choices) : `${bot(question(S.at).q)}${chips(S.choices || question(S.at).c)}`}`;
  else now = `${bot(question(S.at).q)}${chips(question(S.at).c)}`;
  log.innerHTML = `${html}<div class="now">${now}</div>`;
  log.scrollTop = log.scrollHeight;
  // A long suggestion is read from its top.
  if (S.phase === "proposal") log.scrollTop = Math.min(log.scrollTop, log.querySelector(".now").offsetTop - 12);
  if (focused) (log.querySelector("[data-pick], [data-act=apply]") || input).focus({ preventScroll: true });
  mark();
}

function open() {
  if (isOpen()) return;
  root.classList.remove("hidden");
  note.classList.add("hidden");
  icon.setAttribute("aria-expanded", "true");
  invoke("crab_model").then((to) => to && modelState(to)).catch(() => {});
  render();
  input.focus({ preventScroll: true });
}

function close() {
  if (!isOpen()) return;
  const had = root.contains(document.activeElement);
  root.classList.add("hidden");
  icon.setAttribute("aria-expanded", "false");
  mark();
  if (had) icon.focus({ preventScroll: true });
}

const toggle = () => (isOpen() ? close() : open());
icon.addEventListener("click", toggle);
note.addEventListener("click", (e) => {
  if (!e.target.closest("[data-act=undo]")) return;
  undo?.();
  undo = null;
  note.classList.add("hidden");
});
root.addEventListener("click", (e) => {
  const pick = e.target.closest("[data-pick]"), wrong = e.target.closest("[data-unread]"), act = e.target.closest("[data-act]")?.dataset.act;
  if (pick) answer(pick.dataset.pick, pick.textContent);
  else if (wrong) unread(Number(wrong.dataset.unread));
  else if (act === "apply") apply();
  else if (act === "close") close();
  else if (act === "restart") { asked++; S = fresh(); render(); input.focus(); }
});
root.querySelector("form").addEventListener("submit", (e) => {
  e.preventDefault();
  const text = input.value;
  input.value = "";
  type(text);
});
document.addEventListener("keydown", (e) => {
  if ($("app-view").classList.contains("hidden")) return;
  if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "j") {
    e.preventDefault();
    toggle();
  } else if (e.key === "Escape" && isOpen() && (root.contains(e.target) || e.target === icon)) {
    e.preventDefault();
    close();
  }
});
// A request waiting for the person is never left under the chat. A tool call that asks is
// a step gaining the `asks` class; a pairing request is a new row under This device.
const ASKS = ".a-step.asks, [data-request]";
const waiting = new MutationObserver((changes) => {
  const asks = changes.some((c) => c.type === "attributes"
    ? c.target.matches(".a-step.asks") && !/\basks\b/.test(c.oldValue || "")
    : [...c.addedNodes].some((n) => n.nodeType === 1 && (n.matches(ASKS) || n.querySelector(ASKS))));
  if (asks) close();
});
for (const id of ["agent-log", "requests"]) waiting.observe($(id), { childList: true, subtree: true, attributes: true, attributeFilter: ["class"], attributeOldValue: true });
window.motion.addCommands(() => [{ group: "Actions", label: "Chat with the crab", icon: "i-agent", sub: `${window.motion.mod}J`, run: open }]);
})();
