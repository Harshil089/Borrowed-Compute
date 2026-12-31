// What a message typed to the crab means: which of the chat's questions it answers. The
// crab never writes its own sentences, so this is all the understanding it needs. No
// network and no page: given the text and the computers' names, the same answer always.

(() => {
const AVOID = /\b(not|no|without|skip|except|exclude|leave|drop|avoid|don'?t|do not|never|gaming|games?|busy|hot|loud|slow|battery|off)\b/;
const NEGATE = /\b(not|no|without|skip|except|exclude|drop|avoid|don'?t|do not|never|leave out)\b/;
const WANT = /\b(use|include|add|with|bring back)\b/;
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

// The computers a message names, by their names or, where only one fits, their system.
function mentioned(t, computers) {
  return computers.filter((c) => {
    const name = String(c.name || "").toLowerCase();
    if (!c.local && name && new RegExp(`(^|\\W)${esc(name)}($|\\W)`).test(t)) return true;
    const system = c.kind === "windows" ? /\b(windows|pc)\b/ : /\bmac\b/;
    if (!c.local && system.test(t) && computers.filter((o) => !o.local && (o.kind === "windows") === (c.kind === "windows")).length === 1) return true;
    return c.local && /\bthis (computer|one|laptop|machine|mac|pc)\b|\bmy laptop\b/.test(t);
  });
}

// Returns { answers }, { say } (a fixed reply), { unsure: [[value, label]] } or null.
function read(text, computers = []) {
  const t = String(text).toLowerCase().replace(/[’]/g, "'").trim();
  if (!t) return null;
  if (/^(hi|hello|hey|yo)\b[\s!.]*$/.test(t)) return { say: "Hi. Tell me what you want a model for, or which computer to leave out." };
  if (/^(thanks|thank you|cheers|great|nice)\b/.test(t)) return { say: "You're welcome." };
  if (/what (can|do) you|who are you|^help\b/.test(t)) return { say: "I can choose a model, choose which computers take part, and choose where a project runs." };
  const answers = {};
  const named = mentioned(t, computers);
  const avoided = [], wanted = [];
  for (const c of named) {
    const at = c.local ? t.search(/this |my laptop/) : Math.max(0, t.indexOf(String(c.name).toLowerCase()));
    const before = t.slice(Math.max(0, at - 24), at);
    if (/\b(only|just)\b/.test(before)) wanted.push(c);
    else if (NEGATE.test(before) || (named.length === 1 && AVOID.test(t))) avoided.push(c);
    else if (WANT.test(t)) answers.include = [...(answers.include || []), c.id];
  }
  if (avoided.some((c) => c.local)) return { say: "This computer always takes part: the model is served from it." };
  if (wanted.length) {
    const keep = new Set(wanted.map((c) => c.id));
    answers.exclude = computers.filter((c) => !c.local && !keep.has(c.id)).map((c) => c.id);
    answers.include = [...keep];
  } else if (avoided.length) {
    answers.exclude = avoided.map((c) => c.id);
  } else if (/\b(all|both|every)( of)?( (my|the))? (computers|them|machines|of them)\b|^(all|everything)$/.test(t)) {
    answers.include = computers.map((c) => c.id);
  }
  if (/\b(run|build|test|compile)\b.*\b(project|it|this)\b|\bwhere (should|to|do)\b.*\brun\b/.test(t)) answers.start = "run";
  if (/summar|pdf|document|report|book|contract|paper|long text/.test(t)) answers.use = "docs";
  else if (/\b(code|coding|program|programming|bug|debug|rust|swift|python|javascript|typescript)\b/.test(t)) answers.use = "code";
  else if (/\b(chat|chatting|talk|questions|writing|email)\b/.test(t)) answers.use = "chat";
  if (/\b(team|several|many|batch|at once|parallel|concurrent)\b/.test(t)) answers.matters = "many";
  else if (/overnight|accura|\bbest\b|smart|quality|careful|better answer/.test(t)) answers.matters = "good";
  else if (/\b(quick|quickly|fast|faster|snappy|instant|speed)\b/.test(t)) answers.matters = "fast";
  if (Object.keys(answers).length) return { answers };
  if (/\b(big|bigger|large|larger|heavy|powerful)\b/.test(t)) return { unsure: [["good", "Better answers"], ["many", "Many requests at once"]] };
  return null;
}

if (typeof module !== "undefined") module.exports = { read };
else window.crabRead = read;
})();
