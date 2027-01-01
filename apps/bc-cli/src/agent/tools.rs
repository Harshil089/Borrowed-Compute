//! What the agent can do. Each tool has a risk level, which decides whether the person is
//! asked first (see `Policy` in the parent module).
//!
//! File tools work only inside the conversation's folder: every path is resolved against
//! it, and anything that leads out (`..`, an absolute path, a symlink) is refused. That is
//! a trust boundary: the model's arguments are untrusted input.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::{json, Value};

use super::format::ToolSpec;
use super::memory::Memory;

/// Most characters of a command's output or a page the model sees.
pub const OUTPUT_CHARS: usize = 4000;
/// Most characters `read_file` returns at once; the model pages on with `offset`.
const READ_CHARS: usize = 8000;
const READ_LINES: usize = 200;
const LIST_ENTRIES: usize = 200;
const SEARCH_HITS: usize = 50;
const NEWS_RESULTS: usize = 5;
const FILE_BYTES: u64 = 1 << 20;
/// Files looked through for a question about the folder, and the largest of them.
const RANKED_FILES: usize = 2000;
const RANKED_BYTES: u64 = 256 << 10;
/// A folder of at most this much is read whole.
const WHOLE_FILES: usize = 8;
const WHOLE_CHARS: usize = 12_000;
/// Most of a page read: some put their text after a megabyte of styles and data.
const PAGE_BYTES: usize = 4 << 20;
/// A page with less text than this is most likely an empty shell that its scripts fill.
const THIN_PAGE: usize = 500;
/// A focused page read: this many passages of about this many characters.
const PASSAGES: usize = 8;
const PASSAGE_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Looks only: never asks.
    Read,
    /// Changes files in the folder, or the notes.
    Write,
    /// Runs a command on a device.
    Run,
    /// Reaches the internet.
    Net,
}

/// A command for a device to run on a copy of the folder.
#[derive(Debug, Clone)]
pub struct RunRequest {
    pub folder: PathBuf,
    pub argv: Vec<String>,
    /// A device name from [`Tools::devices`]; `None` is the first (this computer, when it
    /// can run jobs).
    pub device: Option<String>,
}

/// Runs a command and returns its exit code and output. The app provides it: on this
/// computer in its job sandbox, or on a paired device as a job.
pub type Runner = Arc<dyn Fn(RunRequest) -> BoxFuture<'static, Result<(i32, String)>> + Send + Sync>;

/// Opens a page in a browser engine and gives its text once its scripts have run. The app
/// provides it, and keeps the page away from this computer and the home network.
pub type Renderer = Arc<dyn Fn(reqwest::Url) -> BoxFuture<'static, Result<String>> + Send + Sync>;

/// The tools one conversation has.
#[derive(Clone)]
pub struct Tools {
    /// The folder file tools work in, canonical; `None` leaves them out.
    pub root: Option<PathBuf>,
    pub memory: Memory,
    /// The conversation using them, left out of `recall`.
    pub conversation: String,
    pub runner: Option<Runner>,
    /// For pages that are empty, or refused, without a browser.
    pub renderer: Option<Renderer>,
    /// Devices `run` can use, the default first.
    pub devices: Vec<String>,
    /// The person's MCP servers, whose tools are named `<server>__<tool>`.
    pub mcp: Vec<Arc<super::mcp::McpServer>>,
    /// Whether `task` may hand work to a sub-agent; a sub-agent's own tools leave it out.
    pub subagents: bool,
}

/// MCP tools listed in the prompt; past this many, the prompt lists `find_tools` instead
/// and the model looks up the ones it needs, so the prompt stays small and cached.
const MCP_LISTED: usize = 30;
const FOUND_TOOLS: usize = 8;

fn spec(name: &str, description: &str, properties: Value, required: &[&str]) -> ToolSpec {
    ToolSpec { name: name.into(), description: description.into(), parameters: json!({ "type": "object", "properties": properties, "required": required }) }
}

impl Tools {
    pub fn new(root: Option<&Path>, memory: Memory, conversation: String, runner: Option<Runner>, devices: Vec<String>) -> Result<Self> {
        let root = match root {
            Some(r) => Some(r.canonicalize().with_context(|| format!("the folder {} is not there", r.display()))?),
            None => None,
        };
        Ok(Tools { root, memory, conversation, runner, renderer: None, devices, mcp: Vec::new(), subagents: true })
    }

    /// The tools this conversation offers the model.
    pub fn specs(&self) -> Vec<ToolSpec> {
        let p = |d: &str| json!({ "type": "string", "description": d });
        let mut out = Vec::new();
        if self.root.is_some() {
            out.push(spec("list_dir", "List the files and folders in a folder of the project.", json!({ "path": p("Folder, relative to the project. Default: the project itself.") }), &[]));
            out.push(spec(
                "read_file",
                "Read a text file of the project, with line numbers. Long files come a part at a time: ask again with a later offset.",
                json!({ "path": p("File, relative to the project."), "offset": { "type": "integer", "description": "First line to read, from 1." }, "limit": { "type": "integer", "description": "Lines to read, at most 200." } }),
                &["path"],
            ));
            out.push(spec("search", "Find lines containing some text (any case) in the project's files.", json!({ "text": p("The text to find."), "path": p("Folder or file to search, relative to the project. Default: all of it.") }), &["text"]));
            out.push(spec("write_file", "Create or replace a file of the project with this content.", json!({ "path": p("File, relative to the project."), "content": p("The whole new content.") }), &["path", "content"]));
            out.push(spec(
                "edit_file",
                "Replace one exact piece of text in a file of the project. The old text must appear exactly once: include enough of the lines around it.",
                json!({ "path": p("File, relative to the project."), "old": p("The exact text to replace."), "new": p("The text to put there.") }),
                &["path", "old", "new"],
            ));
            if self.runner.is_some() && !self.devices.is_empty() {
                out.push(spec(
                    "run",
                    "Run a command (a build, tests, a script) on a copy of the project and get its output. Changes the command makes to files are not kept; change files with write_file or edit_file.",
                    json!({ "command": p("The command, such as `cargo test` or `npm run build`."), "device": { "type": "string", "enum": self.devices, "description": format!("Where to run it. Default: {}.", self.devices[0]) } }),
                    &["command"],
                ));
            }
        }
        out.push(spec(
            "read_artifact",
            "Read more of a long tool output that was kept whole as an artifact, with line numbers.",
            json!({ "id": p("The artifact's id, as the clipped output names it."), "offset": { "type": "integer", "description": "First line to read, from 1." } }),
            &["id"],
        ));
        out.push(spec("clock", "The exact time now in a city or country, from the timezone database. Use it for any question about the time somewhere.", json!({ "place": p("A city or country, such as London or Japan. Empty: here.") }), &[]));
        out.push(spec("calculate", "Work out arithmetic exactly: + - * / ^, brackets, percentages.", json!({ "expression": p("Such as (17 * 23) + 4 or 15% of 240.") }), &["expression"]));
        out.push(spec("web_search", "Search the web. Gives titles, addresses and snippets of the top results; read one in full with fetch_url.", json!({ "query": p("What to search for.") }), &["query"]));
        out.push(spec(
            "fetch_url",
            "Read a web page (https) as text. With focus, only the passages about it.",
            json!({ "url": p("The https address."), "focus": p("What you are looking for on the page (optional).") }),
            &["url"],
        ));
        out.push(spec("recall", "Search the past conversations for something said before.", json!({ "query": p("Words to look for.") }), &["query"]));
        #[cfg(feature = "harbor-tools")]
        out.push(super::harbor::spec());
        out.push(spec(
            "remind",
            "Set a reminder: the app shows it as a notification at that time.",
            json!({ "when": p("When, such as 21:00, 9pm, in 20 minutes, tomorrow 9am or 2026-11-24 09:00."), "text": p("What to remind the person of.") }),
            &["when", "text"],
        ));
        out.push(spec("remember", "Keep a short note for every future conversation: a fact about the person, a preference, a decision.", json!({ "note": p("The note, one line.") }), &["note"]));
        let skills = self.memory.skills();
        if !skills.is_empty() {
            out.push(spec("use_skill", "Load one of the person's skills (listed in the prompt): its instructions in full.", json!({ "name": p("The skill's name.") }), &["name"]));
        }
        if self.subagents {
            out.push(spec(
                "task",
                "Hand a self-contained part of the work to a helper with the same tools and a fresh context: research, reading many files, a long check. Only its final answer comes back.",
                json!({ "goal": p("What the helper should find or do, and what to answer with; it sees nothing of this conversation.") }),
                &["goal"],
            ));
        }
        let mcp: Vec<&ToolSpec> = self.mcp.iter().flat_map(|s| &s.tools).collect();
        if mcp.len() <= MCP_LISTED {
            out.extend(mcp.into_iter().cloned());
        } else {
            out.push(spec(
                "find_tools",
                &format!("Find tools from the person's {} other tools (their MCP servers) by what they do; then call one by the name this gives.", mcp.len()),
                json!({ "query": p("What the tool should do.") }),
                &["query"],
            ));
        }
        out
    }

    fn server(&self, name: &str) -> Option<(&super::mcp::McpServer, String)> {
        let (server, tool) = name.split_once("__")?;
        self.mcp.iter().find(|s| s.name == server).map(|s| (s.as_ref(), tool.to_string()))
    }

    pub fn risk(&self, name: &str) -> Risk {
        if let Some((server, _)) = self.server(name) {
            // An MCP server is a program of the person's; only they know what it does.
            return if server.read_only { Risk::Read } else { Risk::Run };
        }
        match name {
            "write_file" | "edit_file" | "remember" | "remind" => Risk::Write,
            "run" => Risk::Run,
            "fetch_url" | "web_search" => Risk::Net,
            // The harness's own checks, over its own transports; the name-only risk
            // cannot tell a probe from a listing, so the higher level covers all three.
            #[cfg(feature = "harbor-tools")]
            "harbor" => Risk::Net,
            _ => Risk::Read,
        }
    }

    /// MCP tools matching `query`, with their parameters, for `find_tools`.
    fn find_tools(&self, query: &str) -> String {
        let all: Vec<&ToolSpec> = self.mcp.iter().flat_map(|s| &s.tools).collect();
        let docs: Vec<Vec<String>> = all.iter().map(|t| super::memory::words(&format!("{} {}", t.name.replace("__", " ").replace('_', " "), t.description))).collect();
        let hits = super::memory::bm25(&super::memory::words(query), &docs, FOUND_TOOLS);
        if hits.is_empty() {
            return "No tool matches; try other words.".into();
        }
        hits.iter().map(|&i| json!({ "name": all[i].name, "description": all[i].description, "parameters": all[i].parameters }).to_string()).collect::<Vec<_>>().join("\n")
    }

    /// Runs one call; the error is what the model is told.
    pub async fn call(&self, name: &str, args: &Value) -> Result<String> {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str().map(String::from).or_else(|| (!v.is_null()).then(|| v.to_string())));
        let need = |k: &str| s(k).with_context(|| format!("{name} needs \"{k}\""));
        let num = |k: &str| s(k).and_then(|v| v.trim().parse::<usize>().ok());
        match name {
            "list_dir" => self.list_dir(&s("path").unwrap_or_else(|| ".".into())),
            "read_file" => self.read_file(&need("path")?, num("offset").unwrap_or(1), num("limit").unwrap_or(READ_LINES)),
            "search" => self.search(&need("text")?, &s("path").unwrap_or_else(|| ".".into())),
            "write_file" => {
                let path = self.resolve(&need("path")?)?;
                let content = need("content")?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&path, &content)?;
                Ok(format!("Wrote {} bytes to {}.", content.len(), self.shown(&path)))
            }
            "edit_file" => {
                let path = self.resolve(&need("path")?)?;
                let (old, new) = (need("old")?, need("new")?);
                // "Edited" must mean the file is different now.
                if old == new {
                    bail!("the old and new text are the same, so nothing would change");
                }
                let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", self.shown(&path)))?;
                match text.matches(old.as_str()).count() {
                    0 => bail!("the old text is not in {}; read the file and copy it exactly", self.shown(&path)),
                    1 => {
                        std::fs::write(&path, text.replacen(old.as_str(), &new, 1))?;
                        Ok(format!("Edited {}.", self.shown(&path)))
                    }
                    n => bail!("the old text is in {} {n} times; include more of the lines around it", self.shown(&path)),
                }
            }
            "run" => {
                let runner = self.runner.clone().context("running commands is not available here")?;
                let folder = self.root.clone().context("choose a folder first")?;
                let argv = crate::flows::split_command(&need("command")?)?;
                let device = s("device").filter(|d| !d.is_empty());
                if let Some(d) = &device {
                    if !self.devices.contains(d) {
                        bail!("no device called {d}; use one of: {}", self.devices.join(", "));
                    }
                }
                let (code, out) = runner(RunRequest { folder, argv, device }).await?;
                // Long output is kept whole as an artifact by the agent, which clips it.
                Ok(format!("Exit code {code}.\n{out}"))
            }
            "fetch_url" => {
                let page = fetch(&need("url")?, self.renderer.as_ref()).await?;
                Ok(match s("focus").filter(|f| !f.trim().is_empty()) {
                    Some(f) => passages(&page, &f),
                    None => page,
                })
            }
            "clock" => super::facts::clock(&s("place").unwrap_or_default(), chrono::Utc::now()),
            "calculate" => super::facts::calculate(&need("expression")?),
            "web_search" => web_search(&need("query")?).await,
            "read_artifact" => self.read_artifact(&need("id")?, num("offset").unwrap_or(1), READ_LINES),
            "recall" => Ok(self.memory.recall(&need("query")?, Some(&self.conversation))),
            "remind" => self.memory.reminders().add(&need("when")?, &need("text")?),
            "remember" => {
                self.memory.remember(&need("note")?)?;
                Ok("Noted.".to_string())
            }
            "find_tools" => Ok(self.find_tools(&need("query")?)),
            "use_skill" => self.memory.skill(&need("name")?),
            #[cfg(feature = "harbor-tools")]
            "harbor" => super::harbor::call(args).await,
            _ => match self.server(name) {
                Some((server, tool)) => server.call(&tool, args).await,
                None => bail!("there is no tool called {name}"),
            },
        }
    }

    /// `path` inside the folder, or an error if it leads out.
    pub fn resolve(&self, path: &str) -> Result<PathBuf> {
        let root = self.root.as_ref().context("no folder is open for file tools")?;
        let p = Path::new(path.trim());
        let rel = if p.is_absolute() { p.strip_prefix(root).map_err(|_| anyhow::anyhow!("{path} is outside the project"))? } else { p };
        // Lexically first: `..` may not climb above the folder.
        let mut out = root.clone();
        for c in rel.components() {
            match c {
                Component::Normal(x) => out.push(x),
                Component::CurDir => {}
                Component::ParentDir => {
                    if out == *root {
                        bail!("{path} is outside the project");
                    }
                    out.pop();
                }
                _ => bail!("{path} is outside the project"),
            }
        }
        // Then on disk: the deepest part that exists, symlinks followed, must still be inside.
        let mut existing = out.as_path();
        while !existing.exists() {
            existing = existing.parent().context("no such place")?;
        }
        if !existing.canonicalize()?.starts_with(root) {
            bail!("{path} leads outside the project");
        }
        Ok(out)
    }

    fn shown(&self, path: &Path) -> String {
        let root = self.root.as_deref().unwrap_or(Path::new(""));
        let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        if rel.is_empty() { ".".into() } else { rel }
    }

    pub fn list_dir(&self, path: &str) -> Result<String> {
        let dir = self.resolve(path)?;
        let mut entries: Vec<(bool, String, u64)> = std::fs::read_dir(&dir)
            .with_context(|| format!("{} is not a folder", self.shown(&dir)))?
            .flatten()
            .filter(|e| e.file_name() != ".git")
            .map(|e| {
                let meta = e.metadata().ok();
                (meta.as_ref().is_some_and(|m| m.is_dir()), e.file_name().to_string_lossy().into_owned(), meta.map_or(0, |m| m.len()))
            })
            .collect();
        entries.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let total = entries.len();
        let mut out: Vec<String> = entries.into_iter().take(LIST_ENTRIES).map(|(d, n, len)| if d { format!("{n}/") } else { format!("{n} ({len} bytes)") }).collect();
        if total > LIST_ENTRIES {
            out.push(format!("… and {} more", total - LIST_ENTRIES));
        }
        Ok(if out.is_empty() { "The folder is empty.".into() } else { out.join("\n") })
    }

    fn read_file(&self, path: &str, offset: usize, limit: usize) -> Result<String> {
        let file = self.resolve(path)?;
        let bytes = std::fs::read(&file).with_context(|| format!("cannot read {}", self.shown(&file)))?;
        if bytes.contains(&0) {
            bail!("{} is not a text file", self.shown(&file));
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut out = numbered(&text, &self.shown(&file), offset, limit);
        // A table's figures come with its first page, worked out over every row.
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if offset <= 1 && (ext == "csv" || ext == "tsv") {
            if let Some(stats) = super::facts::table_stats(&text, ext == "tsv") {
                out.push_str(&format!("\n\n{stats}"));
            }
        }
        Ok(out)
    }

    /// The rest of a long tool output the agent kept (see `Agent::run_call`).
    fn read_artifact(&self, id: &str, offset: usize, limit: usize) -> Result<String> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("no artifact called {id}");
        }
        let file = self.memory.run_log(&self.conversation).artifacts().join(format!("{id}.txt"));
        let text = std::fs::read_to_string(&file).with_context(|| format!("no artifact called {id} in this conversation"))?;
        Ok(numbered(&text, &format!("artifact {id}"), offset, limit))
    }

    /// Every text file under the folder, hidden and ignored ones left out, by its path.
    fn texts(&self) -> Vec<(String, String)> {
        let Some(root) = &self.root else { return Vec::new() };
        let mut files: Vec<(String, String)> = ignore::WalkBuilder::new(root)
            .build()
            .flatten()
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()) && e.metadata().is_ok_and(|m| m.len() <= RANKED_BYTES))
            .take(RANKED_FILES)
            .filter_map(|e| std::fs::read_to_string(e.path()).ok().filter(|t| !t.contains('\0')).map(|t| (self.shown(e.path()), t)))
            .collect();
        files.sort();
        files
    }

    /// The files of a folder small enough to read whole.
    pub fn whole_folder(&self) -> Option<Vec<String>> {
        let files = self.texts();
        (!files.is_empty() && files.len() <= WHOLE_FILES && files.iter().map(|f| f.1.len()).sum::<usize>() <= WHOLE_CHARS).then(|| files.into_iter().map(|f| f.0).collect())
    }

    /// The files that hold most of `question`'s words, best first, each with the line to
    /// read from; none when no file holds two of them and two thirds of them.
    pub fn files_about(&self, question: &str, k: usize) -> Vec<(String, usize)> {
        let mut terms: Vec<String> = super::memory::words(question).iter().filter(|w| w.len() >= 3).map(|w| super::memory::stem(w).to_string()).collect();
        terms.sort();
        terms.dedup();
        let files = self.texts();
        let holds = |text: &str| -> Vec<bool> {
            let words = super::memory::words(text);
            terms.iter().map(|t| words.iter().any(|w| w.starts_with(t.as_str()))).collect()
        };
        let held: Vec<Vec<bool>> = files.iter().map(|(path, text)| holds(&format!("{path}\n{text}"))).collect();
        let rarity: Vec<f64> = (0..terms.len()).map(|i| (1.0 + files.len() as f64 / (1.0 + held.iter().filter(|h| h[i]).count() as f64)).ln()).collect();
        let mut found: Vec<(f64, usize)> = held
            .iter()
            .enumerate()
            .filter(|(_, h)| { let n = h.iter().filter(|x| **x).count(); n >= 2 && n * 3 >= terms.len() * 2 })
            .map(|(i, h)| (h.iter().zip(&rarity).filter(|(x, _)| **x).map(|(_, r)| r).sum(), i))
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        found
            .into_iter()
            .take(k)
            .map(|(_, i)| {
                let (path, text) = &files[i];
                // A long file from just above the lines that match most.
                let from = if text.len() <= OUTPUT_CHARS {
                    1
                } else {
                    let lines: Vec<f64> = text.lines().map(|l| holds(l).iter().zip(&rarity).filter(|(x, _)| **x).map(|(_, r)| r).sum()).collect();
                    let best = lines.windows(20.min(lines.len())).map(|w| w.iter().sum::<f64>()).enumerate().fold((0, 0.0), |b, (i, s)| if s > b.1 { (i, s) } else { b }).0;
                    best.saturating_sub(5) + 1
                };
                (path.clone(), from)
            })
            .collect()
    }

    fn search(&self, text: &str, path: &str) -> Result<String> {
        let start = self.resolve(path)?;
        let needle = text.to_lowercase();
        if needle.is_empty() {
            bail!("search needs some text");
        }
        let mut hits = Vec::new();
        for entry in ignore::WalkBuilder::new(&start).build().flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) || entry.metadata().map_or(true, |m| m.len() > FILE_BYTES) {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else { continue };
            if bytes.contains(&0) {
                continue;
            }
            for (i, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if line.to_lowercase().contains(&needle) {
                    hits.push(format!("{}:{}: {}", self.shown(entry.path()), i + 1, super::format::clip(line.trim(), 200)));
                    if hits.len() >= SEARCH_HITS {
                        hits.push(format!("[stopped at {SEARCH_HITS} matches; search a smaller folder]"));
                        return Ok(hits.join("\n"));
                    }
                }
            }
        }
        Ok(if hits.is_empty() { format!("No line contains \"{text}\".") } else { hits.join("\n") })
    }
}

/// Lines `offset..` of a text, numbered, within [`READ_LINES`] and [`READ_CHARS`].
fn numbered(text: &str, name: &str, offset: usize, limit: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let first = offset.max(1);
    let mut out = String::new();
    let mut last = first - 1;
    for (i, line) in lines.iter().enumerate().skip(first - 1).take(limit.clamp(1, READ_LINES)) {
        let l = format!("{:>5}  {line}\n", i + 1);
        if out.len() + l.len() > READ_CHARS {
            break;
        }
        out.push_str(&l);
        last = i + 1;
    }
    if lines.is_empty() {
        return format!("{name} is empty.");
    }
    if last < lines.len() {
        out.push_str(&format!("[lines {first}–{last} of {}; read on with offset {}]", lines.len(), last + 1));
    }
    out
}

/// `text` in blocks of whole lines, of about [`PASSAGE_CHARS`] characters.
fn blocks(text: &str) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    let mut block = String::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !block.is_empty() && block.len() + line.len() > PASSAGE_CHARS {
            blocks.push(std::mem::take(&mut block));
        }
        block.push_str(line);
        block.push('\n');
    }
    if !block.is_empty() {
        blocks.push(block);
    }
    blocks
}

/// The part of `text` that matches `focus` best: a search result's snippet.
pub(super) fn best_passage(text: &str, focus: &str) -> String {
    let mut blocks = blocks(text);
    let docs: Vec<Vec<String>> = blocks.iter().map(|b| super::memory::words(b)).collect();
    let best = super::memory::bm25(&super::memory::words(focus), &docs, 1).first().copied().unwrap_or(0);
    if blocks.is_empty() { String::new() } else { super::format::clip(blocks.swap_remove(best).trim(), PASSAGE_CHARS) }
}

/// The passages of a page that match `focus` best (BM25 over its blocks), in page order. A small model given a whole page answers from its first lines, which on most
/// sites are menus and lists; given these, it answers from what the question is about.
fn passages(page: &str, focus: &str) -> String {
    let blocks = blocks(page);
    if blocks.len() <= PASSAGES {
        return page.to_string();
    }
    let docs: Vec<Vec<String>> = blocks.iter().map(|b| super::memory::words(b)).collect();
    let mut best = super::memory::bm25(&super::memory::words(focus), &docs, PASSAGES);
    if best.is_empty() {
        return page.to_string();
    }
    best.sort();
    let title = blocks[0].lines().next().unwrap_or("");
    format!("{title}\n[The {} passages of this page about \"{}\", in page order]\n\n{}", best.len(), focus.trim(), best.iter().map(|&i| blocks[i].trim()).collect::<Vec<_>>().join("\n…\n"))
}

/// A web page as text: https and the public internet only. A page that needs its scripts,
/// or answers only browsers, is opened in the app's browser engine when there is one.
async fn fetch(url: &str, renderer: Option<&Renderer>) -> Result<String> {
    let parsed = reqwest::Url::parse(url.trim()).context("not a web address")?;
    check_url(&parsed)?;
    let plain = download(parsed.clone()).await;
    match renderer {
        Some(render) if wants_browser(&plain) => fuller(plain, render(parsed).await),
        _ => plain,
    }
}

/// Whether a browser may get more of a page than `plain` has: it is nearly empty, or the
/// site answered with an error. A site that cannot be reached is no different in one.
fn wants_browser(plain: &Result<String>) -> bool {
    match plain {
        Ok(text) => text.len() < THIN_PAGE,
        Err(e) => !e.downcast_ref::<reqwest::Error>().is_some_and(reqwest::Error::is_connect),
    }
}

/// The browser's text if it says more. Little text after an error is a bot check or an
/// error page: the error itself says more.
fn fuller(plain: Result<String>, rendered: Result<String>) -> Result<String> {
    match rendered {
        Ok(text) if text.len() > plain.as_ref().map_or(THIN_PAGE, String::len) => Ok(text),
        _ => plain,
    }
}

/// Whether an address is on the public internet. Everything else (this computer, the home
/// network, link-local, carrier NAT, multicast, reserved and documentation ranges, and
/// IPv6 forms that carry such an IPv4 address) is refused: a page could otherwise tell
/// the model to probe the router or a device on the person's network.
pub(super) fn is_public(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    let v4 = |a: Ipv4Addr| {
        let [x, y, z, _] = a.octets();
        !(a.is_unspecified()
            || a.is_loopback()
            || a.is_private()
            || a.is_link_local()
            || a.is_broadcast()
            || a.is_multicast()
            || a.is_documentation()
            || x == 0
            || x >= 240
            || (x == 100 && (64..128).contains(&y))
            || (x == 192 && y == 0 && z == 0)
            || (x == 198 && (y == 18 || y == 19)))
    };
    match ip {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => {
            let s = a.segments();
            let embedded = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
            if let Some(m) = a.to_ipv4_mapped() {
                return v4(m);
            }
            match s[0] {
                // NAT64 (64:ff9b::/96) and 6to4 (2002::/16) reach an IPv4 address.
                0x64 if s[1] == 0xff9b => v4(embedded(s[6], s[7])),
                0x2002 => v4(embedded(s[1], s[2])),
                // Teredo and documentation.
                0x2001 if s[1] == 0 || s[1] == 0xdb8 => false,
                _ => !(a.is_unspecified() || a.is_loopback() || a.is_multicast() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || s[..6] == [0; 6]),
            }
        }
    }
}

/// An address the agent may read: https, and a host that is not a literal address off the
/// public internet, `localhost` or a `.local` name. Names are checked when they resolve ([`PublicOnly`]), so a name
/// pointing home is refused too, at connection time, with no gap to swap the answer.
pub fn check_url(url: &reqwest::Url) -> Result<()> {
    if url.scheme() != "https" {
        bail!("only https addresses");
    }
    // The URL parser already turns forms like 2130706433 or 0x7f.1 into 127.0.0.1.
    let host = url.host_str().context("the address has no host")?;
    let literal = host.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().ok();
    let name = host.trim_end_matches('.');
    let local = ["localhost", "local"].iter().any(|n| name == *n || name.strip_suffix(n).is_some_and(|rest| rest.ends_with('.')));
    if local || literal.is_some_and(|ip| !is_public(ip)) {
        bail!("{} is not on the public internet; the agent reads only public pages", url.host_str().unwrap_or_default());
    }
    Ok(())
}

/// A resolver that gives only public addresses, so no name (`localhost`, a router's name,
/// a public name pointing at 192.168.x) leads the agent into this computer or the home
/// network, redirects included.
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let all: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let public: Vec<std::net::SocketAddr> = all.into_iter().filter(|a| is_public(a.ip())).collect();
            if public.is_empty() {
                return Err(format!("{host} is not on the public internet; the agent reads only public pages").into());
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// The web's results for `query`, from the search services of [`super::web`], else Bing's
/// news feed. Bing's web feed is not used: it answers programs with unrelated pages.
async fn web_search(query: &str) -> Result<String> {
    let query = query.trim();
    let hosted = super::web::search(query).await;
    if let Ok(found) = &hosted {
        if !found.is_empty() {
            return Ok(format!("Web:\n{}", found.join("\n")));
        }
    }
    let mut url = reqwest::Url::parse("https://www.bing.com/news/search").expect("a fixed address");
    url.query_pairs_mut().append_pair("q", query).append_pair("format", "rss");
    let news = download(url).await.map(|x| search_results(&x, query, NEWS_RESULTS, true));
    match (hosted, news) {
        (_, Ok(news)) if !news.is_empty() => Ok(format!("News:\n{}", news.join("\n"))),
        (Err(e), _) => bail!("the search did not answer: {e:#}"),
        _ => Ok(format!("No results mention \"{query}\". Say the search found nothing on it; do not guess.")),
    }
}

/// The items of an RSS search page that mention the query: title (with its date, for
/// news), address, snippet. Bing fills a page it has little for with news portals' front
/// pages, which a small model then reads and answers from as if they were on topic.
fn search_results(xml: &str, query: &str, max: usize, dated: bool) -> Vec<String> {
    let query = query.to_lowercase();
    let topic: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3 && !super::route::RECENT.contains(w)).collect();
    let tag = |item: &str, name: &str| -> String {
        let open = format!("<{name}>");
        let start = item.find(&open).map(|i| i + open.len());
        let end = item.find(&format!("</{name}>"));
        match (start, end) {
            (Some(a), Some(b)) if a <= b => html_text(&html_text(&item[a..b])).replace('\n', " "),
            _ => String::new(),
        }
    };
    xml.split("<item>")
        .skip(1)
        .filter(|item| {
            let item = html_text(&html_text(item)).to_lowercase();
            // Most of the topic's words, not one: "time england wednesday" otherwise keeps
            // every page with "time" in it.
            topic.is_empty() || topic.iter().filter(|w| item.contains(*w)).count() * 2 >= topic.len()
        })
        .take(max)
        .map(|item| {
            let link = tag(item, "link");
            // News links go through a Bing redirect over http; the article's own https
            // address is in its `url` parameter, and fetch_url takes only https.
            let link = reqwest::Url::parse(&link)
                .ok()
                .and_then(|u| u.query_pairs().find(|(k, _)| k == "url").map(|(_, v)| v.into_owned()))
                .unwrap_or(link);
            // "Mon, 23 Nov 2026 12:34:00 GMT" to "Mon, 23 Nov 2026".
            let date = tag(item, "pubDate");
            let date = if dated && date.len() >= 16 { format!(" ({})", &date[..16]) } else { String::new() };
            format!("- {}{date}\n  {link}\n  {}", tag(item, "title"), tag(item, "description"))
        })
        .collect()
}

/// A page's text, HTML reduced to its words, at most [`PAGE_BYTES`] of it.
async fn download(parsed: reqwest::Url) -> Result<String> {
    check_url(&parsed)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .dns_resolver(std::sync::Arc::new(PublicOnly))
        // Every hop is checked like the first: a public page may redirect home.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if let Err(e) = check_url(attempt.url()) {
                attempt.error(e.to_string())
            } else {
                attempt.follow()
            }
        }))
        .build()?;
    let mut resp = client.get(parsed).header("user-agent", "BorrowedCompute-agent").send().await?;
    let status = resp.status();
    let html = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.contains("html"));
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        body.extend_from_slice(&chunk);
        if body.len() >= PAGE_BYTES {
            body.truncate(PAGE_BYTES);
            break;
        }
    }
    let text = String::from_utf8_lossy(&body);
    let text = if html { page_text(&text) } else { text.into_owned() };
    if !status.is_success() {
        bail!("the page answered {status}: {}", super::format::clip(&text, 300));
    }
    Ok(text)
}

/// `&#8211;` and `&#x2014;` as the characters they stand for.
fn numeric_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("&#") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let end = tail.find(';').filter(|&e| e <= 8);
        let code = end.and_then(|e| match tail[..e].strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => tail[..e].parse().ok(),
        });
        match (end, code.and_then(char::from_u32)) {
            (Some(e), Some(c)) => {
                out.push(c);
                rest = &tail[e + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A page's article (or main part) when it marks one, without the menus around it, which
/// would otherwise fill the model's room before the story starts.
fn main_part(html: &str) -> &str {
    let lower = html.to_ascii_lowercase();
    for (open, close) in [("<article", "</article>"), ("<main", "</main>")] {
        if let (Some(a), Some(b)) = (lower.find(open), lower.rfind(close)) {
            if a < b {
                return &html[a..b + close.len()];
            }
        }
    }
    html
}

/// A page's text: its main part, unless that is only a card in a bigger page (a related
/// story, a review marked up as an article).
fn page_text(html: &str) -> String {
    let (main, whole) = (html_text(main_part(html)), html_text(html));
    if main.len() * 4 < whole.len() { whole } else { main }
}

/// The readable text of a page: no scripts, styles or tags, whitespace collapsed.
fn html_text(html: &str) -> String {
    // ASCII lowercase keeps every byte where it is, so indices into both agree.
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    while i < html.len() {
        if lower[i..].starts_with("<script") || lower[i..].starts_with("<style") {
            let close = if lower[i..].starts_with("<script") { "</script>" } else { "</style>" };
            i = lower[i..].find(close).map_or(html.len(), |e| i + e + close.len());
            continue;
        }
        if html[i..].starts_with('<') {
            let end = html[i..].find('>').map_or(html.len(), |e| i + e + 1);
            // Block tags end a line.
            let tag = &lower[i..end];
            if ["<p", "<br", "<div", "<li", "<h1", "<h2", "<h3", "<tr", "</p", "</div", "</h"].iter().any(|t| tag.starts_with(t)) {
                out.push('\n');
            }
            i = end;
            continue;
        }
        let next = html[i..].find('<').map_or(html.len(), |e| i + e);
        out.push_str(&html[i..next]);
        i = next;
    }
    let out = numeric_entities(&out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")).replace("&amp;", "&");
    let mut lines: Vec<String> = out.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect();
    lines.dedup();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(dir: &Path) -> Tools {
        Tools::new(Some(dir), Memory::at(&dir.join(".mem")), "c".into(), None, Vec::new()).unwrap()
    }

    #[test]
    fn paths_stay_inside_the_folder() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(outer.path().join("secret.txt"), "no").unwrap();
        let t = tools(&root);
        let root = root.canonicalize().unwrap();
        assert_eq!(t.resolve("src/../a.txt").unwrap(), root.join("a.txt"));
        assert_eq!(t.resolve("./new/dir/file").unwrap(), root.join("new/dir/file"));
        assert_eq!(t.resolve(root.join("src").to_str().unwrap()).unwrap(), root.join("src"));
        for bad in ["../secret.txt", "src/../../secret.txt", "/etc/passwd"] {
            assert!(t.resolve(bad).is_err(), "{bad} must be refused");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outer.path(), root.join("out")).unwrap();
            assert!(t.resolve("out/secret.txt").is_err(), "a symlink out is refused");
            assert!(t.resolve("out/new.txt").is_err(), "and so is a new file through it");
        }
    }

    #[tokio::test]
    async fn file_tools_read_write_edit_and_search() {
        let dir = tempfile::tempdir().unwrap();
        let t = tools(dir.path());
        let call = |n: &'static str, a: Value| {
            let t = t.clone();
            async move { t.call(n, &a).await }
        };
        assert_eq!(call("write_file", json!({"path": "src/a.rs", "content": "fn main() {\n    println!(\"hi\");\n}\n"})).await.unwrap(), "Wrote 34 bytes to src/a.rs.");
        assert_eq!(call("read_file", json!({"path": "src/a.rs", "offset": "2", "limit": 1})).await.unwrap(), "    2      println!(\"hi\");\n[lines 2–2 of 3; read on with offset 3]");
        assert!(call("edit_file", json!({"path": "src/a.rs", "old": "nope", "new": "x"})).await.unwrap_err().to_string().contains("not in src/a.rs"));
        call("write_file", json!({"path": "b.txt", "content": "x x"})).await.unwrap();
        assert!(call("edit_file", json!({"path": "b.txt", "old": "x", "new": "y"})).await.unwrap_err().to_string().contains("2 times"));
        call("edit_file", json!({"path": "src/a.rs", "old": "\"hi\"", "new": "\"hello\""})).await.unwrap();
        assert_eq!(call("search", json!({"text": "HELLO"})).await.unwrap(), "src/a.rs:2: println!(\"hello\");");
        assert_eq!(call("list_dir", json!({})).await.unwrap(), "src/\nb.txt (3 bytes)");
        assert!(call("read_file", json!({})).await.unwrap_err().to_string().contains("needs \"path\""));
        assert!(call("nope", json!({})).await.is_err());
        // Without a runner there is no `run`, and without a folder no file tools.
        assert!(!t.specs().iter().any(|s| s.name == "run"));
        let bare = Tools::new(None, Memory::at(dir.path()), "c".into(), None, Vec::new()).unwrap();
        let specs = bare.specs();
        let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
        let mut expected: Vec<&str> = ["read_artifact", "clock", "calculate", "web_search", "fetch_url", "recall", "remind", "remember", "task"].to_vec();
        #[cfg(feature = "harbor-tools")]
        expected.splice(6..6, ["harbor"]); // After recall; the feature adds one spec.
        assert_eq!(names, expected);
        assert!(bare.call("read_file", &json!({"path": "b.txt"})).await.is_err());
    }

    #[test]
    fn a_question_finds_the_files_that_answer_it() {
        let dir = tempfile::tempdir().unwrap();
        let t = tools(dir.path());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let write = |p: &str, text: &str| std::fs::write(dir.path().join(p), text).unwrap();
        write("src/server.py", "PORT = 7421\n# the server listens here\n");
        write("src/store.py", &format!("{}def save(ship):\n    # ships are stored in sqlite\n", "import os\n".repeat(600)));
        write("notes.md", "Lunch is at noon.");
        write(".env", "SERVER_PORT=secret");
        assert_eq!(t.files_about("which port does the server use?", 4), [("src/server.py".to_string(), 1)]);
        let found = t.files_about("where are ships stored?", 4);
        assert!(found.len() == 1 && found[0].0 == "src/store.py" && (570..=600).contains(&found[0].1), "{found:?}");
        assert!(t.files_about("what is the capital of France", 4).is_empty());
        assert!(t.files_about("thanks", 4).is_empty());
        assert_eq!(t.whole_folder().map(|f| f.len()), Some(3));
        write("big.txt", &"x ".repeat(WHOLE_CHARS));
        assert_eq!(t.whole_folder(), None);
    }

    #[tokio::test]
    async fn run_goes_to_the_runner_and_fetch_wants_https() {
        let dir = tempfile::tempdir().unwrap();
        let runner: Runner = Arc::new(|r: RunRequest| Box::pin(async move { Ok((3, format!("{:?} on {:?}", r.argv, r.device))) }));
        let t = Tools::new(Some(dir.path()), Memory::at(dir.path()), "c".into(), Some(runner), vec!["This computer".into(), "mini".into()]).unwrap();
        assert_eq!(t.call("run", &json!({"command": "cargo test --lib", "device": "mini"})).await.unwrap(), "Exit code 3.\n[\"cargo\", \"test\", \"--lib\"] on Some(\"mini\")");
        assert!(t.call("run", &json!({"command": "ls", "device": "elsewhere"})).await.is_err());
        assert!(fetch("http://example.com", None).await.unwrap_err().to_string().contains("only https"));
        // Nothing on this computer or the home network, by address or by name.
        for url in ["https://127.0.0.1/", "https://192.168.1.1/admin", "https://10.0.0.8/", "https://[::1]/", "https://[::ffff:192.168.0.1]/", "https://2130706433/", "https://169.254.169.254/latest/meta-data", "https://localhost:8080/", "https://a.localhost./", "https://printer.local/"] {
            let e = format!("{:#}", fetch(url, None).await.unwrap_err());
            assert!(e.contains("not on the public internet"), "{url}: {e}");
        }
        assert_eq!(t.risk("run"), Risk::Run);
        assert_eq!(t.risk("read_file"), Risk::Read);
    }

    #[tokio::test]
    async fn many_mcp_tools_are_found_rather_than_listed() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Tools::new(None, Memory::at(dir.path()), "c".into(), None, Vec::new()).unwrap();
        let tool = |name: &str, d: &str| ToolSpec { name: format!("gh__{name}"), description: d.into(), parameters: json!({"type": "object"}) };
        t.mcp = vec![super::super::mcp::McpServer::fake("gh", false, vec![tool("create_issue", "Open an issue in a repository."), tool("list_pulls", "List pull requests.")])];
        assert!(t.specs().iter().any(|s| s.name == "gh__create_issue"));
        assert_eq!(t.risk("gh__create_issue"), Risk::Run);
        let mut many: Vec<ToolSpec> = (0..40).map(|i| tool(&format!("t{i}"), "Something else entirely.")).collect();
        many.push(tool("create_issue", "Open an issue in a repository."));
        t.mcp = vec![super::super::mcp::McpServer::fake("gh", true, many)];
        let specs = t.specs();
        assert!(specs.iter().any(|s| s.name == "find_tools") && !specs.iter().any(|s| s.name.starts_with("gh__")));
        let found = t.call("find_tools", &json!({"query": "open an issue"})).await.unwrap();
        assert!(found.lines().next().unwrap().contains("\"gh__create_issue\""), "{found}");
        assert_eq!(t.risk("gh__t3"), Risk::Read);
    }

    #[test]
    fn only_public_addresses_count_as_public() {
        let public = |s: &str| is_public(s.parse().unwrap());
        for ip in ["93.184.216.34", "1.1.1.1", "2606:4700:4700::1111", "100.128.0.1", "172.32.0.1"] {
            assert!(public(ip), "{ip}");
        }
        for ip in [
            "127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "255.255.255.255", "224.0.0.1", "240.0.0.1",
            "192.0.0.8", "198.18.0.1", "::1", "::", "fe80::1", "fd00::1", "ff02::1", "::ffff:10.0.0.1", "64:ff9b::a00:1", "2002:c0a8:101::1", "2001:db8::1", "::a00:1",
        ] {
            assert!(!public(ip), "{ip}");
        }
    }

    #[test]
    fn search_results_read_rss_items() {
        let xml = "<rss><channel><title>Bing</title><item><title>Race &amp; result</title><link>http://www.bing.com/news/apiclick.aspx?ref=FexRss&amp;url=https%3a%2f%2fexample.com%2fa&amp;c=1</link><description>Winner &lt;b&gt;took&lt;/b&gt;\nit</description><pubDate>Mon, 23 Nov 2026 12:34:00 GMT</pubDate></item><item><title>Two</title><link>https://example.com/b</link></item></channel></rss>";
        assert_eq!(search_results(xml, "", 5, true), ["- Race & result (Mon, 23 Nov 2026)\n  https://example.com/a\n  Winner took it", "- Two\n  https://example.com/b\n  "]);
        assert_eq!(search_results(xml, "", 1, false), ["- Race & result\n  https://example.com/a\n  Winner took it"]);
        assert!(search_results("<rss></rss>", "x", 5, false).is_empty());
        let page = format!("Site title\n{}\nThe price of bitcoin today is 60,000 dollars.\n{}", "Menu item\n".repeat(400), "Footer link\n".repeat(400));
        let out = passages(&page, "bitcoin price");
        assert!(out.starts_with("Site title\n[The ") && out.contains("60,000") && out.len() < 4000, "{out}");
        assert_eq!(passages("short page", "x"), "short page");
        // Results that do not mention the topic, like news portals' front pages, are left out.
        assert_eq!(search_results(xml, "latest winner", 5, false).len(), 1);
        assert!(search_results(xml, "colima", 5, false).is_empty());
    }

    #[tokio::test]
    async fn a_page_off_the_public_internet_is_never_opened_in_the_browser() {
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let o = opened.clone();
        let r: Renderer = Arc::new(move |_| {
            o.store(true, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { Ok("x".repeat(1000)) })
        });
        for url in ["http://example.com", "https://127.0.0.1/", "https://192.168.1.1/admin", "file:///etc/passwd"] {
            assert!(fetch(url, Some(&r)).await.is_err());
        }
        assert!(!opened.load(std::sync::atomic::Ordering::SeqCst));
        // An empty shell or a refusal is opened in the browser, whose text is used if it says more.
        let refused = || Err(anyhow::anyhow!("the page answered 403 Forbidden"));
        assert!(wants_browser(&Ok("Loading…".into())) && wants_browser(&refused()) && !wants_browser(&Ok("x".repeat(THIN_PAGE))));
        assert_eq!(fuller(refused(), Ok("x".repeat(1000))).unwrap().len(), 1000);
        assert!(fuller(refused(), Ok("Checking your browser".into())).unwrap_err().to_string().contains("403"));
        assert_eq!(fuller(Ok("Loading…".into()), Ok("The page".repeat(3))).unwrap(), "The page".repeat(3));
        assert_eq!(fuller(Ok("Short page".into()), Err(anyhow::anyhow!("no window"))).unwrap(), "Short page");
    }

    #[test]
    fn pages_become_text() {
        // A small article in a bigger page is not the page.
        let page = format!("<article><p>Related</p></article><div>{}</div>", "The page itself. ".repeat(20));
        assert!(page_text(&page).contains("The page itself."));
        assert_eq!(page_text("<nav>menu</nav><article><p>A story of some length</p></article>"), "A story of some length");
        assert_eq!(html_text("A &#8211; B &#x2014; C &#oops; &amp;#38;"), "A – B — C &#oops; &#38;");
        assert_eq!(main_part("<nav>menu</nav><article><p>Story</p></article><footer>x</footer>"), "<article><p>Story</p></article>");
        let t = html_text("<html><head><style>p{}</style><script>var x = '<p>';</script></head><body><h1>Title</h1><p>One &amp; two</p><div>three</div></body></html>");
        assert_eq!(t, "Title\nOne & two\nthree");
    }
}
