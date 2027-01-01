// The small Hermit on top of the Agent page's message box. It fiddles while the agent
// works on the open conversation and sits still otherwise, so a glance says which it is.
// agent.js says which; this only draws. Each animation is a short list of poses on a
// 32 × 20 pixel stage, drawn as one path, so a frame costs one attribute.

(() => {
const W = 32, H = 20;
// Where the 16 × 12 crab (the drawing in crab.js) stands on the stage.
const OX = 8, OY = 8;
const FRAME = 130;

const art = (...rows) => rows.flatMap((r, y) => [...r].flatMap((c, x) => (c === "#" ? [[x, y]] : [])));
const CLAW = art(".##.", "#..#", "#.##", ".###");
const SHUT = art("..#.", ".##.", "####", ".###");
const BODY = art(
  "......####......",
  "...##########...",
  "...##########...",
  "...##########...",
  "....########....",
).map(([x, y]) => [x, y + 4]);
// Outer and inner leg on the left; the right ones mirror them.
const OUTER = [[2, 9], [1, 10]];
const INNER = [[4, 10], [4, 11]];

const PROPS = {
  dot: art("#"),
  ball: art("##", "##"),
  ring: art(".#.", "#.#", ".#."),
  lens: art(".##.", "#..#", "#..#", ".##.", "...#"),
  keys: art("#.#.#.", "######"),
  bulb: art(".###.", "#...#", "#...#", ".###.", "..#..", ".###."),
  rays: art("#.......#", ".........", ".........", "#.......#"),
  cog: art("..#..", ".###.", "##.##", ".###.", "..#.."),
  cog2: art("#...#", ".###.", ".#.#.", ".###.", "#...#"),
  block: art("####", "#..#", "####"),
  chip: art(".#.#.#.", "#######", ".##.##.", "#######", ".#.#.#."),
  page: art("######", "#....#", "#.##.#", "#....#", "######"),
  page2: art("######", "#.##.#", "#....#", "#.##.#", "######"),
  hammer: art("####", "####", ".#..", ".#.."),
  flag: art("#####", "#.#.#", "#####", "#....", "#....", "#...."),
  flag2: art("#.#..", "#####", "#.###", "#....", "#....", "#...."),
  ask: art("###", "..#", ".##", "...", ".#."),
};
const p = (name, x, y) => [name, x, y];
const around = (x, y, f) => {
  for (let dx = -1; dx <= 1; dx++) for (let dy = -1; dy <= 1; dy++) f(x + dx, y + dy);
};

// A pose: x, y move the whole crab; b sinks (1) or raises (-1) its body over its legs;
// L and R move a claw (positive dx is inwards); eyes is [dx, dy], "shut" or "wide";
// legs is "a" or "b" (mid-step) or "tuck"; sx narrows it, rot turns it in quarters.
function cells(pose = {}) {
  const { x = 0, y = 0, b = 0, sx = 1, rot = 0, L = {}, R = {}, eyes = [0, 0], legs, props = [] } = pose;
  const crab = new Map();
  const set = (cx, cy, on = true) => crab.set(`${cx},${cy}`, on ? [cx, cy] : null);
  BODY.forEach(([cx, cy]) => set(cx, cy + b));
  for (const [claw, side] of [[L, 0], [R, 1]]) {
    const { dx = 0, dy = 0, shut } = claw;
    const flip = (cx) => (side ? 15 - cx : cx);
    const shape = (shut ? SHUT : CLAW).map(([cx, cy]) => [cx + dx, cy + dy + b]);
    // Brought in across the body, it keeps a clear edge or it would vanish into it.
    if (dx >= 2) shape.forEach(([cx, cy]) => around(cx, cy, (ax, ay) => set(flip(ax), ay, false)));
    shape.forEach(([cx, cy]) => set(flip(cx), cy));
    // The arm, from the shoulder to wherever the claw went.
    for (let cy = Math.min(dy + 4, 4); cy <= Math.max(4, dy); cy++) {
      const along = dy > 4 ? (cy - 4) / (dy - 4) : (4 - cy) / Math.max(1, 4 - dy);
      for (const cx of [2, 3]) set(flip(cx + Math.round(dx * along)), cy + b);
    }
  }
  const holes = eyes === "shut" ? [] : eyes === "wide" ? [[5, 5], [10, 5], [5, 6], [10, 6]] : [[5 + eyes[0], 6 + eyes[1]], [10 + eyes[0], 6 + eyes[1]]];
  holes.forEach(([cx, cy]) => set(cx, cy + b, false));
  for (const side of [0, 1]) {
    for (const [leg, lifted] of [[OUTER, legs === (side ? "b" : "a")], [INNER, legs === (side ? "a" : "b")]]) {
      if (legs === "tuck") { set(side ? 15 - leg[0][0] : leg[0][0], 9); continue; }
      leg.forEach(([cx, cy]) => set(side ? 15 - cx : cx, cy - (lifted ? 1 : 0)));
      if (b < 0) set(side ? 15 - leg[0][0] : leg[0][0], leg[0][1] - 1);
    }
  }

  const out = new Map();
  const put = (cx, cy) => {
    if (cx >= 0 && cx < W && cy >= 0 && cy < H) out.set(`${cx},${cy}`, [cx, cy]);
  };
  for (let [cx, cy] of [...crab.values()].filter(Boolean)) {
    // Turned about its middle, in quarter turns.
    for (let i = 0; i < rot; i++) [cx, cy] = [13 - cy, cx - 2];
    if (sx !== 1) cx = Math.round(7.5 + (cx - 7.5) * sx);
    put(OX + x + cx, OY + y + cy);
  }
  // What he holds stands off him by a pixel, in the same ink.
  const held = props.flatMap(([name, px, py]) => PROPS[name].map(([cx, cy]) => [px + cx, py + cy]));
  held.forEach(([cx, cy]) => around(cx, cy, (ax, ay) => out.delete(`${ax},${ay}`)));
  held.forEach(([cx, cy]) => put(cx, cy));
  return [...out.values()];
}
const path = (pose) => cells(pose).map(([x, y]) => `M${x} ${y}h1v1h-1z`).join("");

// ---- The thirty ----

const n = (count, f) => Array.from({ length: count }, (_, i) => f(i));
const each = (values, f) => values.map(f);
const hold = (pose, count) => n(count, () => pose);
const step = (i) => (i % 2 ? "a" : "b");
const up = (dy) => ({ dy });

const ANIMATIONS = {
  "Scuttle": () => each([-1, -2, -3, -4, -5, -6, -6, -4, -2, 0, 2, 4, 6, 6, 4, 2, 0], (x, i) => ({ x, legs: step(i), eyes: [i < 6 || i > 13 ? -1 : 1, 0] })),
  "Wave": () => each([0, -1, -2, -3, -2, -3, -2, -3, -2, -1, 0], (dy, i) => ({ R: { dy, dx: i > 2 && i < 9 && i % 2 ? -1 : 0 }, eyes: [1, 0] })),
  "Snip snip": () => each([1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 1, 0], (s) => ({ L: { shut: !!s, dy: -1 }, R: { shut: !!s, dy: -1 } })),
  "Hop": () => [{ b: 1 }, { b: 1 }, { y: -3, legs: "tuck" }, { y: -6, legs: "tuck", L: up(-1), R: up(-1) }, { y: -6, L: up(-2), R: up(-2), eyes: "wide" }, { y: -6, legs: "tuck" }, { y: -3 }, { b: 1 }, {}, { b: 1 }, { y: -4, legs: "tuck" }, { y: -2 }, { b: 1 }, {}],
  "Peekaboo": () => [...each([2, 4, 7, 10, 12], (y) => ({ y })), ...hold({ y: 12 }, 3), ...hold({ y: 5, eyes: [-1, 0] }, 4), ...hold({ y: 5, eyes: [1, 0] }, 4), { y: 12 }, { y: 6 }, { y: 0 }, { y: -2, eyes: "wide" }, { y: 0 }],
  "Blink": () => [...hold({}, 3), { eyes: "shut" }, {}, { eyes: "shut" }, ...hold({}, 4), ...hold({ eyes: "shut" }, 3), {}],
  "Look around": () => [...hold({ eyes: [-1, 0] }, 4), ...hold({ eyes: [-1, -1] }, 3), ...hold({ eyes: [0, -1] }, 3), ...hold({ eyes: [1, -1] }, 3), ...hold({ eyes: [1, 0] }, 4), { eyes: "shut" }, {}],
  "Drum roll": () => n(18, (i) => ({ L: { dx: -2, dy: i % 2 ? 5 : 1 }, R: { dx: -2, dy: i % 2 ? 1 : 5 }, b: i % 4 < 2 ? 0 : 1, eyes: [0, 1] })),
  "Juggle": () => n(24, (i) => {
    const arc = [[9, 6], [10, 3], [12, 1], [15, 0], [18, 1], [20, 3], [21, 6], [20, 3], [18, 1], [15, 0], [12, 1], [10, 3]];
    const [x, y] = arc[i % 12];
    return { L: up(i % 12 < 2 || i % 12 > 10 ? 1 : -1), R: up(i % 12 > 4 && i % 12 < 8 ? 1 : -1), eyes: [x < 14 ? -1 : x > 16 ? 1 : 0, -1], props: [p("ball", x, y)] };
  }),
  "Thinking dots": () => n(24, (i) => ({ eyes: [1, -1], L: { dx: -2, dy: 3 }, props: [13, 16, 19].slice(0, Math.floor(i / 3) % 4).map((x) => p("ball", x, 3)) })),
  "Spin": () => each([1, 0.75, 0.55, 0.35, 0.55, 0.75, 1, 0.75, 0.55, 0.35, 0.55, 0.75, 1], (sx, i) => ({ sx, eyes: i > 2 && i < 10 && i !== 6 ? "shut" : [0, 0], y: i % 6 === 3 ? -2 : 0 })),
  "Big stretch": () => [{ b: 1 }, { b: 1 }, { L: up(-2), R: up(-2) }, ...hold({ b: -1, L: { dy: -5, dx: -1 }, R: { dy: -5, dx: -1 }, eyes: "shut" }, 8), { L: up(-3), R: up(-3) }, { b: 1 }, { b: 1 }, {}],
  "Cartwheel": () => [...each([[1, -1], [2, -3], [3, -5], [0, -6], [1, -5], [2, -3], [3, -1], [0, 0], [0, 0], [3, 2], [2, 4], [1, 2], [0, 0]], ([rot, x]) => ({ rot, x, y: rot % 2 ? -2 : 0 }))],
  "Bubbles": () => n(24, (i) => ({ eyes: i % 8 < 2 ? "shut" : [1, -1], props: [0, 8, 16].flatMap((at) => { const t = (i + at) % 24; return t < 10 ? [p(t < 3 ? "dot" : "ring", 20 + Math.floor(t / 2) + (t % 2), 12 - t)] : []; }) })),
  "Magnifier": () => each([0, 0, 1, 2, 3, 3, 3, 2, 1, 0, -1, -1, -1, 0, 1, 2, 2, 1, 0, 0], (d) => ({ R: { dx: 2 - d, dy: -1 }, eyes: [d > 0 ? 1 : 0, d < 0 ? -1 : 0], props: [p("lens", 19 + d, 5 + Math.max(0, -d))] })),
  "Typing": () => n(22, (i) => ({ L: { dx: -2, dy: i % 2 ? 5 : 4 }, R: { dx: -2, dy: i % 3 ? 4 : 5 }, eyes: i % 11 > 8 ? [0, -1] : [0, 1], props: [p("keys", 4, 18), p("keys", 22, 18)] })),
  "Bright idea": () => [...hold({ eyes: [1, -1], L: { dx: -2, dy: 3 } }, 6), { props: [p("bulb", 14, 1)], eyes: "wide" }, { y: -2, legs: "tuck", props: [p("bulb", 14, 0)], eyes: "wide" }, ...n(10, (i) => ({ eyes: "wide", L: up(-1), R: up(-1), props: [p("bulb", 14, 1), ...(i % 4 < 2 ? [p("rays", 12, 1)] : [])] })), {}],
  "Turning cog": () => n(22, (i) => ({ eyes: [0, -1], L: { shut: i % 6 > 2 }, R: { shut: i % 6 < 3 }, props: [p(i % 4 < 2 ? "cog" : "cog2", 11, 2), p(i % 4 < 2 ? "cog2" : "cog", 17, 5)] })),
  "Crab dance": () => n(24, (i) => { const beat = Math.floor(i / 3) % 2; return { x: beat ? 2 : -2, b: i % 3 === 1 ? 1 : 0, L: up(beat ? -3 : 2), R: up(beat ? 2 : -3), legs: beat ? "a" : "b", eyes: "shut" }; }),
  "Applause": () => n(18, (i) => ({ L: { dy: -3, dx: i % 2 ? 4 : 1 }, R: { dy: -3, dx: i % 2 ? 4 : 1 }, b: i % 4 < 2 ? 0 : 1, eyes: i % 6 < 3 ? "shut" : [0, 0] })),
  "Shake off": () => [...n(12, (i) => ({ x: i % 2 ? 1 : -1, eyes: "shut", legs: step(i), props: [p("dot", 6 - (i % 4), 12 - (i % 3)), p("dot", 25 + (i % 4), 11 - (i % 3)), p("dot", 11 + (i % 2), 7 - (i % 4)), p("dot", 20 - (i % 2), 6 - (i % 3))] })), {}, { eyes: "wide" }, ...hold({}, 3)],
  "Balancing act": () => [...each([0, 0, 1, 1, 0, -1, -1, 0, 1, 2, 2, 1, -1, -2, -2, 0], (d) => ({ x: d > 0 ? 1 : d < 0 ? -1 : 0, eyes: [0, -1], L: up(d), R: up(-d), props: [p("block", 14 + d, 9)] })), { eyes: "wide", props: [p("block", 18, 9)] }, { eyes: "wide", props: [p("block", 23, 11)] }, { eyes: [1, 0], props: [p("block", 26, 14)] }, ...hold({ eyes: [1, 1], props: [p("block", 27, 17)] }, 4)],
  "Sand digging": () => n(22, (i) => ({ y: Math.min(3, Math.floor(i / 4)), L: up(i % 2 ? 6 : 1), R: up(i % 2 ? 1 : 6), eyes: [0, 1], props: i % 2 ? [p("dot", 5, 17 - (i % 3)), p("dot", 3, 15 + (i % 2)), p("dot", 7, 14)] : [p("dot", 26, 17 - (i % 3)), p("dot", 28, 15 + (i % 2)), p("dot", 24, 14)] })),
  "New shell": () => [...each([0, 2, 4, 6, 7], (y) => ({ eyes: [0, -1], props: [p("chip", 12, y)] })), ...hold({ b: 1, eyes: "shut", props: [p("chip", 12, 8)] }, 2), ...n(8, (i) => ({ x: i < 4 ? -1 : 1, legs: step(i), props: [p("chip", i < 4 ? 11 : 13, 7)] })), { L: { dy: -4, dx: 2 }, R: { dy: -4, dx: 2 }, props: [p("chip", 12, 5)] }, { L: { dy: -5, dx: 2 }, R: { dy: -5, dx: 2 }, props: [p("chip", 12, 2)] }, {}],
  "Tiptoe": () => [...n(20, (i) => ({ x: i < 10 ? -Math.floor(i / 2) : -5 + Math.floor((i - 10) / 2), b: -1, legs: i % 4 < 2 ? "a" : "b", eyes: [i < 10 ? -1 : 1, 0], L: up(1), R: up(1) })), {}],
  "Push ups": () => [...n(20, (i) => ({ b: i % 5 > 2 ? 2 : 0, L: { dx: -2, dy: i % 5 > 2 ? 4 : 5 }, R: { dx: -2, dy: i % 5 > 2 ? 4 : 5 }, eyes: i % 5 > 2 ? "shut" : [0, 0] })), { eyes: "wide" }, {}],
  "Reading": () => n(26, (i) => ({ x: -2, L: { dy: 2 }, R: { dy: 3 }, eyes: [i % 4 < 2 ? 0 : 1, i % 13 > 10 ? -1 : 0], props: [p(i < 13 ? "page" : "page2", 22, 11)] })),
  "Hammering": () => n(20, (i) => { const t = i % 5, dy = [-2, -3, -3, 2, 1][t]; return { R: { dy, shut: true }, b: t === 3 ? 1 : 0, eyes: [1, 0], props: [p("hammer", 22, OY + dy - 3), ...(t === 3 ? [p("dot", 20, 14), p("dot", 27, 12), p("dot", 29, 16)] : [])] }; }),
  "Flag": () => [{ L: up(-1) }, ...n(20, (i) => ({ L: { dy: -2, shut: true }, x: i % 8 < 4 ? 0 : 1, eyes: [-1, -1], props: [p(i % 4 < 2 ? "flag" : "flag2", (i % 8 < 4 ? 0 : 1) + 9, 2)] })), { L: up(-1) }, {}],
  "Head scratch": () => n(22, (i) => ({ L: { dx: i % 4 < 2 ? 3 : 4, dy: 0, shut: true }, eyes: i % 11 > 8 ? "shut" : [1, -1], props: i > 7 ? [p("ask", 23, i % 8 < 4 ? 2 : 3)] : [] })),
};
const NAMES = Object.keys(ANIMATIONS);

// Any of them but the one just played.
let last = "";
const pick = () => {
  const rest = NAMES.filter((name) => name !== last);
  return (last = rest[Math.floor(Math.random() * rest.length)]);
};

// ---- Playing ----

function player(root) {
  const line = root.querySelector("path");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  let wanted = false, seen = true, timer = 0, frames = [], at = 0;
  const draw = (pose) => line.setAttribute("d", path(pose));
  function tick() {
    // A short sit between one and the next.
    if (at >= frames.length) frames = [...ANIMATIONS[pick()](), {}, {}], (at = 0);
    root.dataset.playing = last;
    draw(frames[at++]);
    timer = setTimeout(tick, FRAME);
  }
  // Runs only while the agent works, on screen, for someone who allows motion.
  function sync() {
    const play = wanted && seen && !document.hidden && !still.matches;
    if (play && !timer) tick();
    else if (!play && timer) {
      clearTimeout(timer);
      timer = 0;
      frames = [];
      at = 0;
      delete root.dataset.playing;
      draw();
    }
  }
  document.addEventListener("visibilitychange", sync);
  still.addEventListener("change", sync);
  new IntersectionObserver((entries) => {
    seen = entries[entries.length - 1].isIntersecting;
    sync();
  }).observe(root);
  draw();
  return (on) => { wanted = on; sync(); };
}

const api = { ANIMATIONS, cells, path, pick };
if (typeof module !== "undefined") module.exports = api;
else window.hermitPerch = { ...api, work: player(document.getElementById("agent-perch")) };
})();
