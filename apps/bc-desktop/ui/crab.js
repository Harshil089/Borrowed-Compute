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
const pixels = (wanted) => CRAB.map((r, y) => [...r].map((c, x) => (c === "#" && wanted(x, y) ? `M${x} ${y}h1v1h-1z` : "")).join("")).join("");
// The left claw is a path of its own, so that it can wave.
const inClaw = (x, y) => x < 4 && y < 4;
const crab = `<svg class="crab-px" viewBox="0 0 16 12" aria-hidden="true"><path d="${pixels((x, y) => !inClaw(x, y))}"/><path class="crab-claw" d="${pixels(inClaw)}"/></svg>`;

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
  shown = "";
  place();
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
icon.title = `Chat with Hermit (${window.motion.mod}J). Drag or use the arrow keys to move it.`;
icon.setAttribute("aria-keyshortcuts", "ArrowUp ArrowDown ArrowLeft ArrowRight");
icon.innerHTML = `${crab}<span class="crab-hi" aria-hidden="true">Hi</span>`;
$("app-view").append(root, note, icon);
// On the Agent page the corner button is away and Hermit on the message box stands in.
const perch = $("agent-perch");
const log = root.querySelector(".crab-log");
const input = root.querySelector("input");

const isOpen = () => !root.classList.contains("hidden");

// Hermit waves once when the pointer or the keyboard comes to it, and is quiet again when
// that leaves, or once it is pressed, moved or opened.
const greet = () => { if (!isOpen()) icon.classList.add("greet"); };
const hush = () => icon.classList.remove("greet");

// ---- Where it sits ----

// The icon is dragged, or moved with the arrow keys, to wherever it is least in the way.
// Its place is kept as distances from the bottom right corner, so it stays by that
// corner as the window grows, and is always pulled back inside the window.
const SIZE = 48, EDGE = 10, HOME = { right: 18, bottom: 18 };
// The strip at the top belongs to the window, which is dragged by it.
const TOP = 34;
let kept = HOME;
try {
  const saved = JSON.parse(localStorage.getItem("hermit-at"));
  if (Number.isFinite(saved?.right) && Number.isFinite(saved?.bottom)) kept = saved;
} catch { /* storage off */ }

const clamp = (n, low, high) => Math.min(Math.max(n, low), Math.max(low, high));
const inside = (at) => ({ right: clamp(at.right, EDGE, innerWidth - SIZE - EDGE), bottom: clamp(at.bottom, EDGE, innerHeight - SIZE - TOP) });
const box = (at) => ({ left: innerWidth - at.right - SIZE, top: innerHeight - at.bottom - SIZE, right: innerWidth - at.right, bottom: innerHeight - at.bottom });

// Approving and pairing are never under it.
const GUARDED = ".a-step.asks button, [data-request] button, [data-request] input, [data-approve], [data-pair]";
function clear(at) {
  const me = box(at);
  return [...document.querySelectorAll(GUARDED)].every((el) => {
    const r = el.getBoundingClientRect();
    return !r.width || r.right <= me.left || r.left >= me.right || r.bottom <= me.top || r.top >= me.bottom;
  });
}

// Where it is drawn: where it was put, or, while that covers such a control, the nearest
// free place above, below or beside it. The kept place does not change.
let shown = "";
function place() {
  let at = inside(kept);
  if (!clear(at)) {
    const tries = [];
    for (let d = 56; d <= 560; d += 56) tries.push({ bottom: at.bottom + d }, { bottom: at.bottom - d }, { right: at.right + d }, { right: at.right - d });
    at = tries.map((t) => inside({ ...at, ...t })).find(clear) || at;
  }
  const to = `${at.right} ${at.bottom} ${innerWidth} ${innerHeight}`;
  if (to === shown) return;
  shown = to;
  icon.style.right = `${at.right}px`;
  icon.style.bottom = `${at.bottom}px`;
  beside(at);
}

// The chat and the note open toward the side of the window with more room.
function beside(at) {
  const me = box(at);
  const onRight = me.left + SIZE / 2 > innerWidth / 2;
  const width = Math.min(368, innerWidth - 2 * EDGE);
  const left = clamp(onRight ? me.right - width : me.left, EDGE, innerWidth - width - EDGE);
  const over = me.top - TOP, under = innerHeight - me.bottom - EDGE;
  const up = over >= under;
  // Beside the icon when there is no room worth having above or below it.
  const room = Math.max(over, under) - 12;
  const aside = room < 320;
  const height = Math.min(580, aside ? innerHeight - TOP - EDGE : room);
  const x = aside ? clamp(onRight ? me.left - width - 12 : me.right + 12, EDGE, innerWidth - width - EDGE) : left;
  const y = aside ? clamp(me.bottom - height, TOP, innerHeight - height - EDGE) : up ? me.top - 12 - height : me.bottom + 12;
  Object.assign(root.style, { left: `${x}px`, top: `${y}px`, right: "auto", bottom: "auto", width: `${width}px`, height: `${height}px`, transformOrigin: `${onRight ? "100%" : "0"} ${up ? "100%" : "0"}` });
  Object.assign(note.style, { right: onRight ? `${innerWidth - me.left + 10}px` : "auto", left: onRight ? "auto" : `${me.right + 10}px`, bottom: `${clamp(at.bottom + 6, EDGE, innerHeight - 60)}px`, maxWidth: `${(onRight ? me.left : innerWidth - me.right) - 20}px` });
}

function moveTo(at, save) {
  kept = inside(at);
  if (save) {
    try { localStorage.setItem("hermit-at", JSON.stringify(kept)); } catch { /* storage off */ }
  }
  shown = "";
  // While it is being moved it follows the hand, and is moved off controls once let go.
  if (save) return place();
  icon.style.right = `${kept.right}px`;
  icon.style.bottom = `${kept.bottom}px`;
  beside(kept);
}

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
  hush();
  note.classList.add("hidden");
  icon.setAttribute("aria-expanded", "true");
  perch.setAttribute("aria-expanded", "true");
  shown = "";
  place();
  invoke("crab_model").then((to) => to && modelState(to)).catch(() => {});
  render();
  input.focus({ preventScroll: true });
}

function close() {
  if (!isOpen()) return;
  const had = root.contains(document.activeElement);
  root.classList.add("hidden");
  icon.setAttribute("aria-expanded", "false");
  perch.setAttribute("aria-expanded", "false");
  mark();
  if (had) {
    (icon.getClientRects().length ? icon : perch).focus({ preventScroll: true });
    // Focus handed back from the chat is no arrival, so no second greeting.
    hush();
  }
}

const toggle = () => (isOpen() ? close() : open());
// A press that travels is a drag; one that stays put is a click.
let drag = null, dragged = false;
// A pointer arriving with a button down is dragging something else.
icon.addEventListener("pointerenter", (e) => { if (!e.buttons) greet(); });
icon.addEventListener("pointerleave", hush);
icon.addEventListener("focus", () => { if (icon.matches(":focus-visible")) greet(); });
icon.addEventListener("blur", hush);
icon.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  hush();
  const r = icon.getBoundingClientRect();
  drag = { x: e.clientX, y: e.clientY, from: { right: innerWidth - r.right, bottom: innerHeight - r.bottom }, moved: false };
  dragged = false;
  icon.setPointerCapture(e.pointerId);
});
icon.addEventListener("pointermove", (e) => {
  if (!drag) return;
  const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
  if (!drag.moved && Math.hypot(dx, dy) < 5) return;
  drag.moved = true;
  icon.classList.add("dragging");
  moveTo({ right: drag.from.right - dx, bottom: drag.from.bottom - dy }, false);
});
const drop = () => {
  if (drag?.moved) {
    dragged = true;
    moveTo(kept, true);
  }
  drag = null;
  icon.classList.remove("dragging");
};
icon.addEventListener("pointerup", drop);
icon.addEventListener("pointercancel", drop);
icon.addEventListener("click", (e) => {
  // The click that ends a drag opens nothing. A keyboard's click always counts.
  if (dragged && e.detail) return void (dragged = false);
  toggle();
});
icon.addEventListener("keydown", (e) => {
  const step = e.shiftKey ? 80 : 16;
  const by = { ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] }[e.key];
  if (!by || e.metaKey || e.ctrlKey || e.altKey) return;
  e.preventDefault();
  hush();
  moveTo({ right: kept.right + by[0], bottom: kept.bottom + by[1] }, true);
});
addEventListener("resize", () => { shown = ""; place(); });
addEventListener("scroll", () => { if (!drag) place(); }, { capture: true, passive: true });
// Controls appear with requests, pages and polls; this follows them.
setInterval(() => { if (!drag && !document.hidden) place(); }, 400);
place();
perch.addEventListener("click", toggle);
perch.title = `Chat with Hermit (${window.motion.mod}J)`;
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
  } else if (e.key === "Escape" && isOpen() && (root.contains(e.target) || e.target === icon || e.target === perch)) {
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
