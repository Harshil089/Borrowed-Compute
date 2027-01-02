//! The agent: a model on the mesh that works through a task with tools, step by step,
//! and remembers past conversations.
//!
//! Each step, the model writes an answer; if it calls tools, they run (after the person
//! allows the ones that change something, see [`tools::Risk`]) and their results go back
//! for the next step, until it answers without a call. A conversation is kept as the
//! token ids already fed, and its stream keeps them on the stages ([`Cached`]), so a step
//! sends only the tool results and the start of the next answer, not the history again.
//! Calls in one answer run at the same time.

pub mod call;
pub mod check;
pub mod edits;
pub mod eval;
pub mod facts;
pub mod format;
#[cfg(feature = "harbor-tools")]
pub mod harbor;
pub mod http;
pub mod log;
pub mod loops;
pub mod mcp;
pub mod memory;
pub mod mesh;
pub mod people;
pub mod pick;
pub mod remind;
pub mod route;
pub mod tools;
pub mod web;
pub mod window;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Result};
use bc_infer::Tokenizer;
use bc_mesh::llm::{Cached, Llm, Stats};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use format::{head_tail, parse, system_prompt, Turns};
use log::RunEvent;
use route::Route;
use memory::{Conversation, Memory, Message};
use tools::{Risk, Tools};

/// Steps one message may take before the agent stops and says so.
pub const MAX_STEPS: usize = 25;
/// Most tokens the model writes in one step.
const STEP_TOKENS: usize = 2048;
/// Most tokens the model writes in one turn, all steps together: a runaway model stops
/// here instead of filling the context.
const TURN_TOKENS: usize = 16_384;
/// What a summary to make room is written from, and its length.
const SUMMARY_SOURCE_CHARS: usize = 24_000;
const SUMMARY_TOKENS: usize = 512;
/// How much of each message stands in for a summary the model did not give.
const SAID_CHARS: usize = 200;
/// Room kept for the next answer when the conversation nears the model's context.
const ANSWER_ROOM: usize = 1024;
/// Times in one turn a prompt the server refused as too long is cut down and sent again.
const MAX_OVERFLOWS: usize = 3;
/// A tool result is not cut below this many characters to make room.
const LEAST_RESULT_CHARS: usize = 1000;

/// How often an answer being waited for looks for Stop.
const STOP_CHECK: std::time::Duration = std::time::Duration::from_millis(100);

/// Room kept for the answer: [`ANSWER_ROOM`], or a quarter of a small context (the
/// devices may hold only a few thousand tokens when memory is short).
fn answer_room(context: usize) -> usize {
    ANSWER_ROOM.min(context / 4)
}

/// Takes the start of an answer off the end of `ids`: a turn that failed, or was stopped
/// before the model wrote, left it open, and what comes next is not part of that answer.
fn drop_open_answer(ids: &mut Vec<u32>, turns: &Turns<'_>) {
    let open = turns.tokenizer.encode_segment(&turns.answer());
    if ids.ends_with(&open) {
        ids.truncate(ids.len() - open.len());
    }
}

/// What a conversation is cut to: what the model might hold, until it has refused a prompt.
fn holds(brain: &dyn Brain, refused: bool) -> usize {
    if refused {
        brain.context()
    } else {
        brain.likely_context()
    }
}

/// [`Brain::prepare`], given up on once `stop` is set.
async fn prepare(brain: &dyn Brain, stop: &AtomicBool) {
    let mut done = brain.prepare();
    while !stop.load(Ordering::Relaxed) && tokio::time::timeout(STOP_CHECK, &mut done).await.is_err() {}
}

/// A model the agent thinks with: the mesh's [`Llm`], or a scripted one in tests.
pub trait Brain: Send + Sync {
    fn tokenizer(&self) -> &Tokenizer;
    fn context(&self) -> usize;
    /// What likely fits, where [`context`](Brain::context) is a safe estimate: a model
    /// server counts in tokens of its own. Nothing is cut below this until it refuses.
    fn likely_context(&self) -> usize {
        self.context()
    }
    /// The most the model might hold: a prompt that cannot be cut further is still sent
    /// up to this, and the server says if it is too long.
    fn hard_context(&self) -> usize {
        self.context()
    }
    /// Called before a turn: a model server is asked how much it holds now.
    fn prepare<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    /// Writes the next answer. With `calls` off it may not call a tool: words only.
    fn complete<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], max: usize, calls: bool, on_text: &'a mut (dyn FnMut(&str) + Send)) -> BoxFuture<'a, Result<(Vec<u32>, Stats)>>;
    /// The one token the model writes next, held to ids in `[range[0], range[1])`.
    fn choose<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], range: [u32; 2]) -> BoxFuture<'a, Result<u32>>;
    /// After `complete` fails: gets the model ready to be asked the same again, and says
    /// whether it is worth asking.
    fn recover<'a>(&'a self, _error: &'a anyhow::Error) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async { Ok(false) })
    }
}

/// [`Brain::recover`], given up on once `stopped`. When the model cannot be got back, the
/// error says both what failed and why.
async fn recovered(brain: &dyn Brain, error: anyhow::Error, stopped: &(dyn Fn() -> bool + Send + Sync)) -> Result<()> {
    let done = {
        let recovery = async {
            match brain.recover(&error).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(None),
                Err(why) => Err(Some(why)),
            }
        };
        tokio::pin!(recovery);
        loop {
            if stopped() {
                return Ok(());
            }
            tokio::select! {
                done = &mut recovery => break done,
                _ = tokio::time::sleep(STOP_CHECK) => {}
            }
        }
    };
    match done {
        Ok(()) => Ok(()),
        Err(None) => Err(error),
        Err(Some(why)) => Err(anyhow::anyhow!("{error:#}. It could not be recovered: {why:#}")),
    }
}

impl Brain for Llm {
    fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }

    fn context(&self) -> usize {
        self.cfg.context
    }

    fn complete<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], max: usize, calls: bool, on_text: &'a mut (dyn FnMut(&str) + Send)) -> BoxFuture<'a, Result<(Vec<u32>, Stats)>> {
        // Sampled as Qwen advises for chat without thinking: greedy decoding lets a small
        // model repeat its last answer word for word. It costs speculative decoding, which
        // checks guesses only against greedy picks.
        // Qwen's vocabularies put `<tool_call>` after every token an answer needs, so words
        // only is the range before it. Elsewhere a call is still possible, and dropped.
        let allow = self.tokenizer.token_id("<tool_call>").filter(|&id| !calls && self.tokenizer.stops().iter().all(|&s| s < id)).map(|id| [0, id]);
        Box::pin(self.generate_cached(cache, ids, max, bc_infer::Sampling { seed: rand::random(), allow, ..ANSWER_SAMPLING }, on_text))
    }

    fn choose<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], range: [u32; 2]) -> BoxFuture<'a, Result<u32>> {
        Box::pin(async move {
            let sampling = bc_infer::Sampling { allow: Some(range), ..Default::default() };
            let (out, _) = self.generate_cached(cache, ids, 1, sampling, |_| {}).await?;
            out.first().copied().ok_or_else(|| anyhow::anyhow!("the model wrote nothing"))
        })
    }
}

const ANSWER_SAMPLING: bc_infer::Sampling = bc_infer::Sampling { temperature: 0.7, top_p: 0.8, seed: 0, allow: None };

/// The pages to open from `web_search`'s results: the top news and the top web result
/// first, then alternating, one per site. A vague question ("the latest colima") then
/// gets pages on its different meanings (a gas pipeline in the news, the container tool
/// on the web) rather than two copies of one story.
fn pages_to_open(results: &str, max: usize) -> Vec<String> {
    let sections: Vec<Vec<&str>> = results.split("\n\n").map(|s| s.lines().map(str::trim).filter(|l| l.starts_with("https://")).collect()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut hosts = HashSet::new();
    for i in 0..sections.iter().map(Vec::len).max().unwrap_or(0) {
        for url in sections.iter().filter_map(|s| s.get(i)) {
            let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()));
            if out.len() < max && host.is_some_and(|h| hosts.insert(h)) {
                out.push(url.to_string());
            }
        }
    }
    out
}

/// The conversation a set of tools works for: the one whose run log records its calls.
fn chat_id_of(tools: &Tools) -> String {
    tools.conversation.clone()
}

/// Words of a message that look like file paths: `notes.txt`, `src/main.rs`.
fn named_paths(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | ',' | '?' | '!' | '(' | ')' | ':' | ';')).trim_end_matches('.'))
        .filter(|w| w.contains('.') || w.contains('/'))
}

/// The question again after results, with the kind of answer it wants, so a small
/// model's attention is on it when it starts to answer (Manus's "recitation").
fn recitation(question: &str) -> String {
    format!(
        "\n\n(Answer the person's question from these results: \"{}\". Say what they show; where they do not answer it, say so.{})",
        format::clip(question.trim(), 300),
        route::answer_shape(question)
    )
}

/// The names in the question that none of the results mentions, said to the model: a small
/// one otherwise describes them from nothing, or gives the facts of whoever was found.
fn not_found(question: &str, results: &str) -> String {
    let missing: Vec<String> = route::missing(question, results).into_iter().map(|n| format!("\"{n}\"")).collect();
    if missing.is_empty() {
        return String::new();
    }
    format!("\n(The search did not find {}: no result mentions it.)", missing.join(" or "))
}

type Recite<'a> = &'a (dyn Fn(&str) -> String + Sync);

/// Files the harness reads for a question about the folder.
const FILES_READ: usize = 4;

/// Pages the harness opens from its own search, so the model reads articles, not only
/// their snippets.
const PREFETCH_PAGES: usize = 2;
const SMALL_CONTEXT: usize = 8192;
/// For each of several people with one name: how much of an opened page is read, and the
/// longest description.
const PERSON_PAGE_CHARS: usize = 1500;
const PERSON_TOKENS: usize = 300;

fn call_key(c: &format::Call) -> String {
    if c.name == "web_search" {
        let mut words = memory::words(c.arguments.get("query").and_then(Value::as_str).unwrap_or(""));
        words.sort();
        words.dedup();
        return format!("web_search {}", words.join(" "));
    }
    format!("{} {}", c.name, c.arguments)
}

/// Answers a turn may write again after a check (`check`) found a problem.
const MAX_CHECKS: usize = 2;

/// Searches a turn may make, the harness's included: a small model that finds nothing
/// otherwise searches again and again with the same words reshuffled.
const MAX_SEARCHES: usize = 3;

/// Whether a search (its `call_key`) adds nothing: the turn's searches are used up, or
/// an earlier one had nearly the same words (most of them shared, or one inside the other).
fn search_again(made: &HashSet<String>, key: &str) -> bool {
    let Some(q) = key.strip_prefix("web_search ") else { return false };
    let new: HashSet<&str> = q.split(' ').filter(|w| !w.is_empty()).collect();
    let earlier: Vec<HashSet<&str>> = made.iter().filter_map(|k| k.strip_prefix("web_search ")).map(|q| q.split(' ').filter(|w| !w.is_empty()).collect()).collect();
    earlier.len() >= MAX_SEARCHES
        || earlier.iter().any(|e| {
            let shared = e.intersection(&new).count();
            shared * 5 >= e.union(&new).count() * 3 || e.is_subset(&new) || new.is_subset(e)
        })
}

/// What the model hears when more calls would bring nothing new.
const WORDS_ONLY: &str = "No more calls: everything they can give is above. Answer the person now, in words, from what is above. Say plainly what it does not show, and make nothing up.";

/// The answer when the model still writes none.
const NO_ANSWER: &str = "I could not put an answer together from what I found. The calls above show what I looked at; try asking about one part of it.";

/// What the person decided about a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    /// Allow this tool for the rest of the conversation.
    AllowAlways,
    Deny,
}

/// A call waiting for the person.
#[derive(Debug, Clone, Serialize)]
pub struct Approval {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    pub risk: Risk,
}

pub type Approver = Arc<dyn Fn(Approval) -> BoxFuture<'static, Decision> + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct CallView {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    /// Why the call could not be read.
    pub error: Option<String>,
}

/// What happens during a turn, for a window to show as it goes.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The model's text as it writes it, tool calls and all.
    Text { text: String },
    /// One step's answer, read.
    Reply { text: String, thought: String, calls: Vec<CallView> },
    Approve(Approval),
    Result { id: String, name: String, ok: bool, text: String },
    Done { steps: usize, prompt_tokens: usize, cached_tokens: usize, generated: usize, tokens_per_s: f64, context_used: usize, context: usize },
    Error { message: String },
    /// The answer just written failed a check and is being written again; drop its text.
    Retry { reason: String },
}

pub type Events = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Settings {
    /// Let the model reason before it answers: better plans, more tokens a step.
    #[serde(default)]
    pub think: bool,
    /// Which calls run without asking.
    #[serde(default)]
    pub mode: Mode,
    /// Run the decision step for messages no shortcut routes. Off by default: on real
    /// qwen3-0.6b weights it added time and no passes (`docs/harness.md`); `sidle agent eval
    /// --decision` measures it again for other models.
    #[serde(default)]
    pub decision: bool,
}

/// How calls are approved, as in Claude Code's modes. Reading never asks in any of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Every change, command and web read asks.
    #[default]
    Ask,
    /// File edits and notes run; commands and web reads ask.
    Edits,
    /// Everything runs without asking.
    Auto,
    /// Looks around and reads the web, changes nothing, and answers with a plan.
    Plan,
}

impl Mode {
    /// Whether a call of this risk runs without asking (`Some(true)`), asks (`None`), or
    /// is refused (`Some(false)`).
    fn allows(self, risk: Risk) -> Option<bool> {
        match (self, risk) {
            (_, Risk::Read) | (Mode::Auto, _) | (Mode::Edits, Risk::Write) | (Mode::Plan, Risk::Net) => Some(true),
            (Mode::Plan, _) => Some(false),
            _ => None,
        }
    }
}

/// One open conversation: what it says, and what the model has been fed of it.
pub struct Chat {
    pub conv: Conversation,
    ids: Vec<u32>,
    cache: Cached,
    allowed: Arc<Mutex<HashSet<String>>>,
    /// The decision step's own stream, so it never disturbs the conversation's.
    route_cache: Cached,
    /// The model `ids` were made for: its tokenizer's address, which changes when another
    /// model (or the same one again) starts on the Mesh page.
    brain: usize,
}

impl Chat {
    pub fn new(conv: Conversation) -> Self {
        Chat { conv, ids: Vec::new(), cache: Cached::default(), allowed: Arc::default(), route_cache: Cached::default(), brain: 0 }
    }

    /// Changes the folder its tools work in; the prompt names the folder, so it is laid
    /// out again on the next message.
    pub fn set_folder(&mut self, folder: Option<String>) {
        self.conv.folder = folder;
        self.ids.clear();
    }
}

pub struct Agent {
    pub brain: Arc<dyn Brain>,
    /// A bigger model to ask when `brain`'s answer still fails its checks (a cascade, as in
    /// FrugalGPT: the small model first, the big one only when needed). The desktop app
    /// sets the model server here while a Mesh model runs.
    pub fallback: Option<Arc<dyn Brain>>,
    pub tools: Tools,
    pub memory: Memory,
    pub events: Events,
    pub approve: Approver,
}

const BASE_PROMPT: &str = "You are the assistant in Sidle, running on the person's own devices.\n\
- When a tool can answer or do what the person asks, call it at once. Do not describe what you could do, and do not ask which details they want when a sensible choice exists.\n\
- You can search the web and read pages with your tools: never say you cannot browse or access the web. When you say you will look something up, call the tool in that same answer.\n\
- For the time anywhere call clock, and for arithmetic call calculate: never guess either.\n\
- For anything current or that you do not know (news, results, prices, weather, docs), call web_search, then fetch_url on the best result when the snippets are not enough. When search results are already there, answer from them and say where the answer came from. When they do not answer the question, say so; never make up facts. When a short or vague question matches different things (a place, a product, a project of the same name), cover each briefly and ask which one they mean.\n\
- A message about the date or time ends with the local time it was sent; use it.\n\
- When the person tells you something to keep (a fact, a preference, a plan) or asks you to remember it, call remember.\n\
- Call recall only when the person asks about something from another conversation. Never bring up past conversations on your own, and answer greetings and small talk directly.\n\
- Never claim to have done something you did not do with a tool. To remind the person of something later, call remind; say the time its result gives.\n\
- In a project: look with the tools before you change anything, make exact edits, and check your work by running it when you can. When done, say briefly what you did.\n\
- Ask only when you cannot go on without an answer.";

impl Agent {
    fn system(&self) -> String {
        let mut base = BASE_PROMPT.to_string();
        if let Some(root) = &self.tools.root {
            // The top of the folder comes with the prompt, so "what is in this" needs no
            // tool call and the model knows from the start which files it can open.
            let top = self.tools.list_dir(".").unwrap_or_default();
            base.push_str(&format!(
                "\n\nThe person chose the project folder {}: \"this\", \"here\" and \"the project\" mean it, and file paths are relative to it. Its top level:\n{top}",
                root.display()
            ));
        }
        let skills = self.memory.skills();
        if !skills.is_empty() {
            let list: String = skills.iter().map(|(n, d)| format!("\n- {n}: {d}")).collect();
            base.push_str(&format!("\n\nThe person's skills, instructions for tasks of theirs; load one with use_skill before such a task:{list}"));
        }
        let notes = self.memory.notes_for_prompt();
        if !notes.is_empty() {
            base.push_str(&format!("\n\nNotes the person asked you to keep:\n{notes}"));
        }
        system_prompt(&base, &self.tools.specs())
    }

    /// The tokens of a conversation as the model reads it, from its messages.
    fn render(&self, chat: &Chat, turns: &Turns) -> Vec<u32> {
        self.render_messages(chat.conv.messages.iter(), turns)
    }

    fn render_messages<'a>(&self, messages: impl Iterator<Item = &'a Message>, turns: &Turns) -> Vec<u32> {
        let tk = turns.tokenizer;
        let mut ids = tk.encode(&turns.open(&self.system()));
        let mut results: Vec<(String, String)> = Vec::new();
        for m in messages {
            if m.role == "tool" {
                results.push((m.name.clone().unwrap_or_default(), m.content.clone()));
                continue;
            }
            if !results.is_empty() {
                ids.extend(tk.encode_segment(&turns.results(&std::mem::take(&mut results))));
            }
            match m.role.as_str() {
                "user" => {
                    drop_open_answer(&mut ids, turns);
                    ids.extend(tk.encode_segment(&turns.user(&m.content)));
                }
                _ => ids.extend(tk.encode_segment(&format!("{}{}", m.content, turns.close()))),
            }
        }
        if !results.is_empty() {
            ids.extend(tk.encode_segment(&turns.results(&results)));
        }
        ids
    }

    /// Answers `text` in `chat`, step by step, until the model answers without calling a
    /// tool, `stop` is set, or [`MAX_STEPS`] pass. The conversation is saved after each step.
    pub async fn turn(&self, chat: &mut Chat, text: &str, settings: Settings, stop: Arc<AtomicBool>) -> Result<()> {
        let result = self.steps(chat, text, settings, stop).await;
        let reason = match &result {
            Ok(reason) => reason.clone(),
            Err(e) => {
                // The stages' state is unknown after a failure, and the answer it was writing
                // is still open in `ids`: lay the conversation out again next time.
                chat.cache.reset();
                chat.ids.clear();
                (self.events)(Event::Error { message: format!("{e:#}") });
                format!("error: {e:#}")
            }
        };
        self.memory.run_log(&chat.conv.id).append(&RunEvent::Ended { at: memory::now(), reason });
        let _ = self.memory.save(&chat.conv);
        result.map(|_| ())
    }

    /// Gives why the turn ended.
    async fn steps(&self, chat: &mut Chat, text: &str, settings: Settings, stop: Arc<AtomicBool>) -> Result<String> {
        let brain = self.brain.clone();
        prepare(brain.as_ref(), &stop).await;
        let tk = brain.tokenizer();
        let turns = Turns { tokenizer: tk, think: settings.think };
        // Another model's token ids mean nothing to this one, and its stages are gone.
        let brain_id = tk as *const Tokenizer as usize;
        if chat.brain != brain_id {
            chat.brain = brain_id;
            chat.ids.clear();
            chat.cache = Cached::default();
            chat.route_cache = Cached::default();
        }
        if chat.ids.is_empty() {
            chat.ids = self.render(chat, &turns);
        }
        if chat.conv.title.is_empty() {
            chat.conv.title = format::clip(text.lines().next().unwrap_or(text).trim(), 60);
        }
        let log = self.memory.run_log(&chat.conv.id);
        // A turn cut off by a crash or a quit: its unfinished calls may or may not have run.
        let cut: Vec<String> = log.interrupted().iter().map(|(name, args)| format!("{name} {args}")).collect();
        log.close_interrupted();
        if !cut.is_empty() {
            (self.events)(Event::Error { message: format!("The last answer was cut off while running {}; it may or may not have finished.", cut.join(", ")) });
        }
        log.append(&RunEvent::Turn { at: memory::now(), text: text.to_string() });
        chat.conv.messages.push(Message { role: "user".into(), content: text.to_string(), name: None });
        chat.conv.updated = memory::now();
        // The time goes to the model only when the message is about time: on every message
        // it made short ones ("hmmm") nearly the same as the last, and a small model then
        // repeated its last answer. Not saved, so a re-render (reopening, trimming) drops it.
        let mut read = if route::asks_time(text) { format!("{text}\n\n(Sent {})", chrono::Local::now().format("%A %Y-%m-%d %H:%M, local time")) } else { text.to_string() };
        // A question back about something the person said earlier in this conversation:
        // their line goes again with it, so a small model answers from it instead of
        // repeating its last reply (recitation, as for search results).
        let earlier: Vec<&str> = chat.conv.messages.iter().rev().skip(1).filter(|m| m.role == "user").map(|m| m.content.as_str()).collect();
        let asked_back = route::said_before(text, earlier.into_iter()).map(str::to_string);
        if let Some(line) = &asked_back {
            read.push_str(&format!("\n\n(Earlier in this conversation the person said: \"{}\")", format::clip(line.trim(), 300)));
        }
        // Writing from what it knows (a poem, code, a translation): said outright, since a
        // small model shown a list of tools otherwise reaches for one or describes them.
        if route::makes_text(&text.to_lowercase()) && !route::grounds("web_search", text) && !(self.tools.root.is_some() && route::refers_to_folder(text)) {
            read.push_str("\n\n(Write it in this answer from what you know; no tool is needed.)");
        }
        if settings.mode == Mode::Plan {
            read.push_str("\n\n(Plan mode: look with the reading tools and the web as needed, change nothing and run nothing, then answer with a short numbered plan of what you would do.)");
        }
        if !cut.is_empty() {
            read.push_str(&format!("\n\n(The app stopped during your last answer while running: {}. It may or may not have finished; check before doing it again.)", cut.join("; ")));
        }
        // Where this turn starts in `ids`, until a trim lays them out again.
        let mut turn_at = Some(chat.ids.len());
        drop_open_answer(&mut chat.ids, &turns);
        chat.ids.extend(tk.encode_segment(&turns.user(&read)));
        chat.cache.stop_with(stop.clone());
        chat.route_cache.stop_with(stop.clone());
        // Calls made this turn, so the same one is not run twice.
        let mut made: HashSet<String> = HashSet::new();
        // The harness looks things up itself when the person asks for something on the web,
        // so a model that would not call web_search still answers from real results.
        // Likewise a reminder asked for with a time: set, whatever the model would do.
        let has_web = self.tools.specs().iter().any(|t| t.name == "web_search");
        let has_harbor = self.tools.specs().iter().any(|t| t.name == "harbor");
        // What the model said and the person asked before this message, for "yes, do it".
        let before: Vec<&Message> = chat.conv.messages.iter().rev().skip(1).collect();
        let last_answer = before.iter().find(|m| m.role == "assistant").map(|m| format::parse(&m.content).text).unwrap_or_default();
        let last_ask = before.iter().find(|m| m.role == "user").map(|m| m.content.clone()).unwrap_or_default();
        let follow_up = has_web && !last_ask.is_empty() && route::accepts_search(text, &last_answer);
        // The question the harness's results answer: the earlier one when this message only
        // says yes to looking it up.
        let remember_ask = last_ask.clone();
        let searched = before.iter().take_while(|m| m.role != "user").any(|m| m.name.as_deref() == Some("web_search"));
        let again = if has_web && !follow_up { route::search_again(text, &before.iter().filter(|m| m.role == "user").map(|m| m.content.as_str()).collect::<Vec<_>>(), searched) } else { None };
        let search_asked = again.is_some();
        let question = if follow_up { last_ask } else { again.unwrap_or_else(|| text.to_string()) };
        // The last exact result, for arithmetic that goes on from it ("and times 3?").
        let last_sum = chat.conv.messages.iter().rev().find(|m| m.role == "tool" && m.name.as_deref() == Some("calculate")).and_then(|m| m.content.rsplit_once(" = ").map(|(_, v)| v.trim().to_string())).unwrap_or_default();
        // Every exact answer the message asks for, so "the time in X and 15% of Y" gets both.
        let mut facts = Vec::new();
        if let Some(place) = route::clock_request(text) {
            facts.push(format::Call { name: "clock".into(), arguments: serde_json::json!({ "place": place }) });
        }
        if let Some(expression) = route::sum_request(text).or_else(|| route::follow_up_sum(text, &last_sum)) {
            facts.push(format::Call { name: "calculate".into(), arguments: serde_json::json!({ "expression": expression }) });
        }
        let route = if let Some((when, what)) = route::reminder_request(text) {
            self.harness_calls(chat, &turns, &mut made, vec![format::Call { name: "remind".into(), arguments: serde_json::json!({ "when": when, "text": what }) }], None, settings).await;
            None
        } else if let Some(note) = route::remember_request(text, &remember_ask, &last_answer) {
            // Asked in so many words, like a reminder: kept whatever the model would do.
            self.harness_calls(chat, &turns, &mut made, vec![format::Call { name: "remember".into(), arguments: serde_json::json!({ "note": note }) }], None, settings).await;
            None
        } else if !facts.is_empty() {
            self.harness_calls(chat, &turns, &mut made, facts, Some(&|_| recitation(text)), settings).await;
            Some(Route::Fact)
        } else if has_harbor && route::exploit_startpoint(text) && route::domain_in(text).is_some() {
            // Exploit work naming a target: the harness's own checks go to the model
            // first, so it plans from what the harness has rather than describing one;
            // it may still probe a check or search the web after this.
            self.harness_calls(chat, &turns, &mut made, vec![format::Call { name: "harbor".into(), arguments: serde_json::json!({ "action": "categories" }) }], Some(&|_| recitation(text)), settings).await;
            Some(Route::Harbor)
        } else if has_web && (route::web_query(text).is_some() || route::domain_in(text).is_some() || follow_up || search_asked || (settings.mode == Mode::Auto && route::asks_who(text))) {
            Some(Route::Web)
        } else if route::refers_to_past(text) {
            Some(Route::Past)
        } else if self.tools.root.is_some() && (route::refers_to_folder(text) || self.files_named(text)) {
            Some(Route::Files)
        } else if chat.conv.messages.len() == 1 && !self.files_for(text).is_empty() {
            // The first message with a small folder chosen: its few files are read once, so
            // a question about them needs neither the right words nor the model's choice.
            Some(Route::Files)
        } else if route::asks_something(text) && !route::makes_text(&text.to_lowercase()) && self.tools.root.is_some() && (route::finds(text).is_some() || !self.tools.files_about(text, 1).is_empty()) {
            // Its words are in the folder's files: a small model asked "which port does the
            // server use" otherwise makes one up without opening a file.
            Some(Route::Files)
        } else {
            None
        };
        if let Some(r) = route {
            log.append(&RunEvent::Route { at: memory::now(), route: r.name().into() });
        }
        // No shortcut matched: the tools that fit the message best are offered to the model
        // to pick from (`pick`), then the call is written for it (`call`). Its first answer
        // starts with `prefill` when the model still has arguments to write.
        let mut prefill = String::new();
        if route.is_none() && settings.decision {
            let specs = self.tools.specs();
            let candidates = pick::rank(&specs, &question);
            if let Some(tool) = pick::pick(brain.as_ref(), &mut chat.route_cache, &question, &candidates).await {
                log.append(&RunEvent::Route { at: memory::now(), route: format!("pick {tool}") });
                match call::known_args(&tool, &question) {
                    Some(arguments) => {
                        self.harness_calls(chat, &turns, &mut made, vec![format::Call { name: tool, arguments }], Some(&|_| recitation(&question)), settings).await;
                    }
                    None => prefill = call::prefill(&tool),
                }
            }
        }
        if route == Some(Route::Past) {
            self.harness_calls(chat, &turns, &mut made, vec![format::Call { name: "recall".into(), arguments: serde_json::json!({ "query": text }) }], None, settings).await;
        }
        if route == Some(Route::Files) {
            let reads = self.files_for(text);
            if !reads.is_empty() {
                // Recited like search results: the question, and the kind of answer it wants.
                self.harness_calls(chat, &turns, &mut made, reads, Some(&|_| recitation(text)), settings).await;
            }
        }
        if route == Some(Route::Web) {
            self.look_up(chat, &turns, &mut made, &question, &stop, settings).await;
        }
        // Answers checked against this turn's results and re-asked (`check`), at most this often.
        let mut checks = 0;
        let mut total = Stats::default();
        let mut steps = 0;
        let mut decode_ms = 0.0;
        let mut stuck = 0;
        let mut idle = 0;
        let mut overflows = 0;
        // A started call the window already has, kept for the step being done again.
        let mut lead_shown = false;
        // Results seen this turn: calls that bring only these again are no progress.
        let mut results_seen: HashSet<String> = HashSet::new();
        // Set once more calls would only go round in circles: the model answers in words.
        let mut words_only = false;
        // The harness starts the edit call (`edits::start`) once a turn on its own.
        let mut edit_started = false;
        // Why the turn had to be cut short, when it was.
        let mut limit: Option<&str> = None;
        let mut reason = "stopped".to_string();
        while !stop.load(Ordering::Relaxed) {
            if limit.is_none() && (steps + 1 >= MAX_STEPS || total.generated >= TURN_TOKENS) {
                let (why, message) = if steps + 1 >= MAX_STEPS {
                    ("step limit", format!("Stopped after {MAX_STEPS} steps. Send another message to let it go on."))
                } else {
                    ("budget", format!("Stopped: this answer reached its budget of {TURN_TOKENS} written tokens. Send another message to go on."))
                };
                (self.events)(Event::Error { message });
                limit = Some(why);
                words_only = true;
                self.note(chat, &turns, WORDS_ONLY.into());
            }
            steps += 1;
            if let Some((answer, stats)) = self.apart(&question, &log, &stop).await? {
                total.prompt_tokens += stats.prompt_tokens;
                total.generated += stats.generated;
                decode_ms += stats.total_ms;
                log.append(&RunEvent::Model { at: memory::now(), text: answer.clone(), prompt_tokens: stats.prompt_tokens, cached_tokens: 0, generated: stats.generated });
                chat.ids.extend(tk.encode_segment(&format!("{answer}{}", turns.close())));
                chat.conv.messages.push(Message { role: "assistant".into(), content: answer.clone(), name: None });
                chat.conv.updated = memory::now();
                let _ = self.memory.save(&chat.conv);
                (self.events)(Event::Reply { text: answer, thought: String::new(), calls: Vec::new() });
                reason = "answered".into();
                break;
            }
            let length = chat.ids.len();
            self.fit(chat, &turns, overflows > 0, &stop).await?;
            if chat.ids.len() != length {
                turn_at = None;
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let base = chat.ids.len();
            let room = holds(brain.as_ref(), overflows > 0);
            let max = room.checked_sub(chat.ids.len()).filter(|&n| n > 0).unwrap_or_else(|| answer_room(room)).min(STEP_TOKENS);
            if prefill.is_empty() && !edit_started && !words_only && settings.mode != Mode::Plan {
                if let Some(start) = edits::start(&self.tools, &chat.conv.messages, &question, false) {
                    prefill = start;
                    edit_started = true;
                }
            }
            let lead = std::mem::take(&mut prefill);
            if !lead.is_empty() {
                chat.ids.extend(tk.encode_segment(&lead));
                // The window reads the call from its start, as when the model writes it all.
                if !std::mem::take(&mut lead_shown) {
                    (self.events)(Event::Text { text: lead.clone() });
                }
            }
            let (out, stats, cut) = match self.write(brain.as_ref(), &mut chat.cache, &chat.ids, max, !words_only, true, &stop).await {
                // The server counted more tokens than expected: its context is now known
                // better, so `fit` cuts the conversation down and this step is done again.
                Err(e) if overflows < MAX_OVERFLOWS && e.is::<window::Overflow>() => {
                    overflows += 1;
                    steps -= 1;
                    chat.ids.truncate(base);
                    lead_shown = !lead.is_empty();
                    prefill = lead;
                    continue;
                }
                done => done?,
            };
            total.prompt_tokens += stats.prompt_tokens;
            total.cached_tokens += stats.cached_tokens;
            total.generated += stats.generated;
            decode_ms += (stats.total_ms - stats.first_token_ms).max(0.0);
            let written = cut.clone().unwrap_or_else(|| tk.decode(&out));
            // A model that begins a call of its own did not take up the one started for it.
            // A call after the started one is finished is a second call, and both stand.
            let own = written.find("<tool_call>").is_some_and(|at| written.find("</tool_call>").is_none_or(|end| at < end));
            let lead = if own { String::new() } else { lead };
            if lead.is_empty() {
                chat.ids.truncate(base);
            }
            let raw = lead + &written;
            log.append(&RunEvent::Model { at: memory::now(), text: raw.clone(), prompt_tokens: stats.prompt_tokens, cached_tokens: stats.cached_tokens, generated: stats.generated });
            match &cut {
                Some(kept) => {
                    log.append(&RunEvent::Check { at: memory::now(), problem: "goes round in circles".into(), again: false });
                    chat.ids.extend(tk.encode_segment(kept));
                }
                None => chat.ids.extend(&out),
            }
            chat.ids.extend(tk.encode_segment(turns.close()));
            chat.conv.messages.push(Message { role: "assistant".into(), content: raw.clone(), name: None });
            chat.conv.updated = memory::now();
            let mut reply = parse(&raw);
            if words_only && !reply.calls.is_empty() {
                reply.calls.clear();
                if let Some(m) = chat.conv.messages.last_mut() {
                    m.content = reply.text.clone();
                }
            }
            // Calls the message gives no grounds for (`route::grounds`) never run and are
            // never shown: an answer of only those is written again, once told why.
            let asked = format!("{text}\n{question}");
            // Over past conversations or the folder, the web only when the words ask for it.
            let inward = (route == Some(Route::Past) || (route == Some(Route::Files) && (route::refers_to_folder(text) || self.files_named(text)))) && route::web_query(&asked).is_none() && route::domain_in(&asked).is_none();
            let grounded = |name: &str| route::grounds(name, &asked) && !(inward && matches!(name, "web_search" | "fetch_url"));
            let ungrounded: Vec<String> = reply.calls.iter().flatten().filter(|c| !grounded(&c.name)).map(|c| c.name.clone()).collect();
            if !ungrounded.is_empty() {
                reply.calls.retain(|c| c.as_ref().map_or(true, |c| grounded(&c.name)));
                let note = format!("Not run: {}. The person's message does not ask for that. Answer their message directly, from what you know or the results above.", ungrounded.join(", "));
                if reply.calls.is_empty() && checks < MAX_CHECKS && limit.is_none() && !stop.load(Ordering::Relaxed) {
                    checks += 1;
                    log.append(&RunEvent::Check { at: memory::now(), problem: "calls the message does not ask for".into(), again: true });
                    self.take_back(chat, &turns, base, &mut turn_at);
                    (self.events)(Event::Retry { reason: "calls the message does not ask for".into() });
                    self.note(chat, &turns, note);
                    continue;
                }
                // Kept as the conversation's own text without those calls, so a later
                // render has no call without its result.
                if let Some(m) = chat.conv.messages.last_mut() {
                    m.content = format!("{}{}", reply.text, reply.calls.iter().flatten().map(|c| format!("\n<tool_call>\n{}\n</tool_call>", serde_json::json!({ "name": c.name, "arguments": c.arguments }))).collect::<String>());
                }
            }
            if reply.calls.is_empty() && !stop.load(Ordering::Relaxed) {
                let receipts = check::Receipts {
                    question: &question,
                    tools: self.tools.specs().into_iter().map(|t| t.name).collect(),
                    calls: log.this_turn(),
                    last_answer: &last_answer,
                    search_unknown: settings.mode == Mode::Auto,
                    wrote_before: chat.conv.messages.iter().any(|m| m.role == "tool" && edits::wrote(m.name.as_deref().unwrap_or(""), &m.content)),
                };
                // Asked back what they said, the right answer says what the last reply said.
                if let Some(problem) = check::check(&reply.text, &receipts).filter(|p| !(asked_back.is_some() && *p == check::Problem::Echo)) {
                    let again = checks < MAX_CHECKS && limit.is_none();
                    log.append(&RunEvent::Check { at: memory::now(), problem: problem.name().into(), again });
                    if again {
                        checks += 1;
                        self.take_back(chat, &turns, base, &mut turn_at);
                        (self.events)(Event::Retry { reason: problem.name().into() });
                        let searched = receipts.calls.iter().any(|(n, _)| n == "web_search");
                        // Only a lookup the message could want: "let me check" over past
                        // conversations or the folder is not a reason to search the web.
                        let web_ok = !matches!(route, Some(Route::Past | Route::Files | Route::Fact)) && route::grounds("web_search", &question);
                        // Not knowing, in auto mode, is reason enough to look (`check` gives
                        // `Unknown` only then); the message's own words need not say "search".
                        let looks = match problem {
                            check::Problem::Denies | check::Problem::Promise => web_ok,
                            check::Problem::Unknown => !matches!(route, Some(Route::Past | Route::Files | Route::Fact)),
                            _ => false,
                        };
                        if looks && has_web && !searched {
                            // The lookup it denied or promised: the harness makes it.
                            self.look_up(chat, &turns, &mut made, &question, &stop, settings).await;
                        } else {
                            // A promised lookup with nothing left to look up: answer from what is here.
                            let note = if matches!(problem, check::Problem::Promise) && !web_ok {
                                "The results above are all there is to look at. Answer from them now, and say plainly what they do not show.".to_string()
                            } else {
                                problem.note()
                            };
                            self.note(chat, &turns, note);
                            if problem == check::Problem::Unchanged && settings.mode != Mode::Plan && !words_only {
                                if let Some(start) = edits::start(&self.tools, &chat.conv.messages, &question, true) {
                                    prefill = start;
                                    edit_started = true;
                                }
                            }
                        }
                        continue;
                    }
                    // A fallback model writes words only: it cannot make the change.
                    if let Some(answer) = match problem {
                        check::Problem::Unchanged => None,
                        _ => self.escalate(chat, settings, &stop).await,
                    } {
                        log.append(&RunEvent::Check { at: memory::now(), problem: "answered by the fallback model".into(), again: false });
                        reply = parse(&answer);
                        let _ = self.memory.save(&chat.conv);
                        (self.events)(Event::Reply { text: reply.text, thought: reply.thought, calls: Vec::new() });
                        reason = "answered".into();
                        break;
                    }
                    if let check::Problem::Unfound(who) = &problem {
                        // Whatever it wrote is made up or about someone else.
                        reply.text = format!("I searched the web and found nothing about \"{who}\". Another spelling, or a place or a company they belong to, may help.");
                        if let Some(m) = chat.conv.messages.last_mut() {
                            m.content = reply.text.clone();
                        }
                        chat.ids.truncate(base);
                        chat.ids.extend(tk.encode_segment(&format!("{}{}", reply.text, turns.close())));
                    }
                    let caveat = problem.caveat();
                    if !caveat.is_empty() {
                        reply.text = format!("{}\n\n{caveat}", reply.text.trim_end());
                        if let Some(m) = chat.conv.messages.last_mut() {
                            m.content.push_str(&format!("\n\n{caveat}"));
                        }
                    }
                }
                if reply.text.trim().is_empty() {
                    reply.text = NO_ANSWER.into();
                    if let Some(m) = chat.conv.messages.last_mut() {
                        m.content = NO_ANSWER.into();
                    }
                }
            }
            let calls: Vec<(CallView, Option<format::Call>)> = reply
                .calls
                .into_iter()
                .map(|c| {
                    let id = format!("{:016x}", rand::random::<u64>());
                    match c {
                        Ok(c) => (CallView { id, name: c.name.clone(), arguments: c.arguments.clone(), error: None }, Some(c)),
                        Err(e) => (CallView { id, name: String::new(), arguments: Value::Null, error: Some(e) }, None),
                    }
                })
                .collect();
            // A small model can make the same call again and again, the more so once it reads
            // its own repeats. An answer of nothing new is taken back, and the next one is
            // held to words.
            let repeated: Vec<bool> = calls
                .iter()
                .map(|(_, c)| {
                    c.as_ref().is_some_and(|c| {
                        let key = call_key(c);
                        search_again(&made, &key) || !made.insert(key)
                    })
                })
                .collect();
            stuck = if calls.iter().zip(&repeated).all(|((_, c), &r)| r || c.is_none()) { stuck + 1 } else { 0 };
            if !calls.is_empty() && !stop.load(Ordering::Relaxed) && (repeated.iter().all(|&r| r) || stuck >= 2) {
                log.append(&RunEvent::Check { at: memory::now(), problem: "the same call again".into(), again: true });
                self.take_back(chat, &turns, base, &mut turn_at);
                (self.events)(Event::Retry { reason: "the same call again".into() });
                self.note(chat, &turns, WORDS_ONLY.into());
                words_only = true;
                continue;
            }
            (self.events)(Event::Reply { text: reply.text, thought: reply.thought, calls: calls.iter().map(|c| c.0.clone()).collect() });
            if calls.is_empty() || stop.load(Ordering::Relaxed) {
                let _ = self.memory.save(&chat.conv);
                if calls.is_empty() && !stop.load(Ordering::Relaxed) {
                    reason = limit.unwrap_or("answered").into();
                }
                break;
            }
            let (allowed, stop) = (&chat.allowed, &stop);
            let results = futures_util::future::join_all(calls.iter().zip(&repeated).map(|((view, call), &again)| async move {
                if again {
                    let text = if view.name == "web_search" {
                        "Not run: enough searching for this message (this one repeats an earlier search, or the searches are used up). Answer from the results above, and say plainly what they do not tell.".to_string()
                    } else {
                        "You already made this exact call; its result is above. Answer from it, or try something different.".to_string()
                    };
                    (self.events)(Event::Result { id: view.id.clone(), name: view.name.clone(), ok: false, text: text.clone() });
                    text
                } else {
                    self.handle(view, call.as_ref(), settings, allowed, stop).await
                }
            }))
            .await;
            // A changed file is worth reading, and a command worth running, once more.
            if calls.iter().zip(&repeated).any(|((v, _), &r)| !r && self.tools.risk(&v.name) == Risk::Write) {
                made.retain(|k| matches!(self.tools.risk(k.split(' ').next().unwrap_or("")), Risk::Write | Risk::Net));
            }
            let mut pairs = Vec::new();
            for ((view, _), text) in calls.iter().zip(results) {
                chat.conv.messages.push(Message { role: "tool".into(), content: text.clone(), name: Some(view.name.clone()) });
                pairs.push((view.name.clone(), text));
            }
            let news = pairs.iter().filter(|(_, text)| results_seen.insert(text.clone())).count();
            idle = if news == 0 { idle + 1 } else { 0 };
            // The model's own lookups get the question recited after them too, as the
            // harness's do (`harness_calls`): only in what the model reads, never saved.
            let pairs_web = pairs.iter().any(|(n, _)| matches!(n.as_str(), "web_search" | "fetch_url"));
            if pairs_web || pairs.iter().any(|(n, _)| matches!(n.as_str(), "read_file" | "recall")) {
                if let Some(last) = pairs.last_mut() {
                    last.1.push_str(&recitation(&question));
                    if pairs_web {
                        last.1.push_str(&not_found(&question, &log.this_turn().into_iter().map(|c| c.1).collect::<Vec<_>>().join("\n")));
                    }
                }
            }
            chat.ids.extend(tk.encode_segment(&turns.results(&pairs)));
            let _ = self.memory.save(&chat.conv);
            if idle >= 2 {
                self.note(chat, &turns, WORDS_ONLY.into());
                words_only = true;
            }
        }
        let tokens_per_s = if decode_ms > 0.0 { total.generated as f64 / (decode_ms / 1000.0) } else { 0.0 };
        (self.events)(Event::Done {
            steps,
            prompt_tokens: total.prompt_tokens,
            cached_tokens: total.cached_tokens,
            generated: total.generated,
            tokens_per_s,
            context_used: chat.ids.len(),
            context: brain.likely_context(),
        });
        Ok(reason)
    }

    /// The answer to "who is X" when this turn's search found several people called X
    /// (`people`): each described from the pages about them alone, so their facts cannot
    /// mix, and put together by code. `None` when the results are about one person.
    async fn apart(&self, question: &str, log: &log::RunLog, stop: &Arc<AtomicBool>) -> Result<Option<(String, Stats)>> {
        let name = route::asked_for(question);
        if name.len() < 2 {
            return Ok(None);
        }
        let done = log.finished();
        let mut hits: Vec<people::Hit> = Vec::new();
        for hit in done.iter().filter(|c| c.0 == "web_search").flat_map(|c| people::hits(&c.2)) {
            if !hits.iter().any(|h| h.url == hit.url) {
                hits.push(hit);
            }
        }
        let Some(split) = people::split(&name, &hits, !route::asks_a_person(question)) else { return Ok(None) };
        let shown = people::shown(&name);
        let tk = self.brain.tokenizer();
        let turns = Turns { tokenizer: tk, think: false };
        let mut total = Stats::default();
        let mut told = Vec::new();
        for person in split.people.iter().take(if split.main { 1 } else { split.people.len() }) {
            // The passages first: an opened page starts with menus and names its neighbors.
            let mut evidence: String = person.iter().map(|&i| format!("{}\n{}\n", hits[i].title, hits[i].text)).collect();
            for (_, _, page) in done.iter().filter(|c| c.0 == "fetch_url" && person.iter().any(|&i| c.1["url"] == hits[i].url.as_str())) {
                evidence.push_str(&format::clip(page, PERSON_PAGE_CHARS));
                evidence.push('\n');
            }
            let long = if split.main { "a short paragraph" } else { "one or two sentences" };
            let mut ids = tk.encode(&turns.open("You say who a person is from web pages about them. Use only facts the pages give about that person: what they do, where, and what they are known for. Leave out everyone else the pages name. Do not mention the pages."));
            ids.extend(tk.encode_segment(&turns.user(&format!("{evidence}\nIn {long}, who is this {shown}?"))));
            let max = PERSON_TOKENS.min(self.brain.context().saturating_sub(ids.len()));
            let receipts = check::Receipts { question, tools: Vec::new(), calls: vec![("fetch_url".into(), evidence.clone())], last_answer: "", search_unknown: false, wrote_before: false };
            let mut text = String::new();
            for _ in 0..2 {
                if stop.load(Ordering::Relaxed) || max == 0 {
                    return Ok(None);
                }
                let (out, stats, cut) = self.write(self.brain.as_ref(), &mut Cached::default(), &ids, max, false, false, stop).await?;
                total.prompt_tokens += stats.prompt_tokens;
                total.generated += stats.generated;
                total.total_ms += (stats.total_ms - stats.first_token_ms).max(0.0);
                let draft = parse(&cut.unwrap_or_else(|| tk.decode(&out))).text.split_whitespace().collect::<Vec<_>>().join(" ");
                if check::check(&draft, &receipts).is_none() {
                    text = draft;
                    break;
                }
            }
            // Made up twice: what the search itself says about them.
            let first = &hits[person[0]];
            told.push(if text.is_empty() { format::clip(&format!("{}. {}", first.title, first.text.replace('\n', " ").trim()), 200) } else { text });
        }
        Ok(Some((people::answer(&shown, &split, &hits, &told), total)))
    }

    /// One answer, shown as it is written when `show` is on. An answer that goes round in circles is stopped,
    /// and comes back cut to its first time round; empty when that is an unfinished call or
    /// thought.
    #[allow(clippy::too_many_arguments)]
    async fn write(&self, brain: &dyn Brain, cache: &mut Cached, ids: &[u32], max: usize, calls: bool, show: bool, stop: &Arc<AtomicBool>) -> Result<(Vec<u32>, Stats, Option<String>)> {
        // A model that fails is asked once more, if it can be got ready again. Only its
        // answer is asked for again: calls already run stay run.
        let mut asked_again = false;
        let (out, stats, guard, circles) = loop {
            let halt = Arc::new(AtomicBool::new(stop.load(Ordering::Relaxed)));
            cache.stop_with(halt.clone());
            let mut guard = loops::Guard::default();
            let mut circles = false;
            let mut shown = false;
            let mut on_text = |t: &str| {
                if !circles {
                    if show {
                        shown = true;
                        (self.events)(Event::Text { text: t.to_string() });
                    }
                    circles = guard.push(t);
                }
                if circles || stop.load(Ordering::Relaxed) {
                    halt.store(true, Ordering::Relaxed);
                }
            };
            let mut answer = brain.complete(cache, ids, max, calls, &mut on_text);
            let done = loop {
                match tokio::time::timeout(STOP_CHECK, &mut answer).await {
                    Ok(done) => break done,
                    // Stop reaches the model even while it has written nothing.
                    Err(_) if stop.load(Ordering::Relaxed) => halt.store(true, Ordering::Relaxed),
                    Err(_) => {}
                }
            };
            drop(answer);
            cache.stop_with(stop.clone());
            let error = match done {
                Ok((out, stats)) => break (out, stats, guard, circles),
                Err(e) if asked_again || stop.load(Ordering::Relaxed) => return Err(e),
                Err(e) => e,
            };
            recovered(brain, error, &|| stop.load(Ordering::Relaxed)).await?;
            if stop.load(Ordering::Relaxed) {
                return Ok(Default::default());
            }
            asked_again = true;
            if shown {
                // The window drops the part it showed.
                (self.events)(Event::Retry { reason: "The model stopped partway through, so the answer is being written again.".into() });
            }
        };
        let cut = circles.then(|| {
            let kept = guard.kept();
            let open = |a: &str, b: &str| kept.matches(a).count() > kept.matches(b).count();
            if open("<tool_call>", "</tool_call>") || open("<think>", "</think>") { String::new() } else { kept.to_string() }
        });
        Ok((out, stats, cut))
    }

    /// Takes the last answer back, out of the conversation and out of what the model reads:
    /// a small model copies its own rejected draft word for word when it can still see it.
    /// Earlier answers that say the same go out of its sight too, for the same reason; the
    /// saved conversation keeps them.
    fn take_back(&self, chat: &mut Chat, turns: &Turns<'_>, base: usize, turn_at: &mut Option<usize>) {
        chat.ids.truncate(base);
        let Some(draft) = chat.conv.messages.pop() else { return };
        let draft = parse(&draft.content).text;
        let Some(at) = *turn_at else { return };
        let before = chat.conv.messages.iter().rposition(|m| m.role == "user").unwrap_or(0);
        let same = |m: &&Message| m.role == "assistant" && check::echoes(&draft, &parse(&m.content).text);
        if chat.conv.messages[..before].iter().any(|m| same(&m)) {
            let mut ids = self.render_messages(chat.conv.messages[..before].iter().filter(|m| !same(m)), turns);
            *turn_at = Some(ids.len());
            ids.extend(&chat.ids[at..]);
            chat.ids = ids;
        }
    }

    /// Tells the model something before it answers (again), in place of the start of an
    /// answer that `ids` end with.
    fn note(&self, chat: &mut Chat, turns: &Turns<'_>, note: String) {
        let tk = turns.tokenizer;
        drop_open_answer(&mut chat.ids, turns);
        chat.ids.extend(tk.encode_segment(&turns.results(&[("check".into(), note)])));
    }

    /// Calls the harness makes for the model, written into the conversation as if the model
    /// had made them: the window shows them as calls, and the model reads the results as
    /// its own. They come from the person's own words, so only web reads (and plan mode's refusals) go through the mode, as `gate` says. Gives
    /// the results, joined.
    /// With `recite`, its text goes after the results, which it is given: the question again,
    /// so a small model's attention is on it when it starts to answer (Manus's "recitation").
    async fn harness_calls(&self, chat: &mut Chat, turns: &Turns<'_>, made: &mut HashSet<String>, calls: Vec<format::Call>, recite: Option<Recite<'_>>, settings: Settings) -> String {
        let tk = turns.tokenizer;
        let raw: String = calls.iter().map(|c| format!("<tool_call>\n{}\n</tool_call>", serde_json::json!({ "name": c.name, "arguments": c.arguments }))).collect::<Vec<_>>().join("\n");
        chat.ids.extend(tk.encode_segment(&format!("{raw}{}", turns.close())));
        chat.conv.messages.push(Message { role: "assistant".into(), content: raw, name: None });
        let views: Vec<CallView> = calls.iter().map(|c| CallView { id: format!("{:016x}", rand::random::<u64>()), name: c.name.clone(), arguments: c.arguments.clone(), error: None }).collect();
        (self.events)(Event::Reply { text: String::new(), thought: String::new(), calls: views.clone() });
        let allowed = &*chat.allowed;
        let results = futures_util::future::join_all(calls.iter().zip(&views).map(|(c, view)| async move {
            // The person's words asked for these, so most run unasked; but a web read sends
            // their words out, and a keyword can misread them: that asks as the model's would.
            // Plan mode's refusals hold too.
            let risk = self.tools.risk(&c.name);
            if risk == Risk::Net || settings.mode.allows(risk) == Some(false) {
                if let Some(text) = self.gate(&view.id, c, settings, allowed).await {
                    return text;
                }
            }
            let (ok, text) = self.run_call(&chat_id_of(&self.tools), &view.id, c, true, tools::OUTPUT_CHARS, Settings::default(), &Arc::default()).await;
            (self.events)(Event::Result { id: view.id.clone(), name: c.name.clone(), ok, text: text.clone() });
            text
        }))
        .await;
        let mut pairs = Vec::new();
        for (c, text) in calls.iter().zip(&results) {
            made.insert(call_key(c));
            chat.conv.messages.push(Message { role: "tool".into(), content: text.clone(), name: Some(c.name.clone()) });
            pairs.push((c.name.clone(), text.clone()));
        }
        if let (Some(recite), Some(last)) = (recite, pairs.last_mut()) {
            last.1.push_str(&recite(&results.join("\n")));
        }
        chat.ids.extend(tk.encode_segment(&turns.results(&pairs)));
        results.join("\n")
    }

    /// The fallback model's answer to the conversation so far, in place of the main model's
    /// last draft, when there is a fallback and the conversation fits it. The main model's
    /// token ids are dropped, so its next turn renders the conversation again.
    async fn escalate(&self, chat: &mut Chat, settings: Settings, stop: &Arc<AtomicBool>) -> Option<String> {
        let fb = self.fallback.clone()?;
        prepare(fb.as_ref(), stop).await;
        let turns = Turns { tokenizer: fb.tokenizer(), think: settings.think };
        let draft = chat.conv.messages.pop()?;
        let ids = self.render(chat, &turns);
        if ids.len() + 256 > fb.context() {
            chat.conv.messages.push(draft);
            return None;
        }
        (self.events)(Event::Retry { reason: "asking the fallback model".into() });
        let max = (fb.context() - ids.len()).min(STEP_TOKENS);
        let done = self.write(fb.as_ref(), &mut Cached::default(), &ids, max, false, true, stop).await;
        let Some((out, _, cut)) = done.ok().filter(|_| !stop.load(Ordering::Relaxed)) else {
            chat.conv.messages.push(draft);
            return None;
        };
        // Its answer only: calls it writes are not run here.
        let text = parse(&cut.unwrap_or_else(|| fb.tokenizer().decode(&out))).text;
        chat.conv.messages.push(Message { role: "assistant".into(), content: text.clone(), name: None });
        chat.ids.clear();
        chat.cache = Cached::default();
        Some(text)
    }

    /// Searches the web for `question` and reads the best pages' passages about it, as
    /// the model's calls: for a message that asks for the web, or an answer that denied or
    /// promised a lookup.
    async fn look_up(&self, chat: &mut Chat, turns: &Turns<'_>, made: &mut HashSet<String>, question: &str, stop: &AtomicBool, settings: Settings) {
        let query = route::search_words(question);
        // Searched already, or the person said no to this search: not again.
        let search = format::Call { name: "web_search".into(), arguments: serde_json::json!({ "query": query }) };
        if search_again(made, &call_key(&search)) {
            return;
        }
        let site = route::domain_in(question).map(|d| format!("https://{d}/"));
        // Recited here when there is no page to open, else after the pages.
        let alone = |found: &str| if site.is_none() && pages_to_open(found, 1).is_empty() { recitation(question) + &not_found(question, found) } else { String::new() };
        let found = self.harness_calls(chat, turns, made, vec![search], Some(&alone), settings).await;
        // One page when the context is small, so the answer still has room. A site the
        // message names comes first: a search engine knows little about a new one.
        let room = if self.brain.context() < SMALL_CONTEXT { 1 } else { PREFETCH_PAGES };
        let host = |u: &str| reqwest::Url::parse(u).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()));
        let mut urls: Vec<String> = site.clone().into_iter().collect();
        // Several people with this name: a page of each, whatever site they share.
        let hits = people::hits(&found);
        if let Some(split) = people::split(&route::asked_for(question), &hits, !route::asks_a_person(question)).filter(|_| urls.is_empty()) {
            urls = people::to_open(&split, &hits, if split.main { room } else { room + 1 });
        }
        for url in pages_to_open(&found, room) {
            if urls.len() < room && !urls.iter().any(|u| host(u) == host(&url)) {
                urls.push(url);
            }
        }
        // Only the passages about the question: a whole page's first lines are menus.
        let pages: Vec<format::Call> = urls.into_iter().map(|url| format::Call { name: "fetch_url".into(), arguments: serde_json::json!({ "url": url, "focus": query }) }).collect();
        if !pages.is_empty() && !stop.load(Ordering::Relaxed) {
            self.harness_calls(chat, turns, made, pages, Some(&|read| recitation(question) + &not_found(question, &format!("{found}\n{read}"))), settings).await;
        }
    }

    /// Runs `goal` as a conversation of its own with the same model and tools, less `task`,
    /// and gives its final answer. The window sees its calls (and approves them) but not
    /// its text; the helper's conversation is not kept, and its steps are in this run log
    /// only as the task's call and result.
    fn subtask<'a>(&'a self, goal: &'a str, settings: Settings, stop: Arc<AtomicBool>) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let mut tools = self.tools.clone();
            tools.subagents = false;
            let mut conv = Conversation::new(tools.root.as_ref().map(|r| r.display().to_string()));
            conv.title = format!("Task: {}", format::clip(goal, 50));
            tools.conversation = conv.id.clone();
            let events = self.events.clone();
            let helper = Agent {
                brain: self.brain.clone(),
                fallback: self.fallback.clone(),
                tools,
                memory: self.memory.clone(),
                events: Arc::new(move |e| match e {
                    Event::Reply { calls, .. } if !calls.is_empty() => events(Event::Reply { text: String::new(), thought: String::new(), calls }),
                    Event::Approve(_) | Event::Result { .. } => events(e),
                    _ => {}
                }),
                approve: self.approve.clone(),
            };
            let mut chat = Chat::new(conv);
            let done = helper.turn(&mut chat, goal, settings, stop).await;
            let _ = self.memory.delete(&chat.conv.id);
            done?;
            let answer = chat.conv.messages.iter().rev().find(|m| m.role == "assistant").map(|m| parse(&m.content).text).unwrap_or_default();
            Ok(if answer.trim().is_empty() { "The helper finished without an answer.".into() } else { answer })
        })
    }

    /// Whether the message names a file in the folder.
    fn files_named(&self, text: &str) -> bool {
        named_paths(text).any(|w| self.tools.resolve(w).is_ok_and(|p| p.is_file()))
    }

    /// What to read for a question about the folder: the files the message names, else all
    /// of them when they are few and small, else those that hold its words, else (about the
    /// folder itself) the README and what its folders hold.
    fn files_for(&self, text: &str) -> Vec<format::Call> {
        let Some(root) = &self.tools.root else { return Vec::new() };
        let read = |path: &str| format::Call { name: "read_file".into(), arguments: serde_json::json!({ "path": path }) };
        let named: Vec<format::Call> = named_paths(text)
            .filter(|w| self.tools.resolve(w).is_ok_and(|p| p.is_file()))
            .take(FILES_READ)
            .map(read)
            .collect();
        if !named.is_empty() {
            return named;
        }
        let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
        let entries: Vec<std::fs::DirEntry> = entries.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).collect();
        let small = |e: &std::fs::DirEntry| e.metadata().is_ok_and(|m| m.is_file() && m.len() <= 16 << 10);
        let mut names: Vec<String> = entries.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        if !entries.is_empty() && entries.len() <= FILES_READ && entries.iter().all(small) {
            return names.iter().map(|n| read(n)).collect();
        }
        let about_folder = route::refers_to_folder(text) || text.to_lowercase().contains("code");
        if about_folder {
            if let Some(all) = self.tools.whole_folder() {
                return all.iter().map(|n| read(n)).collect();
            }
        }
        let found = self.tools.files_about(text, FILES_READ);
        if !found.is_empty() || (!about_folder && route::finds(text).is_none()) {
            return found
                .into_iter()
                .map(|(path, from)| if from == 1 { read(&path) } else { format::Call { name: "read_file".into(), arguments: serde_json::json!({ "path": path, "offset": from, "limit": 80 }) } })
                .collect();
        }
        if let Some(word) = route::finds(text) {
            return vec![format::Call { name: "search".into(), arguments: serde_json::json!({ "text": word }) }];
        }
        // About the folder as a whole: its README, and what is in its folders.
        let readme = names.iter().find(|n| n.to_lowercase().starts_with("readme")).map(|n| read(n));
        let mut folders: Vec<String> = entries.iter().filter(|e| e.metadata().is_ok_and(|m| m.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        folders.sort();
        let list = |path: &String| format::Call { name: "list_dir".into(), arguments: serde_json::json!({ "path": path }) };
        readme.into_iter().chain(folders.iter().take(FILES_READ - 1).map(list)).collect()
    }

    /// Runs one call, recorded in the run log before and after. Output longer than `keep`
    /// characters is kept whole as an artifact and the model gets its start and end, with
    /// the artifact's id to read the rest.
    #[allow(clippy::too_many_arguments)]
    async fn run_call(&self, conversation: &str, id: &str, call: &format::Call, by_harness: bool, keep: usize, settings: Settings, stop: &Arc<AtomicBool>) -> (bool, String) {
        let log = self.memory.run_log(conversation);
        log.append(&RunEvent::Started { at: memory::now(), call: id.to_string(), name: call.name.clone(), arguments: call.arguments.clone(), by_harness });
        let result = if call.name == "task" && self.tools.subagents {
            match call.arguments["goal"].as_str() {
                Some(goal) => self.subtask(goal, settings, stop.clone()).await,
                None => Err(anyhow::anyhow!("task needs \"goal\"")),
            }
        } else {
            self.tools.call(&call.name, &call.arguments).await
        };
        let (ok, text) = match result {
            Ok(t) => (true, t),
            Err(e) => (false, format!("Error: {e:#}")),
        };
        let text = if text.chars().count() > keep {
            let dir = log.artifacts();
            let kept = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(format!("{id}.txt")), &text)).is_ok();
            let note = if kept { format!("\n[The whole output is {} characters, kept as artifact {id}: read the rest with read_artifact.]", text.chars().count()) } else { String::new() };
            format!("{}{note}", head_tail(&text, keep))
        } else {
            text
        };
        // Whole as the model read it (up to twice the tool output cap): answers are checked against it.
        log.append(&RunEvent::Finished { at: memory::now(), call: id.to_string(), ok, text: format::clip(&text, tools::OUTPUT_CHARS * 2 + 500) });
        (ok, text)
    }

    /// Makes room for the next answer: the oldest tool results are cut down first, then
    /// everything before this turn is replaced by the model's summary of it. The tokens
    /// then change from that point, so the next step sends them again.
    async fn fit(&self, chat: &mut Chat, turns: &Turns<'_>, refused: bool, stop: &Arc<AtomicBool>) -> Result<()> {
        let room = holds(self.brain.as_ref(), refused);
        let limit = room.saturating_sub(answer_room(room));
        if chat.ids.len() <= limit {
            return Ok(());
        }
        const TRIMMED: &str = "[left out to save room]";
        let turn_start = chat.conv.messages.iter().rposition(|m| m.role == "user").unwrap_or(0);
        for i in 0..chat.conv.messages.len() {
            let m = &mut chat.conv.messages[i];
            if m.role == "tool" && m.content != TRIMMED && i < turn_start {
                m.content = TRIMMED.into();
                chat.ids = self.render(chat, turns);
                if chat.ids.len() <= limit {
                    return Ok(());
                }
            }
        }
        if turn_start >= 2 && chat.conv.messages[..turn_start].iter().any(|m| m.content != TRIMMED) {
            let summary = self.summarize(&chat.conv.messages[..turn_start], turns, stop).await;
            // Stopped: a summary cut short must not replace the conversation.
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let summary = summary?;
            self.memory.run_log(&chat.conv.id).append(&RunEvent::Compacted { at: memory::now(), messages: turn_start, summary: summary.clone() });
            let mut kept = vec![
                Message { role: "user".into(), content: format!("[The conversation so far, summarized to save room]\n{summary}"), name: None },
                Message { role: "assistant".into(), content: "Understood; I will go on from that summary.".into(), name: None },
            ];
            kept.extend(chat.conv.messages.drain(turn_start..));
            chat.conv.messages = kept;
            chat.ids = self.render(chat, turns);
            if chat.ids.len() <= limit {
                return Ok(());
            }
        }
        // Last, this turn's own results, oldest first, keeping the newest: a small context
        // can fill within one turn (a search and the pages it opened).
        let turn_start = chat.conv.messages.iter().rposition(|m| m.role == "user").unwrap_or(0);
        let newest = chat.conv.messages.iter().rposition(|m| m.role == "tool");
        for i in turn_start..chat.conv.messages.len() {
            let m = &mut chat.conv.messages[i];
            if m.role == "tool" && m.content != TRIMMED && Some(i) != newest {
                m.content = TRIMMED.into();
                chat.ids = self.render(chat, turns);
                if chat.ids.len() <= limit {
                    return Ok(());
                }
            }
        }
        // The newest result alone can be more than a small context holds: its middle goes.
        if let Some(i) = newest.filter(|&i| i >= turn_start) {
            while chat.conv.messages[i].content.chars().count() > LEAST_RESULT_CHARS {
                let m = &mut chat.conv.messages[i];
                m.content = head_tail(&m.content, m.content.chars().count() / 2);
                chat.ids = self.render(chat, turns);
                if chat.ids.len() <= limit {
                    return Ok(());
                }
            }
        }
        // By a server's estimate only: it is asked, and refuses what it cannot take.
        let most = self.brain.hard_context();
        if chat.ids.len() <= most.saturating_sub(answer_room(most)) {
            return Ok(());
        }
        bail!("this conversation no longer fits in the model's context of {} tokens; start a new one", self.brain.context())
    }

    /// The model's summary of `messages`, on a stream of its own.
    async fn summarize(&self, messages: &[Message], turns: &Turns<'_>, stop: &Arc<AtomicBool>) -> Result<String> {
        let tk = turns.tokenizer;
        let transcript: String = messages
            .iter()
            .map(|m| {
                let text = if m.role == "assistant" { let r = parse(&m.content); format!("{}{}", r.text, r.calls.iter().flatten().map(|c| format!(" [called {} {}]", c.name, c.arguments)).collect::<String>()) } else { m.content.clone() };
                format!("{}: {}\n", m.role, format::clip(&text, 1500))
            })
            .collect();
        let quiet = Turns { tokenizer: tk, think: false };
        // No more than the context holds beside the instructions and the summary itself.
        let mut room = SUMMARY_SOURCE_CHARS.min(self.brain.context().saturating_sub(SUMMARY_TOKENS + ANSWER_ROOM)).max(LEAST_RESULT_CHARS);
        let out = loop {
            let mut ids = tk.encode(&quiet.open("Summarize this conversation for the assistant who will continue it: what the person wants, what was found and done (files, commands, results), decisions, and what is left. Plain sentences, at most 250 words."));
            ids.extend(tk.encode_segment(&quiet.user(&head_tail(&transcript, room))));
            match self.write(self.brain.as_ref(), &mut Cached::default(), &ids, SUMMARY_TOKENS, false, false, stop).await {
                // A small context may not even hold what the summary is written from.
                Err(e) if room > LEAST_RESULT_CHARS && e.is::<window::Overflow>() => room /= 2,
                done => break done?.0,
            }
        };
        let summary = parse(&tk.decode(&out)).text.trim().to_string();
        if summary.is_empty() {
            // A thinking model can spend all of a summary's length on thought. The person's
            // own words, each cut short, keep what they asked and told.
            let said: String = messages.iter().filter(|m| m.role == "user").map(|m| format!("- {}\n", format::clip(m.content.trim(), SAID_CHARS))).collect();
            if said.is_empty() {
                bail!("the model gave no summary to make room with");
            }
            return Ok(format!("What the person said, each message cut short:\n{}", head_tail(&said, SAID_CHARS * 8)));
        }
        Ok(summary)
    }

    async fn handle(&self, view: &CallView, call: Option<&format::Call>, settings: Settings, allowed: &Mutex<HashSet<String>>, stop: &Arc<AtomicBool>) -> String {
        let Some(call) = call else {
            let text = format!("Error: {}", view.error.as_deref().unwrap_or("unreadable call"));
            (self.events)(Event::Result { id: view.id.clone(), name: String::new(), ok: false, text: text.clone() });
            return text;
        };
        if let Some(spec) = self.tools.specs().into_iter().find(|s| s.name == call.name) {
            if let Err(e) = call::check_args(&spec, &call.arguments) {
                let text = format!("Error: {e}. Write the call again with that fixed.");
                (self.events)(Event::Result { id: view.id.clone(), name: call.name.clone(), ok: false, text: text.clone() });
                return text;
            }
        }
        if let Some(text) = self.gate(&view.id, call, settings, allowed).await {
            return text;
        }
        let (ok, text) = self.run_call(&chat_id_of(&self.tools), &view.id, call, false, tools::OUTPUT_CHARS * 2, settings, stop).await;
        (self.events)(Event::Result { id: view.id.clone(), name: call.name.clone(), ok, text: text.clone() });
        text
    }

    /// What the mode says about `call`: `None` to run it, or the result to give instead
    /// (plan mode's refusal, or the person's no), already shown.
    async fn gate(&self, id: &str, call: &format::Call, settings: Settings, allowed: &Mutex<HashSet<String>>) -> Option<String> {
        let risk = self.tools.risk(&call.name);
        let refused = if settings.mode.allows(risk) == Some(false) {
            "Not run: plan mode changes nothing. Finish the plan instead; the person carries it out by switching modes."
        } else if settings.mode.allows(risk).is_none() && !allowed.lock().unwrap().contains(&call.name) {
            let approval = Approval { id: id.to_string(), name: call.name.clone(), arguments: call.arguments.clone(), risk };
            (self.events)(Event::Approve(approval.clone()));
            match (self.approve)(approval).await {
                Decision::Deny => "The person did not allow this call.",
                Decision::AllowAlways => {
                    allowed.lock().unwrap().insert(call.name.clone());
                    return None;
                }
                Decision::Allow => return None,
            }
        } else {
            return None;
        };
        (self.events)(Event::Result { id: id.to_string(), name: call.name.clone(), ok: false, text: refused.into() });
        Some(refused.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bc_infer::gguf::write::{gguf, Meta};

    /// A byte-level BPE vocabulary of ChatML control tokens and every byte (as GPT-2 maps
    /// bytes to characters), with no merges: any text encodes, one token a byte.
    fn tokenizer() -> Tokenizer {
        let mut tokens: Vec<String> = ["<unk>", "<s>", "</s>", "<|im_start|>", "<|im_end|>"].map(String::from).to_vec();
        let mut types = vec![2, 3, 3, 3, 3];
        let mut extra = 0;
        for b in 0..256u32 {
            let printable = (33..=126).contains(&b) || (161..=172).contains(&b) || (174..=255).contains(&b);
            let c = if printable { char::from_u32(b).unwrap() } else { extra += 1; char::from_u32(255 + extra).unwrap() };
            tokens.push(c.to_string());
            types.push(1);
        }
        let n = tokens.len();
        let meta = vec![
            ("tokenizer.ggml.model", Meta::Str("gpt2".into())),
            ("tokenizer.ggml.tokens", Meta::Strs(tokens)),
            ("tokenizer.ggml.scores", Meta::F32s(vec![0.0; n])),
            ("tokenizer.ggml.token_type", Meta::I32s(types)),
            ("tokenizer.ggml.bos_token_id", Meta::U32(1)),
            ("tokenizer.ggml.eos_token_id", Meta::U32(2)),
        ];
        Tokenizer::from_header(&bc_infer::gguf::parse(&gguf(&meta, &[])).unwrap()).unwrap()
    }

    /// Answers from a script, one a step, and records what it was fed.
    struct Script {
        tk: Tokenizer,
        answers: Mutex<Vec<String>>,
        fed: Mutex<Vec<Vec<u32>>>,
        /// The digit the decision step picks; none picks the first option, Answer.
        choice: Mutex<Option<u32>>,
        chose: Mutex<Vec<Vec<u32>>>,
        context: std::sync::atomic::AtomicUsize,
    }

    impl Brain for Script {
        fn tokenizer(&self) -> &Tokenizer {
            &self.tk
        }
        fn context(&self) -> usize {
            self.context.load(Ordering::Relaxed)
        }
        fn complete<'a>(&'a self, _: &'a mut Cached, ids: &'a [u32], _: usize, _: bool, on_text: &'a mut (dyn FnMut(&str) + Send)) -> BoxFuture<'a, Result<(Vec<u32>, Stats)>> {
            self.fed.lock().unwrap().push(ids.to_vec());
            let mut answers = self.answers.lock().unwrap();
            let a = if answers.len() > 1 { answers.remove(0) } else { answers[0].clone() };
            if a == FAIL {
                return Box::pin(async { Err(anyhow::anyhow!("the model went away")) });
            }
            if [DROPPED, DROPPED_MID_ANSWER, LOST, HANGS].contains(&a.as_str()) {
                if a == DROPPED_MID_ANSWER {
                    on_text("Half an ans");
                }
                let why = if a == DROPPED_MID_ANSWER { DROPPED.into() } else { a };
                return Box::pin(async move { Err(anyhow::anyhow!(why)) });
            }
            on_text(&a);
            let out = self.tk.encode_segment(&a);
            Box::pin(async move { Ok((out, Stats::default())) })
        }
        fn recover<'a>(&'a self, error: &'a anyhow::Error) -> BoxFuture<'a, Result<bool>> {
            let error = error.to_string();
            Box::pin(async move {
                match error.as_str() {
                    LOST => Err(anyhow::anyhow!("no device answers")),
                    HANGS => std::future::pending().await,
                    e => Ok(e == DROPPED),
                }
            })
        }
        fn choose<'a>(&'a self, _: &'a mut Cached, ids: &'a [u32], range: [u32; 2]) -> BoxFuture<'a, Result<u32>> {
            self.chose.lock().unwrap().push(ids.to_vec());
            let pick = self.choice.lock().unwrap().and_then(|d| self.tk.token_id(&d.to_string())).unwrap_or(range[0]);
            Box::pin(async move { Ok(pick) })
        }
    }

    struct Run {
        agent: Agent,
        brain: Arc<Script>,
        seen: Arc<Mutex<Vec<Event>>>,
        dir: tempfile::TempDir,
    }

    fn agent(answers: &[&str], decision: Decision) -> Run {
        let dir = tempfile::tempdir().unwrap();
        let brain = Arc::new(Script { tk: tokenizer(), answers: Mutex::new(answers.iter().map(|s| s.to_string()).collect()), fed: Mutex::default(), choice: Mutex::default(), chose: Mutex::default(), context: (1 << 16).into() });
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let memory = Memory::at(&dir.path().join("home"));
        std::fs::create_dir_all(dir.path().join("project")).unwrap();
        let tools = Tools::new(Some(&dir.path().join("project")), memory.clone(), "c".into(), None, Vec::new()).unwrap();
        let agent = Agent {
            brain: brain.clone(),
            fallback: None,
            tools,
            memory,
            events: Arc::new(move |e| s.lock().unwrap().push(e)),
            approve: Arc::new(move |_| Box::pin(async move { decision })),
        };
        Run { agent, brain, seen, dir }
    }

    /// An answer the scripted model fails instead of writing.
    const FAIL: &str = "(fail)";

    /// A failure the scripted model recovers from, one with part of an answer written
    /// first, one it cannot get back from, and one whose recovery never ends.
    const DROPPED: &str = "(drop)";
    const DROPPED_MID_ANSWER: &str = "(drop mid answer)";
    const LOST: &str = "(lost)";
    const HANGS: &str = "(recovery never ends)";

    const WRITE: &str = "Writing it.\n<tool_call>\n{\"name\": \"write_file\", \"arguments\": {\"path\": \"a.txt\", \"content\": \"hi\"}}\n</tool_call>";

    /// The rest of an `edit_file` call the harness started with its path and `"old": "`.
    const REST: &str = "PORT = 8000\", \"new\": \"PORT = 9000\"}}\n</tool_call>";

    /// An agent whose folder holds `config.py`, with the approvals it asks for counted.
    fn with_config(answers: &[&str], decision: Decision) -> (Run, Arc<Mutex<Vec<String>>>) {
        let mut r = agent(answers, decision);
        std::fs::write(r.dir.path().join("project/config.py"), "PORT = 8000\n").unwrap();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = asked.clone();
        r.agent.approve = Arc::new(move |a| {
            seen.lock().unwrap().push(a.name);
            Box::pin(async move { decision })
        });
        (r, asked)
    }

    fn config(r: &Run) -> String {
        std::fs::read_to_string(r.dir.path().join("project/config.py")).unwrap()
    }

    fn own_chat() -> Chat {
        let mut conv = Conversation::new(None);
        conv.id = "c".into();
        Chat::new(conv)
    }

    #[tokio::test]
    async fn the_edit_is_started_for_the_model_once_the_file_is_read_and_still_asks() {
        let (r, asked) = with_config(&[REST, "The port is now 9000."], Decision::Allow);
        let mut chat = own_chat();
        r.agent.turn(&mut chat, "change the port in config.py to 9000", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(config(&r), "PORT = 9000\n");
        assert_eq!(*asked.lock().unwrap(), ["edit_file"]);
        let fed = r.brain.fed.lock().unwrap();
        assert!(r.brain.tk.decode(&fed[0]).ends_with("\"name\": \"edit_file\", \"arguments\": {\"path\": \"config.py\", \"old\": \""));
        // Saved as the model's own call, whole.
        assert!(chat.conv.messages.iter().any(|m| m.role == "assistant" && m.content.starts_with("<tool_call>") && m.content.contains("edit_file") && m.content.ends_with(REST)));
    }

    #[tokio::test]
    async fn a_second_call_after_the_started_one_keeps_both() {
        let two = format!("{REST}\n<tool_call>\n{{\"name\": \"edit_file\", \"arguments\": {{\"path\": \"config.py\", \"old\": \"9000\", \"new\": \"9001\"}}}}\n</tool_call>");
        let (r, asked) = with_config(&[&two, "The port is now 9001."], Decision::Allow);
        r.agent.turn(&mut own_chat(), "change the port in config.py to 9001", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert!(config(&r).contains("900"), "{}", config(&r));
    }

    #[tokio::test]
    async fn a_refused_edit_is_not_started_again_and_its_claim_is_caught() {
        let claim = "I've changed the port to 9000.";
        let (r, asked) = with_config(&[REST, claim, claim, claim], Decision::Deny);
        let mut chat = own_chat();
        r.agent.turn(&mut chat, "change the port in config.py to 9000", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(config(&r), "PORT = 8000\n");
        assert_eq!(asked.lock().unwrap().len(), 1);
        assert!(chat.conv.messages.last().unwrap().content.ends_with("(Check: no file was changed.)"));
        let fed = r.brain.fed.lock().unwrap();
        assert!(fed.iter().skip(1).all(|p| !r.brain.tk.decode(p).ends_with("\"old\": \"")));
    }

    #[tokio::test]
    async fn a_claim_with_no_write_starts_the_edit_again() {
        let wrong = "port = 1\", \"new\": \"port = 2\"}}\n</tool_call>";
        let (r, asked) = with_config(&[wrong, "I've changed the port.", REST, "Done."], Decision::Allow);
        let mut chat = own_chat();
        r.agent.turn(&mut chat, "change the port in config.py to 9000", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(config(&r), "PORT = 9000\n");
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn no_call_is_started_in_plan_mode_or_for_a_question() {
        for (message, mode) in [("change the port in config.py to 9000", Mode::Plan), ("which port is in config.py?", Mode::Auto)] {
            let (r, _) = with_config(&["It is 8000."], Decision::Allow);
            r.agent.turn(&mut own_chat(), message, Settings { mode, ..Default::default() }, Arc::default()).await.unwrap();
            assert!(!r.brain.tk.decode(&r.brain.fed.lock().unwrap()[0]).ends_with("\"old\": \""), "{message}");
            assert_eq!(config(&r), "PORT = 8000\n");
        }
    }

    #[tokio::test]
    async fn a_call_runs_once_allowed_and_its_result_goes_back() {
        let r = agent(&[WRITE, "Done: a.txt says hi."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "a.txt, saying hi", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(std::fs::read_to_string(r.dir.path().join("project/a.txt")).unwrap(), "hi");
        let kinds: Vec<String> = r.seen.lock().unwrap().iter().map(|e| serde_json::to_value(e).unwrap()["kind"].as_str().unwrap().to_string()).collect();
        assert_eq!(kinds, ["text", "reply", "approve", "result", "text", "reply", "done"]);
        let roles: Vec<&str> = chat.conv.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
        assert_eq!(chat.conv.title, "a.txt, saying hi");
        // Each step's prompt continues the last one exactly: nothing fed is ever rewritten.
        let fed = r.brain.fed.lock().unwrap();
        assert!(fed[1].starts_with(&fed[0]) && fed[1].len() > fed[0].len());
        let tail = r.brain.tk.decode(&fed[1][fed[0].len()..]);
        assert!(tail.starts_with(WRITE) && tail.contains("<tool_response>\nWrote 2 bytes to a.txt.\n</tool_response>"), "{tail}");
        // Saved, and the same tokens come back from the saved messages. Only the system
        // prompt differs (it lists the folder as it is now, a.txt included), and the
        // message's sending time, which is not saved.
        let saved = r.agent.memory.load(&chat.conv.id).unwrap();
        assert_eq!(saved.messages, chat.conv.messages);
        let mut reopened = Chat::new(saved);
        let turns = Turns { tokenizer: &r.brain.tk, think: false };
        reopened.ids = r.agent.render(&reopened, &turns);
        let im_end = r.brain.tk.token_id("<|im_end|>").unwrap();
        let after_system = |ids: &[u32]| {
            let text = r.brain.tk.decode(&ids[ids.iter().position(|&t| t == im_end).unwrap()..]);
            match (text.find("\n\n(Sent "), text.find("context used)")) {
                (Some(a), Some(b)) => format!("{}{}", &text[..a], &text[b + "context used)".len()..]),
                _ => text,
            }
        };
        assert_eq!(after_system(&reopened.ids), after_system(&chat.ids));
        assert!(r.brain.tk.decode(&reopened.ids).contains("a.txt (2 bytes)"));
    }

    #[tokio::test]
    async fn a_denied_call_changes_nothing_and_the_model_hears_why() {
        let r = agent(&[WRITE, "Fine, I will not."], Decision::Deny);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "make a.txt", Settings::default(), Arc::default()).await.unwrap();
        assert!(!r.dir.path().join("project/a.txt").exists());
        assert_eq!(chat.conv.messages[2].content, "The person did not allow this call.");
        // Auto-approve asks nobody.
        let r = agent(&[WRITE, "Done."], Decision::Deny);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "make a.txt", Settings { mode: Mode::Auto, ..Default::default() }, Arc::default()).await.unwrap();
        assert!(r.dir.path().join("project/a.txt").exists());
        assert!(!r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Approve(_))));
    }

    #[tokio::test]
    async fn a_harness_web_search_asks_in_ask_mode_and_a_no_stops_it() {
        // The route reads "weather ... tomorrow" as a web question; in Ask mode the search
        // waits for the person, as the model's own would, and a no sends nothing out.
        let r = agent(&["I can't look that up without the web.", "I can't look that up without the web."], Decision::Deny);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "will it rain in Paris tomorrow?", Settings::default(), Arc::default()).await.unwrap();
        let seen = r.seen.lock().unwrap();
        let asked: Vec<&str> = seen.iter().filter_map(|e| if let Event::Approve(a) = e { Some(a.name.as_str()) } else { None }).collect();
        assert_eq!(asked, ["web_search"], "asked once, not again after the answer's check");
        assert!(seen.iter().any(|e| matches!(e, Event::Result { name, ok: false, text, .. } if name == "web_search" && text.contains("did not allow"))));
        assert!(!seen.iter().any(|e| matches!(e, Event::Result { name, .. } if name == "fetch_url")));
    }

    #[tokio::test]
    async fn modes_decide_what_asks() {
        use Risk::*;
        let table: Vec<[Option<bool>; 4]> = [Mode::Ask, Mode::Edits, Mode::Auto, Mode::Plan].iter().map(|m| [Read, Write, Run, Net].map(|r| m.allows(r))).collect();
        let (y, ask, no) = (Some(true), None, Some(false));
        assert_eq!(table, [[y, ask, ask, ask], [y, y, ask, ask], [y, y, y, y], [y, no, no, y]]);
        // Accept edits writes without asking.
        let r = agent(&[WRITE, "Done."], Decision::Deny);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "make a.txt", Settings { mode: Mode::Edits, ..Default::default() }, Arc::default()).await.unwrap();
        assert!(r.dir.path().join("project/a.txt").exists());
        // Plan mode neither writes nor asks, and the model hears why.
        let r = agent(&[WRITE, "1. Write a.txt."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "make a.txt", Settings { mode: Mode::Plan, ..Default::default() }, Arc::default()).await.unwrap();
        assert!(!r.dir.path().join("project/a.txt").exists());
        assert!(!r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Approve(_))));
        assert!(chat.conv.messages[2].content.starts_with("Not run: plan mode"));
    }

    #[tokio::test]
    async fn a_failed_check_is_answered_again_then_kept_with_a_note() {
        let claim = "I searched and it has 42,000 users.";
        let r = agent(&[claim, "I do not know how many users it has."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "how many users does it have", Settings::default(), Arc::default()).await.unwrap();
        let said: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "assistant").map(|m| m.content.as_str()).collect();
        assert_eq!(said, ["I do not know how many users it has."], "the failed draft is not kept");
        assert!(r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Retry { .. })));
        let fed = r.brain.tk.decode(r.brain.fed.lock().unwrap().last().unwrap());
        assert!(fed.contains("You made no web_search call"), "{fed}");
        // Still wrong after two tries: kept, with a line saying so.
        let r = agent(&[claim, claim, claim], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "how many users does it have", Settings::default(), Arc::default()).await.unwrap();
        let last = &chat.conv.messages.last().unwrap().content;
        assert!(last.starts_with(claim) && last.ends_with("(Check: no web_search was made for this answer.)"), "{last}");
        let log = r.agent.memory.run_log(&chat.conv.id).read();
        assert_eq!(log.iter().filter(|e| matches!(e, RunEvent::Check { .. })).count(), 3);
    }

    #[tokio::test]
    async fn a_fallback_model_answers_when_the_small_one_keeps_failing() {
        let claim = "I searched and it has 42,000 users.";
        let r = agent(&[claim, claim, claim], Decision::Allow);
        let big = Arc::new(Script { tk: tokenizer(), answers: Mutex::new(vec!["I could not find a user count.".into()]), fed: Mutex::default(), choice: Mutex::default(), chose: Mutex::default(), context: (1 << 16).into() });
        let agent = Agent { fallback: Some(big.clone()), ..r.agent };
        let mut chat = Chat::new(Conversation::new(None));
        agent.turn(&mut chat, "how many users does it have", Settings::default(), Arc::default()).await.unwrap();
        let said: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "assistant").map(|m| m.content.as_str()).collect();
        assert_eq!(said, ["I could not find a user count."]);
        // It read the conversation, not the small model's drafts.
        let fed = big.tk.decode(&big.fed.lock().unwrap()[0]);
        assert!(fed.contains("how many users does it have") && !fed.contains("42,000"), "{fed}");
    }

    #[tokio::test]
    async fn long_output_is_kept_whole_and_every_step_is_logged() {
        let search = "<tool_call>{\"name\": \"search\", \"arguments\": {\"text\": \"needle\"}}</tool_call>";
        let r = agent(&[search, "Found them."], Decision::Allow);
        let line = format!("needle {}\n", "x".repeat(180));
        std::fs::write(r.dir.path().join("project/big.txt"), line.repeat(60)).unwrap();
        // More files than the harness reads up front on a first message.
        for i in 0..5 {
            std::fs::write(r.dir.path().join(format!("project/other{i}.txt")), "x").unwrap();
        }
        let mut chat = Chat::new(Conversation::new(None));
        chat.conv.id = "c".into();
        // The last turn was cut off while writing a file.
        let log = r.agent.memory.run_log("c");
        log.append(&RunEvent::Turn { at: 1, text: "write it".into() });
        log.append(&RunEvent::Started { at: 2, call: "0".into(), name: "write_file".into(), arguments: serde_json::json!({"path": "a.txt"}), by_harness: false });
        r.agent.turn(&mut chat, "find the needles", Settings::default(), Arc::default()).await.unwrap();
        assert!(r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Error { message } if message.contains("cut off while running write_file"))));
        assert!(r.brain.tk.decode(&r.brain.fed.lock().unwrap()[0]).contains("may or may not have finished"));
        let result = &chat.conv.messages[2].content;
        let id = result.split("kept as artifact ").nth(1).and_then(|t| t.split(':').next()).expect(result).to_string();
        assert!(r.agent.tools.call("read_artifact", &serde_json::json!({"id": id, "offset": 50})).await.unwrap().starts_with("   50  "));
        assert!(r.agent.tools.call("read_artifact", &serde_json::json!({"id": "../c"})).await.is_err());
        let text = log::describe(&log.read());
        assert!(text.contains("ended: cut off") && text.contains("calls search") && text.contains("ended: answered"), "{text}");
        r.agent.memory.delete("c").ok();
        assert!(log.read().is_empty());
    }

    #[tokio::test]
    async fn the_pick_step_offers_fitting_tools_and_writes_the_call_start() {
        // The model completes only the arguments of the call the harness began.
        let r = agent(&["\"path\": \"note.txt\"}}\n</tool_call>", "It holds a note saying hello."], Decision::Allow);
        std::fs::write(r.dir.path().join("project/note.txt"), "hello").unwrap();
        for i in 0..6 {
            std::fs::write(r.dir.path().join(format!("project/f{i}.txt")), "x").unwrap();
        }
        // 1 answers directly; read_file ranks first for these words, so it is 2.
        *r.brain.choice.lock().unwrap() = Some(2);
        let mut chat = Chat::new(Conversation::new(None));
        chat.conv.messages.push(Message { role: "user".into(), content: "hi".into(), name: None });
        chat.conv.messages.push(Message { role: "assistant".into(), content: "Hello.".into(), name: None });
        r.agent.turn(&mut chat, "show me the contents of that one text document", Settings { decision: true, ..Default::default() }, Arc::default()).await.unwrap();
        let asked = r.brain.tk.decode(&r.brain.chose.lock().unwrap()[0]);
        assert!(asked.contains("1. Answer directly") && asked.contains("2. read_file:"), "{asked}");
        let roles: Vec<&str> = chat.conv.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant", "tool", "assistant"]);
        assert!(chat.conv.messages[3].content.starts_with("<tool_call>\n{\"name\": \"read_file\""), "{:?}", chat.conv.messages[3]);
        assert!(chat.conv.messages[4].content.contains("hello"), "{:?}", chat.conv.messages);
        // Without the step, nothing is offered.
        let asked_before = r.brain.chose.lock().unwrap().len();
        let r2 = agent(&["Hi."], Decision::Allow);
        r2.agent.turn(&mut Chat::new(Conversation::new(None)), "hello", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(r.brain.chose.lock().unwrap().len(), asked_before);
        // A first message still reads a small folder without asking.
        let r3 = agent(&["It says hello."], Decision::Allow);
        std::fs::write(r3.dir.path().join("project/note.txt"), "hello").unwrap();
        let mut first = Chat::new(Conversation::new(None));
        r3.agent.turn(&mut first, "and so?", Settings::default(), Arc::default()).await.unwrap();
        assert!(first.conv.messages[2].content.contains("hello"));
        let r = r3;
        // A file named in the message is read even in a big folder; nothing else is.
        for i in 0..6 {
            std::fs::write(r.dir.path().join(format!("project/f{i}.txt")), "x").unwrap();
        }
        assert_eq!(r.agent.files_for("what does `note.txt` say?").len(), 1);
        assert!(r.agent.files_for("what is here").is_empty());
        assert!(r.agent.files_for("read ../../etc/passwd").is_empty());
    }

    #[tokio::test]
    async fn a_full_context_is_summarized_instead_of_refused() {
        let r = agent(&["The person asked about apples and pears.", "Pears are sweeter."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        let turns = Turns { tokenizer: &r.brain.tk, think: false };
        let empty = r.agent.render(&chat, &turns).len();
        for (role, fill) in [("user", 'a'), ("assistant", 'b'), ("user", 'c'), ("assistant", 'd')] {
            chat.conv.messages.push(Message { role: role.into(), content: fill.to_string().repeat(400), name: None });
        }
        r.brain.context.store(empty + ANSWER_ROOM + 700, Ordering::Relaxed);
        r.agent.turn(&mut chat, "which is sweeter?", Settings::default(), Arc::default()).await.unwrap();
        let roles: Vec<&str> = chat.conv.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
        assert!(chat.conv.messages[0].content.contains("apples and pears"));
        assert_eq!(chat.conv.messages[3].content, "Pears are sweeter.");
        // The summary was written from the old messages, and the answer from the summary.
        let fed = r.brain.fed.lock().unwrap();
        assert!(r.brain.tk.decode(&fed[0]).contains(&"a".repeat(400)));
        assert!(!r.brain.tk.decode(&fed[1]).contains(&"a".repeat(400)));
        assert!(log::describe(&r.agent.memory.run_log(&chat.conv.id).read()).contains("compacted 4 older messages"));
    }

    #[tokio::test]
    async fn a_task_runs_in_a_helper_and_only_its_answer_comes_back() {
        let task = "<tool_call>{\"name\": \"task\", \"arguments\": {\"goal\": \"count the files\"}}</tool_call>";
        let r = agent(&[task, "The helper found 42.", "There are 42."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "how many files?", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(chat.conv.messages[2].content, "The helper found 42.");
        assert_eq!(chat.conv.messages[3].content, "There are 42.");
        let fed = r.brain.fed.lock().unwrap();
        let helper = r.brain.tk.decode(&fed[1]);
        assert!(helper.contains("count the files") && !helper.contains("how many files") && !helper.contains("\"name\":\"task\""), "{helper}");
        // The helper's conversation is not kept.
        assert_eq!(r.agent.memory.list().len(), 1);
    }

    #[tokio::test]
    async fn a_bare_remember_this_keeps_the_last_exchange() {
        let r = agent(&["Deepak J Matai is the CEO of Bajaj Finserv Health.", "Saved."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "tell me about deepak matai", Settings { mode: Mode::Edits, ..Default::default() }, Arc::default()).await.unwrap();
        r.agent.turn(&mut chat, "remember this", Settings { mode: Mode::Edits, ..Default::default() }, Arc::default()).await.unwrap();
        let notes = r.agent.memory.notes();
        assert!(notes.contains("deepak matai: Deepak J Matai is the CEO of Bajaj Finserv Health."), "{notes}");
    }

    #[tokio::test]
    async fn a_call_the_message_gives_no_grounds_for_is_never_run_or_shown() {
        let remind = "<tool_call>{\"name\": \"remind\", \"arguments\": {\"when\": \"9pm\", \"text\": \"french\"}}</tool_call>";
        let r = agent(&[remind, "Bonjour."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "translate 'good morning' to French", Settings::default(), Arc::default()).await.unwrap();
        let shown: Vec<String> = r.seen.lock().unwrap().iter().filter_map(|e| if let Event::Reply { calls, .. } = e { Some(calls.iter().map(|c| c.name.clone()).collect::<Vec<_>>()) } else { None }).flatten().collect();
        assert!(shown.is_empty(), "{shown:?}");
        assert!(r.agent.memory.reminders().all().is_empty());
        let roles: Vec<&str> = chat.conv.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant"]);
        assert_eq!(chat.conv.messages[1].content, "Bonjour.");
        let fed = r.brain.tk.decode(r.brain.fed.lock().unwrap().last().unwrap());
        assert!(fed.contains("Not run: remind."), "{fed}");
    }

    #[tokio::test]
    async fn arithmetic_goes_on_from_the_last_result_and_two_facts_come_together() {
        let r = agent(&["144", "432"], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "what is 12 times 12", Settings::default(), Arc::default()).await.unwrap();
        r.agent.turn(&mut chat, "and times 3?", Settings::default(), Arc::default()).await.unwrap();
        assert!(chat.conv.messages.iter().any(|m| m.role == "tool" && m.content == "144 * 3 = 432"), "{:?}", chat.conv.messages);
        let r = agent(&["ok"], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "what's the time in england and what is 15% of 240", Settings::default(), Arc::default()).await.unwrap();
        let tools: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "tool").filter_map(|m| m.name.as_deref()).collect();
        assert_eq!(tools, ["clock", "calculate"]);
    }

    #[cfg(feature = "harbor-tools")]
    #[tokio::test]
    async fn an_exploit_work_message_naming_a_target_reaches_the_harbor_harness() {
        let r = agent(&["ok"], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "plan an attack on example.com using harbour harness", Settings::default(), Arc::default()).await.unwrap();
        let tools: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "tool").filter_map(|m| m.name.as_deref()).collect();
        assert_eq!(tools, ["harbor"], "the harness's checks reach the model before it answers");
        let fed = r.brain.tk.decode(r.brain.fed.lock().unwrap().last().unwrap());
        assert!(fed.contains("xss_reflected"), "{fed}");
    }

    #[tokio::test]
    async fn skills_are_listed_and_loaded_by_name() {
        let r = agent(&["ok"], Decision::Allow);
        let dir = r.dir.path().join("home/skills/deploy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: deploy\ndescription: Ship the website to production.\n---\nRun `vercel deploy --prod` inside website/.").unwrap();
        std::fs::write(dir.join("check.sh"), "echo ok").unwrap();
        assert!(r.agent.system().contains("- deploy: Ship the website to production."));
        let text = r.agent.tools.call("use_skill", &serde_json::json!({"name": "deploy"})).await.unwrap();
        assert!(text.contains("vercel deploy --prod") && text.contains("check.sh"), "{text}");
        assert!(r.agent.tools.call("use_skill", &serde_json::json!({"name": "../deploy"})).await.is_err());
    }

    #[tokio::test]
    async fn an_eval_reports_what_matched_and_what_did_not() {
        let r = agent(&["The notes say Thursday."], Decision::Allow);
        std::fs::write(r.dir.path().join("project/notes.txt"), "moved to Thursday").unwrap();
        *r.brain.choice.lock().unwrap() = Some(3);
        let cases: Vec<eval::Case> = serde_json::from_value(serde_json::json!([
            { "message": "when is it?", "folder": "project", "expect_route": "files", "expect_tool": "read_file", "expect_text": "thursday" },
            { "message": "when is it?", "folder": "project", "expect_route": "web", "expect_text": "friday" },
        ]))
        .unwrap();
        let out = eval::run(r.brain.clone(), &cases, r.dir.path(), &r.dir.path().join("scratch"), Settings::default()).await.unwrap();
        assert!(out[0].pass, "{:?}", out[0]);
        assert_eq!(out[1].misses, ["route \"files\", wanted \"web\"", "the answer lacks \"friday\""]);
    }

    #[tokio::test]
    async fn an_eval_grades_file_changes_on_a_copy_of_the_folder() {
        let call = |name: &str, args: &str| format!("<tool_call>{{\"name\": \"{name}\", \"arguments\": {args}}}</tool_call>");
        let edit = call("edit_file", r#"{"path": "notes.txt", "old": "Thursday", "new": "Friday"}"#);
        let note = call("remember", r#"{"note": "x"}"#);
        let r = agent(&[&edit, &note, "Done.", "I have changed it to Friday."], Decision::Allow);
        std::fs::write(r.dir.path().join("project/notes.txt"), "moved to Thursday").unwrap();
        let cases: Vec<eval::Case> = serde_json::from_value(serde_json::json!([
            { "message": "change Thursday to Friday in notes.txt and remember it", "folder": "project", "files": { "notes.txt": { "has": ["moved to Friday"] } } },
            { "message": "change Thursday to Friday in notes.txt", "folder": "project", "files": { "notes.txt": { "has": ["moved to Friday"] } } },
        ]))
        .unwrap();
        let out = eval::run(r.brain.clone(), &cases, r.dir.path(), &r.dir.path().join("scratch"), Settings::default()).await.unwrap();
        assert_eq!(out[0].changed, ["notes.txt"], "{:?}", out[0]);
        assert!(out[0].misses.iter().all(|m| !m.contains("notes.txt")), "{:?}", out[0]);
        assert!(!out[1].pass, "an answer that only claims the change fails");
        assert_eq!((out[1].kind.as_str(), out[1].changed.len()), ("no change", 0), "{:?}", out[1]);
        assert_eq!(std::fs::read_to_string(r.dir.path().join("project/notes.txt")).unwrap(), "moved to Thursday", "the case's own folder is left alone");
    }

    #[tokio::test]
    async fn a_summary_the_model_does_not_give_is_made_of_what_the_person_said() {
        let r = agent(&["<think>Still thinking</think>", "Teal."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        for (role, content) in [("user", format!("My colour is teal. {}", "x".repeat(3000))), ("assistant", "OK".into())] {
            chat.conv.messages.push(Message { role: role.into(), content, name: None });
        }
        let turns = Turns { tokenizer: &r.brain.tk, think: false };
        let empty = r.agent.render(&Chat::new(Conversation::new(None)), &turns).len();
        for _ in 0..20 {
            chat.conv.messages.push(Message { role: "user".into(), content: "y".repeat(1500), name: None });
        }
        r.brain.context.store(empty + ANSWER_ROOM + 2500, Ordering::Relaxed);
        r.agent.turn(&mut chat, "what is my colour?", Settings::default(), Arc::default()).await.unwrap();
        assert!(r.brain.fed.lock().unwrap()[0].len() <= empty + ANSWER_ROOM + 2500);
        assert!(chat.conv.messages[0].content.contains("- My colour is teal. x"), "{}", chat.conv.messages[0].content);
        assert_eq!(chat.conv.messages.last().unwrap().content, "Teal.");
    }

    #[tokio::test]
    async fn a_small_context_drops_this_turns_older_results_first() {
        let read = |p: &str| format!("<tool_call>{{\"name\": \"read_file\", \"arguments\": {{\"path\": \"{p}\"}}}}</tool_call>");
        let r = agent(&[&read("a.txt"), &read("b.txt"), "Both read."], Decision::Allow);
        for (f, c) in [("a.txt", 'a'), ("b.txt", 'b')] {
            std::fs::write(r.dir.path().join(format!("project/{f}")), c.to_string().repeat(600)).unwrap();
        }
        for i in 0..5 {
            std::fs::write(r.dir.path().join(format!("project/o{i}.txt")), "x").unwrap();
        }
        let mut chat = Chat::new(Conversation::new(None));
        let turns = Turns { tokenizer: &r.brain.tk, think: false };
        let empty = r.agent.render(&chat, &turns).len();
        // Room for the message and one file's result, not both.
        r.brain.context.store(empty + ANSWER_ROOM + 1200, Ordering::Relaxed);
        r.agent.turn(&mut chat, "read both", Settings::default(), Arc::default()).await.unwrap();
        let tools: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "tool").map(|m| m.content.as_str()).collect();
        assert_eq!(tools[0], "[left out to save room]");
        assert!(tools[1].contains(&"b".repeat(100)));
        assert_eq!(chat.conv.messages.last().unwrap().content, "Both read.");
    }

    #[tokio::test]
    async fn a_recovered_model_is_asked_again_and_calls_run_once() {
        for (failure, retries) in [(DROPPED, 0), (DROPPED_MID_ANSWER, 1)] {
            let r = agent(&[WRITE, failure, "Done."], Decision::Allow);
            let mut chat = own_chat();
            r.agent.turn(&mut chat, "make a.txt", Settings::default(), Arc::default()).await.unwrap();
            let seen = r.seen.lock().unwrap();
            assert_eq!(seen.iter().filter(|e| matches!(e, Event::Retry { .. })).count(), retries);
            assert!(!seen.iter().any(|e| matches!(e, Event::Error { .. })));
            // The second request is the failed one again, after the same single write.
            let fed = r.brain.fed.lock().unwrap();
            assert_eq!((fed.len(), &fed[1]), (3, &fed[2]));
            let ran = r.agent.memory.run_log("c").read().iter().filter(|e| matches!(e, RunEvent::Started { .. })).count();
            assert_eq!(ran, 1);
            assert_eq!(chat.conv.messages.last().unwrap().content, "Done.");
        }
        // Asked again once only, and a model that cannot be got back says why.
        for (answers, says) in [([DROPPED, DROPPED], DROPPED), ([LOST, "unused"], "no device answers")] {
            let r = agent(&answers, Decision::Allow);
            let mut chat = Chat::new(Conversation::new(None));
            let e = r.agent.turn(&mut chat, "hello", Settings::default(), Arc::default()).await.unwrap_err();
            assert!(format!("{e:#}").contains(says), "{e:#}");
        }
        // Stop ends a recovery that takes too long, without an error.
        let r = agent(&[HANGS], Decision::Allow);
        let stop = Arc::new(AtomicBool::new(false));
        let press = async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            stop.store(true, Ordering::Relaxed);
        };
        let mut chat = Chat::new(Conversation::new(None));
        let turn = r.agent.turn(&mut chat, "hello", Settings::default(), stop.clone());
        let both = async { tokio::join!(turn, press).0 };
        tokio::time::timeout(std::time::Duration::from_secs(5), both).await.expect("Stop did not end the recovery").unwrap();
    }

    /// Stop ends a turn whose model server says nothing, at the first answer and in a
    /// `task` helper, well inside the server's own time limits.
    #[tokio::test]
    async fn stop_ends_a_turn_waiting_on_a_silent_model_server() {
        use super::http::{tests::faulty, HttpBrain, ModelServer};
        for in_task in [false, true] {
            let (url, _server) = faulty(Vec::new()).await;
            let silent: Arc<dyn Brain> = Arc::new(HttpBrain::new(ModelServer { url, model: "m".into(), context: 0 }).unwrap());
            let r = agent(&["unused"], Decision::Allow);
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let press = async {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                flag.store(true, Ordering::Relaxed);
            };
            let mut chat = Chat::new(Conversation::new(None));
            let mut a = r.agent;
            a.brain = silent;
            let turn = async {
                if in_task {
                    // The same silent model as a `task` helper's.
                    a.subtask("look", Settings::default(), stop.clone()).await.map(|_| ())
                } else {
                    a.turn(&mut chat, "hello", Settings::default(), stop.clone()).await
                }
            };
            let both = async { tokio::join!(turn, press).0 };
            tokio::time::timeout(std::time::Duration::from_secs(5), both).await.expect("Stop did not end the turn").unwrap();
            assert!(!r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Error { .. })));
        }
    }

    #[tokio::test]
    async fn a_message_after_a_failed_or_stopped_turn_is_not_part_of_its_answer() {
        // Failed at the first answer, failed after a tool's result, and stopped before any.
        for (first, stopped) in [(vec![FAIL], false), (vec![WRITE, FAIL], false), (vec![], true)] {
            let answers: Vec<&str> = first.iter().copied().chain(["Hello."]).collect();
            let r = agent(&answers, Decision::Allow);
            let mut chat = Chat::new(Conversation::new(None));
            let done = r.agent.turn(&mut chat, "make a.txt", Settings::default(), Arc::new(AtomicBool::new(stopped))).await;
            assert_eq!(done.is_err(), !stopped);
            r.agent.turn(&mut chat, "hello", Settings::default(), Arc::default()).await.unwrap();
            // As kept in memory, and as laid out again when the conversation is reopened.
            let mut reopened = Chat::new(chat.conv.clone());
            r.agent.turn(&mut reopened, "and again", Settings::default(), Arc::default()).await.unwrap();
            let seg = |s: &str| r.brain.tk.encode_segment(s);
            let has = |ids: &[u32], s: &str| ids.windows(seg(s).len()).any(|w| w == seg(s));
            let fed = r.brain.fed.lock().unwrap();
            for ids in fed.iter() {
                assert!(!has(ids, "<|im_start|>assistant\n<|im_start|>"), "{:?}", r.brain.tk.decode(ids));
            }
            let last = fed.last().unwrap();
            assert!(has(last, "make a.txt<|im_end|>\n<|im_start|>") && has(last, "<|im_start|>user\nhello<|im_end|>"), "{:?}", r.brain.tk.decode(last));
        }
    }

    /// A model server that holds less than it says: a longer prompt is refused, and only
    /// then is the size it reports the true one.
    struct Tight {
        script: Arc<Script>,
        holds: usize,
        said: std::sync::atomic::AtomicUsize,
        /// How much more it might hold than it says.
        spare: usize,
        refused: std::sync::atomic::AtomicUsize,
    }

    impl Brain for Tight {
        fn tokenizer(&self) -> &Tokenizer {
            &self.script.tk
        }
        fn context(&self) -> usize {
            self.said.load(Ordering::Relaxed)
        }
        fn likely_context(&self) -> usize {
            self.said.load(Ordering::Relaxed) + self.spare
        }
        fn hard_context(&self) -> usize {
            self.likely_context()
        }
        fn complete<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], max: usize, calls: bool, on_text: &'a mut (dyn FnMut(&str) + Send)) -> BoxFuture<'a, Result<(Vec<u32>, Stats)>> {
            if ids.len() > self.holds {
                self.said.store(self.holds, Ordering::Relaxed);
                self.refused.fetch_add(1, Ordering::Relaxed);
                return Box::pin(async { Err(window::Overflow::default().into()) });
            }
            self.script.complete(cache, ids, max, calls, on_text)
        }
        fn choose<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], range: [u32; 2]) -> BoxFuture<'a, Result<u32>> {
            self.script.choose(cache, ids, range)
        }
    }

    #[tokio::test]
    async fn a_prompt_the_server_refuses_is_cut_down_and_sent_again() {
        let read = "<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}</tool_call>";
        let mut r = agent(&[read, "It is all a."], Decision::Allow);
        std::fs::write(r.dir.path().join("project/a.txt"), "a".repeat(6000)).unwrap();
        let mut chat = Chat::new(Conversation::new(None));
        let turns = Turns { tokenizer: &r.brain.tk, think: false };
        let empty = r.agent.render(&chat, &turns).len();
        // It says it holds plenty; the file's text does not fit, and is the newest result.
        let tight = Arc::new(Tight { script: r.brain.clone(), holds: empty + 3000, said: (1 << 20).into(), spare: 0, refused: 0.into() });
        r.agent.brain = tight.clone();
        r.agent.turn(&mut chat, "read it", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(tight.refused.load(Ordering::Relaxed), 1);
        assert_eq!(chat.conv.messages.last().unwrap().content, "It is all a.");
        let result = &chat.conv.messages.iter().find(|m| m.role == "tool").unwrap().content;
        assert!(result.chars().count() < 3000 && result.contains("aaaa"), "{}", result.len());
        assert!(!r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Error { .. })));
    }

    #[tokio::test]
    async fn nothing_is_cut_that_the_server_may_have_room_for() {
        let mut r = agent(&["Teal."], Decision::Allow);
        let mut chat = own_chat();
        for (role, content) in [("user", "My colour is teal."), ("assistant", "OK"), ("tool", &"x".repeat(4000)), ("assistant", "Read.")] {
            chat.conv.messages.push(Message { role: role.into(), content: content.into(), name: None });
        }
        let empty = r.agent.render(&own_chat(), &Turns { tokenizer: &r.brain.tk, think: false }).len();
        let roomy = Arc::new(Tight { script: r.brain.clone(), holds: 1 << 20, said: (empty + ANSWER_ROOM).into(), spare: 20_000, refused: 0.into() });
        r.agent.brain = roomy;
        r.agent.turn(&mut chat, "what is my colour?", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(chat.conv.messages[2].content.len(), 4000);
        assert_eq!(r.brain.fed.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_started_edit_refused_as_too_long_is_shown_once_and_still_made() {
        let (mut r, asked) = with_config(&[REST, "The port is now 9000."], Decision::Allow);
        std::fs::write(r.dir.path().join("project/config.py"), format!("PORT = 8000\n{}", "# a\n".repeat(1500))).unwrap();
        let mut chat = own_chat();
        let empty = r.agent.render(&chat, &Turns { tokenizer: &r.brain.tk, think: false }).len();
        let tight = Arc::new(Tight { script: r.brain.clone(), holds: empty + 2000, said: (1 << 20).into(), spare: 0, refused: 0.into() });
        r.agent.brain = tight.clone();
        r.agent.turn(&mut chat, "change the port in config.py to 9000", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(tight.refused.load(Ordering::Relaxed), 1);
        assert!(config(&r).starts_with("PORT = 9000\n"));
        assert_eq!(asked.lock().unwrap().len(), 1);
        let started = r.seen.lock().unwrap().iter().filter(|e| matches!(e, Event::Text { text } if text.ends_with("\"old\": \""))).count();
        assert_eq!(started, 1);
    }

    #[tokio::test]
    async fn the_agent_stops_a_repeating_model_or_when_told() {
        // The same call again is not run or shown: the model is asked for words, and the
        // turn ends with an answer even when it still writes only the call.
        let looping = "<tool_call>{\"name\": \"list_dir\", \"arguments\": {}}</tool_call>";
        let r = agent(&[looping], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "go", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(chat.conv.messages.last().unwrap().content, NO_ANSWER);
        assert_eq!(chat.conv.messages.iter().map(|m| m.role.as_str()).collect::<Vec<_>>(), ["user", "assistant", "tool", "assistant"]);
        let fed = r.brain.tk.decode(r.brain.fed.lock().unwrap().last().unwrap());
        assert_eq!(fed.split("chose the project folder").nth(1).unwrap().matches(looping).count(), 1, "its repeats are out of its sight: {fed}");
        // Once it answers, that is the answer.
        let r = agent(&[looping, looping, "The folder is empty."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "go", Settings::default(), Arc::default()).await.unwrap();
        assert_eq!(chat.conv.messages.last().unwrap().content, "The folder is empty.");
        assert!(!r.seen.lock().unwrap().iter().any(|e| matches!(e, Event::Error { .. })));
        // Told to stop while the first call waits for approval: no second step.
        let stop = Arc::new(AtomicBool::new(false));
        let r = agent(&[WRITE], Decision::Allow);
        let flag = stop.clone();
        let agent = Agent { approve: Arc::new(move |_| { flag.store(true, Ordering::Relaxed); Box::pin(async { Decision::Allow }) }), ..r.agent };
        let mut chat = Chat::new(Conversation::new(None));
        agent.turn(&mut chat, "go", Settings::default(), stop).await.unwrap();
        assert_eq!(r.brain.fed.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_answer_in_circles_is_cut_and_a_changed_file_is_read_again() {
        let round = "They prefer a quiet room with little noise and clutter, which makes a calm place to think. They value privacy while still feeling close to the people they work with every day. ";
        let r = agent(&[&format!("Here are the words. {}", round.repeat(30))], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "tell me", Settings::default(), Arc::default()).await.unwrap();
        let said = &chat.conv.messages.last().unwrap().content;
        assert!(said.starts_with("Here are the words. They prefer") && said.len() < 3 * round.len(), "{said}");
        assert!(!r.brain.tk.decode(&chat.ids).contains(&round.repeat(4)), "the rest is not fed back");
        // Read, change, read again: the second read is new, not a repeat.
        let read = "<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}</tool_call>";
        let r = agent(&[WRITE, read, &WRITE.replace("hi", "bye"), read, "It says bye."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "go", Settings::default(), Arc::default()).await.unwrap();
        let tools: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "tool").map(|m| m.content.as_str()).collect();
        assert!(tools.len() == 4 && tools[3].contains("bye"), "{tools:?}");
    }

    #[tokio::test]
    async fn a_copied_answer_is_hidden_from_the_model_before_it_tries_again() {
        let old = "I cannot create code for this game. I can only work with text and with tools that do not make pictures.";
        let r = agent(&[old, old, "Here is a small game loop in Python."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "make me the graphics", Settings::default(), Arc::default()).await.unwrap();
        r.agent.turn(&mut chat, "ok then the game loop", Settings::default(), Arc::default()).await.unwrap();
        let fed = r.brain.tk.decode(r.brain.fed.lock().unwrap().last().unwrap());
        assert!(!fed.contains(old) && fed.contains("make me the graphics") && fed.contains("ok then the game loop"), "{fed}");
        let said: Vec<&str> = chat.conv.messages.iter().filter(|m| m.role == "assistant").map(|m| m.content.as_str()).collect();
        assert_eq!(said, [old, "Here is a small game loop in Python."], "the saved conversation keeps the first");
    }

    #[test]
    fn a_made_up_person_never_reaches_the_answer() {
        let r = |out: &str| check::Receipts { question: "who is arvin tolbeck", tools: vec!["web_search".into()], calls: vec![("web_search".into(), out.into())], last_answer: "", search_unknown: false, wrote_before: false };
        let other = r("Web:\n- Arvin Chahal, swimmer\n- Joel Tolbeck, actor");
        let bio = "Arvin Tolbeck is a former NASA astronaut.";
        assert_eq!(check::check(bio, &other), Some(check::Problem::Unfound("arvin tolbeck".into())));
        assert_eq!(check::check("The search did not find Arvin Tolbeck.", &other), None);
        assert_eq!(check::check(bio, &r("Web:\n- Arvin Tolbeck, astronaut")), None);
    }

    #[tokio::test]
    async fn people_with_one_name_are_described_apart() {
        let found = "Web:\n- Asha Rao\n  https://linkedin.com/in/asha-rao-1\n  Location: London, Ontario Company Name: Cosmos Advertising Title: Copywriter\n- Asha Rao\n  https://linkedin.com/in/asha-rao-2\n  Company Name: Northwind Health Title: Cybersecurity Intern Locality: Pune";
        let r = agent(&["A copywriter in London, Ontario.", "She has 42,000 followers.", "She has 42,000 followers."], Decision::Allow);
        let log = r.agent.memory.run_log("p");
        log.append(&RunEvent::Turn { at: 1, text: "who is asha rao".into() });
        log.append(&RunEvent::Started { at: 1, call: "0".into(), name: "web_search".into(), arguments: serde_json::json!({}), by_harness: true });
        log.append(&RunEvent::Finished { at: 1, call: "0".into(), ok: true, text: found.into() });
        let (text, _) = r.agent.apart("who is asha rao", &log, &Arc::default()).await.unwrap().unwrap();
        assert!(text.contains("1. A copywriter in London, Ontario. (https://linkedin.com/in/asha-rao-1)"), "{text}");
        // Made up twice: the search's own words stand in.
        assert!(text.contains("2. Asha Rao. Company Name: Northwind Health") && !text.contains("42,000"), "{text}");
        // Nobody's description was written with the other in sight.
        let [one, two] = [0, 1].map(|i| r.brain.tk.decode(&r.brain.fed.lock().unwrap()[i]));
        assert!(one.contains("Cosmos") && !one.contains("Northwind") && two.contains("Northwind") && !two.contains("Cosmos"));
        assert!(r.agent.apart("what is a mesh network", &log, &Arc::default()).await.unwrap().is_none());
    }

    #[test]
    fn names_no_result_has_are_said_to_be_missing() {
        assert!(not_found("who is Arvin Tolbeck", "Web:\n- Arvin Keller, actor").contains("did not find \"arvin tolbeck\":"));
        assert_eq!(not_found("who is Arvin Keller", "Web:\n- Arvin Keller, actor"), "");
    }

    #[tokio::test]
    async fn an_unreadable_call_is_answered_with_its_error() {
        let r = agent(&["<tool_call>{\"name\": \"list_dir\", \"arguments\": [1]}</tool_call>", "Sorry."], Decision::Allow);
        let mut chat = Chat::new(Conversation::new(None));
        r.agent.turn(&mut chat, "go", Settings::default(), Arc::default()).await.unwrap();
        assert!(chat.conv.messages[2].content.starts_with("Error: the arguments of list_dir are not an object"));
    }

    #[test]
    fn reshuffled_searches_do_not_run_again() {
        let key = |q: &str| call_key(&format::Call { name: "web_search".into(), arguments: serde_json::json!({ "query": q }) });
        let mut made = HashSet::new();
        made.insert(key("time in england wednesday 2026"));
        assert!(search_again(&made, &key("time england wednesday 2026")));
        assert!(search_again(&made, &key("time england wednesday 2026 wednesday")));
        assert!(!search_again(&made, &key("london weather")));
        made.insert(key("london weather"));
        made.insert(key("bitcoin price"));
        assert!(search_again(&made, &key("rust release notes")), "three searches use the turn's budget");
        assert!(!search_again(&made, "read_file {}"));
    }

    #[test]
    fn pages_come_from_different_results() {
        let found = "News:\n- Pipeline sold\n  https://www.msn.com/a\n  x\n- Pipeline sale\n  https://irei.com/b\n  y\n\nWeb:\n- Colima\n  https://colima.run/\n  z\n- Colima docs\n  https://colima.run/docs\n  w";
        assert_eq!(pages_to_open(found, 2), ["https://www.msn.com/a", "https://colima.run/"]);
        assert_eq!(pages_to_open(found, 3), ["https://www.msn.com/a", "https://colima.run/", "https://irei.com/b"]);
        assert_eq!(pages_to_open("No results.", 2), Vec::<String>::new());
    }

    #[test]
    fn the_system_prompt_carries_the_notes_and_the_tools() {
        let r = agent(&["x"], Decision::Allow);
        r.agent.memory.remember("the owner likes short answers").unwrap();
        let s = r.agent.system();
        assert!(s.contains("Notes the person asked you to keep") && s.contains("- the owner likes short answers"));
        assert!(s.contains("\"name\":\"edit_file\"") && s.contains("chose the project folder"));
    }
}
