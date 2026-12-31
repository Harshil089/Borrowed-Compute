// Sidle window. The Rust side does the work; this file renders state and
// forwards clicks.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

// The web view has no native confirm() dialog, so ask inside the window instead.
function ask(message, okLabel = "OK", danger = false) {
  return new Promise((resolve) => {
    const overlay = document.createElement("div");
    overlay.className = "ask-overlay";
    overlay.setAttribute("role", "alertdialog");
    overlay.setAttribute("aria-modal", "true");
    overlay.innerHTML = `
      <div class="ask-box">
        <p></p>
        <div class="ask-actions">
          <button data-ask="no">Cancel</button>
          <button data-ask="yes" class="primary ${danger ? "danger" : ""}"></button>
        </div>
      </div>`;
    overlay.querySelector("p").textContent = message;
    overlay.querySelector('[data-ask="yes"]').textContent = okLabel;
    const done = (answer) => {
      overlay.remove();
      document.removeEventListener("keydown", onKey, true);
      resolve(answer);
    };
    const onKey = (e) => {
      if (e.key === "Escape") { e.stopPropagation(); done(false); }
    };
    overlay.addEventListener("click", (e) => {
      const button = e.target.closest("[data-ask]");
      if (button) { e.stopPropagation(); done(button.dataset.ask === "yes"); }
    });
    document.addEventListener("keydown", onKey, true);
    document.body.appendChild(overlay);
    overlay.querySelector('[data-ask="no"]').focus();
  });
}

// Per-viewer conveniences only; the device identity and session live in Rust.
const store = {
  get(key) { try { return localStorage.getItem(key); } catch { return null; } },
  set(key, value) { try { localStorage.setItem(key, value); } catch { /* storage off */ } },
};

let status = null;
let devices = null;
let selectedMac = null;
let running = false;
let verificationUri = null;
let specCommand = null;
let myName = null;

// The route from this PC to the chosen Mac, and how far along it the run is.
const LEGS = ["pack", "upload", "run", "return"];
function setRoute() {
  $("node-from-pc").innerHTML = pixel.computer(pixel.face(status?.device_id, status?.kind));
  $("node-from-name").textContent = myName || "";
  $("node-to-name").textContent = selectedMac || "Choose a device";
  const mac = allMacs().find((d) => d.name === selectedMac);
  $("node-to-pc").innerHTML = pixel.computer(faceOf(mac));
  $("node-to-kind").textContent = !mac ? "" : mac.shared ? "Shared with you" : `${mac.kind === "windows" ? "PC" : "Mac"} · ${mac.online ? "online" : "offline"}`;
}

// The route strip: the dot travels out with the upload and back with the result, and the
// computer the job is on lights up.
let routeAt = "idle";
function setRouteLeg(leg, failed) {
  const fill = $("wire-fill"), packet = $("packet");
  const still = window.motion?.reduced() ?? false;
  const wire = (f, dur) => { fill.style.setProperty("--dur", `${still ? 0 : dur}ms`); fill.style.setProperty("--f", String(f)); };
  const travel = (from, to, back, dur) => {
    packet.classList.toggle("back", back);
    packet.style.setProperty("--dur", "0ms");
    packet.style.setProperty("--x", String(from));
    void packet.offsetWidth;
    packet.classList.add("on");
    packet.style.setProperty("--dur", `${still ? 0 : dur}ms`);
    packet.style.setProperty("--x", String(to));
    clearTimeout(packet.hideTimer);
    packet.hideTimer = setTimeout(() => packet.classList.remove("on"), still ? 0 : dur);
  };
  $("node-from").classList.toggle("active", leg === "pack" || leg === "upload");
  $("node-to").classList.toggle("active", leg === "run" && !failed);
  if (leg === "idle" || leg === "pack") { wire(0, 0); packet.classList.remove("on"); }
  else if (leg === "upload" && routeAt !== "upload") { wire(1, 900); travel(0, 1, false, 900); }
  else if (leg === "run") wire(1, 300);
  else if (leg === "done" && routeAt !== "done") { wire(1, 300); travel(1, 0, true, 500); }
  routeAt = leg;
}
$("relay-only").addEventListener("change", () => {
  const relay = $("relay-only").checked;
  $("wire").classList.toggle("relay", relay);
  $("wire-label").textContent = relay ? "via relay · encrypted" : "direct · encrypted";
});
function setLeg(leg, failed = false) {
  const legs = $("legs");
  const at = leg === "idle" ? -1 : leg === "done" ? LEGS.length : LEGS.indexOf(leg);
  legs.querySelectorAll("li").forEach((li, i) => {
    li.classList.toggle("done", i < at);
    li.classList.toggle("active", i === at);
  });
  legs.classList.toggle("idle", leg === "idle");
  legs.classList.toggle("failed", failed);
  // The marker sits at the start of the active phase, or at the Mac once the run is done.
  const p = leg === "idle" ? 0 : leg === "done" ? 1 : (at + 0.5) / LEGS.length;
  legs.style.setProperty("--p", String(p));
  setRouteLeg(leg, failed);
}

function showError(message) {
  $("error").textContent = message || "";
  $("error").classList.toggle("hidden", !message);
}

function ago(secs) {
  if (secs == null) return "never seen";
  if (secs < 86400) return `seen ${window.motion.since(secs)} ago`;
  const days = Math.floor(secs / 86400);
  return `seen ${days} ${days === 1 ? "day" : "days"} ago`;
}

// Signed out but with a Mac someone shared: the app works as a guest, without an account.
let wantSignIn = false;

function showAccount(name) {
  $("account").textContent = $("account-name").textContent = name;
}

async function loadStatus() {
  status = await invoke("get_status");
  const pc = status.kind === "windows";
  $("me-pc").innerHTML = pixel.computer(pixel.face(status.device_id, status.kind));
  $("me-kind").textContent = pc ? "This PC" : "This Mac";
  window.lendUI?.refresh();
  const guest = !status.signed_in && status.shared.length > 0 && !wantSignIn;
  $("signin-view").classList.toggle("hidden", status.signed_in || guest);
  renderSigninWhere();
  $("app-view").classList.toggle("hidden", !status.signed_in && !guest);
  $("signout").lastElementChild.textContent = guest ? "Sign in" : "Sign out";
  if (guest) {
    selectedMac = selectedMac || status.default_mac;
    myName = null;
    showAccount("Guest");
    devices = { me: status.device_id, devices: [], pairings: [] };
    renderMacs();
    loadServices();
    return;
  }
  if (!status.signed_in) {
    if (status.cloud_url_set) loadProviders();
    loadProviders();
    return;
  }
  selectedMac = selectedMac || status.default_mac;
  try {
    const a = await invoke("get_account");
    myName = a.device_name || null;
    showAccount(`${a.login}${a.device_name ? ` · ${a.device_name}` : ""}`);
    setRoute();
  } catch (e) {
    // The session belonged to another cloud; the app signed out, so show sign-in.
    if (String(e) === "signed-out") return loadStatus();
  }
  await loadDevices();
}

function cloudMessage(box, ok, text) {
  box.className = `banner ${ok ? "ok" : "bad"}`;
  box.textContent = text;
}

// The code part of a saved address; the account device's own code when it lives here.
function codeOf(url) {
  if (url.startsWith("iroh://")) return url.slice("iroh://".length);
  return status.lend?.host?.hosting ? status.device_id || "" : "";
}

async function testCloud(input, box) {
  const url = input.value.trim();
  if (!url) { cloudMessage(box, false, "Paste its code first."); return null; }
  box.className = "banner hidden";
  try {
    const normalized = await invoke("test_cloud_url", { url });
    input.value = codeOf(normalized);
    cloudMessage(box, true, "Connected. It answers.");
    return normalized;
  } catch (e) {
    cloudMessage(box, false, `Could not reach it: ${e}`);
    return null;
  }
}

async function loadDevices() {
  if (!status?.signed_in) { await loadStatus(); return; }
  try {
    devices = await invoke("list_devices");
    showError("");
  } catch (e) {
    showError(`Could not reach the cloud: ${e}`);
  }
  renderMacs();
}

function pairingFor(mac) {
  // A shared Mac let this PC in when it joined; its owner can still remove it there.
  if (mac.shared) return { status: "approved" };
  return devices?.pairings.find((p) => p.mac_id === mac.endpoint_id);
}

// Lending devices on this account, Mac or PC, then devices shared with this one through
// invites. Only a lending device checks in, so one that never did is left out. Whether a
// shared device is online is unknown until a run tries it, so it is treated as reachable.
function allMacs() {
  const own = (devices?.devices || []).filter((d) => d.last_seen_secs_ago != null && d.endpoint_id !== devices.me);
  const ownIds = new Set(own.map((m) => m.endpoint_id));
  const shared = (status?.shared || [])
    .filter((s) => !ownIds.has(s.id))
    .map((s) => ({ name: s.name, endpoint_id: s.id, kind: "mac", online: true, shared: true }));
  return own.concat(shared);
}

// A shared device's kind is not known until it reports it.
const faceOf = (m) => pixel.face(m?.endpoint_id, m?.shared ? undefined : m?.kind, m?.name);

function renderMacs() {
  const macs = allMacs();
  if (!macs.length) {
    $("macs").innerHTML = `<p class="empty-note">No other computer lends itself on this account yet. Install Sidle on it, sign in with the same account and turn on Lend this device, or join one someone shared with you.</p>`;
    setRoute();
    return;
  }
  if (!macs.some((m) => m.name === selectedMac)) {
    const paired = macs.find((m) => pairingFor(m)?.status === "approved");
    selectedMac = (paired || macs[0]).name;
  }
  $("macs").innerHTML = macs.map((m) => {
    const pairing = pairingFor(m);
    const paired = pairing?.status === "approved";
    // Whether it is online is in its line; only what there is to do gets a button.
    const action = m.shared
      ? `<button data-leave="${esc(m.name)}">Leave</button>`
      : paired ? "" : `<button data-pair="${esc(m.name)}">${pairing ? "Show code" : "Pair"}</button>`;
    return `
      <div class="mac ${m.name === selectedMac ? "selected" : ""}" data-mac="${esc(m.name)}" tabindex="0" role="button" aria-pressed="${m.name === selectedMac}">
        <span class="mini">${pixel.computer(faceOf(m))}</span>
        <span class="mac-meta">
          <span class="mac-name">${esc(m.name)}</span>
          <span class="mac-seen">${m.shared ? "Shared with you" : `${m.kind === "windows" ? "PC" : "Mac"} · ${m.online ? (isNearby(m.endpoint_id) ? "on this network" : "ready for runs") : esc(ago(m.last_seen_secs_ago))}`}</span>
        </span>
        ${action && `<span class="mac-foot">${action}</span>`}
      </div>`;
  }).join("");
  setRoute();
  updateRunButton();
  renderNearby();
  window.motion?.syncNav();
}

// ---- Devices on this network ----
// The device that holds the account, Mac or PC, advertises its code on the local network,
// so it can be picked instead of its long code being pasted. Picking one still leads to
// sign-in and pairing.
let nearby = [];
const isNearby = (id) => nearby.some((n) => n.id === id);

function nearbyButton(n, attr, action) {
  return `
    <button class="nearby-mac" ${attr}="${esc(n.id)}" data-name="${esc(n.name)}">
      <span class="mini">${pixel.computer(pixel.face(n.id, n.kind, n.name))}</span>
      <span class="mac-meta"><span class="mac-name">${esc(n.name)}</span><span class="mac-seen">${n.kind === "windows" ? "PC" : "Mac"} · on this network</span></span>
      <span class="nearby-go">${action}</span>
    </button>`;
}

function renderNearby() {
  $("signin-nearby").classList.toggle("hidden", !nearby.length);
  $("signin-nearby-list").innerHTML = nearby.map((n) => nearbyButton(n, "data-use-mac", "Use")).join("");
  // Signed in, offer only Macs that are not already in the list above.
  const known = new Set(allMacs().map((m) => m.endpoint_id));
  const others = nearby.filter((n) => !known.has(n.id));
  $("nearby-box").classList.toggle("hidden", !others.length);
  $("nearby").innerHTML = others.map((n) => nearbyButton(n, "data-switch-mac", "Switch")).join("");
}

listen("nearby", (event) => {
  nearby = event.payload;
  if (devices) renderMacs(); else renderNearby();
});
invoke("nearby_devices").then((list) => { nearby = list; renderNearby(); }).catch(() => {});

// Signed out: fill in the Mac's code and test it, as if it had been pasted.
$("signin-nearby-list").addEventListener("click", (event) => {
  const pick = event.target.closest("[data-use-mac]");
  if (!pick) return;
  $("signin-cloud").value = pick.dataset.useMac;
  $("signin-test").click();
});

// Signed in to another Mac: switching changes the account list, so sign in again.
async function switchToMac(id, name) {
  if (!(await ask(`Use the account on ${name}? You will sign in again there, then pair this computer with its devices.`, "Switch"))) return;
  try {
    const url = await invoke("test_cloud_url", { url: id });
    await invoke("set_cloud_url", { url });
    devices = null;
    await loadStatus();
  } catch (e) {
    showError(`Could not reach ${name}: ${e}`);
  }
}
$("nearby").addEventListener("click", (event) => {
  const pick = event.target.closest("[data-switch-mac]");
  if (pick) switchToMac(pick.dataset.switchMac, pick.dataset.name);
});

// ---- Add a device: one of yours signs in with the account code; someone else's by invite ----
const copyIcon = `<svg class="icon"><use href="#i-copy"/></svg>Copy`;
function renderAdd() {
  const code = codeOf(status.cloud_url);
  $("add-account").innerHTML = code
    ? `<span class="mono code">${esc(code)}</span><button data-copy="${esc(code)}">${copyIcon}</button>`
    : `<span>Sign in first.</span>`;
  // Only devices already on this account: picking another would mean switching accounts.
  const known = new Set(allMacs().map((m) => m.endpoint_id));
  const mine = nearby.filter((n) => known.has(n.id));
  $("add-nearby").classList.toggle("hidden", !mine.length);
  $("add-nearby-list").innerHTML = mine.map((n) => nearbyButton(n, "data-pick-mac", "Select")).join("");
}
$("add-open").addEventListener("click", () => { renderAdd(); $("add-dialog").classList.remove("hidden"); });
$("add-close").addEventListener("click", () => $("add-dialog").classList.add("hidden"));
$("add-nearby-list").addEventListener("click", (event) => {
  const own = event.target.closest("[data-pick-mac]");
  $("add-dialog").classList.add("hidden");
  if (own) {
    // Already on the account: select it, and start pairing if it is not paired yet.
    const mac = allMacs().find((m) => m.endpoint_id === own.dataset.pickMac);
    if (mac) document.querySelector(`[data-mac="${CSS.escape(mac.name)}"]`)?.click();
    document.querySelector(`[data-pair="${CSS.escape(mac?.name || "")}"]`)?.click();
  }
});
$("join-open").addEventListener("click", () => $("add-dialog").classList.add("hidden"));

function updateRunButton() {
  const mac = allMacs().find((d) => d.name === selectedMac);
  const paired = mac && pairingFor(mac)?.status === "approved";
  $("run").disabled = running || !selectedMac || !$("folder").value.trim();
  $("run-label").innerHTML = `${esc(selectedMac ? `Run on ${selectedMac}` : "Run")} <kbd>${window.motion?.mod ?? "⌘"}↵</kbd>`;
  if (selectedMac && mac && !paired) {
    $("run").title = `Pair with ${selectedMac} first`;
  } else {
    $("run").title = "";
  }
}

async function selectMac(name) {
  window.lendUI?.showRun();
  const switchedSystem = systemOf(name) !== systemOf(selectedMac);
  selectedMac = name;
  await invoke("choose_mac", { mac: name }).catch(() => {});
  renderMacs();
  loadServices();
  // Suggestions for a Mac do not run on a PC, and the other way round.
  if (switchedSystem && folder()) setFolder(folder());
}

// What the crab (crab.js) may ask of the run page: what could run this, and selecting one.
window.runCrab = {
  snapshot: () => ({
    folder: folder(),
    selected: selectedMac,
    macs: allMacs().map((m) => ({ name: m.name, kind: m.kind, online: m.online, nearby: isNearby(m.endpoint_id), paired: pairingFor(m)?.status === "approved" })),
  }),
  select: (name) => selectMac(name),
};

// ---- Services ----

let services = [];
// Ports forwarded to this PC, from the forwarding task: [{ job_id, remote, local }].
let forwards = [];
listen("forwards", (event) => { forwards = event.payload; renderServices(); });
// The forwarding task's poll of the selected Mac: the only source of this list, so a slow
// or failed check leaves it as it was instead of emptying it.
listen("services", (event) => {
  if (event.payload.mac !== selectedMac) return;
  services = event.payload.services;
  renderServices();
});
let servicesMac = null;

function loadServices() {
  const mac = allMacs().find((d) => d.name === selectedMac);
  if (servicesMac !== selectedMac) { servicesMac = selectedMac; services = []; forwards = []; renderServices(); }
  // Only an unpaired or missing Mac stops forwarding. One that looks offline for a moment
  // (a slow relay, a VPN) keeps its ports; forwarding ends by itself when a service does.
  if (!mac || pairingFor(mac)?.status !== "approved") { services = []; invoke("stop_forwarding").catch(() => {}); renderServices(); return; }
  if (mac.online) invoke("start_forwarding", { mac: selectedMac }).catch(() => {});
}

function uptime(startedAt) {
  const s = Math.max(0, Math.floor(Date.now() / 1000) - startedAt);
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}

function renderServices() {
  $("services-box").classList.toggle("hidden", services.length === 0);
  $("services").innerHTML = services.map((s) => `
    <li class="service">
      <span class="service-cmd">${esc(s.argv.join(" "))}</span>
      ${forwards.filter((f) => f.job_id === s.job_id).map((f) => `
        <button class="link service-port" data-open-port="${f.local}" title="Port ${f.remote} on ${esc(selectedMac)}">
          <svg class="icon"><use href="#i-plane"/></svg>localhost:${f.local}</button>`).join("")}
      ${s.ports.length && !forwards.some((f) => f.job_id === s.job_id) ? `<span class="service-up faint">Forwarding port ${s.ports.join(", ")}…</span>` : ""}
      <div class="service-foot">
        <span class="service-up">up ${esc(uptime(s.started_at))}</span>
        <span class="actions">
          <button data-watch="${esc(s.job_id)}" ${running ? "disabled" : ""}>Watch</button>
          <button class="danger" data-stop="${esc(s.job_id)}">Stop</button>
        </span>
      </div>
    </li>`).join("");
}

$("services").addEventListener("click", async (event) => {
  const port = event.target.closest("[data-open-port]");
  if (port) { invoke("open_url", { url: `http://localhost:${port.dataset.openPort}/` }).catch((e) => showError(String(e))); return; }
  const watch = event.target.closest("[data-watch]");
  const stop = event.target.closest("[data-stop]");
  if (watch) watchService(watch.dataset.watch);
  if (stop) {
    const s = services.find((x) => x.job_id === stop.dataset.stop);
    if (!(await ask(`Stop ${s ? s.argv.join(" ") : "this service"} on ${selectedMac}? Its workspace is deleted.`, "Stop service", true))) return;
    stop.disabled = true;
    try {
      await invoke("stop_job_service", { mac: selectedMac, jobId: stop.dataset.stop });
    } catch (e) {
      showError(String(e));
    }
    loadServices();
  }
});

// ---- Sign-in ----

$("signin-test").addEventListener("click", async () => {
  const url = await testCloud($("signin-cloud"), $("signin-cloud-msg"));
  if (!url) return;
  // Ask the new address which sign-ins it offers, and carry on with the sign-in waiting on it.
  await invoke("set_cloud_url", { url }).catch(() => {});
  loadProviders();
  finishMacChoice(true);
});

// The account lives on a Mac, so sign-in needs one. Use the Mac chosen before, else the
// only one on this network, else ask.
let macChoice = null;
function finishMacChoice(ok) {
  if (!macChoice) return;
  $("mac-dialog").classList.add("hidden");
  macChoice(ok);
  macChoice = null;
}
$("mac-cancel").addEventListener("click", () => finishMacChoice(false));
$("keep-here").addEventListener("click", async () => {
  if (!(await ask("Keep your account on this computer? Your other computers then sign in through this one, so it needs to be on when they sign in or pair.", "Keep it here"))) return;
  $("keep-here").disabled = true;
  try {
    await invoke("keep_account_here");
    loadProviders();
    finishMacChoice(true);
  } catch (e) {
    $("signin-cloud-msg").className = "banner bad";
    $("signin-cloud-msg").textContent = `Could not start the account here: ${e}`;
  } finally {
    $("keep-here").disabled = false;
  }
});

// Where sign-in goes, with a way to choose again: a computer can be pointed at someone
// else's account (which then refuses it), or at a computer that is gone.
function renderSigninWhere() {
  const code = codeOf(status.cloud_url || "");
  const here = status.lend?.host?.hosting;
  $("signin-where").classList.toggle("hidden", !status.cloud_url_set);
  const n = nearby.find((x) => x.id === code);
  $("signin-where-name").textContent = here ? "this computer" : n ? n.name : `the computer with code ${code.slice(0, 8)}…`;
}
$("signin-change").addEventListener("click", () => {
  $("signin-error").classList.add("hidden");
  $("signin-cloud").value = "";
  $("signin-cloud-msg").className = "banner hidden";
  $("mac-dialog").classList.remove("hidden");
  macChoice = () => loadStatus();
});

async function chooseMac() {
  if (status.cloud_url_set) return true;
  if (nearby.length === 1) {
    try {
      const url = await invoke("test_cloud_url", { url: nearby[0].id });
      await invoke("set_cloud_url", { url });
      return true;
    } catch { /* not reachable after all: ask */ }
  }
  $("signin-cloud").value = "";
  $("signin-cloud-msg").className = "banner hidden";
  $("mac-dialog").classList.remove("hidden");
  return new Promise((resolve) => { macChoice = resolve; });
}

// Shows Sign in with Google when the cloud at the typed address offers it.
async function loadProviders() {
  try {
    const p = await invoke("providers");
    $("signin-google").classList.toggle("hidden", !p.google);
  } catch {
    $("signin-google").classList.add("hidden");
  }
}

$("signin-btn").addEventListener("click", () => signIn("github"));
$("signin-google").addEventListener("click", () => signIn("google"));

async function signIn(provider) {
  $("signin-btn").disabled = true;
  $("signin-google").disabled = true;
  $("signin-error").classList.add("hidden");
  try {
    if (!(await chooseMac())) return;
    await invoke("login", { name: $("pc-name").value, provider });
    await loadStatus();
  } catch (e) {
    // The computer this one points at hosts another person's account.
    $("signin-error").textContent = /belongs to (another account|someone else)/.test(String(e))
      ? "That computer's account belongs to someone else, so it refused this sign-in. Press Change below and keep your own account on this computer (or on another computer of yours)."
      : `Sign-in failed: ${e}`;
    $("signin-error").classList.remove("hidden");
    await loadStatus().catch(() => {});
  } finally {
    $("signin-btn").disabled = false;
    $("signin-google").disabled = false;
    $("signin-code").classList.add("hidden");
  }
}

$("reopen").addEventListener("click", async () => {
  $("reopen-error").classList.add("hidden");
  try {
    await invoke("open_url", { url: verificationUri });
  } catch {
    $("reopen-error").textContent = `Your browser could not be opened. Type this address into it: ${verificationUri}`;
    $("reopen-error").classList.remove("hidden");
  }
});

listen("login-code", (event) => {
  verificationUri = event.payload.verification_uri;
  $("user-code").textContent = event.payload.user_code;
  $("reopen").textContent = verificationUri;
  $("reopen-error").classList.add("hidden");
  $("signin-code").classList.remove("hidden");
  // In a narrow window the code sits below the form, out of sight.
  $("signin-code").scrollIntoView({ block: "nearest" });
});

$("settings").addEventListener("click", () => {
  $("cloud-input").value = codeOf(status.cloud_url);
  $("cloud-msg").className = "banner hidden";
  $("cloud-dialog").classList.remove("hidden");
});
$("cloud-test").addEventListener("click", () => testCloud($("cloud-input"), $("cloud-msg")));
$("cloud-cancel").addEventListener("click", () => $("cloud-dialog").classList.add("hidden"));
$("cloud-save").addEventListener("click", async () => {
  const url = await testCloud($("cloud-input"), $("cloud-msg"));
  if (!url) return;
  // Unchanged, including this computer's own code while the account lives here.
  if (codeOf(url) === codeOf(status.cloud_url)) { $("cloud-dialog").classList.add("hidden"); return; }
  if (!(await ask("Save and sign out? You will sign in again through that computer.", "Save and sign out"))) return;
  await invoke("set_cloud_url", { url }).catch((e) => cloudMessage($("cloud-msg"), false, String(e)));
  $("cloud-dialog").classList.add("hidden");
  devices = null;
  await loadStatus();
});

// ---- Updates ----

function updateMessage(cls, text) {
  $("update-msg").className = `banner ${cls}`;
  $("update-text").textContent = text;
  $("update-meter").classList.add("hidden");
}

// "Downloading 1.9 of 6.9 MB", plus the attempt once a download has started again.
function updateProgressText(p) {
  const mb = (b) => (b / 1e6).toFixed(1);
  let text = p.total ? `Downloading ${mb(p.downloaded)} of ${mb(p.total)} MB` : `Downloading ${mb(p.downloaded)} MB`;
  if (p.attempt > 1) text += ` (connection dropped, try ${p.attempt} of ${p.attempts})`;
  return `${text}… The app restarts when it is done.`;
}

function meterScale(p) {
  return p.total ? `scaleX(${Math.min(1, p.downloaded / p.total).toFixed(3)})` : "";
}

listen("update-progress", (event) => {
  const p = event.payload;
  $("update-msg").className = "banner";
  $("update-text").textContent = updateProgressText(p);
  const meter = $("update-meter");
  meter.classList.remove("hidden");
  meter.classList.toggle("unknown", !p.total);
  meter.firstElementChild.style.transform = meterScale(p);
});

// Hotfix releases are 0.3.29-1 to the updater (semver) and 0.3.28.1 to people.
const shownVersion = (v) => v.replace(/^(\d+)\.(\d+)\.(\d+)-(\d+)$/, (_, a, b, c, n) => `${a}.${b}.${c - 1}.${n}`);

async function checkUpdate() {
  $("update-check").disabled = true;
  $("update-install").classList.add("hidden");
  updateMessage("", "Checking…");
  try {
    const u = await invoke("check_update");
    $("update-version").textContent = `This is version ${shownVersion(u.current)}.`;
    if (u.available) {
      updateMessage("warn", `Version ${shownVersion(u.available)} is available.`);
      $("update-install").classList.remove("hidden");
    } else {
      updateMessage("ok", "You have the latest version.");
    }
  } catch (e) {
    updateMessage("bad", `Could not check for updates: ${e}`);
  } finally {
    $("update-check").disabled = false;
  }
}

$("updates").addEventListener("click", () => {
  $("update-dialog").classList.remove("hidden");
  checkUpdate();
});
$("update-check").addEventListener("click", checkUpdate);
$("update-close").addEventListener("click", () => $("update-dialog").classList.add("hidden"));
$("update-install").addEventListener("click", installUpdate);

async function installUpdate() {
  $("update-install").disabled = true;
  $("update-check").disabled = true;
  updateMessage("", "Downloading and installing… The app restarts when it is done.");
  try {
    await invoke("install_update");
  } catch (e) {
    updateMessage("bad", `Could not install the update: ${e}`);
    $("update-install").disabled = false;
    $("update-check").disabled = false;
  }
}

// Whatever installer put this app here, it moves to the latest release on start, so an
// old setup file never leaves anyone on an old version.
async function updateOnStart() {
  let u;
  try {
    u = await invoke("check_update");
  } catch (_) {
    return; // Offline or GitHub unreachable: Check for updates still works later.
  }
  // Local builds are 0.1.0; replacing one with a release would undo the build under test.
  if (!u.available || u.current === "0.1.0") return;
  $("update-version").textContent = `This is version ${shownVersion(u.current)}.`;
  $("update-install").classList.remove("hidden");
  $("update-dialog").classList.remove("hidden");
  installUpdate();
}

$("signout").addEventListener("click", async () => {
  if (!status.signed_in) { wantSignIn = true; await loadStatus(); return; }
  if (!(await ask("Sign out of Sidle on this computer?", "Sign out", true))) return;
  await invoke("logout");
  devices = null;
  await loadStatus();
});

// ---- Macs and pairing ----

$("refresh").addEventListener("click", loadDevices);

$("macs").addEventListener("click", async (event) => {
  const pair = event.target.closest("[data-pair]");
  if (pair) { startPairing(pair.dataset.pair); return; }
  const leave = event.target.closest("[data-leave]");
  if (leave) {
    const name = leave.dataset.leave;
    if (!(await ask(`Leave ${name}? This PC forgets it. To use it again you need a new invite from its owner.`, "Leave", true))) return;
    await invoke("leave_mac", { mac: name }).catch((e) => showError(String(e)));
    if (selectedMac === name) selectedMac = null;
    await loadStatus();
    return;
  }
  const mac = event.target.closest("[data-mac]");
  if (mac) selectMac(mac.dataset.mac);
});
$("macs").addEventListener("keydown", (event) => {
  const mac = event.target.closest("[data-mac]");
  if (mac && (event.key === "Enter" || event.key === " ")) { event.preventDefault(); selectMac(mac.dataset.mac); }
});

let pairingOpen = false;

async function startPairing(macName) {
  $("pair-mac").textContent = macName;
  $("pair-code").textContent = "······";
  $("pair-msg").className = "banner hidden";
  $("pair-wait").classList.remove("hidden");
  $("pair-dialog").classList.remove("hidden");
  pairingOpen = true;
  try {
    const request = await invoke("request_pairing", { mac: macName });
    if (request.status === "approved") return pairDone(true, `Already paired with ${macName}.`);
    $("pair-code").textContent = request.code;
    const approved = await invoke("wait_pairing", { id: request.id, expiresInSecs: request.expires_in_secs ?? 600 });
    pairDone(approved, approved ? `Paired with ${macName}. You can run jobs on it now.` : "The code expired. Close this and click Pair again.");
  } catch (e) {
    pairDone(false, String(e));
  }
}

function pairDone(ok, message) {
  if (!pairingOpen) return;
  $("pair-wait").classList.add("hidden");
  $("pair-msg").className = `banner ${ok ? "ok" : "bad"}`;
  $("pair-msg").textContent = message;
  loadDevices();
}

$("pair-close").addEventListener("click", () => {
  pairingOpen = false;
  $("pair-dialog").classList.add("hidden");
  loadDevices();
});

// ---- Joining a shared Mac ----

let joining = false;

function openJoin() {
  $("join-input").value = "";
  $("join-msg").className = "banner hidden";
  $("join-stub").classList.add("hidden");
  $("join-go").disabled = false;
  $("join-dialog").classList.remove("hidden");
  $("join-input").focus();
}

listen("join-code", (event) => {
  $("join-code").textContent = event.payload;
  $("join-msg").className = "banner hidden";
  $("join-stub").classList.remove("hidden");
  $("join-wait").classList.remove("hidden");
});

$("join-go").addEventListener("click", async () => {
  const invite = $("join-input").value.trim();
  if (!invite) { $("join-input").focus(); return; }
  joining = true;
  $("join-go").disabled = true;
  $("join-msg").className = "banner";
  $("join-msg").textContent = "Reaching it…";
  try {
    const mac = await invoke("join_mac", { invite });
    if (!joining) return;
    $("join-wait").classList.add("hidden");
    $("join-msg").className = "banner ok";
    $("join-msg").textContent = `You're in. ${mac.name} is in your Macs; pick a folder and press Run.`;
    selectedMac = mac.name;
    wantSignIn = false;
    await loadStatus();
  } catch (e) {
    if (!joining) return;
    $("join-wait").classList.add("hidden");
    $("join-msg").className = "banner bad";
    $("join-msg").textContent = String(e);
    $("join-go").disabled = false;
  }
});

$("join-close").addEventListener("click", () => {
  joining = false;
  $("join-dialog").classList.add("hidden");
});
$("join-open").addEventListener("click", openJoin);
$("signin-join").addEventListener("click", openJoin);

// ---- Project and command ----

// What this project can run: its Build, Run and Test, then everything else.
let project = null;
// The command and Keep running each folder was last left with, so one project's command
// never runs in another.
const runs = (() => { try { return JSON.parse(store.get("runs")) || {}; } catch { return {}; } })();
const MAX_RUNS = 40;

const folder = () => $("folder").value.trim();
const systemOf = (name) => allMacs().find((d) => d.name === name)?.kind || null;

function remember() {
  const command = $("command").value.trim();
  delete runs[folder()];
  if (command && folder()) runs[folder()] = { command, service: $("as-service").checked };
  for (const old of Object.keys(runs).slice(0, -MAX_RUNS)) delete runs[old];
  store.set("runs", JSON.stringify(runs));
}

function setCommand(command, service) {
  $("command").value = command;
  $("as-service").checked = !!service;
  commandChanged();
}

// Presses the task the box holds, and says what has to run before it.
function commandChanged() {
  const now = $("command").value.trim();
  document.querySelectorAll("#tasks [data-pick]").forEach((b) => {
    b.setAttribute("aria-pressed", String(project.suggestions[b.dataset.pick].command === now));
  });
  updateRunButton();
  showFirst();
}

let firstAsked = 0, firstTimer = 0;
function showFirst() {
  const mine = ++firstAsked;
  clearTimeout(firstTimer);
  firstTimer = setTimeout(async () => {
    const command = $("command").value.trim() || specCommand || "";
    const steps = command && folder() ? await invoke("run_steps", { folder: folder(), command, kind: systemOf(selectedMac) }).catch(() => []) : [];
    if (mine !== firstAsked) return;
    $("first").innerHTML = steps.length ? `Runs ${steps.map((s) => `<code>${esc(s)}</code>`).join(" and ")} there first.` : "";
  }, 150);
}

function renderProject(info) {
  project = info;
  closeCommands();
  $("project-kind").textContent = info?.kind || "";
  $("project-kind").title = info ? `From ${info.reason}` : "";
  $("tasks").innerHTML = (info?.suggestions || []).map((s, i) => `<button type="button" data-pick="${i}" title="${esc(s.command)}">${esc(s.label)}</button>`).join("");
  $("tasks").classList.toggle("hidden", !info?.suggestions.length);
  $("commands-open").classList.toggle("hidden", !info?.more.length);
}

function pickCommand(s) {
  setCommand(s.command, s.service);
  remember();
}

$("tasks").addEventListener("click", (event) => {
  const task = event.target.closest("[data-pick]");
  if (task) pickCommand(project.suggestions[task.dataset.pick]);
});

let folderAsked = 0;
async function setFolder(path) {
  const mine = ++folderAsked;
  $("folder").value = path || "";
  // The end of a path says which project it is.
  $("folder").scrollLeft = $("folder").scrollWidth;
  store.set("folder", path || "");
  specCommand = null;
  $("hint").textContent = "";
  renderProject(null);
  // What each kind of device can run differs: no Swift on a PC, no make on Windows.
  const info = path ? await invoke("project_info", { folder: path, kind: systemOf(selectedMac) }) : {};
  if (mine !== folderAsked) return;
  $("command").placeholder = info.command || "cargo test";
  if (info.spec_error) {
    $("hint").textContent = `bc.toml has a problem: ${info.spec_error}`;
  } else if (info.has_spec) {
    specCommand = info.command;
    $("hint").textContent = "Using bc.toml from this folder. A command typed here replaces its command.";
  }
  renderProject(info.detected || null);
  const last = runs[path] || project?.suggestions[0];
  setCommand(last?.command || "", last?.service);
}

// ---- Everything the project can run, under the command ----

let picked = -1;
const all = () => [...project.suggestions, ...project.more];

function closeCommands() {
  picked = -1;
  $("commands-box").classList.add("hidden");
  $("command").setAttribute("aria-expanded", "false");
  $("command").removeAttribute("aria-activedescendant");
}

function openCommands() {
  if (!project?.more.length) return;
  $("commands").innerHTML = all().map((s, i) =>
    `<li id="command-${i}" role="option" data-pick="${i}" title="${esc(s.command)}"><span class="name">${esc(s.label)}</span><span class="hint">${esc(s.command)}</span></li>`).join("");
  $("commands-box").classList.remove("hidden");
  $("command").setAttribute("aria-expanded", "true");
  const now = $("command").value.trim();
  markCommand(Math.max(0, all().findIndex((s) => s.command === now)));
}

function markCommand(i) {
  picked = i;
  document.querySelectorAll("#commands li").forEach((li, n) => li.setAttribute("aria-selected", String(n === i)));
  $("command").setAttribute("aria-activedescendant", `command-${i}`);
  $(`command-${i}`)?.scrollIntoView({ block: "nearest" });
}

// The box keeps focus, or leaving it would close the list before the click.
for (const id of ["commands-open", "commands-box"]) $(id).addEventListener("mousedown", (e) => { e.preventDefault(); $("command").focus(); });
$("commands-open").addEventListener("click", () => ($("commands-box").classList.contains("hidden") ? openCommands() : closeCommands()));
$("commands").addEventListener("click", (event) => {
  const li = event.target.closest("[data-pick]");
  if (!li) return;
  pickCommand(all()[li.dataset.pick]);
  closeCommands();
});
$("command").addEventListener("blur", closeCommands);

$("choose").addEventListener("click", async () => {
  const picked = await invoke("pick_folder").catch((e) => showError(String(e)));
  if (picked) setFolder(picked);
});
$("folder").addEventListener("change", () => setFolder(folder()));
$("folder").addEventListener("blur", () => { $("folder").scrollLeft = $("folder").scrollWidth; });
$("folder").addEventListener("input", updateRunButton);
$("command").addEventListener("input", () => { closeCommands(); commandChanged(); remember(); });
$("command").addEventListener("keydown", (e) => {
  const open = picked >= 0, step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  if (step && project?.more.length) {
    e.preventDefault();
    if (open) markCommand((picked + step + all().length) % all().length);
    else openCommands();
  } else if (e.key === "Escape" && open) {
    e.stopPropagation();
    closeCommands();
  } else if (e.key === "Enter" && !e.metaKey && !e.ctrlKey) {
    if (open) { pickCommand(all()[picked]); closeCommands(); } else if (!$("run").disabled) runJob();
  }
});

// ---- Running ----

const consoleEl = $("console");
let atBottom = true;
consoleEl.addEventListener("scroll", () => {
  atBottom = consoleEl.scrollHeight - consoleEl.scrollTop - consoleEl.clientHeight < 24;
});

function appendOutput(stream, text) {
  const last = consoleEl.lastChild;
  if (last && last.dataset.stream === stream) {
    last.textContent += text;
  } else {
    const span = document.createElement("span");
    span.dataset.stream = stream;
    if (stream !== "stdout") span.className = stream;
    span.textContent = text;
    consoleEl.appendChild(span);
  }
  if (atBottom) consoleEl.scrollTop = consoleEl.scrollHeight;
}

let sawOutput = false;
listen("job-output", (event) => {
  // The first output means the upload is over and the job is running on the Mac.
  if (running && !sawOutput && event.payload.stream !== "notice") {
    sawOutput = true;
    setPhase(`Running on ${selectedMac}…`, true);
    setLeg("run");
  }
  appendOutput(event.payload.stream, event.payload.text);
});
listen("job-phase", (event) => {
  setPhase(event.payload, true);
  // Phase messages come from the Rust side; their opening word says which leg is flying.
  const text = String(event.payload);
  if (/^(Finding|Packing)/.test(text)) setLeg("pack");
  else if (/^Connecting/.test(text)) setLeg("upload");
});

$("result").addEventListener("click", (event) => {
  const log = event.target.closest("[data-log]");
  if (log) invoke("open_log", { path: log.dataset.log }).catch((e) => showError(String(e)));
});

function setPhase(text, busy) {
  $("phase").innerHTML = `${busy ? '<span class="spinner"></span>' : ""}<span>${esc(text)}</span>`;
}

function ms(v) { return v == null ? "–" : v < 1000 ? `${v} ms` : `${(v / 1000).toFixed(1)} s`; }
// The same figure as HTML: the number in carbon, the unit set small beside it.
function fig(v) {
  if (v == null) return "–";
  return v < 1000 ? `${v}<i>ms</i>` : `${(v / 1000).toFixed(1)}<i>s</i>`;
}
function mb(bytes) { return `${Math.round(bytes / 1048576)}<i>MB</i>`; }
function setRunTab(word) {
  $("run-tab").textContent = word;
  $("run-tab").classList.toggle("hidden", word === "Ready");
}

// The outcome badge on the result, and its color.
function stampFor(r) {
  if (r.outcome === "success") return ["ok", "Done"];
  if (r.outcome === "cancelled") return ["void", "Cancelled"];
  if (r.outcome === "detached") return ["ok", "Still up"];
  if (r.outcome === "rejected") return ["bad", "Refused"];
  return ["bad", r.status === 124 ? "Timed out" : `Exit ${r.status}`];
}

function renderResult(r) {
  const t = r.timings;
  const u = r.usage;
  const [cls, word] = stampFor(r);
  const cores = u && u.wall_ms > 0 ? ((u.user_ms + u.system_ms) / u.wall_ms).toFixed(1) : null;
  const row = (label, value) => `<dt>${label}</dt><dd data-count>${value}</dd>`;
  $("result").innerHTML = `
    <div class="result-top">
      <div class="result-time">
        <span class="label">${u ? `Ran on ${esc(selectedMac || "the other computer")}` : "Total"}</span>
        <strong data-count>${fig(u ? u.wall_ms : t.total_ms)}</strong>
      </div>
      <span class="stamp ${cls}">${esc(word)}</span>
    </div>
    <div class="result-line">
      <p class="result-msg">${esc(r.message)}</p>
      <button class="link" data-log="${esc(r.log_path)}"><svg class="icon"><use href="#i-doc"/></svg>Open log</button>
    </div>
    <p class="result-trip">
      <span><b>Total</b> <span class="num">${fig(t.total_ms)}</span></span>
      <span><b>Path</b> ${t.via_relay ? "via relay" : "direct"}</span>
    </p>
    <dl class="ledger">
      ${u ? row("CPU", `${fig(u.user_ms + u.system_ms)}`) : row("CPU", "<small>n/a</small>")}
      ${u ? row("Cores", `${cores}`) : row("Cores", "<small>n/a</small>")}
      ${u ? row("Memory", mb(u.max_rss_bytes)) : row("Memory", "<small>n/a</small>")}
      ${row("Upload", `${fig(t.upload_ms)}`)}
      ${row("Connect", fig(t.connect_ms))}
      ${row("First out", fig(t.first_log_ms))}
    </dl>`;
  $("result").classList.remove("hidden");
  window.motion?.countUp($("result"));
}

// While a run or server is up, the Run button becomes its clock.
let runTimer = null;
function clockText(secs) {
  const s = Math.max(0, Math.floor(secs)), h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}
function startRunTimer(service, sinceMs = Date.now()) {
  const tick = () => {
    const secs = (Date.now() - sinceMs) / 1000;
    $("run-time").textContent = service ? `Serving · ${clockText(secs)}` : secs < 60 ? `${secs.toFixed(1)} s` : clockText(secs);
  };
  tick();
  clearInterval(runTimer);
  runTimer = setInterval(tick, service ? 1000 : 100);
  $("run").classList.add("is-running");
}
function stopRunTimer() {
  clearInterval(runTimer);
  runTimer = null;
  $("run").classList.remove("is-running");
}

function sizeOf(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1048576).toFixed(1)} MB`;
}

async function runJob() {
  if (running) return;
  const command = $("command").value.trim();
  if (!command && !specCommand) { showError("Type a command to run, or choose a folder with a bc.toml."); return; }
  showError("");
  running = true;
  sawOutput = false;
  consoleEl.textContent = "";
  atBottom = true;
  $("result").classList.add("hidden");
  const service = $("as-service").checked;
  startRunTimer(service);
  updateRunButton();
  $("cancel").textContent = service ? "Detach" : "Cancel run";
  $("cancel").title = service ? "Stop watching. The service keeps running on the other computer." : "";
  $("cancel").classList.remove("hidden");
  $("cancel").disabled = false;
  setPhase("Starting…", true);
  setLeg("pack");
  setRunTab("Running");
  // Once it is up, list it so it can be stopped from the rail.
  const listSoon = service ? setInterval(loadServices, 4000) : null;
  try {
    const r = await invoke("run_job", {
      mac: selectedMac,
      folder: $("folder").value.trim(),
      command,
      relayOnly: $("relay-only").checked,
      service,
    });
    clearInterval(listSoon);
    renderResult(r);
    setRunTab(stampFor(r)[1]);
    if (r.outcome === "success" || r.outcome === "detached") setLeg("done");
    else $("legs").classList.add("failed");
    setPhase(
      r.outcome === "rejected" ? `Not paired with ${selectedMac}. Click Pair next to it.`
        : r.outcome === "detached" ? "Detached. The service keeps running there until you stop it."
        : "Done.",
      false,
    );
    if (r.outcome === "rejected") loadDevices();
  } catch (e) {
    setPhase("Could not run the job.", false);
    $("legs").classList.add("failed");
    setRunTab("Not sent");
    showError(String(e));
  } finally {
    running = false;
    stopRunTimer();
    $("cancel").classList.add("hidden");
    updateRunButton();
    loadServices();
  }
}

// Shows a running service's recent and live output.
async function watchService(jobId) {
  if (running) return;
  showError("");
  running = true;
  sawOutput = false;
  consoleEl.textContent = "";
  atBottom = true;
  renderServices();
  $("result").classList.add("hidden");
  const started = services.find((s) => s.job_id === jobId)?.started_at;
  startRunTimer(true, started ? started * 1000 : Date.now());
  updateRunButton();
  $("cancel").textContent = "Detach";
  $("cancel").title = "Stop watching. The service keeps running on the other computer.";
  $("cancel").classList.remove("hidden");
  $("cancel").disabled = false;
  setLeg("run");
  setRunTab("Watching");
  try {
    const r = await invoke("attach_job_service", { mac: selectedMac, jobId });
    renderResult(r);
    setRunTab(stampFor(r)[1]);
    setPhase(r.outcome === "detached" ? "Detached. The service is still running." : "The service ended.", false);
  } catch (e) {
    setPhase("Could not watch the service.", false);
    showError(String(e));
  } finally {
    running = false;
    stopRunTimer();
    $("cancel").classList.add("hidden");
    updateRunButton();
    loadServices();
  }
}

$("run").addEventListener("click", runJob);
document.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key === "Enter" && !$("run-view").classList.contains("hidden") && !$("run").disabled) {
    e.preventDefault();
    runJob();
  }
});

// The command palette's Use-side entries: devices to run on, then actions.
window.motion?.addCommands(() => {
  if (!status?.signed_in) return [];
  const runOn = allMacs().map((m) => ({
    group: "Run on",
    label: m.name,
    sub: m.shared ? "Shared with you" : `${m.kind === "windows" ? "PC" : "Mac"} · ${m.online ? "online" : "offline"}`,
    icon: "i-laptop",
    run: () => selectMac(m.name),
  }));
  const actions = [];
  if (!$("run").disabled) actions.push({ group: "Actions", label: `Run ${$("command").value.trim() || "the folder's command"}`, sub: `${window.motion.mod}↵`, icon: "i-plane", run: runJob });
  actions.push(
    { group: "Actions", label: "Choose a project folder", icon: "i-folder", run: () => $("choose").click() },
    { group: "Actions", label: "Add a device", icon: "i-plus", run: () => $("add-open").click() },
    { group: "Actions", label: "Check for updates", icon: "i-down", run: () => $("updates").click() },
    { group: "Actions", label: "Sign out", icon: "i-out", run: () => $("signout").click() },
  );
  return runOn.concat(actions);
});
$("cancel").addEventListener("click", () => { $("cancel").disabled = true; invoke("cancel_job"); });
$("clear").addEventListener("click", () => {
  consoleEl.textContent = "";
  $("result").classList.add("hidden");
  setLeg("idle");
  setRunTab("Ready");
  setPhase("", false);
});

// ---- Start ----

$("as-service").addEventListener("change", remember);
setLeg("idle");
loadStatus()
  .then(() => { loadServices(); return setFolder(store.get("folder") || ""); })
  .catch((e) => showError(String(e)));
updateOnStart();
// Keep online states fresh without hammering the cloud.
setInterval(() => {
  if (status?.signed_in && !running && document.visibilityState === "visible") loadDevices().then(loadServices);
}, 15000);
