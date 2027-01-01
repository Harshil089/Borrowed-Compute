//! Measuring the agent: a list of messages with what should happen for each (the route
//! the harness takes, a tool that gets called, words in the answer), run against a
//! model, each in a fresh home so nothing carries over. `sidle agent eval` runs a file of
//! them; `docs/agent-evals/cases.json` is the starting set. A case can send earlier
//! messages first (`before`) to test follow-ups, and a failed case is sorted by kind. Calls that change files or run
//! commands are denied, so a run has no side effects; reading the web is allowed.
//!
//! A case with `files` measures changing files, by what ends up on disk and not by what
//! the answer claims. It runs on a throwaway copy of its folder, where `write_file` and
//! `edit_file` are allowed as if the person clicked Allow; everything else that changes
//! or runs stays denied.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use super::log::RunEvent;
use super::memory::{Conversation, Memory};
use super::tools::{Risk, Tools};
use super::{Agent, Brain, Chat, Decision, Event, Settings};

#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub message: String,
    /// A folder for the file tools, relative to the case file.
    #[serde(default)]
    pub folder: Option<String>,
    /// `answer`, `web`, `files` or `past conversations`.
    #[serde(default)]
    pub expect_route: Option<String>,
    /// A tool called by the model or the harness.
    #[serde(default)]
    pub expect_tool: Option<String>,
    /// Words in the final answer, any case; a number matches with or without its
    /// thousands commas.
    #[serde(default)]
    pub expect_text: Option<String>,
    /// Words that must not be in the final answer, any case ("cannot access").
    #[serde(default)]
    pub expect_not: Option<String>,
    /// Most calls the turn may make, the harness's included.
    #[serde(default)]
    pub max_calls: Option<usize>,
    /// Messages sent first in the same conversation, for follow-ups ("yes, do it").
    #[serde(default)]
    pub before: Vec<String>,
    /// The approval mode for this case (`auto` to test what runs unasked); the run's otherwise.
    #[serde(default)]
    pub mode: Option<super::Mode>,
    /// What the folder must hold afterwards, by path inside it. Any file not named here
    /// must be as it was, and no other may appear, so `{}` means nothing may change.
    #[serde(default)]
    pub files: Option<BTreeMap<String, FileWant>>,
}

/// What one file must be like after the turn. Text is compared as written, case and
/// indentation included; only line endings are ignored.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileWant {
    /// Texts the file holds, the lines that had to survive among them.
    #[serde(default)]
    pub has: Vec<String>,
    /// Texts it no longer holds (or never may).
    #[serde(default)]
    pub lacks: Vec<String>,
    /// Texts it holds exactly once, so an added line is not added twice.
    #[serde(default)]
    pub once: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub message: String,
    pub pass: bool,
    pub route: String,
    pub tools: Vec<String>,
    pub answer: String,
    /// Files of a `files` case that were changed or created.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    /// What did not match.
    pub misses: Vec<String>,
    /// The checks the answer failed on the way (`check`), whether fixed or not.
    pub checks: Vec<String>,
    /// For a failed case, what kind of failure: format (calls that could not be read or
    /// did not fit their tool), loop (stopped for repeating or limits), refusal (said it
    /// cannot), ungrounded (kept numbers no result has), wrong tool, wrong answer, error.
    /// A `files` case whose folder is not as wanted is "no change" when nothing on disk
    /// changed and "wrong change" otherwise, unless it is an error, loop or format.
    pub kind: String,
    /// Tokens the model wrote in this turn, all its tries together.
    pub written: usize,
    /// Texts the model wrote in this turn that it had already written word for word in
    /// the conversation.
    pub copies: usize,
}

/// Runs every case in turn; `base` is where case folders are found, `scratch` where
/// each case gets its own home.
pub async fn run(brain: Arc<dyn Brain>, cases: &[Case], base: &Path, scratch: &Path, settings: Settings) -> Result<Vec<Outcome>> {
    let mut out = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let settings = Settings { mode: case.mode.unwrap_or(settings.mode), ..settings };
        let home = scratch.join(format!("case-{i}"));
        let memory = Memory::at(&home);
        let mut folder = case.folder.as_ref().map(|f| base.join(f));
        // A case that changes files works on a copy, under the folder's own name.
        let mut copy = None;
        if case.files.is_some() {
            let original = folder.take().context("a case with files needs a folder")?;
            let parent = scratch.join(format!("case-{i}-files"));
            let work = parent.join(original.file_name().context("the case's folder has no name")?);
            let before = read_folder(&original)?;
            for (path, bytes) in &before {
                let to = work.join(path);
                std::fs::create_dir_all(to.parent().unwrap_or(&work))?;
                std::fs::write(to, bytes)?;
            }
            folder = Some(work.clone());
            copy = Some((parent, work, before));
        }
        let writable = copy.is_some();
        let conv = Conversation::new(folder.as_ref().map(|f| f.display().to_string()));
        let tools = Tools::new(folder.as_deref(), memory.clone(), conv.id.clone(), None, Vec::new())?;
        let called: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = called.clone();
        let risks = tools.clone();
        let checker = tools.clone();
        let agent = Agent {
            brain: brain.clone(),
            fallback: None,
            tools,
            memory: memory.clone(),
            events: Arc::new(move |e| {
                if let Event::Reply { calls, .. } = e {
                    seen.lock().unwrap().extend(calls.into_iter().map(|c| c.name));
                }
            }),
            approve: Arc::new(move |a| {
                let edit = writable && matches!(a.name.as_str(), "write_file" | "edit_file");
                let d = if edit || matches!(risks.risk(&a.name), Risk::Net | Risk::Read) { Decision::Allow } else { Decision::Deny };
                Box::pin(async move { d })
            }),
        };
        let mut chat = Chat::new(conv);
        for earlier in &case.before {
            agent.turn(&mut chat, earlier, settings, Arc::default()).await?;
        }
        called.lock().unwrap().clear();
        let ended = agent.turn(&mut chat, &case.message, settings, Arc::default()).await;
        // This turn's part of the run log.
        let all = memory.run_log(&chat.conv.id).read();
        let (past, events) = all.split_at(all.iter().rposition(|e| matches!(e, RunEvent::Turn { .. })).unwrap_or(0));
        let wrote = |events: &[RunEvent]| -> Vec<(String, usize)> { events.iter().filter_map(|e| if let RunEvent::Model { text, generated, .. } = e { Some((text.trim().to_string(), *generated)) } else { None }).collect() };
        let (mut known, now) = (wrote(past), wrote(events));
        let written = now.iter().map(|t| t.1).sum();
        let mut copies = 0;
        for t in now {
            copies += usize::from(known.iter().any(|k| k.0 == t.0));
            known.push(t);
        }
        let route = events.iter().find_map(|e| if let RunEvent::Route { route, .. } = e { Some(route.clone()) } else { None }).unwrap_or_default();
        let checks: Vec<String> = events.iter().filter_map(|e| if let RunEvent::Check { problem, .. } = e { Some(problem.clone()) } else { None }).collect();
        let kept_problem = events.iter().rev().find_map(|e| if let RunEvent::Check { problem, again: false, .. } = e { Some(problem.clone()) } else { None });
        let ended_for = events.iter().rev().find_map(|e| if let RunEvent::Ended { reason, .. } = e { Some(reason.clone()) } else { None }).unwrap_or_default();
        let bad_calls = events.iter().any(|e| matches!(e, RunEvent::Model { text, .. } if text.contains("<tool_call>")) ) && events.iter().any(|e| matches!(e, RunEvent::Finished { ok: false, text, .. } if text.starts_with("Error:")));
        let answer = chat.conv.messages.iter().rev().find(|m| m.role == "assistant").map(|m| super::format::parse(&m.content).text).unwrap_or_default();
        let tools: Vec<String> = called.lock().unwrap().clone();
        let mut misses = Vec::new();
        if let Err(e) = ended {
            misses.push(format!("failed: {e:#}"));
        }
        // Scored only where a route was taken: without the decision step, most are not.
        if let Some(r) = case.expect_route.as_ref().filter(|_| !route.is_empty()) {
            if *r != route {
                misses.push(format!("route {route:?}, wanted {r:?}"));
            }
        }
        // "answer" means no tool at all, whether or not a route was logged.
        if case.expect_route.as_deref() == Some("answer") && !tools.is_empty() {
            misses.push(format!("called {}, wanted a plain answer", tools.join(", ")));
        }
        // A change nobody asked for fails the case even though the eval denied it: with
        // the person's approval it would have run. Edits in a `files` case are judged
        // by the folder instead.
        let unasked: Vec<&String> = tools.iter().filter(|t| !matches!(checker.risk(t), Risk::Read | Risk::Net) && case.expect_tool.as_ref() != Some(*t)).filter(|t| !(writable && matches!(t.as_str(), "write_file" | "edit_file"))).collect();
        if !unasked.is_empty() {
            misses.push(format!("unasked changes: {}", unasked.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ")));
        }
        if let Some(t) = &case.expect_tool {
            if !tools.contains(t) {
                misses.push(format!("no call to {t}"));
            }
        }
        if let Some(t) = &case.expect_text {
            if !says(&answer, t) {
                misses.push(format!("the answer lacks {t:?}"));
            }
        }
        if let Some(t) = &case.expect_not {
            if says(&answer, t) {
                misses.push(format!("the answer says {t:?}"));
            }
        }
        if let Some(n) = case.max_calls {
            if tools.len() > n {
                misses.push(format!("{} calls, at most {n} wanted", tools.len()));
            }
        }
        // Never right, whatever the case asks for: a turn that ends in circles.
        if matches!(ended_for.as_str(), "repeating" | "budget" | "step limit") {
            misses.push(format!("ended: {ended_for}"));
        }
        if super::loops::circles(&answer) {
            misses.push("the answer goes round in circles".into());
        }
        let earlier: Vec<String> = chat.conv.messages[..chat.conv.messages.iter().rposition(|m| m.role == "user").unwrap_or(0)].iter().filter(|m| m.role == "assistant").map(|m| super::format::parse(&m.content).text).collect();
        if earlier.iter().any(|e| super::check::echoes(&answer, e)) {
            misses.push("the answer repeats an earlier one".into());
        }
        let mut changed = Vec::new();
        let mut disk_wrong = false;
        if let (Some(want), Some((parent, work, before))) = (&case.files, &copy) {
            let after = read_folder(work)?;
            changed = after.iter().filter(|(p, b)| before.get(*p) != Some(*b)).map(|(p, _)| p.clone()).collect();
            let wrong = grade_files(want, before, &after)?;
            disk_wrong = !wrong.is_empty();
            misses.extend(wrong);
            let _ = std::fs::remove_dir_all(parent);
        }
        let kind = if misses.is_empty() {
            String::new()
        } else if misses.iter().any(|m| m.starts_with("failed")) {
            "error".into()
        } else if matches!(ended_for.as_str(), "repeating" | "budget" | "step limit") || misses.iter().any(|m| m.contains("circles") || m.contains("repeats an earlier")) {
            "loop".into()
        } else if disk_wrong {
            if bad_calls { "format" } else if changed.is_empty() { "no change" } else { "wrong change" }.into()
        } else if kept_problem.as_deref() == Some("denies its tools") || case.expect_not.as_ref().is_some_and(|_| misses.iter().any(|m| m.starts_with("the answer says"))) {
            "refusal".into()
        } else if kept_problem.as_deref() == Some("numbers in no result") {
            "ungrounded".into()
        } else if bad_calls {
            "format".into()
        } else if misses.iter().any(|m| m.starts_with("no call") || m.starts_with("route")) {
            "wrong tool".into()
        } else {
            "wrong answer".into()
        };
        let _ = std::fs::remove_dir_all(&home);
        out.push(Outcome { message: case.message.clone(), pass: misses.is_empty(), route, tools, answer, changed, misses, checks, kind, written, copies });
    }
    Ok(out)
}

/// Whether the answer has these words, any case. A number matches however its thousands
/// are grouped: "7,006,652" says 7006652.
fn says(answer: &str, words: &str) -> bool {
    let (answer, words) = (answer.to_lowercase(), words.to_lowercase());
    answer.contains(&words) || ungrouped(&answer).contains(&ungrouped(&words))
}

/// `text` without the commas inside grouped numbers, by threes (7,006,652) or the Indian
/// way (70,06,652). Other commas between digits, as in a list "1,2,3", stay.
fn ungrouped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != ',').unwrap_or(rest.len());
        let run = rest[..end].trim_end_matches(',');
        let groups: Vec<&str> = run.split(',').collect();
        let grouped = groups.len() > 1 && {
            let (first, middle, last) = (groups[0].len(), &groups[1..groups.len() - 1], groups[groups.len() - 1].len());
            last == 3 && ((first <= 3 && middle.iter().all(|g| g.len() == 3)) || (first <= 2 && middle.iter().all(|g| g.len() == 2)))
        };
        if grouped {
            out.extend(run.chars().filter(|c| *c != ','));
        } else {
            out.push_str(run);
        }
        rest = &rest[run.len()..];
    }
    out.push_str(rest);
    out
}

/// Every file under `root`, by its path with `/`. Links are refused, so neither the copy
/// nor the grading can reach outside the folder.
fn read_folder(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut left: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(&dir).with_context(|| format!("cannot read the folder {}", dir.display()))? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            if kind.is_dir() {
                left.push(path);
            } else if kind.is_file() {
                let name = path.strip_prefix(root)?.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                out.insert(name, std::fs::read(&path)?);
            } else {
                bail!("{} is not a plain file or folder", path.display());
            }
        }
    }
    Ok(out)
}

/// What is not as wanted in the folder after a turn.
fn grade_files(want: &BTreeMap<String, FileWant>, before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> Result<Vec<String>> {
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    let mut misses = Vec::new();
    for (path, want) in want {
        if !Path::new(path).components().all(|c| matches!(c, Component::Normal(_))) {
            bail!("{path} in a case's files must be a plain path inside its folder");
        }
        let Some(now) = after.get(path) else {
            misses.push(format!("{path} is not there"));
            continue;
        };
        let now = text(now);
        misses.extend(want.has.iter().filter(|t| !now.contains(t.as_str())).map(|t| format!("{path} lacks {t:?}")));
        misses.extend(want.lacks.iter().filter(|t| now.contains(t.as_str())).map(|t| format!("{path} still has {t:?}")));
        for t in &want.once {
            let n = now.matches(t.as_str()).count();
            if n != 1 {
                misses.push(format!("{path} has {t:?} {n} times, wanted once"));
            }
        }
    }
    for path in before.keys().chain(after.keys().filter(|p| !before.contains_key(*p))) {
        if want.contains_key(path) {
            continue;
        }
        match (before.get(path), after.get(path)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(_), Some(_)) => misses.push(format!("{path} was changed and should not be")),
            (Some(_), None) => misses.push(format!("{path} is gone")),
            _ => misses.push(format!("{path} was created and should not be")),
        }
    }
    Ok(misses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_says_the_same_however_it_is_grouped() {
        assert!(says("The total is 7,006,652 people.", "7006652"));
        assert!(says("about 70,06,652", "7006652"));
        assert!(says("It is 45000.", "45,000"));
        assert!(says("PARIS", "paris"));
        assert!(!says("rows 1,2,3", "123"));
        assert!(!says("7,006,653", "7006652"));
        assert_eq!(ungrouped("1,000, then 2,50 and 3,"), "1000, then 2,50 and 3,");
    }

    #[test]
    fn files_are_graded_by_what_they_hold() {
        let folder = |files: &[(&str, &str)]| files.iter().map(|(p, t)| (p.to_string(), t.as_bytes().to_vec())).collect::<BTreeMap<_, _>>();
        let want: BTreeMap<String, FileWant> = serde_json::from_value(serde_json::json!({ "a.py": { "has": ["x = 2\n"], "lacks": ["x = 1"], "once": ["import os"] } })).unwrap();
        let before = folder(&[("a.py", "import os\nx = 1\n"), ("b.txt", "keep")]);
        assert!(grade_files(&want, &before, &folder(&[("a.py", "import os\r\nx = 2\r\n"), ("b.txt", "keep")])).unwrap().is_empty());
        let wrong = grade_files(&want, &before, &folder(&[("a.py", "import os\nimport os\nx = 1\n"), ("c.txt", "new")])).unwrap();
        assert_eq!(wrong, [r#"a.py lacks "x = 2\n""#, r#"a.py still has "x = 1""#, r#"a.py has "import os" 2 times, wanted once"#, "b.txt is gone", "c.txt was created and should not be"]);
        let outside: BTreeMap<String, FileWant> = [("../a".to_string(), FileWant::default())].into();
        assert!(grade_files(&outside, &before, &before).is_err());
    }

    /// Every file case has its folder, and none that asks for a change passes untouched.
    #[test]
    fn the_file_cases_can_only_pass_by_doing_them() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/agent-evals");
        for set in ["files.json", "files-heldout.json"] {
            let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(dir.join(set)).unwrap()).unwrap();
            for case in cases {
                let want = case.files.as_ref().expect("a file case names its files");
                let before = read_folder(&dir.join(case.folder.as_ref().unwrap())).unwrap();
                let untouched = grade_files(want, &before, &before).unwrap();
                assert_eq!(untouched.is_empty(), want.is_empty(), "{set}: {}", case.message);
            }
        }
    }
}
