// Pixel drawings of computers seen from behind, with their maker's mark on the lid, so
// people can tell their devices apart at a glance. Plain SVG squares: the colours are in
// the stylesheet (`.px`).

(() => {
const W = 48, H = 30;

// 3 by 5 letters, a row of three bits at a time. Lids carry the maker's name in these,
// so a maker without a drawn mark still has one.
const LETTERS = {
  A: "75755", B: "65656", C: "74447", D: "65556", E: "74647", F: "74644", G: "74557", H: "55755", I: "72227", J: "31157",
  K: "55655", L: "44447", M: "57755", N: "65555", O: "75557", P: "75744", Q: "75571", R: "75655", S: "74717", T: "72222",
  U: "55557", V: "55552", W: "55775", X: "55255", Y: "55722", Z: "71247",
  0: "75557", 1: "26227", 2: "71747", 3: "71717", 4: "55711", 5: "74717", 6: "74757", 7: "71111", 8: "75757", 9: "75717",
};

const APPLE = [
  ".......##...",
  "......##....",
  "......#.....",
  "..###.###...",
  ".#########..",
  "#########...",
  "########....",
  "########....",
  "########....",
  "#########...",
  "###########.",
  ".##########.",
  ".#########..",
  "..#######...",
  "...##.##....",
];
const MICROSOFT = Array.from({ length: 11 }, (_, y) => (y === 5 ? "..........." : "#####.#####"));
const HP = [
  "....#######....",
  "..###########..",
  ".####.########.",
  ".####.########.",
  "#####.#########",
  "#####...#...###",
  "#####.#.#.#.###",
  "#####.#.#.#.###",
  "#####.#.#...###",
  "#########.#####",
  ".########.####.",
  ".########.####.",
  "..###########..",
  "....#######....",
];

// What firmware calls each maker, and what its lids say.
const MAKERS = [
  [/apple/i, "Apple", APPLE],
  [/microsoft/i, "Microsoft", MICROSOFT],
  [/^hp\b|hewlett/i, "HP", HP],
  [/alienware/i, "Alienware"],
  [/dell/i, "Dell"],
  [/lenovo/i, "Lenovo"],
  [/asus/i, "ASUS"],
  [/acer/i, "Acer"],
  [/micro-star|\bmsi\b/i, "MSI"],
  [/samsung/i, "Samsung"],
  [/\blg\b/i, "LG"],
  [/razer/i, "Razer"],
  [/gigabyte/i, "Gigabyte"],
  [/framework/i, "Framework"],
  [/huawei/i, "Huawei"],
  [/honor/i, "Honor"],
  [/sony/i, "Sony"],
  [/vaio/i, "VAIO"],
  [/toshiba/i, "Toshiba"],
  [/dynabook/i, "Dynabook"],
  [/fujitsu/i, "Fujitsu"],
  [/panasonic/i, "Panasonic"],
  [/xiaomi|timi/i, "Xiaomi"],
  [/system76/i, "System76"],
  [/intel/i, "Intel"],
];
// Firmware nobody filled in: a computer built from parts, or a virtual one.
const NOBODY = /^$|o\.e\.m|system manufacturer|default string|not applicable|^none$|^unknown$/i;

// The maker's name and mark (null: write the name). A Mac on an older version says nothing
// of its maker, but only Apple makes them.
function maker(name, os) {
  const said = os === "macos" ? "Apple" : String(name || "").trim();
  if (NOBODY.test(said)) return { name: "", mark: null };
  const known = MAKERS.find(([re]) => re.test(said));
  return known ? { name: known[1], mark: known[2] || null } : { name: said.split(/[\s,]+/)[0], mark: null };
}

// A word in letters, twice the size when the lid has room.
function word(text, room) {
  const said = text.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, Math.floor((room + 1) / 4));
  const rows = Array.from({ length: 5 }, (_, y) =>
    [...said].map((c) => Number(LETTERS[c][y]).toString(2).padStart(3, "0")).join("0").replace(/0/g, ".").replace(/1/g, "#"));
  if ((said.length * 4 - 1) * 2 > room) return rows;
  return rows.flatMap((r) => { const wide = [...r].map((c) => c + c).join(""); return [wide, wide]; });
}

// `d`: { maker, model, os, desktop }. Every square belongs to one tone; a tone is one path.
// A laptop is seen from behind, its mark on the lid. A desktop is seen from the front: its
// mark on the screen, and beside it the machine itself, by which people know it.
function computer(d) {
  const grid = Array.from({ length: H }, () => Array(W).fill(""));
  const box = (x, y, w, h, tone) => { for (let j = y; j < y + h; j++) for (let i = x; i < x + w; i++) grid[j][i] = tone; };
  // A box with its corner squares left out.
  const round = (x, y, w, h, tone) => { box(x + 1, y, w - 2, h, tone); box(x, y + 1, w, h - 2, tone); };
  const who = maker(d.maker, d.os), model = String(d.model || "");
  // Nothing known of it: no mark, rather than a guess.
  const mark = who.mark || word(who.name || (d.os ? "PC" : ""), d.desktop ? 30 : 35);
  const stamp = (x, y, w, h, tone) => {
    const left = x + Math.round((w - mark[0].length) / 2), top = y + Math.floor((h - mark.length) / 2);
    mark.forEach((row, j) => [...row].forEach((c, i) => { if (c === "#") grid[top + j][left + i] = tone; }));
  };
  if (!d.desktop) {
    round(5, 0, 38, 25, "edge");
    box(6, 1, 36, 23, "lid");
    box(7, 1, 34, 1, "lite");
    box(9, 25, 30, 1, "edge");
    box(2, 26, 44, 3, "edge");
    box(3, 26, 42, 2, "lid");
    box(3, 26, 42, 1, "lite");
    box(41, 27, 2, 1, "led");
    stamp(6, 1, 36, 23, "mark");
  } else {
    const whole = /imac/i.test(model);
    const x = whole ? 5 : 0, w = whole ? 38 : 34, mid = x + w / 2;
    // The screen on its stand; an iMac's has a chin, being the whole computer.
    round(x, 0, w, 23, "edge");
    box(x + 1, 1, w - 2, 21, "screen");
    if (whole) { box(x + 1, 18, w - 2, 4, "lid"); box(x + 1, 18, w - 2, 1, "lite"); box(x + w - 5, 20, 2, 1, "led"); }
    box(mid - 3, 23, 6, 4, "edge");
    box(mid - 2, 23, 4, 4, "lid");
    round(mid - 8, 26, 16, 3, "edge");
    box(mid - 7, 27, 14, 1, "lid");
    stamp(x + 1, 1, w - 2, whole ? 17 : 21, "glow");
    if (!whole) {
      // The machine: a Mac mini is flat, a Mac Studio twice that, anything else a tower.
      const h = /mini/i.test(model) ? 7 : /studio/i.test(model) ? 11 : 24, y = 29 - h;
      round(36, y, 12, h, "edge");
      box(37, y + 1, 10, h - 2, "lid");
      box(37, y + 1, 10, 1, "lite");
      if (h > 12) { box(39, y + 4, 6, 1, "edge"); box(39, y + 6, 6, 1, "edge"); }
      else { box(38, 26, 1, 1, "edge"); box(40, 26, 1, 1, "edge"); }
      box(44, 26, 2, 1, "led");
    }
  }

  const paths = {};
  grid.forEach((row, y) => {
    for (let x = 0; x < W;) {
      const tone = row[x];
      let n = 1;
      while (x + n < W && row[x + n] === tone) n++;
      if (tone) paths[tone] = `${paths[tone] || ""}M${x} ${y}h${n}v1h-${n}z`;
      x += n;
    }
  });
  return `<svg class="px ${who.name === "Apple" ? "silver" : "graphite"}" viewBox="0 0 ${W} ${H}" aria-hidden="true">${Object.entries(paths).map(([t, p]) => `<path class="px-${t}" d="${p}"/>`).join("")}</svg>`;
}

// How a computer looks, by its id: as its last report on the Mesh page said (mesh.js keeps
// them), else what its kind ("mac" or "windows", when known) and its name tell: a Mac is
// named after its model unless someone renamed it.
function face(id, kind, name) {
  let seen = null;
  try { seen = JSON.parse(localStorage.getItem("mesh-faces"))?.[id]; } catch { /* storage off */ }
  if (seen?.model) return seen;
  const mac = kind !== "windows" && seen?.os !== "windows" && String(name || "").match(/macbook( air| pro)?|mac[ _-]?mini|mac[ _-]?studio|mac[ _-]?pro|imac/i)?.[0];
  if (mac) return { maker: "Apple", model: mac, os: "macos", desktop: !/macbook/i.test(mac) };
  return seen || { os: kind === "mac" ? "macos" : kind || "" };
}

window.pixel = { computer, maker, face };
})();
