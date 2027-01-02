# Harness: the agent runtime around the mesh model

The Agent page runs a model on the person's own devices and lets it work with tools. The
harness is everything around the model: what it is told, which tools it gets, what runs
without it, what is remembered, what stops it, and what is recorded. A small model on a
laptop mesh is weak at planning and at deciding when to call a tool, so the harness must
carry as much of the work as it can: **the quality of an answer should depend on the
harness first and the model second.**

This document maps a full "universal platform harness" brief onto Sidle. Much
of that brief assumes a hosted multi-tenant service (Kubernetes, Postgres, S3, RBAC,
SOC 2 audit). Sidle is one person's devices, local-first, with zero data on
lenders (owner decision 2026-10-25) and weights in RAM only (2026-11-06). Those parts are
listed under "Not doing" with the reason; everything else is planned here in phases,
each one a PR with tests.

## 1. Architecture

```
┌────────────────────────── Desktop app (Tauri, one process) ──────────────────────────┐
│ Agent page (ui/agent.js)        Mesh page (ui/mesh.js)       OpenAI endpoint (serve.rs)│
│      │ agent_send / approve / stop     │ start model               │ /v1/chat/completions│
│      ▼ agent-event (typed, ordered)    ▼                           ▼                     │
│ ┌──────────────────────── apps/bc-cli/src/agent ─────────────────────────────────────┐ │
│ │ Run loop ── Policy (approval, budgets, repeat guard, step limit)                    │ │
│ │   │  ├─ Router: harness-side actions before the model (search, remind, recall)     │ │
│ │   │  ├─ Context manager: prompt layout for KV reuse, budgets, offload, compaction  │ │
│ │   │  └─ Run log: append-only events per run (resume, replay, evals)                │ │
│ │   ▼                                                                                 │ │
│ │ Model gateway (Brain) ── mesh Llm │ OpenAI-compatible HTTP (Ollama, LM Studio, …)  │ │
│ │   │      constrained decoding (JSON schema to grammar), fallback, token budget     │ │
│ │   ▼                                                                                 │ │
│ │ Tool registry ── native tools │ MCP servers (stdio, HTTP) │ sub-agents             │ │
│ │   │      middleware: validate, risk, approve, cache, clip, offload, record         │ │
│ │   ▼                                                                                 │ │
│ │ Memory ── conversations │ BM25 recall │ notes │ reminders │ skills │ artifacts     │ │
│ └─────────────────────────────────────────────────────────────────────────────────────┘ │
│      │ run                         │ stages (activations only)                           │
└──────┼─────────────────────────────┼────────────────────────────────────────────────────┘
       ▼                             ▼
  Job sandbox (Seatbelt /       Paired devices: LLM stages (bc-mesh), jobs (bc-agent)
  AppContainer), here or on a
  paired device
```

Control plane: the run loop, policy and router, all in the app's process. Data plane:
model text, tool results and fetched pages, always treated as untrusted and kept in
`<tool_response>` turns, never in the system prompt.

## 2. What is built

| Part | Built | Where |
|---|---|---|
| Loop, approvals, stop | Steps until no call, 25-step cap, a 16,384-token budget per turn, repeat guard, Allow / Always / Deny, Stop at the next token, and at once while waiting on a model server (a `task` helper too) | `agent/mod.rs` |
| Prompt and KV reuse | Conversations kept as token ids, append-only; the stages keep the stream; a step sends only new tokens (98–99% reuse measured in the app); per-message notes (time, context use) go at the end of the user turn, never into the prefix | `Cached` in `bc-mesh/src/llm.rs`, `agent/mod.rs` |
| Router | Shortcuts that read the message: a reminder with a time; news or the web; past-conversation phrases ("I mentioned", "we discussed"); folder words or a named file; and on a conversation's first message, a small folder (at most 4 files of 16 KB) is read whatever the words. The harness then makes the calls itself: a search and its top 2 pages, the files, or recall. A **decision step** (the model picks one numbered action, decoding held to those digit tokens by `Sampling::allow`) is built but off by default: see the measurements below | `agent/route.rs`, `harness_calls`, `files_for` |
| Run log | `<home>/runs/<conversation>.jsonl`: message, route, each answer with token counts, each call before and after, compaction, end reason. A turn cut off by a crash is reported, with the calls that may have run, to the person and the model. `sidle agent list`, `sidle agent log <id>` | `agent/log.rs` |
| Context | Tool output past its room is kept whole as an artifact (`read_artifact`); old tool results trimmed; then everything before the current turn replaced by the model's summary | `run_call`, `fit`, `summarize` |
| Model gateway | The mesh `Llm`, or any OpenAI-compatible server (Ollama, LM Studio, llama.cpp, vLLM) through `/v1/completions` (Ollama through `/api/generate`, see 5.3.1) with a byte-level vocabulary in the model's chat format, used when no mesh model runs. A server silent too long ends the turn with the reason: 10 minutes for the first text (it may load the model, then read the whole prompt on a CPU), then 2 minutes between pieces; the part already sent is not kept. Stop keeps it. Brief failures are retried, and a failed Mesh model is restarted (below the table) | `agent/http.rs`, `Tokenizer::byte_level` |
| Tools | Folder-confined files, `run` in the job sandbox here or on a paired device, `web_search` (news and web), `fetch_url` (public https only), `recall`, `remember`, `remind`, `read_artifact`, `use_skill`, `task` | `agent/tools.rs` |
| MCP | stdio and Streamable HTTP servers from `<home>/mcp.json`; tools as `<server>__<tool>`; `find_tools` (BM25) past 30 tools; each call asks unless the server is `readOnly` | `agent/mcp.rs` |
| Sub-agents | `task(goal)`: a helper with the same model and tools less `task`, a fresh context and the same approvals; only its answer returns | `subtask` |
| Memory | Saved conversations, BM25 recall (the latest conversations when no words match) pulled in when a message refers to the past, notes, reminders (notifications), skills (`<home>/skills/<name>/SKILL.md`) | `agent/memory.rs`, `agent/remind.rs` |
| Evals | `sidle agent eval <cases> --url --model`: cases with an expected route, tool and answer words, each in a fresh home, side effects denied except file edits on a throwaway copy in cases graded on disk | `agent/eval.rs`, `docs/agent-evals/` |
| Streaming API | OpenAI-compatible endpoint with tool calls and prompt reuse | `apps/bc-cli/src/serve.rs` |
| Sandbox | Per-job Seatbelt or AppContainer, workspace deleted after each job | `apps/bc-agent` |

**When the model fails.** Only the model is asked again, never a tool: calls that already
ran stay run. Stop ends every wait below.

| Failure | What happens |
|---|---|
| Model server: lost connection or 5xx before any text | Sent again after 0.5, 1, 2 and 4 s, then the turn ends with the reason (`agent/http.rs`) |
| Model server: 503, as while it loads its model | The same, but asked again every 8 s for up to 2 minutes |
| Model server: connection lost part way through an answer | The window drops the part shown, with a Retry note, and the answer is asked for once more |
| Model server: any other status, or silent past its time limit | The turn ends with the reason at once |
| Mesh: a pipeline fails (a device sleeps or leaves) | The devices are looked for again and the model restarted on those that answer (`Session::recover`, `agent/mesh.rs`), then the answer is asked for once more. Not once the model was stopped on the Mesh page |

A turn is never moved to another model or server by a failure: that could send the
conversation off the person's devices. The restarted Mesh model keeps the context limit
it started with, even if fewer devices now hold it.

Measured on 2027-01-01 against a fault server (cloud Linux, one turn each):

| Fault | Before | After |
|---|---|---|
| One 500, or a hang-up before the answer | failed at 0.1 s | answered in 0.6 s |
| 503 "Loading model" for 10 s | failed at 0.1 s | answered in 15.6 s |
| Server starts 2 s late | failed at 0.1 s | answered in 3.6 s |
| 503 after a file was written | failed at 0.2 s | answered in 0.6 s, written once |
| Connection lost mid-answer | failed at 0.4 s | answered in 0.4 s |
| 500 every time, or nothing listening | failed at 0.1 s | failed at 7.6 s, after 5 tries |
| 400 | failed at 0.1 s | the same |

Measured with `sidle agent eval docs/agent-evals/cases.json --mesh qwen3-0.6b` on an M-series
MacBook Air, the model on this computer alone (2026-11-23):

| Harness | Passed | Time |
|---|---|---|
| Before the shortcuts below, decision step on | 11 of 20 | |
| Before the shortcuts, decision step off | 6 of 20 | |
| Past-conversation and folder shortcuts, worked examples in the decision prompt | 17 of 20 (on), 18 of 20 (off) | |
| Plus reading a small folder on the first message: decision step off | **20 of 20** | 393 s |
| The same, decision step on | 18 of 20 | 614 s |
| Sampled answers (temperature 0.7, top-p 0.8), the time only on messages about time, search results filtered to the topic | 18 of 20 twice (17 × 23 answered wrong once, a file answer missed once; greedy decoding repeated the last answer to "hmmm") | 143 s |

Measured again on 2026-12-07, same model and machine, with a stricter grader: a case that
wants a plain answer fails on any call, every case caps its calls (`max_calls`), and a
reminder or note nobody asked for fails the case even though the eval denies it. Three
held-out sets were written in the same session: `heldout.json` before the second
harness was built (its failures then shaped some fixes), `heldout2.json` before any of it
was run and not tuned on afterwards, `heldout3.json` after tuning was done, run only to
measure. Answers are sampled (temperature 0.7), so a case can pass on one run and fail
on the next.

| Set | Before (#106) | After |
|---|---|---|
| `cases.json` (50) | 40 and 44 of 50 | **50 of 50** twice (341 s) |
| `heldout.json` (20) | 14 of 20 | **20 of 20** |
| `heldout2.json` (20) | 16 of 20 | **20 of 20** |
| `heldout3.json` (20) | 17 of 20 | **19 of 20** (the model does not know "gute Nacht") |

What made the difference, by the failures it ended: calls the message gives no grounds for
are dropped and the answer written again (`route::grounds`: a web search for a haiku, the
clock for a leap year or a translation, reminders, notes and helpers nobody asked for, and
the web over past conversations or the folder); a request to write from what the model
knows is told so; several facts in one message, arithmetic going on from the last result
("and times 3?") and notes asked for outright are made by the harness; "yesterday" or
"did I" no longer send a question about the world to past conversations, nor "what time is
the meeting" to the clock; weather asked about a time goes to the web; a CSV's lowest,
highest, average and total come with it, worked out by code; the question is recited after
the model's own lookups too, with the kind of answer it wants ("it asks who: give the
name"); a question back about something the person said earlier gets their line recited,
and its answer is not taken for a repeat of the last one.

The decision step picked "answer" for every message before it had worked examples, and
afterwards added time without a pass the shortcuts missed, so it is off by default
(`Settings::decision`; `sidle agent eval --decision` measures it for other models). One run
with it on stopped with "the GPU stopped with status Error" on a long web-results prompt,
an engine bug to chase. qwen3-8b is not measured yet.

### Changing files (2027-01-01)

The sets above never change a file, so they cannot see an edit that was claimed and not
made, or half made. A case with `files` is graded by what is on disk afterwards: texts each
named file must hold, must not hold or must hold exactly once, every other file byte for
byte as it was, and nothing new. It runs on a copy of its folder, where `write_file` and
`edit_file` are allowed as if the person clicked Allow; `run`, notes, reminders and MCP
changes stay denied. `{}` for `files` means nothing may change. A failed one is "no change"
or "wrong change" unless it is an error, a loop or an unreadable call.

`files.json` (12, folders in `edit/`) is the set to tune on. `files-heldout.json` (12,
folders in `edit-heldout/`) is only for measuring: fix nothing by reading its failures.
Each set has one case where nothing may change, which passes without any work, so the
second number counts only the 11 that ask for a change.

Baseline, agent as on `main` at 6ce9cdc, three runs of each set, cases passed out of 36
(per run), then changes made right out of 33:

| Model | `files.json` | changes | `files-heldout.json` | changes |
|---|---|---|---|---|
| Llama 3.2 1B | 2 (0, 1, 1) | 0 | 0 (0, 0, 0) | 0 |
| Qwen3 0.6B | 6 (2, 2, 2) | 3 | 1 (0, 1, 0) | 1 |
| Qwen3.5 2B | 19 (7, 7, 5) | 16 | 10 (2, 2, 6) | 8 |

Measured on a 4-core x86_64 Linux virtual machine with no GPU: llama.cpp server b13884
(`-c 8192 -np 1 -t 4 --cache-ram 0`), Q4_K_M files, thinking as the server leaves it,
through `sidle agent eval <set> --url … --model …`. Of the 178 failed cases,
151 were "no change" or "wrong change", 19 an unreadable call and 8 a wrong answer. One run of a set swings widely (2B
held out: 2 to 6 of 12), so compare totals of several runs. Not measured: Qwen3.5 4B, the
Mesh engine, thinking off.

Then, the harness made edits happen (`agent/edits.rs`):

- **The edit call is started for the model.** When the message orders a change ("set …",
  "fix it", not "how do I …?") and a file has been read in this turn or the one before, the
  model's next step begins inside `edit_file`, with the path (when one file was read, or
  the message names one of them) and `"old": "`. A new file the message names starts as
  `write_file` with its path, with nothing read. Once a turn, and again after a claim with no write behind it.
  It is read, grounded and approved like any call the model makes, never started in plan
  mode or in a turn where the person refused a write, and a forced call can never replace a whole
  file: `write_file` is started only for a file that does not exist.
- **Adding is never a forced replacement.** For "add", the model put the line it had read
  in `old` and only the new one in `new`, which deleted the old line. So for a list file
  (txt, csv, tsv, env, ignore files) the harness writes `old` (the last line) and the start
  of `new` (that line again), and the model writes only the addition. Any other "add" is
  left to the model.
- **A claim needs a write.** "I've changed it", "the port has been updated" or "Done!" for a
  change that was ordered, with no `write_file` or `edit_file` that succeeded, is answered
  again and then kept with "(Check: no file was changed.)". The fallback model is not asked,
  since it writes words only. An edit whose old and new text are the same is now an error.

Measured as the baseline above was, both builds in one session, three runs each. Passed of
36, then right changes of 33:

| Model | `files.json` before | after | `files-heldout.json` before | after |
|---|---|---|---|---|
| Llama 3.2 1B | 3, 1 | 6, 3 | 0, 0 | 1, 1 |
| Qwen3 0.6B | 5, 2 | 12, 9 | 5, 5 | 5, 5 |
| Qwen3.5 2B | 14, 11 | 25, 22 | 15, 12 | 22, 20 |

The same build and settings gave 2B 16 right changes in the baseline above and 11 here, so
differences of a few are noise. 0.6B gained nothing on the held-out set, and more of its
failures there are a wrong change where there was none (2 before, 8 after): a forced call
makes it write something.

The sets that change no file, one run each, passed of 128 before and after: 0.6B 120 and
122, 2B 124 and 122 (Llama was not run on them). No edit call was started and no claim of a
change was flagged in any of their cases, so the differences are sampling and live web
results.

What still destroys or misses content, seen on `files.json` and not fixed here: the model
copies the line numbers or their padding from `read_file` into `old` (the edit fails, or
writes them into the file); it writes a fragment as `new` for a longer `old`; it sends a
whole file through `write_file` with parts left out; it repeats an existing line inside an
addition; and a rename stops after one file while the answer says both.

Not built yet, in the order they would pay off:

1. **A smaller, faster key/value cache.** The GPU error above was the cache running out
   of memory: f32 keys and values (229 KB a token for qwen3-0.6b) doubled from 8,192 to
   16,384 tokens while the old cache was still held. The cache now grows by a quarter,
   and a session's context is capped at what its stages hold (`context_room`: memory
   left after the weights, over the cache a token takes, 2.25 times for growing; at least
   8,192 tokens, where qwen3-0.6b ran on this M2), so the
   agent trims and summarizes before the GPU runs out. Storing the cache as f16 would
   halve it, and an attention kernel that shares each key and value read across query
   rows would end the slowdown on long prompts (9 s a 256-token chunk at 8k tokens,
   from re-reading the whole cache per row and head).
2. **Grammar-constrained tool arguments.** The decision step holds one token to a range;
   holding a whole JSON object to a schema needs a token mask per step sent to the last
   stage, a wire change.
3. **Deterministic replay through the loop.** The log records every answer and result;
   feeding them back instead of calling the model and tools would turn any run into a
   test.
4. **A mid-turn fallback.** The model server is used when no mesh model runs; a mesh
   model that cannot be restarted mid-turn still ends the turn.
5. **A folder index** for ranked search, and embedding recall.

## 3. Data

No database: one JSONL run log per conversation beside the conversation file, appended
as events happen and synced at the end of a turn, a torn last line skipped on read; large
outputs as files beside it; reminders in `<home>/reminders.json`; MCP servers in
`<home>/mcp.json`; the model server in `<home>/model-server.json`; skills in
`<home>/skills/`. All of it stays on the device that runs the agent.

```rust
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunEvent {
    Turn { at: u64, text: String },
    Route { at: u64, route: String },
    Model { at: u64, text: String, prompt_tokens: usize, cached_tokens: usize, generated: usize },
    Started { at: u64, call: String, name: String, arguments: Value, by_harness: bool },
    Finished { at: u64, call: String, ok: bool, text: String },
    Compacted { at: u64, messages: usize, summary: String },
    Ended { at: u64, reason: String },
}
```

## 4. Layout

The agent stays in `apps/bc-cli/src/agent` (moving it to a crate of its own would only
move files):

```
mod.rs     Agent, Brain, Chat, the loop, harness calls, run_call, fit and summarize, subtask
route.rs   fast paths and the decision step
log.rs     the run log
format.rs  the Hermes tool-call format and its parser
tools.rs   built-in tools, MCP routing, risk, find_tools
mcp.rs     the MCP client
http.rs    the model-server brain
mesh.rs    the Mesh brain, restarted when a pipeline fails
memory.rs  conversations, recall, notes, skills
remind.rs  reminders and the time parser
eval.rs    evals
```

## 5. Components

The design each part follows; section 2 says what of it is built.

### 5.1 Run loop: durable, resumable, replayable

- Every `RunEvent` is appended before its effect is visible: `Started` before a tool
  runs, `Model` before its calls are parsed. Resume reads the log, rebuilds the token
  ids, and continues from the last event. A `Started` without `Finished` runs again only
  if the tool is idempotent (read, search, fetch); otherwise the person is asked.
- Approval waits are already suspendable in memory; with the log they survive a restart:
  the pending call shows again when the conversation opens.
- Replay feeds recorded `Model` and `Finished` events instead of calling the model and
  tools, so any run becomes a deterministic test (`sidle agent replay`), and a recorded run
  with a new model or prompt becomes an eval (`sidle agent eval`): same tool results,
  compare the calls and the answer.

### 5.2 Router: the harness acts before the model

Today: keyword rules for the web and reminders. Next, a **decision step** that works with
any model because the output is constrained: before the free answer, the model fills

```json
{"action": "answer" | "web_search" | "read_files" | "run" | "recall" | "remind", "argument": "..."}
```

with decoding masked to that grammar, so even a 0.6B model can only produce a valid
choice. The harness then makes the call itself (as `harness_calls` does now) and the
model writes the answer from the results. It costs one short constrained generation per
message, on a prefix the stages already hold. The keyword rules stay as a fast path.

### 5.2.1 The small-model pipeline

A 0.6–2B model fails in ways a harness can prevent, so every message goes through the same
stages, whatever the tool (`apps/bc-cli/src/agent/`). Each stage follows a published result.

| Stage | Module | What it does | Why |
|---|---|---|---|
| 1. Understand | `route.rs`, `pick.rs` | Shortcuts first, when the message's own words say what to do: a reminder, a note asked for outright, the time somewhere and arithmetic (both when a message asks both, and arithmetic going on from the last result), the web, a named site, "yes, search it", past conversations, the folder. A word like "yesterday" counts as the past only next to a word for talking, and "what time is the meeting" is not the clock. A request to write from what the model knows (a poem, code, a translation) is told so outright. Otherwise every tool, MCP tools included, is ranked against the message by BM25 over its name, description and example phrasings, and the model picks one of the top 3 or "answer directly", with decoding held to the digit tokens. | Fewer tools shown, better choices: TinyAgent's ToolRAG (arXiv 2409.00608), "Less is More" (arXiv 2411.15399). A held choice is always valid. |
| 2. Act | `call.rs` | Arguments the message gives (search words, a site, a place, a sum) are filled in by code and the call runs as the harness's. Otherwise the harness writes the start of the call (`<tool_call>{"name": "…", "arguments": {`) and the model writes only the arguments. Every call, the model's own included, is checked against its tool's schema; a wrong one comes back naming the field. | Control flow in code, the model for judgment and wording: ReWOO (arXiv 2305.18323), LLMCompiler (arXiv 2312.04511), CAAF (arXiv 2604.17025). Constraining the format fixes form, not sense (arXiv 2609.23742), so the field-level error is what lets the model correct it. |
| 3. Evidence | `facts.rs`, `tools.rs`, `mod.rs` | Exact answers by code (`clock` from the timezone database, `calculate`). Pages come back as the 6 passages that match the question (BM25 over blocks), not their first 4,000 characters. A CSV or TSV file comes with its lowest, highest, average and total per number column, worked out by code. The question is recited after the results, the model's own lookups included, with the kind of answer it wants ("it asks who: give the name"); a question back about something the person said earlier gets that line recited. At most 3 searches a turn, and none sharing most of its words with an earlier one. | Shorter, relevant context; recitation keeps attention on the goal (Manus, "Context engineering for AI agents"). |
| 4. Verify | `check.rs`, `route::grounds` | A call the message gives no grounds for (a reminder or a note nobody asked for, the clock for a leap year, the web for a haiku or, over past conversations and the folder, at all) is never run or shown; an answer of only those is written again, once told why. Before the person sees an answer, code checks it against this turn's results from the run log: denying tools it has, promising a lookup without making it, claiming a search, a read or a change that did not happen, numbers that appear in no result, saying nothing was found when something was, repeating the last answer, an empty answer. In auto mode an answer that says it does not know, before any search, is a reason to look too. A denied, promised or (in auto mode) unknown lookup is made by the harness; otherwise the model hears the exact problem and answers again, up to twice. Still wrong, the answer is kept with a line saying what is unconfirmed. | Deterministic checks against tool receipts (arXiv 2603.10060), not the model judging itself. A retry with a typed reason (Reflexion, with a concrete signal). |
| 5. Escalate | `Agent::fallback` | When the answer still fails and a model server is set while a Mesh model answers, the server's model writes the answer from the conversation. | A cascade: small first, big only when needed (FrugalGPT, arXiv 2305.05176). |

**Loops and made-up facts** (2026-12-23, from run logs of real use). Four causes, each with
its own fix in code:

- *A rejected draft stayed in what the model reads*, to save sending the prompt again. It
  then copied the draft: one answer came back word for word nine times over three messages.
  `take_back` removes the draft, and earlier answers that say nearly the same, before the
  next try. A Qwen3.5 model has a running state that cannot go back, so there a retry sends
  the whole prompt again.
- *Nothing watched an answer while it was written*: "write me 100 words" ran to the
  2,048-token limit on one paragraph. `loops.rs` stops it once most of the last 48 words
  (240 in code) are 8-word runs written three times before, and keeps the first time round.
- *A repeated call ended the turn with an error and no answer.* It is now taken back, and
  the next answer may only use words. The same happens at the step and token limits, and
  after two steps whose results were all seen before.
- *The model answered with nothing to go on.* Asked "which port does the server use?" in a
  folder with subfolders it said 8080 without opening a file. Files are now found by the
  message's words. A person no single line of the results names is said to be missing, and an
  answer that describes them anyway is replaced by saying nothing was found: on a page about
  an Arvin and one about a Tolbeck, the model made "Arvin Tolbeck" an astronaut.

**Several people with one name** (2026-12-24, from a real answer that made one person of a
copywriter in Canada and a security intern in India). `people.rs` sorts the results first:
pages about one person share words, pages about two share next to none, and two profiles on
one site are always two people. `Agent::apart` then has each person described from their own
pages, one short completion each, and code puts the list together; when most pages are about
one person, the rest are listed as maybe someone else. Namesakes whose pages share general
words (two software engineers) are not told apart, and are answered as before.
`docs/agent-evals/names.json` checks it live.

`sidle agent eval` measures it: about 50 cases (`docs/agent-evals/cases.json`) across chat,
follow-ups (`before`), facts, the web, a named site, the folder, past conversations,
reminders and notes, with `expect_not` for refusals and `max_calls` for loops; `loops.json` holds the cases above, and `--answers` prints every answer, since a made-up fact passes a word check. Each failure
is sorted by kind (format, loop, refusal, ungrounded, wrong tool, wrong answer), and the run
reports how many answers a check sent back and that then passed.

### 5.3 Model gateway

- `Brain` stays the interface. Add an OpenAI-compatible HTTP brain (Ollama, LM Studio,
  llama.cpp server, vLLM, or a hosted API with its key in the OS keychain through
  `bc-secrets`, never in a prompt or log).
- Fallback: an ordered list of brains; a brain that fails or answers slower than its
  measured speed by a margin is skipped for a minute (circuit breaker), and the turn
  continues from the run log on the next one. Mesh first, since it keeps data on the
  person's devices.
- Constrained decoding in `bc-infer`: compile a JSON schema (the tool's parameters) to a
  token mask per step; used for tool-call arguments and the decision step. Speculative
  decoding still works: the target's mask filters the draft's guesses.
- Budgets: `Policy.max_generated` per turn, counted from `Stats`.

#### 5.3.1 A model server's context

Assuming a size is not safe. Ollama on a computer without a big GPU runs 4,096 tokens and,
through `/v1/completions`, cuts a longer prompt from the start (the instructions go first)
and answers 200. So before each turn `agent/window.rs` asks the server:

| Server | Asked | Size used |
|---|---|---|
| Ollama | `/api/show`, `/api/ps` | The person's setting; else the model's `num_ctx`; else what it is loaded with, at least 8,192. Never more than the model's `context_length`. Sent as `num_ctx` |
| llama.cpp | `/props` | `n_ctx` of a slot, or the person's setting if smaller |
| vLLM, some gateways | `/v1/models` | `max_model_len` (or `context_length`), or the setting if smaller |
| Anything else | | The setting, else 8,192 |

Ollama gets its prompts at `/api/generate` (not `raw`), which `/v1/completions` is itself a
wrapper of, so the model is fed the same text; only this route takes `num_ctx` and
`truncate: false`, which turns the silent cut into an error.

The agent counts 3 bytes a token, and dense text (numbers, code) has fewer. Ollama,
llama.cpp and vLLM refuse what does not fit, so on those nothing is cut until the prompt
passes 4 bytes a token (what plain text comes to), or the server's own count where it has
given one (a prompt that cannot be cut further is still sent up to 5, and the server
judges); any other server is held to 3, or fewer once it counts more tokens. A refused
prompt (`window::overflow` reads each server's wording) lowers the count or the size, `fit`
trims, and the step runs again, up to 3 times a turn. Ollama can answer a prompt with the
refusal of the one before it; a refusal counting more tokens than the bytes sent is retried
as any server failure. An Ollama that did not say what it holds is asked again before the
request.

Thinking models think at `/api/generate` as they did at `/v1/completions`, and the thought is
thrown away the same. The tokens written are counted from the answer, as before. Turning
thought off (`think: false`) would change answers and is not done.

When this
turn's newest result alone is too much, its middle is cut out. A summary that comes back
empty (a thinking model can spend it all on thought) is replaced by the person's messages,
each cut to 200 characters.

Measured with `sidle agent eval docs/agent-evals/long-context.json` (long chats, long
messages and number tables, each asking for a fact from the start; 6 cases), on a 4-core
cloud Linux machine without a GPU, Ollama 0.40.26 and llama.cpp b13880, three runs each,
`--context` left at its default (before: `main` with retries, which assumed 8,192).
Right answers / wrong answers / turns that ended in an error, of 18:

| Server and model | Before | After |
|---|---|---|
| Ollama, qwen3:0.6b | 8 / 10 / 0 | 11 / 4 / 3 |
| Ollama, llama3.2:1b | 1 / 17 / 0 | 11 / 7 / 0 |
| llama.cpp at 8,192, qwen3-0.6b | 6 / 0 / 12 | 4 / 10 / 4 |
| llama.cpp at 4,096, qwen3-0.6b | 0 / 0 / 18 | 0 / 4 / 14 |

- Before, every Ollama answer came back with HTTP 200, so each wrong one was silent.
- Of the 21 errors left, 19 are turns whose new message, with the instructions, is more than
  the server holds (a table of 7,000 to 8,000 characters is about a token a character; a
  13,000 character message at 4,096): a message is never cut. The other 2 are a small model
  writing about 10 KB in one turn at 4,096, which is not cut either.
- The wrong answers left are mostly a fact the model's summary dropped.
- llama.cpp at 8,192 gave two fewer right answers: the same cases now mostly finish, and
  the summary loses the fact.

Short conversations (`heldout.json`, nothing to trim): Ollama 97 of 100 before and 91 of 100
after (5 runs), llama.cpp 40 of 40 and 39 of 40 (2 runs). The same agent prompt sent to
`/v1/completions` and `/api/generate` with 8 seeds gave the same prompt token count and the
same text every time, so the Ollama difference is taken to be sampling noise.

### 5.4 Tool registry and middleware

Every call goes through one pipeline, in order: parse, validate against the schema
(repair message back to the model on failure), repeat guard, risk and approval, rate
limit, run with a timeout, clip, offload above 8 KB to an artifact, record. Native tools
and MCP tools share it.

- **MCP client**: stdio servers started by the app (configured on the Agent page), and
  Streamable HTTP servers. Tools are named `server__tool`; their risk is Run unless the
  person marks a server read-only. With more than 30 tools, the prompt lists only a
  `find_tools(query)` tool (BM25 over names and descriptions) and loads schemas on
  demand, so the prompt stays small and cached.
- **Sub-agents**: a `task(goal, tools)` tool runs a child `Agent` with its own context, a
  subset of tools and a share of the budget; only its final answer returns to the parent.
- **Search** (`agent/web.rs`): Parallel's keyless MCP server, then Exa's, then Bing's news
  feed; each result with its date and the one passage about the query. On 20 questions
  with known answers (2026-12-23) the results held the answer 20 times with Parallel, 18
  with Exa (which limited the rate) and 5 with Bing's web feed, used until then: it now
  answers programs with unrelated pages. Free limits are unpublished.
- **Browser** (`bc-desktop/src/reader.rs`): `fetch_url` downloads a page first, and opens
  it in a hidden web view (WebKit or WebView2, a private session, never the person's own
  browser profile) when it comes back nearly empty or refused. On 30 pages with one known
  fact each, the fact was in the text of 21 pages before and 30 after; the 8 passages the
  model is given (6 before) held it for 16 before and 27 after. Without the app (`sidle agent
  eval`) and on macOS before 14, pages are only downloaded.

### 5.5 Context manager

- Layout for reuse: system prompt and tool list first and stable for a conversation,
  then turns, append-only (as now). Anything that changes per message (time, related
  lines, context use) goes at the end of the user turn, never into the prefix.
- Offload: a tool result over 8 KB is saved as an artifact under
  `<home>/runs/<conversation>/` and the model gets its head and tail plus
  `read_artifact(id, offset)`.
- Compaction: near the limit, old turns are summarized by the model into one
  `Compacted` event, and the ids are re-rendered once (one full prefill), instead of
  refusing with "start a new one".

### 5.6 Memory

- Episodic: conversations and run logs, BM25 recall when a message refers to the past
  (built). Memory sent with every message was dropped: qwen3-0.6b repeated it back in
  place of an answer. Add recency weighting to recall.
- Semantic: index the chosen folder's files with BM25 at conversation start (code
  chunked by blank lines and definitions), so `search` ranks instead of greps. Embedding
  search waits for a small embedding model on the mesh.
- Procedural: skills in `<home>/skills/<name>/SKILL.md` (instructions plus scripts),
  listed by name and one line in the prompt, loaded in full with `use_skill(name)`.

## 6. Threat model

| Threat | Path | Mitigation |
|---|---|---|
| Prompt injection from a page or file | Fetched text tells the model to run, write or send something | Anything but reading asks the person (Allow / Always / Deny); results stay in `<tool_response>` turns; harness-side calls come only from the person's own words, never from tool output |
| SSRF into the home network | `fetch_url("https://192.168.1.1/…")` from injected text | Literal addresses checked before the request; names resolved only to public addresses (`PublicOnly`, so no gap between check and connect); every redirect checked again; https only (built, Phase 0). A page open in the web view has only `public_proxy` to go out through, which resolves and checks names the same way; WebKit skips any proxy for this computer's own addresses, so on a Mac a content rule also blocks addresses given as numbers, `localhost` and `.local` (`RULES`) |
| Data leaving through search | Injected text makes the model search with private file contents | `web_search` is Net risk when the model calls it, so it asks; the harness's own searches use only the person's message |
| Sandbox escape | `run` with a hostile command | Seatbelt or AppContainer per job, workspace deleted after, the real folder never mounted (built) |
| Folder escape | `..`, absolute paths, symlinks | `Tools::resolve` canonicalizes and refuses (built, tested) |
| Token and step exhaustion | A model looping or writing forever | Step limit, repeat guard (built), per-turn token budget (Phase 1) |
| Prompt exposure on the mesh | Activations reveal the prompt to every stage | Mesh only on paired devices, guests only when the owner allows (built) |
| Secrets in context | API keys for hosted brains or MCP servers | Kept in the OS keychain, passed at the tool or HTTP boundary, never rendered into prompts or run logs (Phase 2) |
| Malicious MCP server | A server's tool descriptions inject instructions | Servers are added by the person only; their tools are Run risk by default; descriptions are clipped |

## 7. Phases

| Phase | Scope | Status |
|---|---|---|
| 0 | Public-pages-only `fetch_url` and `web_search`; reminders; context use | Built |
| 1 | Run log, cut-off turns, turn budget, the constrained decision step | Built; measured on qwen3-0.6b (20 of 20 with the shortcuts; the decision step off by default) |
| 2 | Artifacts and compaction, the model-server brain, MCP with `find_tools` | Built; fallback only when no mesh model runs |
| 3 | Sub-agents, skills, evals | Built; replay, a folder index and script-rendered pages remain |

Each part has tests with the scripted brain (and a stand-in model server and MCP
server), and the eval set has run on real qwen3-0.6b weights (section 2); qwen3-8b is
next.

## Not doing

- **Multi-tenant RBAC, ABAC, OAuth for the harness, per-tenant budgets**: one person's
  devices; pairing and the cloud's account checks already decide who may use what.
- **Postgres, Redis, S3, Kubernetes, Helm**: conversations and run logs are files on the
  device that runs them, by the owner's zero-data decision; there is no server to scale.
- **Firecracker or gVisor**: the job sandbox (Seatbelt, AppContainer) already isolates
  `run`, on Mac and Windows where those do not exist.
- **Tamper-evident (hash-chained) audit logs for compliance**: the run log is for resume,
  replay and evals; no compliance regime applies. Adding a hash chain later is cheap.
- **TypeScript and Python SDKs, YAML workflows**: the OpenAI-compatible endpoint is the
  integration surface; agent tools such as opencode and Aider already speak it.
- **Anti-bot and proxy management for browsing**: the agent never tries to pass bot
  checks (the reason `web_search` asks services meant for programs and not DuckDuckGo's
  page). The page reader is the system's own web engine and does not disguise itself; a
  page that answers it with a check is reported as refused.
