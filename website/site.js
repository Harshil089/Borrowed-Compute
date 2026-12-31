// Sidle website: theme, header, sliding pills, the jump-to palette, release history, and the
// hero, where the crab carries one real measured run to the other computer and back.
(() => {
  const root = document.documentElement;
  root.classList.add("js");
  // ?still shows every part settled, for screenshots and reviews.
  const still = location.search.includes("still");
  const reduced = still || matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (still) root.classList.add("still");
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];
  const esc = (t) => String(t).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

  // ---- Which computer is reading: the hero window wears its frame, Download leads with it ----
  const plat = (navigator.userAgentData?.platform || navigator.platform || navigator.userAgent || "").toLowerCase();
  const os = /mac|iphone|ipad/.test(plat) ? "mac" : /win/.test(plat) ? "windows" : "other";
  root.dataset.os = os;
  const isMac = os === "mac";
  $$("[data-mod]").forEach((k) => { k.textContent = isMac ? "⌘K" : "Ctrl K"; });
  $(`.dl-card[data-os="${os}"]`)?.classList.add("mine");

  // ---- Download stage: OS switcher (keeps both platforms readable with or without JS) ----
  const dlStage = $("[data-dl-stage]");
  if (dlStage) {
    const dlStatus = $("[data-dl-status]", dlStage);
    const setOs = (targetOs) => {
      const next = targetOs === "windows" ? "windows" : "mac";
      dlStage.dataset.activeOs = next;
      $$("[data-os-switch]", dlStage).forEach((btn) => {
        const active = btn.dataset.osSwitch === next;
        btn.classList.toggle("is-active", active);
        btn.setAttribute("aria-pressed", String(active));
      });
      $$(".dl-panel", dlStage).forEach((panel) => {
        panel.classList.toggle("is-active", panel.dataset.os === next);
      });
      if (dlStatus) {
        dlStatus.textContent = next === "windows"
          ? "Windows 10 or 11 (64-bit) · Sidle-setup.exe"
          : "Apple Silicon Mac · Sidle.dmg";
      }
    };
    setOs(os === "windows" ? "windows" : "mac");
    $$("[data-os-switch]", dlStage).forEach((btn) => {
      btn.addEventListener("click", () => setOs(btn.dataset.osSwitch));
    });
  }

  // ---- Theme: follows the system until you choose, then remembers ----
  // A click crossfades the page into the other theme; the keyboard switches instantly.
  function toggleTheme(instant) {
    const next = root.dataset.theme === "dark" ? "light" : "dark";
    const apply = () => {
      root.dataset.theme = next;
      try { localStorage.setItem("bc-theme", next); } catch (_) {}
    };
    if (instant || reduced || !document.startViewTransition) apply();
    else document.startViewTransition(apply);
  }
  $$(".theme-btn").forEach((btn) => btn.addEventListener("click", (e) => toggleTheme(e.detail === 0)));

  // ---- Header: frosted once the page moves under it ----
  const bar = $("#bar");
  const onScroll = () => bar?.classList.toggle("scrolled", scrollY > 8);
  onScroll();
  addEventListener("scroll", onScroll, { passive: true });

  // ---- One pill slides to the link you point at, and rests on the page you're on ----
  function pill(container, pillEl, { vertical = false } = {}) {
    let shown = false;
    const place = (el, instant) => {
      if (!el || !el.offsetParent) { pillEl.classList.remove("on"); shown = false; return; }
      const c = container.getBoundingClientRect(), r = el.getBoundingClientRect();
      if (instant || !shown || reduced) pillEl.classList.add("jump");
      if (vertical) pillEl.style.transform = `translateY(${r.top - c.top}px)`;
      else { pillEl.style.transform = `translateX(${r.left - c.left}px)`; pillEl.style.width = `${r.width}px`; }
      pillEl.classList.add("on");
      shown = true;
      requestAnimationFrame(() => requestAnimationFrame(() => pillEl.classList.remove("jump")));
    };
    return place;
  }
  const nav = $("#nav"), navPill = $(".nav-pill");
  if (nav && navPill) {
    const place = pill(nav, navPill);
    const current = () => $('a[aria-current="page"]', nav);
    const rest = () => place(current(), false);
    $$("a", nav).forEach((a) => a.addEventListener("pointerenter", () => place(a)));
    nav.addEventListener("pointerleave", rest);
    if (document.fonts?.ready) document.fonts.ready.then(() => place(current(), true)); else place(current(), true);
    addEventListener("resize", () => place(current(), true));
  }

  // ---- Menu on narrow screens ----
  const menu = $(".menu-btn");
  if (bar && menu) {
    const set = (open) => { bar.classList.toggle("open", open); menu.setAttribute("aria-expanded", String(open)); };
    menu.addEventListener("click", () => set(!bar.classList.contains("open")));
    $$("#nav a").forEach((a) => a.addEventListener("click", () => set(false)));
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") set(false); });
  }

  // ---- Copy buttons ----
  $$("[data-copy]").forEach((btn) => btn.addEventListener("click", async () => {
    try { await navigator.clipboard.writeText(btn.dataset.copy); } catch (_) { return; }
    const label = btn.textContent;
    btn.textContent = "Copied";
    setTimeout(() => { btn.textContent = label; }, 1600);
  }));

  // ---- Guide index: a pill follows the section you're reading ----
  const toc = $(".toc");
  if (toc) {
    const links = $$("a", toc);
    const place = pill(toc, $(".toc-pill", toc), { vertical: true });
    const map = new Map(links.map((a) => [a.getAttribute("href").slice(1), a]));
    const seen = new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        links.forEach((a) => a.classList.remove("on"));
        const a = map.get(e.target.id);
        a?.classList.add("on");
        place(a);
      }
    }, { rootMargin: "-20% 0px -70% 0px" });
    map.forEach((_, id) => { const s = document.getElementById(id); if (s) seen.observe(s); });
  }

  // ---- Releases: versions on Download and the What's new timeline ----
  // Served by /api/releases on this site, which reads the public feed server side.
  const versionSlots = $$("[data-version]");
  const timeline = $("#timeline");
  if (versionSlots.length || timeline) {
    const day = (d) => new Date(d).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
    const unavailable = `<li class="timeline-empty">Release history is unavailable right now. Try again in a minute.</li>`;
    const PLAIN = "Fixes and improvements.";
    const countEl = $("[data-cl-count]");
    const updateCount = (n, only) => {
      if (!countEl) return;
      const scope = only === "agent" ? "Mac" : only === "client" ? "Windows" : "Mac & Windows";
      countEl.textContent = `${n} ${scope} release${n === 1 ? "" : "s"}`;
    };
    let drawReleases = (only) => {
      let visible = 0;
      $$(".rel", timeline).forEach((li) => {
        const apps = ($(".rel-head span", li)?.textContent || "").toLowerCase();
        const show = only === "all" || (only === "agent" && apps.includes("mac")) || (only === "client" && apps.includes("windows"));
        li.hidden = !show;
        if (show) visible++;
      });
      updateCount(visible, only);
    };
    if (timeline) drawReleases("all");
    fetch("/api/releases")
      .then((r) => r.json())
      .then(({ releases = [] }) => {
        for (const slot of versionSlots) {
          const rel = releases.find((r) => r.key === slot.dataset.version);
          if (!rel) continue;
          slot.textContent = rel.version;
          const when = slot.parentElement.querySelector("[data-released]");
          if (when) when.textContent = day(rel.date);
        }
        if (!timeline) return;
        const hasPrerendered = () => !!$(".rel", timeline);
        if (!releases.length) { if (!hasPrerendered()) timeline.innerHTML = unavailable; return; }
        drawReleases = (only) => {
          const rows = [];
          for (const r of releases) {
            if (only !== "all" && r.key !== only) continue;
            const said = r.notes.join("\n"), prev = rows.at(-1);
            const twin = rows.find((x) => x.said === said && x.versions.includes(r.version));
            if (twin) { if (!twin.apps.includes(r.app)) twin.apps.push(r.app); }
            else if (prev?.said === said && said === PLAIN) { prev.versions.push(r.version); if (!prev.apps.includes(r.app)) prev.apps.push(r.app); }
            else rows.push({ said, notes: r.notes, versions: [r.version], apps: [r.app], date: r.date });
          }
          timeline.innerHTML = rows.map((r, i) => {
            const newest = r.versions[0], oldest = r.versions.at(-1);
            return `
          <li class="rel${i ? "" : " latest"}">
            <div class="rel-when">${day(r.date)}</div>
            <div class="rel-body">
              <div class="rel-head"><b>${esc(newest === oldest ? newest : `${oldest} to ${newest}`)}</b><span>${esc(r.apps.sort().join(" and "))}</span></div>
              <ul>${r.notes.map((n) => `<li>${esc(n)}</li>`).join("")}</ul>
            </div>
          </li>`;
          }).join("");
          updateCount(rows.length, only);
        };
        drawReleases("all");
      })
      .catch(() => { if (timeline && !$(".rel", timeline)) timeline.innerHTML = unavailable; });
    const seg = $(".segmented");
    if (seg) {
      const segPill = $(".seg-pill", seg);
      const placeSeg = (btn, instant) => {
        if (instant || reduced) segPill.classList.add("jump");
        segPill.style.width = `${btn.offsetWidth}px`;
        segPill.style.transform = `translateX(${btn.offsetLeft - 3}px)`;
        requestAnimationFrame(() => requestAnimationFrame(() => segPill.classList.remove("jump")));
      };
      const pressed = () => $('[aria-pressed="true"]', seg);
      (document.fonts?.ready || Promise.resolve()).then(() => placeSeg(pressed(), true));
      $$("[data-filter]", seg).forEach((btn) => btn.addEventListener("click", () => {
        $$("[data-filter]", seg).forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
        placeSeg(btn);
        drawReleases(btn.dataset.filter);
      }));
    }
  }

  // ---- Jump to: ⌘K / Ctrl K, or "/" ----
  const COMMANDS = [
    ...[["Home", "/"], ["How it works", "/how-it-works"], ["Pricing", "/pricing"], ["Download", "/download"], ["What's new", "/changelog"], ["About", "/about"], ["Privacy", "/privacy"], ["Terms", "/terms"], ["Consent", "/consent"]]
      .map(([label, href]) => ({ group: "Pages", label, href, icon: "i-page" })),
    ...[["Set up", "setup"], ["Run a job", "run"], ["bc.toml", "bc-toml"], ["Dev servers", "servers"], ["Sharing", "guests"], ["Mesh", "mesh"], ["Agent", "agent"], ["Command line", "cli"], ["Security", "security"], ["Updates", "updates"], ["Troubleshooting", "troubleshooting"]]
      .map(([label, id]) => ({ group: "Guide", label, href: `/how-it-works#${id}`, icon: "i-hash" })),
    { group: "Get the app", label: "Download for Mac", href: "/download/mac", icon: "i-apple", sub: "Apple Silicon" },
    { group: "Get the app", label: "Download for Windows", href: "/download/windows", icon: "i-windows", sub: "Windows 10 and 11" },
    { group: "Get the app", label: "Switch between light and dark", icon: "i-sun", run: (kb) => toggleTheme(kb) },
  ];
  let overlay = null, items = [], sel = 0, returnFocus = null;
  function renderPalette(q) {
    const t = q.trim().toLowerCase();
    items = COMMANDS.filter((c) => !t || `${c.group} ${c.label}`.toLowerCase().includes(t));
    sel = Math.min(sel, Math.max(0, items.length - 1));
    let group = null, html = "";
    items.forEach((c, i) => {
      if (c.group !== group) { group = c.group; html += `<li class="group" role="presentation">${esc(group)}</li>`; }
      html += `<li role="option" id="pal-${i}" data-i="${i}" aria-selected="${i === sel}"><svg class="icon" aria-hidden="true"><use href="#${c.icon}"/></svg><span>${esc(c.label)}</span>${c.sub ? `<small>${esc(c.sub)}</small>` : ""}</li>`;
    });
    const list = $("ul", overlay);
    list.innerHTML = html || `<li class="none">Nothing matches.</li>`;
    $("input", overlay).setAttribute("aria-activedescendant", items.length ? `pal-${sel}` : "");
    $('[aria-selected="true"]', list)?.scrollIntoView({ block: "nearest" });
  }
  function choose(c, kb) {
    if (!c) return;
    closePalette(kb);
    if (c.run) c.run(kb); else location.href = c.href;
  }
  function openPalette(fromKeyboard) {
    if (overlay) return;
    returnFocus = document.activeElement;
    overlay = document.createElement("div");
    overlay.className = `overlay${fromKeyboard ? " instant" : ""}`;
    overlay.innerHTML = `<div class="palette" role="dialog" aria-modal="true" aria-label="Jump to"><input type="text" role="combobox" aria-expanded="true" aria-controls="pal-list" placeholder="Jump to a page or section…" autocomplete="off" spellcheck="false"><ul id="pal-list" role="listbox"></ul></div>`;
    document.body.appendChild(overlay);
    const input = $("input", overlay);
    sel = 0;
    renderPalette("");
    input.focus();
    input.addEventListener("input", () => { sel = 0; renderPalette(input.value); });
    input.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        if (!items.length) return;
        sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
        renderPalette(input.value);
      } else if (e.key === "Enter") { e.preventDefault(); choose(items[sel], true); }
      else if (e.key === "Escape") { e.preventDefault(); closePalette(); }
      else if (e.key === "Tab") e.preventDefault();
    });
    overlay.addEventListener("pointerdown", (e) => { if (e.target === overlay) closePalette(false); });
    $("ul", overlay).addEventListener("click", (e) => { const li = e.target.closest("[data-i]"); if (li) choose(items[+li.dataset.i], false); });
  }
  // Closing is quieter than opening: a short fade by pointer, instant by keyboard.
  function closePalette(kb = true) {
    const el = overlay;
    if (!el) return;
    overlay = null;
    returnFocus?.focus?.();
    if (kb || reduced) { el.remove(); return; }
    el.classList.add("closing");
    el.addEventListener("animationend", () => el.remove(), { once: true });
    setTimeout(() => el.remove(), 300);
  }
  $$("[data-palette]").forEach((b) => b.addEventListener("click", (e) => openPalette(e.detail === 0)));
  document.addEventListener("keydown", (e) => {
    const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName || "");
    if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "k") {
      e.preventDefault();
      overlay ? closePalette() : openPalette(true);
    } else if (e.key === "/" && !typing && !overlay) {
      e.preventDefault();
      openPalette(true);
    }
  });

  // ---- Layered Mesh Bus & Node Trace parallax ----
  const planes = $$("[data-parallax]");
  if (planes.length && !reduced) {
    let rafId = 0;
    const renderParallax = () => {
      rafId = 0;
      const y = scrollY;
      for (const el of planes) {
        const speed = parseFloat(el.dataset.parallax) || 0;
        const x = el.dataset.drift ? Math.sin(y * 0.0014) * 18 : 0;
        el.style.transform = `translate3d(${x.toFixed(2)}px, ${(-y * speed).toFixed(2)}px, 0)`;
      }
    };
    const scheduleParallax = () => {
      if (!rafId) rafId = requestAnimationFrame(renderParallax);
    };
    renderParallax();
    addEventListener("scroll", scheduleParallax, { passive: true });
    addEventListener("resize", scheduleParallax, { passive: true });
  }

  // ---- Hero: Live Mesh Constellation (Agent panel <-> localhost <-> Mesh nodes) ----
  const constellation = $("[data-constellation]");
  if (constellation) {
    const statusEl = $("[data-constellation-status]", constellation);
    const busLabel = $("[data-bus-label]", constellation);
    const approvalPill = $("[data-approval-pill]", constellation);
    const ledgerModel = $("[data-ledger-model]", constellation);
    const replayBtn = $("[data-constellation-replay]");
    const steps = $$(".ledger-step", constellation);
    const layers = $$(".layer-block", constellation);
    let timers = [];

    const clearTimers = () => { timers.forEach((id) => clearTimeout(id)); timers = []; };
    const setSettled = () => {
      clearTimers();
      constellation.dataset.phase = "verified";
      if (statusEl) statusEl.textContent = "Tool-verified answer streamed to Agent";
      if (busLabel) busLabel.textContent = "Prompt → Mesh layers → Verified answer";
      steps.forEach((s) => { s.classList.remove("is-active"); s.classList.add("is-done"); });
      layers.forEach((b, i) => { if (i < 20) b.classList.add("is-lit"); });
    };

    const playFlow = () => {
      if (reduced) { setSettled(); return; }
      clearTimers();
      constellation.dataset.phase = "prompt";
      if (statusEl) statusEl.textContent = "Prompt leaving Agent panel…";
      if (busLabel) busLabel.textContent = "Agent → localhost/v1";
      steps.forEach((s) => s.classList.remove("is-active", "is-done"));
      layers.forEach((b) => b.classList.remove("is-lit"));

      timers.push(setTimeout(() => {
        constellation.dataset.phase = "mesh";
        steps[0]?.classList.add("is-active");
        if (statusEl) statusEl.textContent = "Routing across Metal, CUDA & RAM fallback…";
        if (busLabel) busLabel.textContent = "Serving layers via localhost";
        layers.forEach((b, i) => {
          if (i >= 20) return;
          timers.push(setTimeout(() => b.classList.add("is-lit"), i * 55));
        });
      }, 650));

      timers.push(setTimeout(() => {
        constellation.dataset.phase = "tool";
        steps[0]?.classList.remove("is-active");
        steps[0]?.classList.add("is-done");
        steps[1]?.classList.add("is-active");
        if (statusEl) statusEl.textContent = "Running cargo test & verifying tool output…";
        if (busLabel) busLabel.textContent = "Tool verification in progress";
      }, 2100));

      timers.push(setTimeout(() => {
        constellation.dataset.phase = "verified";
        steps[1]?.classList.remove("is-active");
        steps[1]?.classList.add("is-done");
        steps[2]?.classList.add("is-done");
        if (statusEl) statusEl.textContent = "Tool-verified answer streamed to Agent";
        if (busLabel) busLabel.textContent = "Prompt → Mesh layers → Verified answer";
      }, 3400));
    };

    $$("[data-select-model]", constellation).forEach((btn) => btn.addEventListener("click", () => {
      const model = btn.dataset.selectModel;
      $$("[data-select-model]", constellation).forEach((b) => {
        const active = b === btn;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      constellation.dataset.model = model;
      if (ledgerModel) ledgerModel.textContent = model === "llama3" ? "Llama 3 · 0.5B–405B-class" : "Qwen 3.6 · 0.5B–405B-class";
      playFlow();
    }));

    $$("[data-select-approval]", constellation).forEach((btn) => btn.addEventListener("click", () => {
      const mode = btn.dataset.selectApproval;
      $$("[data-select-approval]", constellation).forEach((b) => {
        const active = b === btn;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      constellation.dataset.approval = mode;
      if (approvalPill) approvalPill.textContent = mode === "auto" ? "Mode: Full autonomy" : "Mode: Ask before edits";
    }));

    replayBtn?.addEventListener("click", playFlow);
    if (reduced) setSettled(); else playFlow();
  }

  // ---- Smooth <details> FAQ accordions (preserves native DOM & no-JS behaviour) ----
  if (!reduced) {
    $$(".qa details").forEach((det) => {
      const summary = $("summary", det);
      const body = summary?.nextElementSibling;
      if (!summary || !body) return;
      let anim = null;
      summary.addEventListener("click", (e) => {
        e.preventDefault();
        anim?.cancel();
        if (det.open) {
          const h = body.offsetHeight;
          body.style.overflow = "hidden";
          anim = body.animate(
            [{ height: `${h}px`, opacity: 1, paddingBottom: "22px" }, { height: "0px", opacity: 0, paddingBottom: "0px" }],
            { duration: 220, easing: "cubic-bezier(0.22, 1, 0.36, 1)" }
          );
          anim.onfinish = () => { det.open = false; body.style.cssText = ""; anim = null; };
        } else {
          det.open = true;
          const h = body.offsetHeight;
          body.style.overflow = "hidden";
          anim = body.animate(
            [{ height: "0px", opacity: 0, paddingBottom: "0px" }, { height: `${h}px`, opacity: 1, paddingBottom: "22px" }],
            { duration: 260, easing: "cubic-bezier(0.22, 1, 0.36, 1)" }
          );
          anim.onfinish = () => { body.style.cssText = ""; anim = null; };
        }
      });
    });
  }

  // ---- How it works (.how-*) interactive diagrams & CLI filter ----
  const howFlow = $("[data-how-flow]");
  if (howFlow) {
    const flowStatus = $("[data-how-flow-status]", howFlow);
    const wireLabel = $("[data-how-wire-label]", howFlow);
    const phaseText = {
      pack: ["01 · Packing project & restoring +x / LF", "Preparing bundle"],
      send: ["02 · Streaming over QUIC E2EE tunnel", "QUIC · E2EE"],
      sandbox: ["03 · Running in isolated workspace", "Live stdout/stderr"],
      clean: ["04 · Workspace & dependencies deleted", "Exit code + 1 MB log"]
    };
    let flowTimers = [];
    const setPhase = (phase) => {
      howFlow.dataset.phase = phase;
      const [st, wl] = phaseText[phase] || phaseText.sandbox;
      if (flowStatus) flowStatus.textContent = st;
      if (wireLabel) wireLabel.textContent = wl;
      $$("[data-flow-phase]", howFlow).forEach((b) => {
        const on = b.dataset.flowPhase === phase;
        b.classList.toggle("is-active", on);
        b.setAttribute("aria-pressed", String(on));
      });
    };
    $$("[data-flow-phase]", howFlow).forEach((b) => b.addEventListener("click", () => {
      flowTimers.forEach(clearTimeout);
      setPhase(b.dataset.flowPhase);
    }));
    $("[data-how-flow-replay]", howFlow)?.addEventListener("click", () => {
      flowTimers.forEach(clearTimeout);
      if (reduced) { setPhase("clean"); return; }
      ["pack", "send", "sandbox", "clean"].forEach((p, idx) => {
        flowTimers.push(setTimeout(() => setPhase(p), idx * 900));
      });
    });
  }

  const howPorts = $("[data-how-ports]");
  if (howPorts) {
    const remote = $("[data-port-remote]", howPorts);
    const local = $("[data-port-local]", howPorts);
    $$("[data-port]", howPorts).forEach((b) => b.addEventListener("click", () => {
      $$("[data-port]", howPorts).forEach((x) => {
        const on = x === b;
        x.classList.toggle("is-active", on);
        x.setAttribute("aria-pressed", String(on));
      });
      if (remote) remote.textContent = `127.0.0.1:${b.dataset.port} (${b.dataset.portLabel})`;
      if (local) local.textContent = `http://localhost:${b.dataset.port}`;
    }));
  }

  const howMesh = $("[data-how-mesh]");
  if (howMesh) {
    const presets = {
      local: { local: "Layers 1–32 (fits here)", cuda: "Standby", ram: "Standby", lit: [8, 0, 0], note: "8B fits on this computer alone—never touches the network." },
      split: { local: "Layers 1–18", cuda: "Layers 19–32", ram: "Standby", lit: [8, 8, 0], note: "32B split across Metal and CUDA. Values cross between computers exactly; layers stay in memory only." },
      ram: { local: "Layers 1–28", cuda: "Layers 29–56", ram: "Layers 57–80 (RAM)", lit: [8, 8, 6], note: "70B+ spills overflow layers into system RAM automatically; dropped 2 min after stop." }
    };
    const lLocal = $('[data-mesh-layers="local"]', howMesh);
    const lCuda = $('[data-mesh-layers="cuda"]', howMesh);
    const lRam = $('[data-mesh-layers="ram"]', howMesh);
    const note = $("[data-how-mesh-note]", howMesh);
    const paintNode = (name, count, isRam) => {
      const blocks = $$(`[data-mesh-node="${name}"] .layer-block`, howMesh);
      blocks.forEach((el, i) => {
        el.classList.toggle("is-lit", i < count);
        el.classList.toggle("is-ram", isRam && i < count);
      });
    };
    $$("[data-mesh-preset]", howMesh).forEach((b) => b.addEventListener("click", () => {
      const p = presets[b.dataset.meshPreset];
      if (!p) return;
      $$("[data-mesh-preset]", howMesh).forEach((x) => {
        const on = x === b;
        x.classList.toggle("is-active", on);
        x.setAttribute("aria-pressed", String(on));
      });
      if (lLocal) lLocal.textContent = p.local;
      if (lCuda) lCuda.textContent = p.cuda;
      if (lRam) lRam.textContent = p.ram;
      if (note) note.textContent = p.note;
      paintNode("local", p.lit[0], false);
      paintNode("cuda", p.lit[1], false);
      paintNode("ram", p.lit[2], true);
    }));
  }

  const howCli = $("[data-how-cli]");
  if (howCli) {
    const rows = $$("[data-cli-cat]", howCli);
    $$("[data-cli-filter]", howCli).forEach((b) => b.addEventListener("click", () => {
      const f = b.dataset.cliFilter;
      $$("[data-cli-filter]", howCli).forEach((x) => {
        const on = x === b;
        x.classList.toggle("is-active", on);
        x.setAttribute("aria-pressed", String(on));
      });
      rows.forEach((r) => { r.hidden = f !== "all" && r.dataset.cliCat !== f; });
    }));
  }

  // ---- Purposeful scroll-reveal for sections & ledger blocks ----
  if (!reduced && "IntersectionObserver" in window) {
    const targets = $$(".section:not(.hero) .head, .plans, .pricing-ledger, .qa, .dl, .dl-stage, .callout, .principles, .about-principles, .status, .cl-ledger, .doc section");
    const vh = window.innerHeight || 900;
    const io = new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        e.target.dataset.reveal = "in";
        io.unobserve(e.target);
      }
    }, { rootMargin: "0px 0px -6% 0px", threshold: 0.04 });
    targets.forEach((el) => {
      const r = el.getBoundingClientRect();
      if (r.top < vh * 0.92) el.dataset.reveal = "in";
      else { el.dataset.reveal = ""; io.observe(el); }
    });
  }
})();
