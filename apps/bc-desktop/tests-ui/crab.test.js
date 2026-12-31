// Hermit's conversations, played against a made-up app: `node --test apps/bc-desktop/tests-ui/`.
// The sizes are the planner's list (crates/bc-mesh/src/plan.rs) and `needs` follows the
// planner's share of free memory; the planner itself is tested in bc_cli::mesh.

const test = require("node:test");
const assert = require("node:assert/strict");
const { create, NAMES } = require("../ui/crab-talk.js");
const { read } = require("../ui/crab-read.js");

const SIZES = { "llama-3.3-70b": 39.6, "qwen3.6-35b-a3b": 20.61, "qwen3.6-35b-a3b-q3": 15.94, "qwen3.8-27b": 15.43, "qwen3.5-9b": 5.29, "qwen3-8b": 5.03, "qwen3.5-4b": 2.55, "qwen3.5-2b": 1.19, "qwen3.5-0.8b": 0.5 };
const needs = (free, size) => {
  let held = 0;
  const n = [...free].sort((a, b) => b - a).findIndex((g) => (held += g * 0.85) >= size);
  return n < 0 ? null : n + 1;
};

const studio = { id: "a", name: "studio", online: true, ready: true, measured: true, freeGb: 20, kind: "mac" };
const gaming = { id: "b", name: "gaming-pc", online: true, ready: true, measured: true, freeGb: 24, kind: "windows" };

function hermit({ paired = [], locked = false, folder = "", macs = [], only = null } = {}) {
  const pcs = [{ id: "me", name: "This computer", local: true, online: true, ready: true, measured: true, freeGb: 9, kind: "mac" }, ...paired];
  return create({
    computers: () => pcs,
    measure: async () => {},
    mesh: () => ({ locked, model: "", goal: "latency", wiring: "auto" }),
    fits: async (free) => Object.entries(SIZES).map(([name, gb]) => ({ name, gb, url: `https://models/${name}`, needs: needs(free, gb) })),
    plan: async (model, throughput, ids) => {
      const take = pcs.filter((p) => p.local || ids.includes(p.id));
      const ok = needs(take.map((p) => p.freeGb), SIZES[model]);
      return { gb: SIZES[model], unused: [], pipelines: ok ? [{ token_ms: 40, stages: take.map((p) => ({ device: p.name })) }] : [] };
    },
    project: () => ({ folder, selected: null, macs }),
    needs: async () => ({ only, kind: only ? "Swift" : "Node" }),
  });
}

// Plays the lines and answers each with what was said, the action and the suggestion.
async function play(talk, ...lines) {
  const out = [];
  for (const line of lines) {
    const got = await talk.say(line);
    out.push({ text: got.messages.map((m) => m.text).join(" "), action: got.action, pick: talk.proposal()?.model, asked: talk.asked() });
  }
  return out;
}

test("the two messages from the screenshot are answered", async () => {
  const [setup, sized] = await play(hermit(), "how can i set it up", "I want your a model that will fit well for 2 machines of 24gb rams");
  assert.match(setup.text, /Install Sidle on the other computer.*Lend this device.*Pair/);
  assert.equal(sized.pick, "qwen3.6-35b-a3b");
  assert.match(sized.text, /2 computers with 24 GB each.*Qwen3\.6 35B \(20\.6 GB\).*both.*assume about three quarters.*18 GB.*Nothing downloads/);
  assert.equal(sized.asked, "confirm");
});

test("it asks only for what is missing", async () => {
  const talk = hermit();
  const [ask, got] = await play(talk, "model for 2 computers", "16");
  assert.match(ask.text, /How much memory/);
  assert.match(got.text, /2 computers with 16 GB each/);
  const [use, pick] = await play(hermit({ paired: [studio] }), "pick me a model", "coding");
  assert.match(use.text, /What will you use it for/);
  assert.match(pick.text, /for writing code on this computer and studio/);
  // Everything said at once: no question.
  const [all] = await play(hermit(), "something fast for coding on three 32gb macs");
  assert.match(all.text, /3 computers with 32 GB each.*quick replies/);
});

test("saying you pick is enough", async () => {
  for (const line of ["you pick", "no idea", "sure", "whatever is fine"]) {
    const [, got] = await play(hermit({ paired: [studio] }), "i want a model", line);
    assert.ok(got.pick, `${line}: ${got.text}`);
  }
});

test("the person changes their mind", async () => {
  const talk = hermit();
  const [first, smaller, code, ram, three, back] = await play(talk, "two 24gb machines", "smaller", "its for coding", "actually they are 16gb", "make it 3", "undo");
  assert.equal(first.pick, "qwen3.6-35b-a3b");
  assert.equal(smaller.pick, "qwen3.6-35b-a3b-q3");
  assert.equal(code.pick, "qwen3.6-35b-a3b-q3", "a size asked for stays");
  assert.match(ram.text, /2 computers with 16 GB/);
  assert.match(three.text, /3 computers with 16 GB/);
  assert.equal(back.pick, ram.pick);
});

test("one of two sizes put right", async () => {
  const [, fixed] = await play(hermit(), "my laptop has 8gb and the desktop has 64gb", "not 64, 32");
  assert.match(fixed.text, /8 GB and 32 GB/);
});

test("memory is read however it is written", () => {
  const list = (t) => read(t, {}).hw?.list;
  assert.deepEqual(list("2 machines of 24gb rams"), [24, 24]);
  assert.deepEqual(list("two 16 gig laptops"), [16, 16]);
  assert.deepEqual(list("2x32GB"), [32, 32]);
  assert.deepEqual(list("both have 8 gb"), [8, 8]);
  assert.deepEqual(list("a 32gb mac and a 16gb windows pc"), [32, 16]);
  assert.deepEqual(list("I have a couple of 64GB studios"), [64, 64]);
  assert.deepEqual(list("my pc has 16gb ram, a 500gb ssd and an rtx 4090 24gb"), [16]);
  assert.deepEqual(list("3 mac minis with 24 gb unified memory each"), [24, 24, 24]);
  assert.equal(list("a model under 8gb"), undefined);
  assert.equal(list("can i run the 70b"), undefined);
  assert.equal(list("hello"), undefined);
});

test("yes fills in only what was offered, and undo puts it back", async () => {
  const talk = hermit();
  const [early] = await play(talk, "yes");
  assert.equal(early.action, undefined);
  const [, yes, again, undo] = await play(talk, "2 x 24gb", "yes please", "yes", "undo");
  assert.equal(yes.action, "apply");
  assert.equal(again.action, undefined);
  assert.equal(undo.action, "undo");
});

test("no, a hedged yes and a question do not fill anything in", async () => {
  for (const line of ["no", "not now", "yes but smaller", "why", "is that ok?", "hmm"]) {
    const [, got] = await play(hermit(), "2 x 24gb", line);
    assert.notEqual(got.action, "apply", line);
  }
});

test("it never claims to start, stop or pair", async () => {
  for (const line of ["start it", "start it for me", "stop the model", "pair them for me", "approve it"]) {
    const [got] = await play(hermit(), line);
    assert.match(got.text, /those stay with you/, line);
    assert.notEqual(got.action, "apply");
  }
});

test("models named are checked against the computers said", async () => {
  const [, no, , yes] = await play(hermit(), "a 32gb mac and a 16gb pc", "can i run the 70b", "2x64gb", "will llama 70b fit?");
  assert.match(no.text, /^No\. Llama 3\.3 70B is 39\.6 GB/);
  assert.match(yes.text, /^Yes\. Llama 3\.3 70B/);
  const [other] = await play(hermit(), "can i run deepseek");
  assert.match(other.text, /I don't pick deepseek/);
});

test("a model too big for them is said plainly", async () => {
  const [, got] = await play(hermit(), "a 2gb laptop", "can it run the 9b");
  assert.match(got.text, /^No\. Qwen3\.5 9B is 5\.3 GB, too big for a 2 GB computer/);
});

test("paired computers are used, left out and told apart", async () => {
  const talk = hermit({ paired: [studio, gaming] });
  const [all, without, only] = await play(talk, "give me the best model", "not the gaming-pc, i play on it", "just this computer");
  assert.match(all.text, /studio and gaming-pc|gaming-pc/);
  assert.match(without.text, /left out gaming-pc/);
  assert.doesNotMatch(without.text, /on this computer, studio and gaming-pc/);
  assert.match(only.text, /on this computer,/);
});

test("a served model is left alone", async () => {
  const [, got] = await play(hermit({ locked: true }), "pick a model", "chat");
  assert.match(got.text, /change nothing/);
});

test("where to run a project", async () => {
  const [none] = await play(hermit(), "run my tests");
  assert.match(none.text, /Choose the project folder/);
  const [got, yes] = await play(hermit({ folder: "/p", macs: [{ name: "studio", paired: true, online: true, kind: "mac" }], only: "mac" }), "where should this project run?", "yes");
  assert.match(got.text, /This Swift project needs a Mac\. I'd run it on studio/);
  assert.equal(yes.action, "apply");
});

test("setup, privacy, sharing and small talk", async () => {
  const cases = [
    ["what do i do next", /Install Sidle/],
    ["how do I add another laptop", /Install Sidle/],
    ["connect my other mac", /Install Sidle/],
    ["is my data private?", /stays here/],
    ["can a friend use it", /create an invite/],
    ["who are you?", /I'm Hermit/],
    ["what models are there", /Llama 3\.3 70B/],
    ["how fast is it", /only give speeds/],
    ["where do I find the gguf link", /Mesh page/],
    ["hi", /Hi|Hello/],
    ["thank you", /welcome|time|Glad/],
    ["what's the weather", /can't help|outside/],
    ["asdfgh", /can't help|outside/],
    ["undo", /nothing to undo/],
    ["what computers do i have", /Only this computer/],
  ];
  for (const [line, want] of cases) {
    const [got] = await play(hermit(), line);
    assert.match(got.text, want, line);
  }
});

test("start over forgets", async () => {
  const talk = hermit();
  const [, over, fresh] = await play(talk, "2 x 24gb", "start over", "yes");
  assert.equal(over.action, "reset");
  assert.match(fresh.text, /Yes to what/);
});

test("the text model fills what words alone did not, only when sure", async () => {
  const talk = hermit({ paired: [studio] });
  const sure = (label) => ({ label, confidence: 0.99, sure: true });
  const unsure = (label) => ({ label, confidence: 0.3, sure: false });
  let got = await talk.say("i want it to think hard", { priority: unsure("quality"), use: unsure("reasoning") });
  assert.equal(talk.facts().matters, null);
  got = await talk.say("i want it to think hard", { priority: sure("quality"), use: sure("reasoning"), topic: sure("need") });
  assert.equal(talk.facts().matters, "good");
  assert.ok(got.messages.length);
  await talk.say("something else", { priority: sure("balanced"), use: sure("chat") });
  assert.equal(talk.facts().matters, "good", "the model changes no stated wish");
  assert.equal(talk.facts().use, "reasoning");
  await talk.say("how do i set it up", { use: sure("chat"), topic: sure("setup") });
  assert.equal(talk.facts().use, "reasoning", "a setup question adds no wish");
});

test("replies stay short, name no unknown model and invent no speed", async () => {
  const talk = hermit();
  for (const line of ["2 x 24gb", "why", "bigger", "smaller", "what now", "how fast", "can i run the 70b", "no"]) {
    const { messages } = await talk.say(line);
    for (const m of messages) {
      assert.ok(m.text.length < 520, `${m.text.length}: ${m.text}`);
      assert.doesNotMatch(m.text, /tokens\/s|ms a token|undefined|NaN|\[object/);
    }
  }
  assert.ok(Object.values(NAMES).length);
});

test("messy messages are still read", async () => {
  const cases = [
    ["my rig: 128GB ram + 2x rtx 3090 (24gb each)", /a 128 GB computer.*graphics card/],
    ["how much ram do i need for llama 70b", /39\.6 GB.*about 63 GB/],
    ["how do i make my two computers work together?", /Install Sidle.*how much memory/i],
    ["why can't i pair", /Three wrong codes/],
    ["my other computer doesnt show up", /Lend this device/],
    ["it says not enough memory", /smaller/],
    ["does it work on linux", /Mac and Windows/],
    ["can you write me a poem", /only help choose/],
    ["i want something small and fast, i only have 8gb", /an 8 GB computer.*quick replies/],
  ];
  for (const [line, want] of cases) {
    const [got] = await play(hermit(), line);
    assert.match(got.text, want, line);
  }
  const [, other] = await play(hermit(), "2 machines of 24gb", "only one of them has 24, the other is 8");
  assert.match(other.text, /24 GB and 8 GB/);
  const [, three] = await play(hermit(), "2 machines of 24gb", "what if i had 3");
  assert.match(three.text, /3 computers with 24 GB each/);
  const [, press] = await play(hermit(), "2 machines of 24gb", "what happens if i press yes");
  assert.match(press.text, /Nothing downloads or starts/);
  const [, go] = await play(hermit(), "2 machines of 24gb", "yeah go ahead and apply it");
  assert.equal(go.action, "apply");
});

test("counts are read, and questions and downloads are not hardware", () => {
  const hw = (t, o) => read(t, o || {}).hw ?? null;
  const count = (t) => hw(t)?.count ?? hw(t)?.list.length;
  for (const [line, n] of [["i've got a macbook and a windows pc", 2], ["i have an imac", 1], ["me have only single computer", 1], ["2 windows computers here", 2], ["2 macs and 1 windows", 3], ["i've got five of them", 5], ["i said one before but its three", 3], ["u can use two", 2], ["macbook pro m3 18gb", 1]]) {
    assert.equal(count(line), n, line);
  }
  assert.deepEqual(hw("me having one mac one windows, both is 16 GB ram").list, [16, 16]);
  for (const line of ["both are fine you choose", "why does it need both computers", "do both computers need to be on same wifi?", "how can i add one more computer", "why 16gb minimum??", "i only have like 5 gigs free on disk", "i dont mind a 40gb download"]) {
    assert.equal(hw(line, { asked: "priority" }), null, line);
  }
});

test("machines are counted however they are listed", () => {
  const list = (t) => read(t, {}).hw?.list;
  for (const [line, want] of [["three old laptops, 8gb", [8, 8, 8]], ["2x macbook 18gb", [18, 18]], ["two windows 8gb", [8, 8]], ["mac + win 16gb", [16, 16]], ["two threadripper boxes 128gb", [128, 128]], ["2 macs, sixteen each", [16, 16]], ["my ram is actually 32 not 16", [32]]]) {
    assert.deepEqual(list(line), want, line);
  }
  assert.equal(read("three computers, 1 mac 2 windows", {}).hw.count, 3);
  for (const line of ["y do u need 2 computers", "if two computers share the model can others read my prompt"]) assert.equal(read(line, {}).hw, undefined, line);
});

test("the model does not turn a wish into a question or forget on its own", async () => {
  const sure = (label) => ({ label, confidence: 0.99, sure: true });
  const talk = hermit();
  await talk.say("2 machines of 24gb");
  const got = await talk.say("can it write code?", { topic: sure("about"), use: sure("none") });
  assert.match(got.messages[0].text, /for writing code/);
  const kept = await talk.say("forget the speed, i want the best answers please", { topic: sure("reset") });
  assert.notEqual(kept.action, "reset");
  assert.ok(talk.facts().hw);
});

test("thirty students are not thirty computers", () => {
  assert.equal(read("about 30 of them at the same time", {}).hw, undefined);
  assert.equal(read("help me get going", {}).topic, "setup");
});
