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
    let drawReleases = () => {};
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
    ...[["Home", "/"], ["How it works", "/how-it-works"], ["Pricing", "/pricing"], ["Download", "/download"], ["What's new", "/changelog"], ["About", "/about"]]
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

  // ---- Hero: one real run, carried across ----
  // The figures are a real CPU-heavy Python benchmark's (61.0 s, 324.5 s of CPU, 5.3 cores,
  // 618 MB). Its 61 seconds play back in about six. The cores are shaded the way the app
  // shades them: light, yellow at medium load, red when heavy. The page arrives with the
  // run finished, which is also all that reduced motion shows.
  const stage = $("[data-replay]");
  if (stage && !reduced) {
    const RUN = 61.0, legs = $$(".legs li", stage), cores = $$("[data-cores] rect", stage);
    const clock = $("[data-clock]", stage), busy = $("[data-busy]", stage);
    const show = (step, leg) => {
      stage.dataset.step = step;
      legs.forEach((li, i) => { li.classList.toggle("done", i < leg); li.classList.toggle("now", i === leg); });
    };
    const heat = (loads) => {
      cores.forEach((c, i) => c.style.setProperty("--l", loads[i].toFixed(2)));
      const avg = loads.reduce((a, b) => a + b, 0) / loads.length;
      stage.dataset.heat = avg > 0.6 ? "high" : avg > 0.35 ? "mid" : "low";
      busy.textContent = avg > 0.05 ? "running" : "idle";
    };
    const cold = () => heat(cores.map(() => 0));
    // Spread around the run's real average of 5.3 of 8 cores, warming up at the start.
    const loadsAt = (secs) => cores.map((_, i) => Math.min(1, secs / 9) * (i < 5 ? 0.9 : i === 5 ? 0.55 : 0.12) + Math.random() * 0.1);
    // Each part of the trip: its name, the leg it lights, and how long it takes.
    const TRIP = [["wait", 0, 700], ["pack", 0, 800], ["go", 1, 1600], ["run", 2, RUN * 100], ["back", 3, 1600], ["landed", 4, 9000]];
    let at = TRIP.length - 1, t = 7000, last = 0, raf = 0, visible = false, lastHeat = 0;
    show("landed", 4);
    const tick = (now) => {
      const dt = Math.min(64, now - last);
      last = now; t += dt;
      if (t > TRIP[at][2]) {
        at = (at + 1) % TRIP.length; t = 0;
        show(TRIP[at][0], TRIP[at][1]);
        if (at === 0) clock.textContent = "0.0";
        if (TRIP[at][0] === "back") { clock.textContent = RUN.toFixed(1); cold(); }
      }
      if (TRIP[at][0] === "run") {
        const secs = Math.min(RUN, t / 100);
        clock.textContent = secs.toFixed(1);
        if (now - lastHeat > 420) { lastHeat = now; heat(loadsAt(secs)); }
      }
      raf = visible ? requestAnimationFrame(tick) : 0;
    };
    new IntersectionObserver(([e]) => {
      visible = e.isIntersecting;
      if (visible && !raf) { last = performance.now(); raf = requestAnimationFrame(tick); }
    }, { threshold: 0.3 }).observe(stage);
  } else if (stage) $$(".legs li", stage).forEach((li) => li.classList.add("done"));
})();
