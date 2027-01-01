// The Agent page: conversations with the running model, which works with tools in a
// folder and remembers past conversations. The loop lives in the Rust side
// (`src/agent.rs`, `bc_cli::agent`); this file shows it. Own scope, like mesh.js.

(() => {
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const store = {
  get: (k) => { try { return localStorage.getItem(k); } catch { return null; } },
  set: (k, v) => { try { localStorage.setItem(k, v); } catch {} },
};

// The open conversation (null: a new one, made when the first message goes out).
let current = null;
let draftFolder = store.get("agent-folder") || null;
let modelReady = false;
let conversations = [];
// Conversations the agent is working on, and when each began.
const working = new Map();
// The log of the open conversation and of every working one, so a call that waits for the
// person is still there after looking at another conversation.
const logs = new Map();
// Calls by id, as shown.
const calls = new Map();

$("agent-think").checked = store.get("agent-think") === "1";
$("agent-think").addEventListener("change", () => store.set("agent-think", $("agent-think").checked ? "1" : "0"));

// Which calls run without asking (`Mode` in bc_cli::agent). The old "Don't ask" switch
// becomes Auto.
const MODES = {
  ask: "Asks before anything but reading",
  edits: "Asks for commands and the web",
  auto: "Never asks",
  plan: "Reads and plans, changes nothing",
};
let mode = store.get("agent-mode") || (store.get("agent-auto") === "1" ? "auto" : "ask");
if (!Object.hasOwn(MODES, mode)) mode = "ask";
// true: runs without asking; false: refused; null: asks. The same table as `Mode::allows`.
const allows = (m, risk) => (risk === "read" || m === "auto" || (m === "edits" && risk === "write") || (m === "plan" && risk === "net") ? true : m === "plan" ? false : null);
function setMode(m) {
  mode = m;
  store.set("agent-mode", m);
  $("agent-mode").value = m;
  $("agent-mode").title = $("agent-mode-about").textContent = MODES[m]; // the title, where the text has no room
  // A turn already running took the mode it started with; calls still waiting follow the new one.
  for (const log of logs.values()) {
    for (const step of log.querySelectorAll(".a-step.asks")) {
      const ok = allows(m, step.dataset.risk);
      if (ok !== null) decide(step, ok ? "allow" : "deny");
    }
  }
}
$("agent-mode").addEventListener("change", (e) => setMode(e.target.value));
setMode(mode);

const when = (secs) => {
  const d = new Date(secs * 1000);
  const today = new Date().toDateString() === d.toDateString();
  return today ? d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : d.toLocaleDateString([], { month: "short", day: "numeric" });
};
const tail = (path, n) => (path || "").split(/[\\/]/).filter(Boolean).slice(-n).join("/");
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

// ---- Steps: one line for each thing the agent did ----

// What each tool does, as a verb that holds before, during and after the call; and the
// argument that says most about it. Commands, paths and sums are set as code.
const TOOLS = {
  list_dir: ["List", "path", true],
  read_file: ["Read", "path", true],
  search: ["Search", "text", true],
  write_file: ["Write", "path", true],
  edit_file: ["Edit", "path", true],
  run: ["Run", "command", true],
  read_artifact: ["Read more", "id", true],
  clock: ["Time", "place"],
  calculate: ["Calculate", "expression", true],
  web_search: ["Web", "query"],
  fetch_url: ["Open", "url"],
  recall: ["Recall", "query"],
  remind: ["Remind", "text"],
  remember: ["Remember", "note"],
  use_skill: ["Skill", "name"],
  find_tools: ["Find tools", "query"],
  task: ["Hand off", "goal"],
};

function describe(c) {
  if (c.error) return ["Call", "It could not be read"];
  const args = c.arguments && typeof c.arguments === "object" ? c.arguments : {};
  const [verb, key, code] = TOOLS[c.name] || [];
  if (!verb) {
    // A tool of the person's own MCP server, `<server>__<tool>`.
    const [server, tool] = c.name.split(/__(.*)/);
    const first = Object.values(args).find((v) => typeof v === "string") || "";
    return [tool ? server : "Call", `<code>${esc(tool || server)}</code> ${esc(first)}`];
  }
  const said = args[key] || (c.name === "list_dir" ? "." : c.name === "clock" ? "here" : "");
  const more = c.name === "run" && args.device ? `on ${args.device}` : c.name === "remind" && args.when ? `${args.when}` : c.name === "search" && args.path ? `in ${args.path}` : "";
  return [verb, `${code ? `<code>${esc(said)}</code>` : esc(said)}${more ? ` <small>${esc(more)}</small>` : ""}`];
}

// An edit line by line, as [sign, line]: the longest run of shared lines stays, the rest
// is taken out or put in.
function diff(args) {
  const a = String(args.old ?? "").split("\n"), b = String(args.new ?? "").split("\n");
  const same = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) same[i][j] = a[i] === b[j] ? same[i + 1][j + 1] + 1 : Math.max(same[i + 1][j], same[i][j + 1]);
  }
  const out = [];
  let i = 0, j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) { out.push([" ", a[i++]]); j++; }
    else if (i < a.length && (j === b.length || same[i + 1][j] >= same[i][j + 1])) out.push(["−", a[i++]]);
    else out.push(["+", b[j++]]);
  }
  return out;
}

const DENIED = "The person did not allow this call.";

// What came of a call, in a few words read from its result; nothing where it gives none.
function fact(c) {
  if (c.asks) return ["", ""];
  if (c.text == null) return c.pending ? ["", '<span class="spinner"></span>Running'] : ["", "Not run"];
  const t = c.text;
  if (t === DENIED) return ["", "Not allowed"];
  if (t.startsWith("Not run:")) return ["", "Not run"];
  if (t.startsWith("You already made this exact call")) return ["", "Already done"];
  if (!c.ok) return ["bad", "Failed"];
  const args = c.arguments || {};
  if (c.name === "edit_file") {
    const d = diff(args);
    return ["", `+${d.filter(([sign]) => sign === "+").length} −${d.filter(([sign]) => sign === "−").length}`];
  }
  if (c.name === "write_file") return ["", plural(String(args.content ?? "").replace(/\n$/, "").split("\n").length, "line", "lines")];
  const exit = c.name === "run" && t.match(/^Exit code (-?\d+)/);
  if (exit) return [exit[1] === "0" ? "" : "bad", `Exit ${exit[1]}`];
  // Counted only when the whole result is here to count.
  if (t.includes("kept as artifact")) return ["", ""];
  if (c.name === "read_file") {
    const part = t.match(/\[lines (\d+–\d+ of \d+);/);
    const n = (t.match(/^ *\d+ {2}/gm) || []).length;
    return ["", part ? `Lines ${part[1]}` : n ? plural(n, "line", "lines") : ""];
  }
  if (c.name === "search") {
    if (t.startsWith("No line contains")) return ["", "No matches"];
    const n = t.split("\n").filter((l) => /^.+?:\d+: /.test(l)).length;
    return ["", !n ? "" : t.includes("[stopped at") ? `First ${n} matches` : plural(n, "match", "matches")];
  }
  return ["", ""];
}

// The whole of a call: what it was given, then what it gave back.
function detail(c) {
  const args = c.arguments || {};
  const parts = [];
  if (c.error) parts.push(`<pre>${esc(c.error)}</pre>`);
  else if (c.name === "edit_file") {
    const cls = { "+": "add", "−": "cut", " ": "" };
    parts.push(`<pre class="a-diff">${diff(args).map(([sign, l]) => `<span class="${cls[sign]}" data-sign="${sign}">${esc(l) || " "}</span>`).join("")}</pre>`);
  } else if (c.name === "write_file") parts.push(`<pre>${esc(args.content)}</pre>`);
  // The line above already says all of a call to one of these.
  else if (!TOOLS[c.name] || Object.keys(args).some((k) => k !== TOOLS[c.name][1] && !["device", "path", "when", "offset", "limit"].includes(k))) parts.push(`<pre>${esc(JSON.stringify(args, null, 2))}</pre>`);
  if (c.text != null && !(c.ok && ["edit_file", "write_file"].includes(c.name))) parts.push(`<pre>${esc(c.text)}</pre>`);
  return parts.length ? `<div class="a-body">${parts.join("")}</div>` : "";
}

function stepHtml(c, open) {
  const [verb, what] = describe(c);
  const [cls, said] = fact(c);
  return `<div class="a-step"${c.id ? ` data-call="${esc(c.id)}"` : ""}><details${open ? " open" : ""}><summary class="a-line"><span class="a-verb">${esc(verb)}</span><span class="a-what">${what}</span><span class="a-fact ${cls}">${said}</span></summary>${detail(c)}</details></div>`;
}

// A step that is only words: one line, and all of them once opened.
const noteHtml = (verb, what) =>
  `<div class="a-step"><details><summary class="a-line"><span class="a-verb">${verb}</span><span class="a-what">${esc(what)}</span></summary></details></div>`;

const find = (log, id) => log.querySelector(`[data-call="${CSS.escape(id)}"]`);

// Shows a call again after it changed, still open if the person had opened it.
function update(log, id, change) {
  const c = calls.get(id), step = find(log, id);
  if (!c || !step) return null;
  const open = step.querySelector("details").open && !c.asks;
  Object.assign(c, change);
  step.outerHTML = stepHtml(c, open || c.asks);
  return find(log, id);
}

// The model writes Markdown; it is shown formatted, never as raw marks. Everything is
// escaped first, so nothing the model writes becomes live HTML, and links stay text:
// following one would take the app's own window to the page.
function inline(s) {
  // Code spans first, untouched by the marks around them.
  return String(s).split(/`([^`]+)`/).map((p, i) => (i % 2 ? `<code>${esc(p)}</code>` : marks(p))).join("");
}

function marks(s) {
  return esc(s)
    .replace(/\*\*(.+?)\*\*|__(.+?)__/g, (_, a, b) => `<strong>${a ?? b}</strong>`)
    .replace(/(^|[^\w*])\*(?!\s)([^*]+?)\*(?!\w)/g, "$1<em>$2</em>")
    .replace(/(^|[^\w])_(?!\s)([^_]+?)_(?!\w)/g, "$1<em>$2</em>")
    .replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, '$1 (<span class="mono">$2</span>)')
    .replace(/\*\*|__/g, "");
}

function md(text) {
  const out = [];
  let list = null; // "ul" or "ol" while inside one
  let para = [];
  const flush = () => {
    if (para.length) out.push(`<p>${para.join("<br>")}</p>`);
    para = [];
  };
  const close = () => {
    if (list) out.push(`</${list}>`);
    list = null;
  };
  const parts = String(text ?? "").split(/^```[^\n]*\n?/m);
  parts.forEach((part, i) => {
    if (i % 2 === 1) {
      flush();
      close();
      out.push(`<pre><code>${esc(part.replace(/\n$/, ""))}</code></pre>`);
      return;
    }
    for (const line of part.split("\n")) {
      const h = line.match(/^\s{0,3}#{1,6}\s+(.*)$/);
      const ul = line.match(/^\s*[-*+•]\s+(.*)$/);
      const ol = line.match(/^\s*(\d+)[.)]\s+(.*)$/);
      if (!line.trim()) {
        flush();
        close();
      } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
        flush();
        close();
      } else if (h) {
        flush();
        close();
        out.push(`<p class="a-h">${inline(h[1].replace(/#+\s*$/, ""))}</p>`);
      } else if (ul || ol) {
        flush();
        const kind = ul ? "ul" : "ol";
        if (list !== kind) {
          close();
          out.push(kind === "ol" ? `<ol start="${Number(ol[1]) || 1}">` : "<ul>");
          list = kind;
        }
        out.push(`<li>${inline(ul ? ul[1] : ol[2])}</li>`);
      } else {
        close();
        para.push(inline(line));
      }
    }
  });
  flush();
  close();
  return out.join("");
}

function assistantHtml(m) {
  for (const c of m.calls || []) calls.set(c.id, c);
  const thought = m.thought ? noteHtml("Think", m.thought.trim()) : "";
  const text = m.text ? `<div class="a-md">${md(m.text)}</div>` : "";
  return thought + text + (m.calls || []).map((c) => stepHtml(c)).join("");
}
const userHtml = (text) => `<h3 class="a-user">${esc(text)}</h3>`;

// Changes a log, keeping the newest line in view if it was.
function grow(log, change) {
  const box = $("agent-scroll");
  const near = box.scrollHeight - box.scrollTop - box.clientHeight < 120;
  change();
  if (near && log.isConnected) box.scrollTop = box.scrollHeight;
}
const add = (log, html) => grow(log, () => log.insertAdjacentHTML("beforeend", html));

function showError(e) {
  $("agent-error").textContent = e ? String(e) : "";
  $("agent-error").classList.toggle("hidden", !e);
}

const pageShown = () => !document.hidden && !document.querySelector('[data-page="agent"]').classList.contains("hidden");

function header(folder) {
  // The last two folders say which project; the whole path is in the tooltip.
  $("agent-folder-text").textContent = folder ? tail(folder, 2) : current ? "No folder" : "Choose a folder";
  $("agent-folder").title = folder || "The folder its file tools and commands work in";
  // A conversation keeps the folder it started with, until it is detached.
  $("agent-folder").disabled = !!current;
  $("agent-folder-clear").classList.toggle("hidden", !folder);
}

function controls() {
  const busy = working.has(current);
  $("agent-send").disabled = !modelReady;
  $("agent-send").classList.toggle("hidden", busy);
  $("agent-stop").classList.toggle("hidden", !busy);
  $("agent-live").classList.toggle("hidden", working.size === 0);
  tick();
}

const waiting = (id) => !!logs.get(id)?.querySelector(".a-step.asks");

// How long the open conversation has been working; nothing while it waits for the person.
function tick() {
  const began = working.get(current);
  $("agent-working").classList.toggle("hidden", !began || waiting(current));
  window.hermitPerch.work(!!began && !waiting(current));
  if (began) $("agent-working").lastElementChild.textContent = `Working, ${window.motion.since((Date.now() - began) / 1000)}`;
}
setInterval(() => working.has(current) && tick(), 1000);

async function renderList() {
  conversations = await invoke("agent_conversations").catch(() => []);
  $("agent-list").innerHTML = conversations.map((c) => {
    const state = waiting(c.id) ? "Needs you" : working.has(c.id) ? "Working" : "";
    const title = c.title || "New conversation";
    return `
    <li>
      <button class="a-conv" data-conv="${esc(c.id)}"><span title="${esc(title)}">${esc(title)}</span><span class="a-conv-where" title="${esc(c.folder || "")}">${esc(tail(c.folder, 1))}</span><span class="a-conv-when${state ? " now" : ""}">${state || esc(when(c.updated))}</span></button>
      <button class="icon-btn a-conv-del" data-del="${esc(c.id)}" title="Delete" aria-label="Delete ${esc(title)}"><svg class="icon"><use href="#i-x"/></svg></button>
    </li>`;
  }).join("") || `<li class="agent-none">None yet. The agent can read and edit the folder's files, run commands on this computer or a paired device, read web pages, and remember what you tell it.</li>`;
}

// Puts a conversation's log on the page; the one it replaces is kept only while working.
function showLog(id, log) {
  for (const k of logs.keys()) if (k !== id && !working.has(k)) logs.delete(k);
  if (id) logs.set(id, log);
  $("agent-log").replaceWith(log);
}

const newLog = () => $("agent-log").cloneNode(false);

function view(name, title) {
  $("agent").dataset.view = name;
  $("agent-title").textContent = title || "";
}

async function open(id) {
  current = id;
  showError("");
  if (!id) {
    view("start");
    showLog(null, newLog());
    header(draftFolder);
  } else {
    const c = await invoke("agent_open", { conversation: id }).catch((e) => { if (current === id) { current = null; showError(e); } return null; });
    if (!c || current !== id) return;
    let log = working.has(id) && logs.get(id);
    if (!log) {
      log = newLog();
      // Tool results follow their calls in order.
      const unanswered = [];
      let n = 0;
      for (const m of c.messages) {
        if (m.role === "assistant") {
          m.calls = (m.calls || []).map((x) => ({ ...x, id: `${id}-${n++}` }));
          unanswered.push(...m.calls);
        } else if (m.role === "tool") {
          const call = unanswered.shift();
          if (call) Object.assign(call, { text: m.text, ok: !m.text.startsWith("Error") });
        }
      }
      log.innerHTML = c.messages.map((m) => (m.role === "user" ? userHtml(m.text) : m.role === "assistant" ? assistantHtml(m) : "")).join("");
    }
    view("chat", c.title || "New conversation");
    showLog(id, log);
    header(c.folder);
  }
  controls();
  $("agent-scroll").scrollTop = $("agent-scroll").scrollHeight;
  renderList();
}

async function send(e) {
  e.preventDefault();
  const text = $("agent-input").value.trim();
  if (!text || !modelReady || working.has(current)) return;
  showError("");
  if (!current) {
    try {
      current = await invoke("agent_new", { folder: draftFolder });
    } catch (err) {
      showError(err);
      return;
    }
    view("chat", text.split("\n")[0].slice(0, 60));
    showLog(current, newLog());
    header(draftFolder);
  }
  const id = current, log = logs.get(id);
  $("agent-input").value = "";
  fitInput();
  log.insertAdjacentHTML("beforeend", userHtml(text));
  working.set(id, Date.now());
  controls();
  $("agent-scroll").scrollTop = $("agent-scroll").scrollHeight;
  renderList();
  try {
    await invoke("agent_send", { conversation: id, text, settings: { think: $("agent-think").checked, mode } });
  } catch {
    // The error came as an event too.
  } finally {
    working.delete(id);
    log.live = null;
    if (current !== id) logs.delete(id);
    controls();
    renderList();
  }
}

listen("agent-event", ({ payload }) => {
  const { conversation, event: ev } = payload;
  const log = logs.get(conversation);
  if (!log) return;
  const dropLive = () => { log.live?.remove(); log.live = null; };
  switch (ev.kind) {
    case "text":
      grow(log, () => {
        if (!log.live) {
          log.insertAdjacentHTML("beforeend", `<div class="a-md"></div>`);
          log.live = log.lastElementChild;
          log.live.raw = "";
        }
        log.live.raw += ev.text;
        log.live.innerHTML = md(log.live.raw);
      });
      break;
    case "retry":
      // The answer failed the harness's check and is being written again.
      dropLive();
      add(log, noteHtml("Retry", ev.reason));
      break;
    case "reply":
      grow(log, () => {
        dropLive();
        log.insertAdjacentHTML("beforeend", assistantHtml({ ...ev, calls: ev.calls.map((c) => ({ ...c, pending: true })) }));
      });
      break;
    case "approve": {
      const c = calls.get(ev.id);
      if (!c || !find(log, ev.id)) break;
      // The mode changed after the turn began: answer for it.
      const ok = allows(mode, ev.risk);
      if (ok !== null) { decide(find(log, ev.id), ok ? "allow" : "deny"); break; }
      grow(log, () => {
        const step = update(log, ev.id, { asks: true });
        step.classList.add("asks");
        step.dataset.risk = ev.risk;
        const yes = ev.name.includes("__") ? "Allow" : { write: "Allow change", run: "Run it", net: "Allow web access" }[ev.risk] || "Allow";
        step.insertAdjacentHTML("beforeend", `<div class="a-approve"><button class="primary" data-decide="allow">${yes}</button><button data-decide="deny">Don't allow</button><button class="link" data-decide="allow_always" title="Every ${esc(ev.name)} call in this conversation runs without asking">Always allow in this conversation</button></div>`);
        // Not while a message is being typed: Enter would answer for them.
        if (log.isConnected && pageShown() && !$("agent-input").value) step.querySelector(".primary").focus({ preventScroll: true });
      });
      tick();
      renderList();
      break;
    }
    case "result":
      grow(log, () => update(log, ev.id, { asks: false, ok: ev.ok, text: ev.text }));
      break;
    case "done": {
      const reused = ev.prompt_tokens ? Math.round((100 * ev.cached_tokens) / ev.prompt_tokens) : 0;
      const room = ev.context ? ` · ${Math.round((100 * ev.context_used) / ev.context)}% of the context used` : "";
      add(log, `<p class="a-stats">${plural(ev.steps, "step", "steps")} · ${ev.tokens_per_s.toFixed(1)} tokens/s · ${reused}% of the prompt already on the devices${room}</p>`);
      break;
    }
    case "error":
      dropLive();
      add(log, `<div class="banner bad">${esc(ev.message)}</div>`);
      break;
  }
});

// A reminder the agent set, now due: shown here too, in case notifications are off.
listen("agent-reminder", ({ payload }) => {
  const box = $("agent-reminders");
  box.insertAdjacentHTML("beforeend", `<div class="banner warn agent-reminder"><span><b>Reminder:</b> ${esc(payload.text)}</span><button class="link" data-dismiss>Dismiss</button></div>`);
});
$("agent-reminders").addEventListener("click", (e) => {
  if (e.target.closest("[data-dismiss]")) e.target.closest(".agent-reminder").remove();
});

function decide(step, decision) {
  const id = step.dataset.call;
  update(step.closest(".agent-log"), id, { asks: false, ...(decision === "deny" ? { text: DENIED, ok: false } : {}) });
  tick();
  renderList();
  invoke("agent_approve", { call: id, decision });
}
$("agent-scroll").addEventListener("click", (e) => {
  const b = e.target.closest("[data-decide]");
  if (b) decide(b.closest("[data-call]"), b.dataset.decide);
});

$("agent-list").addEventListener("click", async (e) => {
  const del = e.target.closest("[data-del]");
  if (del) {
    if (!(await ask("Delete this conversation? The agent can no longer recall it.", "Delete", true))) return;
    await invoke("agent_delete", { conversation: del.dataset.del }).catch(showError);
    renderList();
    return;
  }
  const row = e.target.closest("[data-conv]");
  if (row) open(row.dataset.conv);
});

// The message box grows with what is typed, up to its limit in the stylesheet.
function fitInput() {
  const box = $("agent-input");
  box.style.height = "auto";
  if (box.value) box.style.height = `${box.scrollHeight}px`;
}
$("agent-input").addEventListener("input", fitInput);
$("agent-back").addEventListener("click", () => open(null));
$("agent-form").addEventListener("submit", send);
$("agent-input").addEventListener("keydown", (e) => {
  if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
  e.preventDefault();
  $("agent-form").requestSubmit();
});
$("agent-stop").addEventListener("click", () => current && invoke("agent_stop", { conversation: current }));
$("agent-folder").addEventListener("click", async () => {
  const picked = await invoke("pick_folder").catch(() => null);
  if (!picked) return;
  draftFolder = picked;
  store.set("agent-folder", picked);
  header(picked);
});
// Detaching: a new conversation simply forgets the choice; an open one drops its folder
// for its next messages (its file tools and `run` go away).
$("agent-folder-clear").addEventListener("click", async () => {
  if (!current) {
    draftFolder = null;
    store.set("agent-folder", "");
    header(null);
    return;
  }
  try {
    await invoke("agent_detach_folder", { conversation: current });
    header(null);
  } catch (e) {
    showError(e);
  }
});
$("agent-to-mesh").addEventListener("click", () => window.lendUI.showPage("mesh"));

// ---- Memory and servers ----

function say(id, text, bad) {
  $(id).textContent = text;
  $(id).classList.toggle("bad", !!bad);
}

async function openMemory() {
  current = null;
  view("memory", "Memory and servers");
  controls();
  $("agent-memory").scrollTop = 0;
  for (const id of ["agent-notes-msg", "agent-server-msg", "agent-mcp-msg"]) say(id, "");
  $("agent-notes").value = await invoke("memory_get").catch(() => "");
  const server = await invoke("model_server_get").catch(() => ({}));
  $("agent-server-url").value = server.url || "";
  $("agent-server-model").value = server.model || "";
  $("agent-server-context").value = server.context || "";
  showMcp(await invoke("mcp_get").catch(() => ({ text: "" })));
}
$("agent-memory-open").addEventListener("click", openMemory);
$("agent-to-server").addEventListener("click", openMemory);
$("agent-notes-save").addEventListener("click", async () => {
  try {
    await invoke("memory_set", { text: $("agent-notes").value });
    say("agent-notes-msg", "Saved.");
  } catch (e) {
    say("agent-notes-msg", String(e), true);
  }
});
$("agent-server-save").addEventListener("click", async () => {
  const context = $("agent-server-context").value.replace(/[\s,]/g, "");
  if (!/^\d*$/.test(context)) { say("agent-server-msg", "The context is a whole number of tokens.", true); return; }
  const server = { url: $("agent-server-url").value.trim(), model: $("agent-server-model").value.trim(), context: Number(context) };
  try {
    await invoke("model_server_set", { server });
    say("agent-server-msg", "Saved.");
    checkModel();
  } catch (e) {
    say("agent-server-msg", String(e), true);
  }
});
function showMcp(m) {
  $("agent-mcp").value = m.text || "";
  const failed = m.failed || [];
  say("agent-mcp-msg", [...(m.servers || []).map((s) => `${s.name}: ${plural(s.tools, "tool", "tools")}`), ...failed].join("\n"), failed.length);
}
$("agent-mcp-save").addEventListener("click", async () => {
  say("agent-mcp-msg", "Starting…");
  try {
    showMcp(await invoke("mcp_set", { text: $("agent-mcp").value }));
  } catch (e) {
    say("agent-mcp-msg", String(e), true);
  }
});
$("agent-forget").addEventListener("click", async () => {
  if (!(await ask("Delete every conversation on this computer? This cannot be undone.", "Delete all", true))) return;
  const failed = await invoke("agent_delete", { conversation: null }).then(() => "", String);
  await open(null);
  showError(failed);
});

// The command palette's Agent entries, so any conversation is a few keys away.
window.motion.addCommands(() => {
  if ($("app-view").classList.contains("hidden")) return [];
  const go = (run) => () => { window.lendUI.showPage("agent"); run(); };
  return [
    { group: "Agent", label: "New conversation", icon: "i-plus", run: go(() => open(null).then(() => $("agent-input").focus())) },
    { group: "Agent", label: "Memory and servers", icon: "i-gear", run: go(openMemory) },
    ...conversations.slice(0, 8).map((c) => ({ group: "Agent", label: c.title || "New conversation", icon: "i-agent", sub: tail(c.folder, 1), run: go(() => open(c.id)) })),
  ];
});

// Whether a model runs, while the page is on screen.
async function checkModel() {
  modelReady = !!(await invoke("agent_model").catch(() => ""));
  $("agent-nomodel").classList.toggle("hidden", modelReady);
  $("agent-send").disabled = !modelReady;
}
setInterval(() => pageShown() && checkModel(), 3000);

checkModel();
open(null);
})();
