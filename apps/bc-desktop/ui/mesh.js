// The Mesh page: one model across this account's paired devices, served on this computer.
// All state lives in the Rust side (`src/mesh.rs`); this file renders it. Own scope, like lend.js.

(() => {
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const copyIcon = `<svg class="icon"><use href="#i-copy"/></svg>Copy`;
const PORT = 8484;

let goal = "latency";
let running = null;
// Devices the owner wants used even when the plan would be faster without them.
let include = [];
try { include = JSON.parse(localStorage.getItem("mesh-include")) || []; } catch {}

function message(text, kind = "bad") {
  $("mesh-msg").className = `banner ${kind}${text ? "" : " hidden"}`;
  $("mesh-msg").textContent = text || "";
}

function busy(text) {
  $("mesh-phase").classList.toggle("hidden", !text);
  $("mesh-phase-text").textContent = text || "";
  $("mesh-run").disabled = !!text;
  $("mesh-measure").disabled = !!text;
}

const fmt = (n, d = 0) => Number(n).toFixed(d);

function renderDevices(devices) {
  if (!devices.length) {
    $("mesh-devices").innerHTML = `<div class="board-empty">This computer is not paired with any device yet. Pair one under Use first.</div>`;
    return;
  }
  $("mesh-devices").innerHTML = devices.map((d) => {
    if (d.error) {
      return `<div class="mesh-dev"><span class="dep-main"><span class="dep-cmd">${esc(d.name)}</span><span class="dep-sub">${esc(d.error)}</span></span><span class="pill ${d.shared ? "warn" : "bad"}">${d.shared ? "Not allowed" : "Unreachable"}</span></div>`;
    }
    const pill = d.engine
      ? `<span class="mesh-pick"><label class="mesh-include" title="Give it layers even when the model would run faster without it"><span class="switch"><input type="checkbox" data-include="${esc(d.name)}"${include.includes(d.name) ? " checked" : ""}><span></span></span>Always use</label><span class="pill ok">Ready</span></span>`
      : `<span class="pill warn">Update needed</span>`;
    return `
      <div class="mesh-dev">
        <span class="dep-main">
          <span class="dep-cmd">${esc(d.name)}${d.shared ? ` <span class="pill">Shared</span>` : ""}</span>
          ${d.shared ? `<span class="dep-sub">Someone else's computer: it sees the conversations that pass through it.</span>` : ""}
          <span class="dep-sub">
            ${d.local ? `<span class="kv"><b>Role</b> coordinates, and holds the first layers</span>` : `<span class="kv"><b>Path</b> ${d.relay ? "relay" : "direct"}</span>
            <span class="kv"><b>Round trip</b> <span class="num">${fmt(d.rtt_ms, 1)}<i>ms</i></span></span>
            <span class="kv"><b>Upload</b> <span class="num">${fmt(d.up_mbps, 1)}<i>Mbit/s</i></span></span>`}
            <span class="kv"><b>Free memory</b> <span class="num">${fmt(d.free_gb, 1)}<i>of ${fmt(d.total_gb)} GB</i></span></span>
            <span class="kv"><b>Memory speed</b> <span class="num">${fmt(d.mem_gbs, 1)}<i>GB/s</i></span></span>
            <span class="kv"><b>GPU</b> ${d.gpu ? esc(d.gpu) : "none, runs on the CPU"}</span>
          </span>
        </span>
        ${pill}
      </div>`;
  }).join("");
}

function renderPlan(pipelines, unused = [], drafters = []) {
  $("mesh-plan-block").classList.toggle("hidden", !pipelines.length);
  if (!pipelines.length) return;
  const layers = Math.max(...pipelines.flatMap((p) => p.stages.map((s) => s.end)));
  $("mesh-plan").innerHTML = pipelines.map((p, i) => {
    const head = pipelines.length > 1 ? `<div class="board-head"><span>Copy ${i + 1} of the model</span></div>` : "";
    const stages = p.stages.map((s, k) => `
      <div class="mesh-stage">
        <span class="mesh-step">${k + 1}</span>
        <span class="dep-main">
          <span class="dep-cmd">${esc(s.device)}</span>
          <span class="dep-sub"><span class="kv"><b>Layers</b> <span class="num">${s.start}–${s.end - 1}</span></span>${s.ms ? `<span class="kv"><b>Measured</b> <span class="num">${fmt(s.ms, 1)}<i>ms a token</i></span></span>` : ""}</span>
          <span class="mesh-layers"><span style="left:${(s.start / layers) * 100}%;width:${((s.end - s.start) / layers) * 100}%"></span></span>
        </span>
        <span class="pill">${s.end - s.start} layers</span>
      </div>`).join("");
    const sum = `<div class="mesh-sum">About ${fmt(p.token_ms)} ms a token for one conversation (${fmt(p.network_ms)} ms of it network); ${fmt(p.tokens_per_s, 1)} tokens/s with every device busy.</div>`;
    return head + stages + sum;
  }).join("") + (drafters.length
    ? `<div class="mesh-sum">Swarm: ${drafters.map(esc).join(", ")} ${drafters.length === 1 ? "drafts" : "draft"} guesses for this model, so each pass can confirm several tokens.</div>`
    : unused.length ? `<div class="mesh-sum">Not used: one conversation is fastest without ${unused.map(esc).join(", ")}. Turn on Always use for a device to add it anyway, or choose Many requests to use every device.</div>` : "");
}

function renderRunning(s) {
  running = s.running ? s : null;
  $("mesh-running").classList.toggle("hidden", !running);
  $("mesh-live").classList.toggle("hidden", !running);
  $("mesh-run").classList.toggle("hidden", !!running);
  $("mesh-measure").classList.toggle("hidden", !!running);
  $("mesh-model").disabled = !!running;
  if (!running) return;
  $("mesh-name").textContent = s.model;
  $("mesh-url").innerHTML = `<span class="mono code">${esc(s.url)}</span><button data-copy="${esc(s.url)}">${copyIcon}</button>`;
  renderPlan(s.pipelines, [], s.drafters || []);
}

const link = () => $("mesh-model").value.trim();

async function measure() {
  message("");
  busy("Measuring your devices at once…");
  try {
    const r = await invoke("mesh_probe", { model: link(), throughput: goal === "throughput", include });
    renderDevices(r.devices);
    renderPlan(r.pipelines, r.unused);
    if (!r.model) return;
    const size = `${r.model} (${fmt(r.gb, 1)} GB)`;
    $("mesh-model-hint").textContent = `This link runs ${size}.`;
    const silent = r.devices.filter((d) => d.error).map((d) => d.name);
    const away = silent.length ? ` ${silent.join(", ")} did not answer and cannot be counted.` : "";
    if (!r.pipelines.length && r.devices.some((d) => d.engine)) message(`${size} does not fit in the free memory of the devices that answered, this computer included.${away} Pick a smaller model or free memory on them.`, "warn");
  } catch (e) {
    message(String(e));
  } finally {
    busy("");
  }
}

async function start() {
  if (!link()) {
    message("Paste a model's link from Hugging Face first.", "warn");
    $("mesh-model").focus();
    return;
  }
  message("");
  busy("Starting…");
  try {
    renderRunning(await invoke("mesh_start", { model: link(), throughput: goal === "throughput", include, port: PORT }));
  } catch (e) {
    message(String(e));
  } finally {
    busy("");
  }
}

listen("mesh-phase", (e) => {
  if (!$("mesh-phase").classList.contains("hidden")) $("mesh-phase-text").textContent = e.payload;
});

$("mesh-measure").addEventListener("click", measure);
$("mesh-devices").addEventListener("change", (e) => {
  const name = e.target.dataset.include;
  if (name === undefined) return;
  include = e.target.checked ? [...new Set([...include, name])] : include.filter((n) => n !== name);
  try { localStorage.setItem("mesh-include", JSON.stringify(include)); } catch {}
  if (!running) measure();
});
$("mesh-cancel").addEventListener("click", () => invoke("mesh_stop").catch((e) => message(String(e))));
$("mesh-run").addEventListener("click", start);
$("mesh-stop").addEventListener("click", async () => {
  await invoke("mesh_stop").catch((e) => message(String(e)));
  renderRunning({ running: false });
  renderPlan([]);
});
document.querySelectorAll("[data-goal]").forEach((b) => b.addEventListener("click", () => {
  goal = b.dataset.goal;
  document.querySelectorAll("[data-goal]").forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
}));

// Stage timings while serving and the page is on screen.
setInterval(async () => {
  if (!running || document.hidden || document.querySelector('[data-page="mesh"]').classList.contains("hidden")) return;
  renderRunning(await invoke("mesh_status").catch(() => ({ running: false })));
}, 3000);

// The last link is kept, so opening the app again does not mean finding it again.
const hint = $("mesh-model-hint").textContent;
try { $("mesh-model").value = localStorage.getItem("mesh-link") || ""; } catch {}
$("mesh-model").addEventListener("input", () => {
  $("mesh-model-hint").textContent = hint;
  try { localStorage.setItem("mesh-link", link()); } catch {}
});
invoke("mesh_status").then(renderRunning).catch(() => {});
})();
