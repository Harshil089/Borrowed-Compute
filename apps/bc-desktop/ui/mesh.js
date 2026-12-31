// The Mesh page: one model across this account's computers, served on this one. The
// computers sit on a desk, and the planner (`src/mesh.rs`) splits the model over the ones
// connected to this one: all that can help (Interconnected, which plugs itself in, in the
// planner's order), or those the person plugged in (Manual). All state but the cables lives
// in the Rust side. Own scope, like lend.js.

(() => {
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const copyIcon = `<svg class="icon"><use href="#i-copy"/></svg>Copy`;
const PORT = 8484;
const fmt = (n, d = 0) => Number(n).toFixed(d);
const saved = (key, or) => { try { return JSON.parse(localStorage.getItem(key)) ?? or; } catch { return or; } };
const save = (key, v) => { try { localStorage.setItem(key, JSON.stringify(v)); } catch { /* storage off */ } };

let goal = "latency";
let running = null;
let starting = false;
// Computers on the desk by id, this one first: { id, name, local, online, row }. `row` is
// what was last measured, once it has been.
let pcs = [];
// "auto" (Interconnected) or "manual".
let wiring = saved("mesh-wiring", "auto") === "manual" ? "manual" : "auto";
// Cables as [from, to] ids, as the person plugged them; used in Manual only.
let cables = saved("mesh-cables", []);
// Computers that get layers even when the plan is faster without them, by id.
let anyway = saved("mesh-anyway", []);
// Maker and model of each computer seen, so one that is off still looks like itself.
const faces = saved("mesh-faces", {});
let plan = null;
let planning = false;
// The newest plan asked for; answers to older ones are dropped.
let planAsked = 0;

function message(text, kind = "bad") {
  $("mesh-msg").className = `banner ${kind}${text ? "" : " hidden"}`;
  $("mesh-msg").textContent = text || "";
}

function busy(text) {
  $("mesh-phase").classList.toggle("hidden", !text);
  $("mesh-phase-text").textContent = text || "";
}

const link = () => $("mesh-model").value.trim();
const me = () => pcs.find((p) => p.local);
const pc = (id) => pcs.find((p) => p.id === id);
const nameOf = (id) => pc(id)?.name || "a computer";
const locked = () => !!running || starting;
// Whether plugs stay where they are: nobody moves them in Interconnected.
const fixed = () => locked() || wiring === "auto";
const shown = () => !document.hidden && !document.querySelector('[data-page="mesh"]').classList.contains("hidden");

// The computers offered to the planner, this one left out: all that can help, or in Manual
// every one a run of cables leads to from this one.
function joined() {
  if (wiring === "auto") return pcs.filter((p) => !p.local && p.row?.engine && !p.row.error).map((p) => p.id);
  const start = me()?.id, seen = new Set([start]), next = [start];
  while (next.length) {
    const at = next.pop();
    for (const [a, b] of cables) {
      const to = a === at ? b : b === at ? a : null;
      if (to && !seen.has(to)) { seen.add(to); next.push(to); }
    }
  }
  seen.delete(start);
  return [...seen].filter(pc);
}

// ---- Always measuring, while the page is on screen ----

const CHECK_EVERY = 8000;
let checked = 0;
let checking = false;

async function check() {
  checking = true;
  try {
    // Who there is, at once; how they are, as soon as they answer.
    const status = await invoke("get_status");
    const account = await invoke("list_devices").catch(() => null);
    const paired = new Set((account?.pairings || []).filter((p) => p.status === "approved").map((p) => p.mac_id));
    const known = [{ id: status.device_id, name: "This computer", local: true, online: true, kind: status.kind }];
    for (const d of account?.devices || []) if (paired.has(d.endpoint_id)) known.push({ id: d.endpoint_id, name: d.name, online: d.online, kind: d.kind });
    for (const s of status.shared || []) if (!known.some((k) => k.id === s.id)) known.push({ id: s.id, name: s.name, online: true });
    if (known[0].id) {
      pcs = known.map((k) => ({ ...k, row: k.online ? pc(k.id)?.row : null }));
      renderDesk();
    }
    const rows = await invoke("mesh_devices");
    for (const row of rows) {
      const p = pc(row.id);
      if (p) p.row = row;
      if (!row.error) faces[row.id] = { maker: row.maker, model: row.model, os: row.os, desktop: row.desktop };
    }
    save("mesh-faces", faces);
    renderDesk();
    if (moved()) replan();
  } catch (e) {
    if (!pcs.some((p) => p.row)) message(String(e));
  } finally {
    checking = false;
    checked = Date.now();
  }
}
setInterval(() => { if (shown() && !checking && !held && Date.now() - checked > CHECK_EVERY) check(); }, 500);

// ---- The desk ----

const plugIcon = `<svg class="plug" viewBox="0 0 7 9" aria-hidden="true"><use href="#i-plug"/></svg>`;

const layersOf = (name) => (running || plan)?.pipelines?.flatMap((p) => p.stages).find((s) => s.device === name);

// The line under a computer's name: what matters most about it now.
function state(p, inMesh) {
  const r = p.row;
  if (!p.online) return ["", "Offline"];
  if (!r) return ["", "Measuring"];
  if (r.error) return r.shared ? ["warn", "Not allowed"] : ["bad", "No answer"];
  if (!r.engine) return ["warn", "Needs an update"];
  if (inMesh && wires.some((w) => w.joins === p.id && !w.leaving && w.at < 1)) return ["", "Connecting"];
  const s = inMesh && layersOf(p.name);
  if (s) return ["on", s.end - s.start === 1 ? `Layer ${s.start}` : `Layers ${s.start}–${s.end - 1}`];
  if (inMesh && running?.drafters?.includes(p.name)) return ["on", "Drafting"];
  if (inMesh && (running || plan?.unused?.includes(p.name))) return ["", "Resting"];
  return ["", `${fmt(r.free_gb, 1)} GB free`];
}

function put(el, html) {
  if (el.dataset.html !== html) { el.dataset.html = html; el.innerHTML = html; }
}

function renderDesk() {
  const box = $("mesh-pcs");
  if (!box.children.length) box.innerHTML = `<div class="desk-others"></div><p class="desk-empty hidden">No other computer yet. Add one under Run on, pair with it, and it appears here.</p>`;
  const others = box.querySelector(".desk-others");
  others.classList.toggle("hidden", pcs.length < 2);
  box.querySelector(".desk-empty").classList.toggle("hidden", pcs.length > 1);
  const inMesh = new Set([me()?.id, ...joined()]);
  for (const el of box.querySelectorAll("[data-pc]")) if (!pc(el.dataset.pc)) el.remove();
  for (const p of pcs) {
    let el = box.querySelector(`[data-pc="${CSS.escape(p.id)}"]`);
    if (!el) {
      el = document.createElement("div");
      el.dataset.pc = p.id;
      el.innerHTML = `<span class="pc-name"></span><span class="pc-state"></span><div class="pc-art"></div><button class="pc-plug" data-plug><svg class="plug" viewBox="0 0 12 9" aria-hidden="true"><use href="#i-plug-loose"/></svg></button>`;
      if (p.local) box.prepend(el); else others.append(el);
    }
    const [cls, text] = state(p, inMesh.has(p.id));
    const face = pixel.face(p.id, p.kind, p.name);
    el.className = `pc${p.online && !p.row?.error ? "" : " away"}${p.row?.engine ? " ready" : ""}`;
    el.querySelector(".pc-name").textContent = p.name;
    el.querySelector(".pc-name").title = p.name;
    el.querySelector(".pc-state").className = `pc-state ${cls}`;
    el.querySelector(".pc-state").textContent = text;
    put(el.querySelector(".pc-art"), pixel.computer(face));
    const plug = el.querySelector("[data-plug]");
    plug.disabled = fixed() || pcs.length < 2;
    plug.setAttribute("aria-label", held ? `Plug ${nameOf(held.from)} into ${p.name}` : `Pick up the plug of ${p.name}`);
  }
  drawCables();
  renderReadout();
}

// ---- Cables, on the drawings' own 2px grid ----

const PX = 2;
// A slack cable: a curve that sags, more over a longer way, as squares of the grid.
function cablePath(a, b) {
  const sag = Math.max(a.y, b.y) + 16 + Math.hypot(a.x - b.x, a.y - b.y) * 0.08;
  const at = (t) => {
    const u = 1 - t;
    return [a, { x: a.x, y: sag }, { x: b.x, y: sag }, b].reduce((o, p, i) => {
      const k = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t][i];
      return { x: o.x + p.x * k, y: o.y + p.y * k };
    }, { x: 0, y: 0 });
  };
  const n = Math.ceil((Math.hypot(a.x - b.x, a.y - b.y) + 120));
  const cells = new Set();
  for (let i = 0; i <= n; i++) {
    const p = at(i / n);
    cells.add(`${Math.round(p.x / PX) * PX} ${Math.round(p.y / PX) * PX}`);
  }
  return [...cells].map((c) => `M${c}h${PX}v${PX}h-${PX}z`).join("");
}

// Where a computer's `slot`th cable meets its base; its own loose plug hangs left of these.
function socket(id, slot, slots) {
  const el = $("mesh-pcs").querySelector(`[data-pc="${CSS.escape(id)}"]`);
  if (!el) return null;
  const r = el.getBoundingClientRect(), d = $("mesh-desk").getBoundingClientRect();
  return { x: r.left - d.left + 44 + slot * Math.min(22, 56 / slots), y: r.bottom - d.top - 28 };
}

function drawCables() {
  if (!$("mesh-desk").offsetWidth) return;
  const live = (wiring === "auto" ? wires.map((w) => [w.from, w.to, w]) : cables).filter((c) => pc(c[0]) && pc(c[1]));
  const inMesh = new Set([me()?.id, ...joined()]);
  const slots = {}, used = {};
  for (const [from, to] of live) for (const id of [from, to]) slots[id] = (slots[id] || 0) + 1;
  const next = (id) => socket(id, (used[id] = (used[id] ?? -1) + 1), slots[id]);
  let paths = "", ends = "";
  live.forEach(([from, to, w]) => {
    const a = next(from), b = next(to);
    if (!a || !b) return;
    const cls = (w ? resting(w.joins) : !inMesh.has(from)) ? "loose" : "";
    if (w && w.at < 1) {
      // On its way: from where its plug hangs to the socket.
      if (w.at <= 0) return;
      const x = a.x - 28 + (b.x - a.x + 28) * w.at, y = a.y + (b.y - a.y) * w.at;
      paths += `<path class="${cls}" d="${cablePath(a, { x, y: y + 21 })}"/><use class="${cls}" href="#i-plug" x="${Math.round((x - 6) / PX) * PX}" y="${Math.round((y + 4) / PX) * PX}" width="14" height="18"/>`;
      return;
    }
    paths += `<path class="${cls}" d="${cablePath(a, { x: b.x, y: b.y + 21 })}"/>`;
    ends += `<button class="desk-end ${cls}" data-end="${esc(from)} ${esc(to)}" data-x="${b.x - 11}" data-y="${b.y}" ${fixed() ? `disabled aria-label="${esc(nameOf(from))} is connected to ${esc(nameOf(to))}"` : `aria-label="Unplug ${esc(nameOf(from))} from ${esc(nameOf(to))}" title="Pull to unplug"`}>${plugIcon}</button>`;
  });
  if (held?.x != null) {
    const a = held.home;
    paths += `<path d="${cablePath(a, { x: held.x, y: held.y + 17 })}"/>`;
    $("mesh-held").style.transform = `translate(${Math.round((held.x - 6) / PX) * PX}px, ${Math.round(held.y / PX) * PX}px)`;
  }
  $("mesh-held").classList.toggle("hidden", held?.x == null);
  $("mesh-cables").innerHTML = paths;
  if ($("mesh-ends").dataset.html !== ends) {
    put($("mesh-ends"), ends);
    for (const el of $("mesh-ends").children) { el.style.left = `${el.dataset.x}px`; el.style.top = `${el.dataset.y}px`; }
  }
}
new ResizeObserver(() => drawCables()).observe($("mesh-desk"));

// ---- Interconnected: the computers plug themselves in ----

// Cables as the plan runs: { from, to, joins, at, leaving, was, start }. `joins` is the
// computer the cable brings in, `at` how far its plug has come, from 0 to 1 (plugged in).
let wires = [];
const FLY = 420, NEXT = 300, LEAVE = 200;

// A connected computer with no part in the model.
function resting(id) {
  const p = pc(id);
  return !!(running || plan)?.pipelines?.length && !layersOf(p?.name) && !running?.drafters?.includes(p?.name);
}

// Each copy of the model as a chain in the order its data flows, starting here; then every
// computer the plan leaves out, straight to this one. Without a plan, all of them are.
function planned() {
  const here = me().id, out = [], done = new Set([here]);
  for (const p of (running || plan)?.pipelines || []) {
    let from = here;
    for (const s of p.stages) {
      const to = pcs.find((x) => x.name === s.device)?.id;
      if (!to || to === from) continue;
      out.push({ from, to, joins: to });
      done.add(to);
      from = to;
    }
  }
  for (const id of joined()) if (!done.has(id)) out.push({ from: id, to: here, joins: id });
  return out;
}

// Plugs in what the plan now asks for, one after another, once what it no longer does has
// been pulled out.
function connect() {
  if (wiring !== "auto" || !me()?.id) return;
  const key = (w) => `${w.from} ${w.to}`;
  const next = planned(), wanted = new Set(next.map(key)), have = new Set(wires.filter((w) => !w.leaving).map(key));
  if (wanted.size === have.size && [...wanted].every((k) => have.has(k))) return;
  if (window.motion.reduced() || !shown()) {
    wires = next.map((w) => ({ ...w, at: 1 }));
    return renderDesk();
  }
  const now = performance.now();
  const leaving = wires.filter((w) => w.leaving || !wanted.has(key(w))).map((w) => (w.leaving ? w : { ...w, leaving: true, was: w.at, start: now }));
  let turn = now + (leaving.length ? LEAVE : 0);
  const staying = next.map((w) => {
    const old = wires.find((o) => !o.leaving && key(o) === key(w));
    if (old) return { ...old, joins: w.joins };
    const start = turn;
    turn += NEXT;
    return { ...w, at: 0, start };
  });
  const idle = !wires.some((w) => w.leaving || w.at < 1);
  wires = [...staying, ...leaving];
  renderDesk();
  if (idle) requestAnimationFrame(fly);
}

function fly(now) {
  let landed = false;
  for (const w of wires) {
    const t = Math.min(1, Math.max(0, (now - w.start) / (w.leaving ? LEAVE : FLY)));
    const eased = 1 - Math.pow(1 - t, 3);
    const at = w.leaving ? w.was * (1 - eased) : w.at === 1 ? 1 : eased;
    landed ||= at === 1 && w.at !== 1;
    w.at = at;
  }
  const before = wires.length;
  wires = wires.filter((w) => !w.leaving || w.at > 0);
  if (landed || wires.length !== before) renderDesk(); else drawCables();
  if (wires.some((w) => w.leaving || w.at < 1)) requestAnimationFrame(fly);
}

function setWiring(how) {
  wiring = how;
  save("mesh-wiring", how);
  document.querySelectorAll("[data-wiring]").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.wiring === how)));
}
document.querySelectorAll("[data-wiring]").forEach((b) => b.addEventListener("click", () => {
  if (b.dataset.wiring === wiring || locked()) return;
  if (held) letGo();
  setWiring(b.dataset.wiring);
  // Each time Interconnected is chosen, everything plugs in afresh.
  wires = [];
  plan = null;
  renderDesk();
  replan();
}));
setWiring(wiring);

// ---- Plugging in ----
// Drag a plug onto a computer; or click it, then click the computer; or from the keyboard,
// Enter on a plug and Enter on the other computer's. A cable's end pulls out the same way.

// The plug in the person's hand: { from, home, x, y, start, stuck }, x and y missing when
// it was picked up from the keyboard.
let held = null;
const say = (text) => { $("mesh-said").textContent = text; };
const at = (e) => { const d = $("mesh-desk").getBoundingClientRect(); return { x: e.clientX - d.left, y: e.clientY - d.top }; };
const under = (e) => document.elementsFromPoint(e.clientX, e.clientY).map((el) => el.closest("[data-pc]")).find((el) => el && el.dataset.pc !== held?.from);

function take(from, spot) {
  const s = socket(from, 0, 1);
  held = { from, home: { x: s.x - 28, y: s.y }, ...spot };
  $("mesh-desk").classList.add("holding");
  say(`Holding the plug of ${nameOf(from)}. Choose the computer to plug it into, or press Escape.`);
  renderDesk();
}

function aim(el) {
  for (const p of $("mesh-pcs").querySelectorAll(".target")) if (p !== el) p.classList.remove("target");
  el?.classList.add("target");
}

function letGo() {
  held = null;
  aim(null);
  $("mesh-desk").classList.remove("holding");
  renderDesk();
}

// A plug dropped on nothing springs back to where it hangs.
function springBack() {
  if (held?.x == null || window.motion.reduced()) return letGo();
  const mine = held, { x, y, home } = held, began = performance.now();
  const step = (now) => {
    if (held !== mine) return;
    const left = Math.pow(1 - Math.min(1, (now - began) / 180), 3);
    if (left < 0.01) return letGo();
    held.x = home.x + (x - home.x) * left;
    held.y = home.y + (y - home.y) * left;
    drawCables();
    requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}

const same = (c, a, b) => (c[0] === a && c[1] === b) || (c[0] === b && c[1] === a);

function plugIn(to) {
  const from = held.from;
  if (!cables.some((c) => same(c, from, to))) cables.push([from, to]);
  save("mesh-cables", cables);
  letGo();
  say(`${nameOf(from)} is plugged into ${nameOf(to)}.`);
  replan();
}

function unplug(from, to) {
  cables = cables.filter((c) => !same(c, from, to));
  save("mesh-cables", cables);
  say(`${nameOf(from)} is unplugged from ${nameOf(to)}.`);
}

const desk = $("mesh-desk");
desk.addEventListener("pointerdown", (e) => {
  if (e.button || fixed()) return;
  if (held?.stuck) {
    const el = under(e);
    e.preventDefault();
    if (el) plugIn(el.dataset.pc); else springBack();
    return;
  }
  const plug = e.target.closest("[data-plug]"), end = e.target.closest("[data-end]");
  if (held || (!plug && !end)) return;
  e.preventDefault();
  const p = at(e);
  if (plug) take(plug.closest("[data-pc]").dataset.pc, { ...p, start: p });
  else {
    const [from, to] = end.dataset.end.split(" ");
    unplug(from, to);
    take(from, { ...p, start: p, pulled: true });
  }
  desk.setPointerCapture(e.pointerId);
});
desk.addEventListener("pointermove", (e) => {
  if (held?.x != null && held.start) {
    Object.assign(held, at(e));
    aim(under(e));
    drawCables();
    return;
  }
  const el = e.target.closest?.("[data-pc]");
  if (el) point(el.dataset.pc);
});
desk.addEventListener("pointerup", (e) => {
  if (!held?.start || held.stuck) return;
  const p = at(e), still = Math.hypot(p.x - held.start.x, p.y - held.start.y) < 5;
  const el = under(e);
  // A click on a hanging plug picks it up; on a cable's end it only unplugs.
  if (still && !held.pulled) held.stuck = true;
  else if (!still && el) plugIn(el.dataset.pc);
  else { const { pulled } = held; springBack(); if (pulled) replan(); }
});
desk.addEventListener("pointercancel", () => { if (held) { letGo(); replan(); } });
// Clicks without a pointer: the keyboard, or a screen reader.
desk.addEventListener("click", (e) => {
  if (e.detail || fixed()) return;
  const plug = e.target.closest("[data-plug]"), end = e.target.closest("[data-end]");
  if (end) {
    const [from, to] = end.dataset.end.split(" ");
    unplug(from, to);
    renderDesk();
    $("mesh-pcs").querySelector(`[data-pc="${CSS.escape(from)}"] [data-plug]`)?.focus();
    replan();
  } else if (plug) {
    const id = plug.closest("[data-pc]").dataset.pc;
    if (!held) take(id, {});
    else if (held.from === id) letGo();
    else plugIn(id);
  }
});
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && held) { e.preventDefault(); springBack(); say("Put the plug back."); } });

// ---- What the pointed-at computer measured ----

let pointed = null;
function point(id) {
  if (pointed === id) return;
  pointed = id;
  renderReadout();
}
desk.addEventListener("focusin", (e) => { const el = e.target.closest("[data-pc]"); if (el) point(el.dataset.pc); });

function renderReadout() {
  const p = pc(pointed), r = p?.row;
  if (held) {
    put($("mesh-readout"), "Drop the plug on the computer to join.");
  } else if (!p) {
    put($("mesh-readout"), pcs.length > 1 && wiring === "manual" && !joined().length && !running ? "Drag a plug from one computer to another to join them." : "Point at a computer to see what it measured.");
  } else {
    const face = pixel.face(p.id, p.kind, p.name), who = pixel.maker(face.maker, face.os).name;
    const model = String(face.model || "");
    const bits = [`<b>${esc(p.name)}</b>`];
    if (model || who) bits.push(esc(model.toLowerCase().startsWith(who.toLowerCase()) ? model : `${who} ${model}`.trim()));
    if (!p.online) bits.push("offline");
    else if (!r) bits.push("measuring");
    else if (r.error) bits.push(esc(r.error));
    else {
      bits.push(`${fmt(r.free_gb, 1)} of ${fmt(r.total_gb)} GB free`, `memory ${fmt(r.mem_gbs)} GB/s`, r.gpu ? `GPU ${esc(r.gpu)}` : "no GPU, runs on the CPU");
      if (!p.local) bits.push(`${r.relay ? "relay" : "direct"}, ${fmt(r.rtt_ms, 1)} ms`, `${fmt(r.up_mbps, 1)} Mbit/s up`);
    }
    put($("mesh-readout"), bits.map((b) => `<span>${b}</span>`).join(" "));
  }
}

// ---- The split ----

// What the last plan was made from, to know when it is out of date: who answered, and how
// much memory they had. Free memory always moves a little, so only a real change counts.
let basis = null;
const present = () => [me()?.id, ...joined()].filter((id) => pc(id)?.row?.engine);
function moved() {
  if (!basis) return true;
  const now = present();
  return now.length !== basis.size || now.some((id) => !basis.has(id) || Math.abs(pc(id).row.free_gb - basis.get(id)) > Math.max(0.5, basis.get(id) * 0.15));
}

async function replan() {
  if (locked()) return;
  const mine = ++planAsked;
  if (!me()?.row || !isLink(link())) {
    plan = null;
    basis = null;
    planning = false;
    message("");
    renderSplit();
    renderDesk();
    return connect();
  }
  planning = true;
  basis = new Map(present().map((id) => [id, pc(id).row.free_gb]));
  renderSplit();
  try {
    const p = await invoke("mesh_plan", { model: link(), throughput: goal === "throughput", devices: joined(), useAnyway: anyway });
    if (mine !== planAsked || locked()) return;
    plan = p;
    message("");
  } catch (e) {
    if (mine !== planAsked || locked()) return;
    plan = null;
    message(String(e));
  }
  planning = false;
  renderSplit();
  renderDesk();
  connect();
}

function renderCells(pipelines) {
  put($("mesh-plan"), pipelines.map((p) => `<div class="mesh-copy">${p.stages.map((s) => {
    const n = s.end - s.start;
    return `<div class="mesh-share" data-layers="${n}"><div class="mesh-cells" aria-hidden="true">${"<i></i>".repeat(n)}</div><p><b>${esc(s.device)}</b></p><p>${n} ${n === 1 ? "layer" : "layers"}${s.ms ? `, ${fmt(s.ms, 1)} ms a token` : ""}</p></div>`;
  }).join("")}</div>`).join(""));
  for (const el of $("mesh-plan").querySelectorAll("[data-layers]")) el.style.flex = `${el.dataset.layers} 1 0`;
}

function speed(pipelines) {
  const p = pipelines[0], all = pipelines.reduce((n, x) => n + x.tokens_per_s, 0);
  const copies = pipelines.length > 1 ? `${pipelines.length} copies of the model. ` : "";
  return `${copies}About ${fmt(p.token_ms)} ms a token for one conversation${p.network_ms >= 0.5 ? `, ${fmt(p.network_ms)} ms of it network` : ""}. ${fmt(all, 1)} tokens/s with every computer busy.`;
}

const list = (names) => names.map(esc).join(", ");

function renderSplit() {
  const lines = [];
  if (running) {
    renderCells(running.pipelines);
    lines.push(speed(running.pipelines));
    if (running.drafters.length) lines.push(`${list(running.drafters)} ${running.drafters.length === 1 ? "drafts" : "draft"} guesses, so each pass can confirm several tokens.`);
  } else if (planning) {
    lines.push("Working out the split…");
  } else if (!plan) {
    renderCells([]);
    lines.push(!me()?.row ? "Measuring this computer…" : wiring === "auto" ? "Pick a model to see how it splits over your computers." : "Pick a model to see how it splits over the computers you plug in.");
  } else {
    renderCells(plan.pipelines);
    const size = `${esc(plan.model)} (${fmt(plan.gb, 1)} GB)`;
    if (plan.pipelines.length) lines.push(`${size}. ${speed(plan.pipelines)}`);
    else lines.push(`${size} does not fit in the free memory of ${joined().length ? "these computers" : "this computer"}. ${wiring === "auto" ? "Pair another one" : "Plug in another one"}, free some memory, or pick a smaller model.`);
    if (plan.pipelines.length) {
      for (const id of joined()) {
        const p = pc(id);
        if (plan.unused.includes(p.name)) lines.push(`${esc(p.name)} rests: ${goal === "latency" ? "one conversation is faster" : "the split is better"} without it. <button class="link" data-anyway="${esc(id)}">Use it anyway</button>`);
        else if (anyway.includes(id)) lines.push(`${esc(p.name)} is used because you asked${plan.free_ms != null && plan.free_ms < plan.pipelines[0].token_ms - 0.5 ? `; without it, ${fmt(plan.free_ms)} ms a token` : ""}. <button class="link" data-anyway="${esc(id)}">Let the planner choose</button>`);
      }
    }
  }
  if (!running && !planning) {
    const out = joined().map(pc).filter((p) => !p.online || p.row?.error || (p.row && !p.row.engine));
    if (out.length) lines.push(`${list(out.map((p) => p.name))} cannot take part now.`);
  }
  const theirs = joined().map(pc).filter((p) => p.row?.shared && !p.row.error);
  if (theirs.length) lines.push(`${list(theirs.map((p) => p.name))} ${theirs.length === 1 ? "is" : "are"} someone else's: conversations pass through ${theirs.length === 1 ? "it" : "them"}.`);
  put($("mesh-sum"), lines.map((l) => `<p>${l}</p>`).join(""));
}
$("mesh-sum").addEventListener("click", (e) => {
  const id = e.target.closest("[data-anyway]")?.dataset.anyway;
  if (!id) return;
  anyway = anyway.includes(id) ? anyway.filter((x) => x !== id) : [...anyway, id];
  save("mesh-anyway", anyway);
  replan();
});

function renderRunning(s) {
  running = s.running ? s : null;
  $("mesh-running").classList.toggle("hidden", !running);
  $("mesh-live").classList.toggle("hidden", !running);
  $("mesh-run").classList.toggle("hidden", !!running);
  $("mesh-stop").classList.toggle("hidden", !running);
  $("mesh-model").disabled = !!running;
  document.querySelectorAll("[data-goal], [data-wiring]").forEach((b) => { b.disabled = !!running; });
  if (running) {
    planning = false;
    $("mesh-name").textContent = s.model;
    put($("mesh-url"), `<span class="mono code">${esc(s.url)}</span><button data-copy="${esc(s.url)}">${copyIcon}</button>`);
  }
  renderSplit();
  renderDesk();
  if (running) connect();
}

async function start() {
  if (!link()) {
    message(account ? "Pick a model first." : "Paste a model's link from Hugging Face first.", "warn");
    $("mesh-model").focus();
    return;
  }
  message("");
  busy("Starting…");
  starting = true;
  renderDesk();
  let s = { running: false };
  try {
    s = await invoke("mesh_start", { model: link(), throughput: goal === "throughput", devices: joined(), useAnyway: anyway, port: PORT });
  } catch (e) {
    message(String(e));
  } finally {
    starting = false;
    busy("");
    renderRunning(s);
  }
}

listen("mesh-phase", (e) => {
  if (!$("mesh-phase").classList.contains("hidden")) $("mesh-phase-text").textContent = e.payload;
});

$("mesh-cancel").addEventListener("click", () => invoke("mesh_stop").catch((e) => message(String(e))));
$("mesh-run").addEventListener("click", start);
$("mesh-stop").addEventListener("click", async () => {
  await invoke("mesh_stop").catch((e) => message(String(e)));
  renderRunning({ running: false });
  replan();
});
document.querySelectorAll("[data-goal]").forEach((b) => b.addEventListener("click", () => {
  goal = b.dataset.goal;
  document.querySelectorAll("[data-goal]").forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
  replan();
}));

// Stage timings while serving and the page is on screen.
setInterval(async () => {
  if (!running || held || !shown()) return;
  renderRunning(await invoke("mesh_status").catch(() => ({ running: false })));
}, 3000);

// Picking a model: a pasted link always works; with a Hugging Face account connected,
// typing searches its models.
const box = $("mesh-model");
const pasteHint = $("mesh-model-hint").textContent;
const SEARCH_HINT = "Type to search, or paste a link. Only models that can run here are listed; the 4-bit file is used.";
let account = null;
let connecting = false;
let found = [];
let active = -1;
// The newest search; answers to older ones are dropped.
let asked = 0;
let timer = 0;
let settled = 0;

const isLink = (t) => /^(https?:\/\/|huggingface\.co\/|hf\.co\/)/i.test(t);
const count = (n) => (n >= 1e6 ? `${fmt(n / 1e6, 1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}K` : String(n));

function closeModels() {
  clearTimeout(timer);
  asked++;
  active = -1;
  $("mesh-models-box").classList.add("hidden");
  box.setAttribute("aria-expanded", "false");
  box.removeAttribute("aria-activedescendant");
}

function showModels(note) {
  $("mesh-models").innerHTML = found.map((m, i) => {
    const [owner, name] = m.id.split("/");
    const size = m.gb >= 0.1 ? `about ${fmt(m.gb, 1)} GB` : "";
    return `<li id="mesh-model-${i}" role="option" data-pick="${i}" aria-selected="${i === active}" title="${esc(m.id)}"><span class="name">${esc(name)} <span class="owner">${esc(owner)}</span></span><span class="hint">${size}</span><span class="hint">${count(m.downloads)} downloads</span></li>`;
  }).join("");
  $("mesh-models-note").textContent = note || "";
  $("mesh-models-box").classList.remove("hidden");
  box.setAttribute("aria-expanded", "true");
}

function mark(i) {
  active = i;
  document.querySelectorAll("#mesh-models li").forEach((li, n) => li.setAttribute("aria-selected", String(n === i)));
  const li = $(`mesh-model-${i}`);
  if (li) {
    box.setAttribute("aria-activedescendant", li.id);
    li.scrollIntoView({ block: "nearest" });
  }
}

async function searchModels(query = link()) {
  const mine = ++asked;
  if (!found.length) showModels("Searching Hugging Face…");
  try {
    const models = await invoke("hf_search", { query });
    if (mine !== asked) return;
    found = models;
    active = -1;
    box.removeAttribute("aria-activedescendant");
    showModels(models.length ? "" : `No model that can run here matches “${query}”.`);
  } catch (e) {
    if (mine !== asked) return;
    found = [];
    showModels(String(e));
  }
}

// Lists models for what is in the box: the most downloaded when it is empty.
function offer(wait) {
  clearTimeout(timer);
  if (box.disabled || isLink(link()) || (!account && !link())) return closeModels();
  if (!account) {
    found = [];
    return showModels("Connect Hugging Face to search its models, or paste a link.");
  }
  timer = setTimeout(() => searchModels(), wait);
}

function keep() {
  $("mesh-model-hint").textContent = account ? SEARCH_HINT : pasteHint;
  try { localStorage.setItem("mesh-link", isLink(link()) ? link() : ""); } catch {}
  // Typing settles before the model's header is read.
  clearTimeout(settled);
  settled = setTimeout(replan, 500);
}

function pick(i) {
  box.value = `https://huggingface.co/${found[i].id}`;
  keep();
  closeModels();
}

function renderAccount() {
  $("hf-state").classList.toggle("hidden", !account && !connecting);
  $("hf-state").textContent = connecting ? "Waiting for your browser…" : account ? `Connected as ${account}` : "";
  $("hf-connect").textContent = connecting ? "Cancel" : account ? "Disconnect" : "Connect Hugging Face";
  box.placeholder = account ? "Search models, such as qwen3 8b" : "Paste a model's link";
  $("mesh-model-hint").textContent = account ? SEARCH_HINT : pasteHint;
}

box.addEventListener("input", () => { keep(); offer(250); });
box.addEventListener("focus", () => offer(0));
box.addEventListener("click", () => { if (box.getAttribute("aria-expanded") === "false") offer(0); });
box.addEventListener("blur", closeModels);
box.addEventListener("keydown", (e) => {
  const open = box.getAttribute("aria-expanded") === "true";
  if (e.key === "Escape" && open) {
    e.stopPropagation();
    closeModels();
  } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && open && found.length) {
    e.preventDefault();
    const step = e.key === "ArrowDown" ? 1 : -1;
    mark(active < 0 ? (step > 0 ? 0 : found.length - 1) : (active + step + found.length) % found.length);
  } else if (e.key === "ArrowDown" && !open) {
    offer(0);
  } else if (e.key === "Enter" && open && active >= 0) {
    e.preventDefault();
    pick(active);
  }
});
// Before the box loses focus, which closes the list.
$("mesh-models-box").addEventListener("mousedown", (e) => e.preventDefault());
$("mesh-models").addEventListener("click", (e) => {
  const li = e.target.closest("[data-pick]");
  if (li) pick(Number(li.dataset.pick));
});
$("hf-connect").addEventListener("click", async () => {
  message("");
  if (account || connecting) {
    await invoke("hf_disconnect").catch((e) => message(String(e)));
    account = null;
    return renderAccount();
  }
  connecting = true;
  renderAccount();
  try {
    account = await invoke("hf_connect");
  } catch (e) {
    message(String(e));
  } finally {
    connecting = false;
    renderAccount();
  }
  // Signed in: the most downloaded models load at once, whatever link is still in the box.
  if (account) {
    box.focus();
    box.select();
    closeModels();
    searchModels("");
  }
});

// What the crab (crab.js) may ask of this page: what is here, and filling in its choices.
// Nothing in it starts or stops a model.
window.meshCrab = {
  snapshot: () => ({
    pcs: pcs.map((p) => ({ ...p, face: faces[p.id] })), locked: locked(), model: link(), goal, wiring, anyway: [...anyway],
    cables: cables.map((c) => [...c]),
  }),
  // Measures now, unless a measurement is already under way, which it waits for.
  async measure() {
    if (checking) {
      while (checking) await new Promise((done) => setTimeout(done, 100));
    } else await check();
  },
  set(to) {
    if (locked()) return;
    if (held) letGo();
    goal = to.goal;
    document.querySelectorAll("[data-goal]").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.goal === goal)));
    cables = to.cables.map((c) => [...c]);
    save("mesh-cables", cables);
    setWiring(to.wiring);
    wires = [];
    plan = null;
    box.value = to.model;
    closeModels();
    keep();
    renderDesk();
  },
};

// The last link is kept, so opening the app again does not mean finding it again.
try { box.value = localStorage.getItem("mesh-link") || ""; } catch {}
invoke("hf_account").then((name) => { account = name; renderAccount(); }).catch(() => {});
renderSplit();
invoke("mesh_status").then(renderRunning).catch(() => {});
})();
