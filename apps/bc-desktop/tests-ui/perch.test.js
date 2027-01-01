// The Agent page's Hermit: `node --test apps/bc-desktop/tests-ui/`.

const test = require("node:test");
const assert = require("node:assert/strict");
const { ANIMATIONS, path, pick } = require("../ui/perch.js");

test("there are thirty animations, all different, each one moving", () => {
  const drawn = Object.values(ANIMATIONS).map((make) => make().map(path));
  assert.equal(drawn.length, 30);
  assert.equal(new Set(drawn.map((frames) => frames.join("|"))).size, 30);
  for (const frames of drawn) {
    assert.ok(new Set(frames).size > 1);
    assert.ok(frames.length >= 8 && frames.length <= 30);
  }
});

test("the same one is never picked twice running", () => {
  let last = pick();
  const seen = new Set([last]);
  for (let i = 0; i < 2000; i++) {
    const next = pick();
    assert.notEqual(next, last);
    seen.add((last = next));
  }
  assert.equal(seen.size, 30);
});
