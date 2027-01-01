// What a message typed to Hermit says: facts in code, not sentences. Memory, counts, yes
// and no, and what kind of thing is asked are read here, so they work with no model at
// all; crab-talk.js adds what the text model reads. No network and no page: given the
// same text, computers and question on screen, the same answer always.

(() => {
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const WORDS = { one: 1, two: 2, three: 3, four: 4, five: 5, six: 6, seven: 7, eight: 8, nine: 9, ten: 10, twelve: 12 };
const MACHINE = "(?:workstations?|imacs?|machines?|computers?|laptops?|desktops?|pcs?|macs?|macbooks?|devices?|nodes?|boxes|box|rigs?|systems?|servers?|mac ?minis?|mac ?studios?|minis?|towers?)";

// A word that may stand between a number and the machines: "3 old laptops", "2 windows".
const KIND_OF = "(?:(?!(?:gb|gigs?|g|b|gigabytes?|ram|of|each|and|or)\\b)[a-z][a-z-]* )?";
const SIZES = { sixteen: 16, "twenty four": 24, "thirty two": 32, "forty eight": 48, "sixty four": 64, "ninety six": 96 };

function clean(text) {
  return String(text)
    .toLowerCase()
    .replace(/[’]/g, "'")
    .replace(/\b(sixteen|twenty[ -]four|thirty[ -]two|forty[ -]eight|sixty[ -]four|ninety[ -]six)\b/g, (w) => String(SIZES[w.replace("-", " ")]))
    // "2x macbook"
    .replace(/\b(\d{1,2}) ?x (?=[a-z])/g, "$1 ")
    .replace(/\ba (?:couple|pair)(?: of)?\b/g, "2")
    .replace(/\bone\b(?!\s+(?:of (?:those|these|them)|is|that))|\b(?:two|three|four|five|six|seven|eight|nine|ten|twelve)\b/g, (w) => String(WORDS[w]))
    .replace(/\bthis 1\b/g, "this one")
    .replace(/\bthe (other )?1\b/g, "the $1one")
    .replace(/\s+/g, " ")
    .trim();
}

// ---- Memory and computers ----

// Memory sizes a message gives, with how many computers have each when it says so.
function memories(t) {
  const out = [];
  const size = new RegExp(`(\\d+(?:\\.\\d+)?)\\s*-?\\s*(?:gb|gigs?|gigabytes?|g)\\b(?:\\s*(?:of )?(?:ram|memory|rams|unified(?: memory)?))?`, "g");
  for (let m; (m = size.exec(t)); ) {
    const gb = Number(m[1]);
    const before = t.slice(Math.max(0, m.index - 28), m.index);
    const after = t.slice(m.index + m[0].length, m.index + m[0].length + 22);
    if (/^\s*(?:(?:of )?(?:free )?(?:on |of )?(?:my |the )?(?:ssd|disk|storage|drive|hard|hdd|space)|free (?:space|on (?:disk|my disk|ssd))|download)/.test(after) || /(?:ssd|disk|storage)\s*(?:of|is|:)?\s*$/.test(before)) continue;
    // A limit on the model, not a computer's memory.
    if (/(?:under|below|less than|at most|max(?:imum)?(?: of)?|smaller than|up to)\s*$/.test(before) && /model|^\s*(?:model|download|file)?\s*$/.test(`${before}${after}`) && /model|download|file/.test(t)) continue;
    const vram = /^\s*(?:of )?(?:vram|video|graphics|gpu)/.test(after) || /(?:vram|graphics card|gpu|rtx ?\d*|gtx ?\d*|\d0[5-9]0(?: ti)?)\s*(?:with|of|is|has|:)?\s*$/.test(before) && !/ram|memory/.test(m[0])
      || /\b(?:rtx|gtx) ?\d{3,4}(?: ?ti)?\s*(?:\(|with |at )?\s*$/.test(before);
    // "2x24gb", "2 machines of 24gb", "two 16 gig laptops".
    const counted = before.match(new RegExp(`(?:^|[^\\d.])(\\d{1,2})\\s*(?:x|×|\\*)\\s*$`))
      || before.match(new RegExp(`(?:^|[^\\d.a-z])(\\d{1,2})\\s+(?:identical |other |more |of |the )*${KIND_OF}(?:${MACHINE}|windows)?\\s*(?:(?:of|with|having|each|at|that have|which have|are|have)\\s+)*(?:a |an )?$`))
      || before.match(new RegExp(`(?:^|[^\\d.a-z])(\\d{1,2})\\s+$`));
    const count = counted ? Math.min(16, Number(counted[1])) : 0;
    if (gb >= 2 && gb <= 1024) out.push({ gb, count, vram });
  }
  return out;
}

// What a message says of computers the person has or means to have. `known` is what was
// already said, which a later message changes rather than repeats; `asked` is the
// question on screen. Returns { list, gpu, assumedOne } or { count } when only that is
// known, or null.
function hardware(t, known, asked, paired) {
  // "16 not 24" and "not 24gb, 16gb" mean the other one.
  const DENIED = /\b(?:not|instead of|rather than)\s+(\d+(?:\.\d+)?)\s*(?:gb|gigs?|g\b)?/g;
  const denied = [...t.matchAll(DENIED)].map((m) => Number(m[1]));
  const said = t.replace(DENIED, " ").replace(/\s+/g, " ").replace(/^[ ,.;:-]+|[ ,;:-]+$/g, "");
  // One of several sizes put right: "not 64, 32".
  const right = said.match(/^(?:(?:no|it's|its|i meant|actually)[ ,]+)*(\d{1,4})(?: ?(?:gb|gigs?))?$/);
  if (right && denied.length === 1 && known?.list?.includes(denied[0])) {
    return { ...known, list: known.list.map((x) => (x === denied[0] ? Number(right[1]) : x)), assumedOne: false };
  }
  const found = memories(said);
  const other = said.match(/\bother(?: one)?(?: (?:is|has|only has|is only|one has))? (?:an? |only )?(\d{1,4})(?: ?(?:gb|gigs?))?\b/);
  if (other) {
    const first = found.find((m) => m.gb !== Number(other[1]))?.gb ?? known?.list?.[0];
    if (first) return { list: [first, Number(other[1])], gpu: !!known?.gpu, vram: known?.vram || 0, assumedOne: false };
  }
  const ram = found.filter((m) => !m.vram);
  const gpu = found.some((m) => m.vram) || /\b(rtx|gtx|nvidia|graphics card|vram|cuda)\b/.test(said);
  const vram = found.find((m) => m.vram)?.gb;
  // Why something is so, or whether it must be, says nothing of what they have.
  if (/^(?:(?:wait|but|and|so|hermit)[ ,]+)*(?:why|y do|how come|what'?s the (?:logic|reason|point))\b|^(?:do|does) both\b.*\bneed\b|^how (?:can|do) i add\b|^if\b.*\bcan (?:others|they|someone|anyone)\b/.test(said)) return null;
  const n = said.match(new RegExp(`(?:^|[^\\d.a-z])(\\d{1,2})\\s+(?:identical |other |more |of (?:these |those |my )?|such )*${KIND_OF}${MACHINE}\\b`)) || said.match(/\b(\d{1,2}) of (?:them|these|those)\b(?! (?:at (?:once|the same time)|students|people|users))/);
  // "both" counts only when it is plainly about computers: "both are fine" is not.
  const both = /\bboth\b/.test(said) && (found.length > 0 || asked === "ram" || asked === "count" || new RegExp(`\\bboth (?:of )?(?:my |the )?${MACHINE}\\b|\\bboth (?:have|has|got)\\b`).test(said));
  let count = n && Number(n[1]) <= 16 ? Number(n[1]) : both ? 2 : 0;
  // "a mac and a windows pc", "2 macs and 1 windows".
  const each = [...said.matchAll(new RegExp(`\\b(\\d{1,2}|an?) ${KIND_OF}(?:${MACHINE}|windows)\\b`, "g"))];
  if (each.length > 1) {
    const n = each.map((m) => Number(m[1]) || 1);
    const rest = n.slice(1).reduce((a, b) => a + b, 0);
    // "3 computers, 1 mac 2 windows" says the total and then what they are.
    count = Math.min(16, rest === n[0] && n.length > 2 ? n[0] : n[0] + rest);
  }
  const OS = "(?:mac(?:book)?|pc|win(?:dows)?|laptop|desktop)";
  if (count < 2 && found.length < 2 && new RegExp(`\\b${OS}(?: box| pc| laptop)? (?:and|n|&|\\+) (?:(?:a|an|my) )?(?:windows )?${OS}\\b`).test(said)) count = 2;
  if (!count) {
    const pointing = paired && /\bthis\b/.test(said);
    const single = !pointing && /\b(?:only|just) (?:this|my|1|a|single|the 1)(?: single)? (?:computer|laptop|machine|mac|pc)\b|\bonly single (?:computer|laptop|machine)\b|\bthe only (?:computer|laptop|machine)\b|^(?:(?:i|me) (?:have|got) )?(?:an? )?(?:imac|mac ?book|mac ?mini|laptop|desktop|pc)[.!]*$|\b(?:i have|i've got|me have) an? (?:imac|mac ?book|mac ?mini|laptop|desktop|pc)\b(?!.*\b(?:and|plus|also)\b)/.test(said);
    const stated = said.match(/\b(?:it'?s|use|actually|there are) (\d{1,2})\b(?!\s*(?:gb|gig|g\b|x\b|b\b))/);
    if (single) count = 1;
    else if (stated && Number(stated[1]) <= 16) count = Number(stated[1]);
  }
  const have = known?.list;
  const adding = /\b(add(?:ing)?|plus|also|another|extra|one more|as well|too)\b/.test(said);

  let list = null;
  if (ram.length > 1) {
    list = ram.flatMap((m) => Array(m.count || 1).fill(m.gb));
  } else if (ram.length === 1) {
    const [m] = ram;
    if (have?.length && adding && !/\beach\b|\bboth\b/.test(said)) list = [...have, ...Array(m.count || 1).fill(m.gb)];
    else {
      const each = m.count || count || (/\b(each|all)\b/.test(said) && (have?.length || known?.count)) || known?.count || (have && !/\b(a|an|my|1)\b/.test(said) ? have.length : 0);
      // "my laptop has 8gb and the desktop has 8gb" gives two; one size alone is one computer.
      list = Array(each || 1).fill(m.gb);
    }
  } else {
    // Sizes with no unit, where nothing else could be meant.
    const bare = said.match(/^(?:(?:no|actually|sorry|i meant|make (?:it|that)|it's|its|they're|they are|each|about|around|just)[ ,]+)*(\d{1,4})(?: ?(?:each|ram|of ram|memory))?[.!]?$/)
      || said.match(/(\d{1,4})\s*(?:of )?(?:ram|memory)\b/) || said.match(/\b(?:ram|memory) (?:is |are )?(?:(?:actually|just|only|about|around) )*(\d{1,4})\b/) || (/\beach\b/.test(said) ? said.match(/(\d{1,4}) each/) : null);
    const value = bare ? Number(bare[1]) : 0;
    if (asked === "count" && value >= 1 && value <= 16) count = value;
    else if (value >= 4 && value <= 1024 && (asked === "ram" || asked === "confirm" || have || /\b(ram|memory)\b/.test(said) || count && /\beach\b/.test(said))) list = Array(count || have?.length || known?.count || 1).fill(value);
    else if (count && have) list = count <= have.length ? have.slice(0, count) : [...have, ...Array(count - have.length).fill(have[have.length - 1])];
    else {
      // "actually make it 3", "add 1 more".
      const change = have && said.match(/\b(?:make (?:it|that)|actually|i have|i had|there are|there were|it was|it's)\s+(\d{1,2})\b(?!\s*(?:gb|gig|g\b))/);
      const more = have && adding && said.match(new RegExp(`\\b(?:add|plus|another)\\b[^\\d]*(\\d{1,2})?`));
      if (change) list = Array(Number(change[1])).fill(have[have.length - 1]);
      else if (more) list = [...have, ...Array(Number(more[1] || 1)).fill(have[have.length - 1])];
      else if (have && /\b(only|just) (?:1|one)\b/.test(said)) list = [have[0]];
    }
  }
  if (list) return { list: list.slice(0, 16), gpu: gpu || !!known?.gpu, vram: vram || known?.vram || 0, assumedOne: list.length === 1 && !count && !/\b(a|an|my|1)\b/.test(said) };
  if (count && !have) return { count, gpu, vram: vram || 0 };
  if (gpu && known) return { ...known, gpu: true, vram: vram || known.vram || 0 };
  if (gpu && found.length) return { gpu: true, vram };
  return null;
}

// ---- Which of the paired computers a message means ----

const AVOID = /\b(not|no|without|skip|except|exclude|leave|drop|avoid|don'?t|do not|never|gaming|games?|busy|hot|loud|slow|battery|off)\b/;
const NEGATE = /\b(not|no|without|skip|except|exclude|drop|avoid|don'?t|do not|never|leave out)\b/;
const WANT = /\b(use|include|add|with|bring back)\b/;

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

function picked(t, computers) {
  const named = mentioned(t, computers);
  const avoided = [], wanted = [], added = [];
  for (const c of named) {
    const at = c.local ? t.search(/this |my laptop/) : Math.max(0, t.indexOf(String(c.name).toLowerCase()));
    const before = t.slice(Math.max(0, at - 24), at);
    if (/\b(only|just)\b/.test(before)) wanted.push(c);
    else if (NEGATE.test(before) || (named.length === 1 && AVOID.test(t))) avoided.push(c);
    else if (WANT.test(t)) added.push(c.id);
  }
  const out = {};
  if (avoided.some((c) => c.local)) out.avoidsThis = true;
  else if (wanted.length) {
    const keep = new Set(wanted.map((c) => c.id));
    out.exclude = computers.filter((c) => !c.local && !keep.has(c.id)).map((c) => c.id);
    out.include = [...keep];
  } else if (avoided.length) out.exclude = avoided.map((c) => c.id);
  else if (added.length) out.include = added;
  else if (/\b(all|every)( of)?( (my|the))? (computers|them|machines|of them)\b|^(all|all of them|everything)$/.test(t)) out.include = computers.map((c) => c.id);
  out.named = named.map((c) => c.id);
  return out;
}

// ---- Models by name ----

// The models on the list a message can mean by name or size, such as "the 70b".
const MODEL_WORDS = [
  [/\b70 ?b\b/, "llama-3.3-70b"],
  [/\b(35 ?b|a3b)\b/, "qwen3.6-35b-a3b"],
  [/\b27 ?b\b/, "qwen3.8-27b"],
  [/\b9 ?b\b/, "qwen3.5-9b"],
  [/\b8 ?b\b(?!yte)/, "qwen3-8b"],
  [/\b4 ?b\b/, "qwen3.5-4b"],
  [/\b2 ?b\b/, "qwen3.5-2b"],
  [/\b0\.8 ?b\b/, "qwen3.5-0.8b"],
  [/\b405 ?b\b/, "hermes-3-405b"],
  [/\b72 ?b\b/, "qwen2.5-72b"],
  [/\b32 ?b\b(?!yte)/, "qwen2.5-32b"],
];
const FAMILY = /\b(llama|qwen|mistral|mixtral|gemma|deepseek|phi ?\d|gpt[- ]?oss|gpt[- ]?\d|claude|gemini|hermes|kimi|glm|falcon|grok)\b/;

// ---- The whole message ----

const YES = /^(?:(?:y|yes|yeah|yea|yep|yup|ya|sure|ok|okay|k|alright|fine|go ahead|go for it|do it|do that|apply(?: it| that)?|sounds (?:good|great|fine)|looks (?:good|great|fine)|fill it(?: in)?|yes please|please(?: do)?|perfect|great|that works|use it|use that|let's do it|lets do it)(?:[ ,.!]+(?:and )?|$))+(?:please|then|thanks)?[.!]*$/;
const NO = /^(?:n|no|nope|nah|not now|not yet|don't|dont|do not|cancel|no thanks|no thank you|leave it|never ?mind|forget it)[.!]*$/;

/** What `text` says. `asked` is the question on screen, `known` the computers already
 * described, `computers` the paired ones. */
function read(text, { computers = [], known = null, asked = "" } = {}) {
  const t = clean(text);
  const out = { t };
  if (!t) return out;
  out.yes = YES.test(t);
  out.no = NO.test(t);
  out.show = /^(?:(?:yes|ok|okay|sure)[ ,]+)?(?:show(?: me)?(?: (?:it|that|where|how))?|open (?:it|that|the page)|take me there|go there)(?: please)?[.!]*$/.test(t);
  out.reset = /\b(start over|start again|reset|from scratch|forget (?:all|everything|that)|clear (?:the )?chat|new chat)\b/.test(t);
  out.undo = /^(?:please )?(?:undo|revert)\b|\b(undo (?:that|it|this)|put (?:it|that) back|take (?:it|that) back)\b|^go back[.!]*$/.test(t);
  if (/^(?:hi|hii+|hello|hey|yo|hiya|good (?:morning|evening|afternoon))(?: there| hermit)?[\s!.,]*$/.test(t)) out.topic = "greet";
  else if (/^(?:thanks?|thank you|thx|ty|cheers|awesome|nice one)\b/.test(t)) out.topic = "thanks";

  const hw = hardware(t, known, asked, computers.length > 1);
  if (hw) out.hw = hw;
  Object.assign(out, picked(t, computers));
  out.mine = /\b(my|the) (?:paired|connected|actual|real)\b|\bpaired (?:ones|computers|devices)\b|\b(?:use|measure|with) my (?:computers|devices|machines)\b/.test(t);
  if (/\b(?:only|just) (?:this (?:computer|one|laptop|machine|mac|pc)|here)\b|\balone\b|\bon its own\b/.test(t)) out.alone = true;

  const limit = t.match(/\b(?:under|below|less than|at most|max(?:imum)?(?: of)?|smaller than|up to)\s*(\d+(?:\.\d+)?)\s*(?:gb|gigs?|g\b)/);
  if (limit && /model|download|file/.test(t) && !hw?.list) out.limit = Number(limit[1]);

  const named = MODEL_WORDS.find(([re]) => re.test(t));
  if (named && !memories(t).length) out.model = named[1];
  else if (named && /\b(model|run|fit|use|try)\b/.test(t) && named[0].test(t.replace(/\d+(?:\.\d+)?\s*(?:gb|gigs?)/g, ""))) out.model = named[1];
  const family = t.match(FAMILY);
  if (family) out.family = family[1];
  out.fitQuestion = /\b(can|could|will|would|does|is|do)\b.*\b(run|fit|handle|work|enough|big|possible|load)\b|\bfits?\b.*\?|\benough\b/.test(t);

  if (/summar|\bpdfs?\b|documents?\b|reports?\b|\bbooks?\b|contracts?\b|\bpapers?\b|long (?:text|files)/.test(t)) out.use = "docs";
  else if (/\b(code|coding|codebase|program|programming|developer?|bugs?|debug(?:ging)?|rust|swift|python|javascript|typescript|refactor(?:ing)?)\b/.test(t)) out.use = "code";
  else if (/\b(chat|chatting|chatbot|talk|questions|writing|write|emails?|blog|story|stories|essays?|assistant|translat\w*|general)\b/.test(t)) out.use = "chat";
  else if (/\b(math|maths|reasoning|research|logic|analysis)\b/.test(t)) out.use = "reasoning";

  if (/\b(team|several people|many (?:people|users|requests|at once)|multiple (?:people|users|requests)|batch|at once|parallel|concurren\w*)\b/.test(t)) out.matters = "many";
  else if (/\b(overnight|accura\w*|best|smart\w*|quality|careful|better answers?|most capable|strongest)\b/.test(t)) out.matters = "good";
  else if (/\b(quick\w*|fast\w*|snappy|instant|speed|responsive|low latency|too slow)\b/.test(t) && !/\bhow (?:fast|quick)\b/.test(t)) out.matters = "fast";
  else if (/\b(balanced?|middle|in between|fits? well|good fit)\b/.test(t)) out.matters = "balanced";
  if (/\b(you (?:pick|choose|decide)|up to you|whatever|anything(?: is fine)?|don'?t (?:care|mind|know)|dunno|not sure|no idea|no preference|surprise me)\b/.test(t)) out.any = true;

  if (/\b(biggest|largest)\b/.test(t)) out.size = "biggest";
  else if (/\b(smaller|lighter|tinier|different (?:model|one)|another (?:model|one)|too (?:big|large|heavy)|less memory|a size down)\b/.test(t)) out.size = "smaller";
  else if (/\b(bigger|larger|too small|more powerful|stronger|a size up|something bigger)\b/.test(t)) out.size = "bigger";

  out.wantsModel = /\b(models?|llm|recommend\w*|suggest\w*|which one|pick (?:one|me)|choose one|local ai|run (?:ai|a model))\b/.test(t);

  if (/\bwhere\b.*\brun\b|\b(run|build|test|compile|execute)\b(?: \w+){0,3} (?:project|code|tests?|app|script|build|folder)\b|\brun (?:it|this)\b|\b(project|tests?|build)\b.*\b(run|where)\b/.test(t) && !/\bmodels?\b|\bllm\b/.test(t)) out.run = true;

  // Asking Hermit to do a model's work.
  out.chore = /^(?:(?:can|could|will) you |please )?(?:write|make|draw|tell|sing|compose|translate|summari[sz]e|fix|solve) (?:me |us )?(?:a|an|this|my|the)\b/.test(t) && !/\bmodel\b/.test(t);
  if (/\bwhich computer (?:should|do|can) i use\b/.test(t)) out.run = true;

  if (!out.topic) {
    if (/\bhow much (?:ram|memory)\b|\bwhat (?:do|would|will) i (?:need|have to buy)\b.*\b(?:run|for)\b/.test(t)) out.topic = "need";
    else if (/\b(?:can'?t|cannot|unable to|fail\w*|won'?t|doesn'?t|does not|not)\b.*\b(?:pair|connect|show(?:ing)?(?: up)?|appear|find|see)\b|\bpair\w*\b.*\b(?:fail|broken|wrong|not work|doesn'?t work)\w*|\bcode\b.*\b(?:doesn'?t|not|wrong)\b/.test(t)) out.topic = "trouble";
    else if (/\bnot enough memory\b|\bout of memory\b|\b(?:doesn'?t|won'?t|does not) (?:fit|load)\b/.test(t)) out.topic = "oom";
    else if (/\b(?:linux|android|ios|iphone|ipad)\b|\bwhat about windows\b|\bwork(?:s)? on (?:windows|mac)\b/.test(t)) out.topic = "os";
    else if (/\bwhat (?:happens|does) .*\b(?:yes|apply)\b/.test(t)) out.topic = "after";
    else if (/\bis (?:it|that) (?:any )?good\b|\bgood enough\b/.test(t)) out.topic = "why";
    else if (/\bwho are you\b|\bwhat are you\b|\bwhat (?:can|do) you\b|\byour name\b|^help[.!?]*$|\bare you (?:a |an )?(?:bot|ai|human|real)\b/.test(t)) out.topic = "about";
    else if (/\b(read my (?:prompts?|chats?|messages?)|privacy|private|offline|without internet|need (?:the )?internet|my data|data (?:sent|leave|go)|leaves? (?:my|this) computer|send\w* (?:anything|data|it) (?:anywhere|online)|is it safe|secure)\b/.test(t)) out.topic = "privacy";
    else if (/\b(share|friend'?s?|guest|invite|someone else'?s?|coworker|colleague)\b/.test(t)) out.topic = "share";
    else if (/\b(stop|kill|shut ?down|turn off)\b.*\b(model|it|serving|server)\b|^stop[.!]*$|\b(start|launch|pair|connect|approve)\b (?:it|them|that|the model)\b(?: (?:for me|now))?[.!]*$|\bfor me\b.*\b(start|pair|approve|stop)\b|\b(start|pair|approve|stop)\b.*\bfor me\b/.test(t)) out.topic = "act";
    else if (/\bhow (?:fast|quick|slow)\b|tokens? (?:per|a|\/) ?s(?:ec\w*)?\b|\bwhat speed\b/.test(t)) out.topic = "speed";
    else if (/\bwhy\b|\bhow come\b|\bexplain\b|\bwhat makes\b/.test(t)) out.topic = "why";
    else if (/\b(what|which|list|show)\b.*\bmodels\b.*\b(are there|do you (?:have|know)|available|exist|can)\b|\blist (?:of )?(?:the )?models\b|\bwhat are (?:my|the) options\b/.test(t)) out.topic = "list";
    else if (/\b(what|which|how many) (?:computers?|devices?|machines?) (?:do i have|are (?:there|paired|connected|here|online))|\bwhat'?s (?:paired|connected)\b|^(?:my )?(?:computers|devices)\??$/.test(t)) out.topic = "status";
    else if (/\bhugging ?face\b|\b(?:paste|find|get|where).*\b(?:link|gguf)\b|\bgguf\b/.test(t)) out.topic = "hf";
    else if (/\bset(?:ting)? ?(?:it |this |that |them |things )?up\b|\bget(?:ting)? (?:me |us )?going\b|\bsetup\b|\bget(?:ting)? started\b|\b(pair|pairing|connect|link|install|join)\b|\badd(?:ing)? (?:a |an |another |my |the |the other )?(?:2nd |second |new |other )?(?:computer|device|machine|pc|mac|laptop|desktop)\b|\bwhat (?:do i (?:do|need)|now|next)\b|\bnext step\b|\bhow (?:do|can|should|would) (?:i|we|you)\b|\bhow (?:does (?:this|it) work|to\b)|\bsteps\b|\bguide me\b|\bwalk me\b|^how\??$/.test(t)) out.topic = "setup";
  }
  return out;
}

if (typeof module !== "undefined") module.exports = { read, clean, memories };
else window.crabRead = read;
})();
