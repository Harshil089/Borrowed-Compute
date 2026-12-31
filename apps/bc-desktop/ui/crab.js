// Hermit: a bot in the corner of the window that holds a typed conversation about which
// model to run, on which computers, how to set them up and where to run a project. It
// only reads until Apply (or a typed yes), and it never starts, stops or pairs anything.
// crab-talk.js decides what to say; this draws it and reaches into the app for facts. A
// typed message is also read by a small model on this computer (crab.rs), when it is
// here. Own scope, like mesh.js.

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

const INTRO = "Hi, I'm Hermit. Tell me what you want to do in your own words: a model for your computers or ones you're planning, help setting them up, or where to run a project.";

// ---- What Hermit may ask of the app ----

const computers = () => window.meshCrab.snapshot().pcs.map((p) => {
  const is = p.row && !p.row.error ? p.row : p.face;
  return {
    id: p.id, name: p.name, local: !!p.local, online: !!p.online, kind: p.kind,
    measured: !!p.row && !p.row.error, ready: !!(p.online && p.row && !p.row.error && p.row.engine),
    shared: !!p.row?.shared, freeGb: p.row && !p.row.error ? p.row.free_gb : 0,
    maker: is?.maker || "", desktop: !!is?.desktop, os: p.kind === "windows" || is?.os === "windows" ? "windows" : "mac",
    gpu: !!p.row?.gpu,
  };
});

const fits = (freeGb) => invoke("crab_size", { freeGb });
let links = null;
const linkOf = async (model) => (links ||= new Map((await fits([])).map((f) => [f.name, f.url]))).get(model);

const talk = window.crabTalk.create({
  computers,
  measure: () => window.meshCrab.measure(),
  mesh: () => window.meshCrab.snapshot(),
  fits,
  plan: (model, throughput, devices) => invoke("mesh_plan", { model, throughput, devices, useAnyway: window.meshCrab.snapshot().anyway }),
  project: () => window.runCrab.snapshot(),
  // What a folder can do differs between systems: what only one can run goes there.
  async needs(folder) {
    const [mac, pc] = await Promise.all(["mac", "windows"].map((kind) => invoke("project_info", { folder, kind })));
    return { only: mac.detected && !pc.detected ? "mac" : pc.detected && !mac.detected ? "windows" : null, kind: (mac.detected || pc.detected)?.kind };
  },
});

// The conversation as drawn: { me } or { text, proposal, bad }.
let turns = [];
let working = 0;
let undo = null;
// Where the text model stands: absent, downloading, ready or failed.
let model = { state: "absent" };
// Messages are answered one at a time, in the order sent.
let answering = Promise.resolve();
// Start over drops whatever is still being worked out.
let epoch = 0;

function restart() {
  epoch++;
  talk.reset();
  turns = [];
  working = 0;
  render();
}

async function modelReading(text) {
  if (model.state !== "ready") return null;
  const list = computers().map((p) => ({ name: p.name, maker: p.maker, kind: p.desktop ? "desktop" : "laptop", os: p.os, gpu: p.os !== "mac" && p.gpu, this: p.local }));
  return invoke("crab_read", { asked: talk.asked(), reply: text, computers: list }).catch(() => null);
}

function send(text) {
  text = text.trim();
  if (!text) return;
  const mine = epoch;
  turns.push({ me: text });
  working++;
  render();
  answering = answering.then(async () => {
    if (mine !== epoch) return;
    try {
      if (!computers().length) await window.meshCrab.measure();
      const reading = await modelReading(text);
      if (mine !== epoch) return;
      const got = await talk.say(text, reading);
      if (mine !== epoch) return;
      // "Start over" typed: what came before goes too.
      if (got.action === "reset") turns = [];
      turns.push(...got.messages);
      if (got.action === "apply") await apply(got.done);
      else if (got.action === "undo") { undo?.(); undo = null; note.classList.add("hidden"); }
      else if (got.action?.startsWith("nav:")) go(got.action.slice(4));
    } catch (e) {
      if (mine !== epoch) return;
      turns.push({ text: `That didn't work: ${e}. Nothing was changed.`, bad: true });
    } finally {
      if (mine === epoch) { working--; render(); }
    }
  });
}

function go(to) {
  close();
  if (to === "pair") $("add-open").click();
  else if (to === "run-page") window.lendUI.showRun();
  else window.lendUI.showPage("mesh");
}

// ---- The suggestion: what would change, from what to what ----

function changes() {
  const p = talk.proposal();
  const row = (k, was, now, sub = "", same = false) => `<div class="crab-change${same ? " same" : ""}"><dt>${k}</dt><dd>${was ? `<s>${esc(was)}</s>` : ""}${esc(now)}${sub ? `<small>${esc(sub)}</small>` : ""}</dd></div>`;
  if (p.kind === "run") {
    const moves = p.was !== p.name;
    return `<dl class="crab-changes">${row("Run on", moves ? p.was : "", moves ? p.name : `${p.name}, unchanged`, "", !moves)}${row("Command", "", "Unchanged", "", true)}</dl>`;
  }
  const now = window.meshCrab.snapshot();
  const name = `${talk.name(p.model)}, ${p.gb.toFixed(1)} GB`;
  if (p.kind === "link") return `<dl class="crab-changes">${row("Model", now.model, name)}</dl>`;
  const goal = p.throughput ? "Many requests" : "One conversation";
  const wiring = p.byHand ? "Manual" : "Interconnected";
  const line = p.plan.pipelines[0];
  const layers = p.plan.pipelines.flatMap((x) => x.stages).map((s) => `${s.device} ${s.end - s.start}`).join(" · ");
  const out = [p.left.length ? `${p.left.join(", ")} left out.` : "", p.plan.unused.length ? `${p.plan.unused.join(", ")} would rest.` : "", p.theirs.length ? `Conversations pass through ${p.theirs.join(", ")}, which someone else owns.` : ""].filter(Boolean).join(" ");
  const goalSame = (now.goal === "throughput") === p.throughput, wiringSame = (now.wiring === "manual") === p.byHand;
  return `<dl class="crab-changes">
    ${row("Model", now.model, name)}
    ${row("Plan for", goalSame ? "" : now.goal === "throughput" ? "Many requests" : "One conversation", goalSame ? `${goal}, unchanged` : goal, "", goalSame)}
    ${row("Connections", wiringSame ? "" : now.wiring === "manual" ? "Manual" : "Interconnected", wiringSame ? `${wiring}, unchanged` : wiring, "", wiringSame)}
    ${row("Layers", "", layers, out)}
    ${row("Speed", "", `About ${Math.round(line.token_ms)} ms a token`, "The planner's estimate from what each computer measured.")}
  </dl>`;
}

// The fields a suggestion would change, marked on the page itself.
function mark() {
  document.querySelectorAll(".will-change").forEach((e) => e.classList.remove("will-change"));
  const p = talk.proposal();
  if (!isOpen() || talk.asked() !== "confirm" || !p || p.kind === "run") return;
  const now = window.meshCrab.snapshot();
  $("mesh-model").classList.add("will-change");
  if (p.kind !== "mesh") return;
  if ((now.goal === "throughput") !== p.throughput) document.querySelector("[data-goal]").parentElement.classList.add("will-change");
  if ((now.wiring === "manual") !== p.byHand) document.querySelector("[data-wiring]").parentElement.classList.add("will-change");
}

// Fills in what was agreed. `said` is shown over the page once the chat folds away.
async function apply(said) {
  const p = talk.proposal();
  if (!p) return;
  if (p.kind === "run") {
    await window.runCrab.select(p.name);
    undo = p.was && p.was !== p.name ? () => window.runCrab.select(p.was) : null;
  } else {
    const before = window.meshCrab.snapshot();
    if (before.locked) {
      talk.undone();
      turns.push({ text: "A model started being served meanwhile, so I changed nothing." });
      return;
    }
    const url = p.url || (await linkOf(p.model));
    window.lendUI.showPage("mesh");
    window.meshCrab.set(p.kind === "link" ? { ...before, model: url } : { model: url, goal: p.throughput ? "throughput" : "latency", wiring: p.byHand ? "manual" : "auto", cables: p.byHand ? p.ids.map((id) => [p.me, id]) : before.cables });
    undo = () => { window.lendUI.showPage("mesh"); window.meshCrab.set(before); };
  }
  talk.applied();
  // The chat folds into its icon, so the button to press shows.
  close();
  note.innerHTML = `<span>${esc(said.replace(/ Say “undo”.*/, ""))}</span>${undo ? '<button class="link" data-act="undo">Undo</button>' : ""}`;
  note.classList.remove("hidden");
}

// ---- The window ----

const root = document.createElement("aside");
root.className = "crab-chat hidden";
root.setAttribute("role", "dialog");
root.setAttribute("aria-label", "Chat with Hermit");
root.innerHTML = `
  <div class="crab-head">${crab}<h2 class="heading">Hermit</h2><button class="link" data-act="restart">Start over</button><button class="icon-btn" data-act="close" aria-label="Close the chat"><svg class="icon"><use href="#i-x"/></svg></button></div>
  <div class="crab-log" role="log" aria-live="polite"></div>
  <div class="crab-foot">
    <form><input type="text" aria-label="Message Hermit" placeholder="Message Hermit" autocomplete="off" spellcheck="false" maxlength="500"><button>Send</button></form>
    <p>Runs on this computer. It chooses; it never starts, stops or pairs.</p>
    <p class="crab-model hidden"></p>
  </div>`;
const note = document.createElement("div");
note.className = "crab-note hidden";
note.setAttribute("role", "status");
const icon = document.createElement("button");
icon.className = "crab-icon";
icon.setAttribute("aria-label", "Chat with Hermit");
icon.setAttribute("aria-expanded", "false");
icon.title = `Chat with Hermit (${window.motion.mod}J)`;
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
  const offered = talk.asked() === "confirm" && talk.proposal();
  const last = turns.map((t) => !!t.proposal).lastIndexOf(true);
  const bubble = (t, i) => {
    if (t.me) return `<div class="m me">${esc(t.me)}</div>`;
    const said = `<div class="${t.bad ? "banner bad" : "m bot"}">${esc(t.text)}</div>`;
    return i === last && offered ? `${changes()}${said}<div class="crab-apply"><button class="primary" data-act="apply">Apply</button></div>` : said;
  };
  log.innerHTML = `<div class="m bot">${esc(INTRO)}</div>${turns.map(bubble).join("")}${working ? '<div class="m bot"><span class="spinner"></span> One moment…</div>' : ""}`;
  // A long answer is read from the message it answers.
  const mine = log.querySelectorAll(".m.me");
  log.scrollTop = Math.min(log.scrollHeight, mine.length ? mine[mine.length - 1].offsetTop - 12 : 0);
  if (focused) input.focus({ preventScroll: true });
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
  const act = e.target.closest("[data-act]")?.dataset.act;
  // The button and a typed yes are the same thing.
  if (act === "apply") send("Yes");
  else if (act === "close") close();
  else if (act === "restart") { restart(); input.focus(); }
});
root.querySelector("form").addEventListener("submit", (e) => {
  e.preventDefault();
  const text = input.value;
  input.value = "";
  send(text);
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
window.motion.addCommands(() => [{ group: "Actions", label: "Chat with Hermit", icon: "i-agent", sub: `${window.motion.mod}J`, run: open }]);
})();
