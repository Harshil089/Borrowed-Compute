//! Edits that happen. A small model asked to change a file often reads it, says the change
//! is made and calls nothing. So the harness reads the message for an order to change
//! something, starts the edit call for the model once the file has been read
//! ([`start`]), and holds an answer that claims a change to the writes that succeeded
//! ([`claims_change`], used by `check`).
//!
//! A call started here is the model's call like any other: it is read, checked and
//! approved the same way. The harness only ever starts `edit_file`, which fails unless the
//! old text is there exactly once, or `write_file` for a file that does not exist yet, so a
//! call it forced can never replace a whole file.

use serde_json::{json, Value};

use super::call::prefill;
use super::format::parse;
use super::memory::Message;
use super::route;
use super::tools::Tools;

/// Verbs that order a change when a sentence starts with one.
const CHANGES: &[&str] = &[
    "add", "append", "bump", "change", "correct", "create", "delete", "disable", "edit", "enable", "fix", "insert", "make", "modify", "put", "remove", "rename", "replace", "set",
    "switch", "turn", "update",
];
/// Words that may come before the verb.
const LEAD_INS: &[&str] = &["also", "and", "can", "could", "hey", "just", "now", "ok", "okay", "please", "so", "then", "will", "would", "you"];
/// Starts that read as a change and are not one.
const NOT_CHANGES: &[&str] = &["add up", "update me", "make sense", "make sure", "make a plan", "make a summary", "make a list", "make me", "turn this into", "turn it into", "set a reminder", "set reminder"];

/// A word as a path: without the quotes and punctuation around it.
fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | ',' | '?' | '!' | '(' | ')' | ':' | ';')).trim_end_matches('.')
}

/// Whether the message orders a change: a sentence of it starts with a verb for one
/// ("set the port to 9000", "in a.json, add a key", "it crashes. fix it"). A question about
/// how to change something does not.
pub fn asks_change(text: &str) -> bool {
    !orders(text).is_empty()
}

/// The verbs of the changes the message orders.
fn orders(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase().replace('’', "'");
    if route::reminder_request(text).is_some() || route::makes_text(&lower) {
        return Vec::new();
    }
    lower.split(['\n', ';', '!', '?']).flat_map(|s| s.split(". ")).filter_map(|sentence| {
        let mut words: Vec<&str> = sentence.split_whitespace().map(bare).filter(|w| !w.is_empty()).collect();
        // "in data/settings.json set …": the file is named first.
        if words.first() == Some(&"in") {
            if let Some(at) = words.iter().position(|w| w.contains('.') || w.contains('/')) {
                words.drain(..=at);
            }
        }
        let skip = words.iter().take_while(|w| LEAD_INS.contains(w)).count();
        let rest = &words[skip..];
        let clause = rest.join(" ");
        let verb = rest.first().and_then(|w| CHANGES.iter().find(|c| *c == w));
        verb.copied().filter(|_| !NOT_CHANGES.iter().any(|n| clause.starts_with(n)))
    })
    .collect()
}

/// Orders that keep what is there. Replacing text is the wrong shape for them: a small
/// model puts a line it read in `old` and only the new one in `new`, losing the first.
const ADDS: &[&str] = &["add", "append", "insert"];
/// Words that put an addition somewhere other than the end.
const ELSEWHERE: &[&str] = &["after", "before", "between", "beginning", "start", "top", "first"];
/// Files that are lists, where an addition goes on a new line at the end.
const LISTS: &[&str] = &["txt", "csv", "tsv", "env", "gitignore", "dockerignore"];

/// The start of an edit that adds a line to the end of a list: `old` is the file's last
/// lines (as many as it takes to be there once) and `new` begins with them, so the model
/// writes only what is added and nothing can be lost.
fn append(tools: &Tools, path: &str, question: &str) -> Option<String> {
    let words = question.to_lowercase();
    if words.split(|c: char| !c.is_alphanumeric()).any(|w| ELSEWHERE.contains(&w)) {
        return None;
    }
    let file = tools.resolve(path).ok()?;
    let name = file.file_name()?.to_str()?.to_lowercase();
    if !LISTS.contains(&name.rsplit('.').next()?) {
        return None;
    }
    let text = std::fs::read_to_string(&file).ok().filter(|t| t.len() <= APPEND_BYTES && !t.trim().is_empty())?;
    let mut from = text.trim_end().rfind('\n').map_or(0, |i| i + 1);
    while text.matches(&text[from..]).count() > 1 {
        from = text[..from - 1].rfind('\n').map_or(0, |i| i + 1);
    }
    let old = &text[from..];
    let kept = if old.ends_with('\n') { old.to_string() } else if text.contains("\r\n") { format!("{old}\r\n") } else { format!("{old}\n") };
    // The string is left open for the model to finish.
    let open = json!(kept).to_string();
    Some(format!("{}\"path\": {}, \"old\": {}, \"new\": {}", prefill("edit_file"), json!(path), json!(old), &open[..open.len() - 1]))
}

/// Past forms that say a change was made.
const DONE: &[&str] = &[
    "added", "appended", "changed", "corrected", "created", "deleted", "disabled", "edited", "enabled", "fixed", "inserted", "modified", "removed", "renamed", "replaced", "saved",
    "set", "switched", "turned", "updated", "written", "wrote", "made",
];

/// How an answer says it changed something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Claim {
    /// "The port has been changed", "Updated config.py", "Done!".
    Said,
    /// "I've changed config.py": about itself and a file, whatever was asked.
    Own,
}

/// The change an answer says was made, if any. A sentence that denies it ("nothing was
/// changed") claims nothing, and code blocks are not read.
pub fn claims_change(answer: &str) -> Option<Claim> {
    let lower = answer.to_lowercase().replace('’', "'");
    let prose = lower.split("```").step_by(2).collect::<Vec<_>>().join("\n");
    let mut found = None;
    for sentence in prose.split(['\n', '!', '?']).flat_map(|s| s.split(". ")) {
        let words: Vec<&str> = sentence.split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).collect();
        if words.iter().any(|w| matches!(*w, "not" | "no" | "nothing" | "never" | "cannot" | "if" | "should" | "would") || w.ends_with("n't")) {
            continue;
        }
        for (i, w) in words.iter().enumerate() {
            if !DONE.contains(w) {
                continue;
            }
            let before: Vec<&str> = words[..i].iter().rev().filter(|w| !matches!(**w, "now" | "also" | "successfully" | "already" | "just")).take(2).copied().collect();
            let claim = match before.as_slice() {
                // "I made a mistake" in a chat is no claim about a file.
                ["i" | "i've", ..] | ["have", "i"] => Some(if names_file(sentence) { Claim::Own } else { Claim::Said }),
                ["been" | "was" | "were" | "is" | "are", ..] => Some(Claim::Said),
                // "Updated config.py", "Done, changed it".
                [] | ["done"] | ["sure"] => Some(Claim::Said),
                _ => None,
            };
            found = found.max(claim);
        }
        if words.first() == Some(&"done") {
            found = found.max(Some(Claim::Said));
        }
    }
    found
}

/// Whether a sentence speaks of a file, by the word or by a name with an ending.
fn names_file(sentence: &str) -> bool {
    sentence.split_whitespace().map(bare).any(|w| w == "file" || has_ending(w))
}

fn has_ending(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Whether a call's result is a write that happened.
pub fn wrote(name: &str, result: &str) -> bool {
    matches!(name, "write_file" | "edit_file") && (result.starts_with("Wrote ") || result.starts_with("Edited "))
}

/// A list larger than this is left to the model.
const APPEND_BYTES: usize = 64 << 10;

/// The messages of this turn and the one before it.
fn recent(messages: &[Message]) -> (&[Message], &[Message]) {
    let users: Vec<usize> = messages.iter().enumerate().filter(|(_, m)| m.role == "user").map(|(i, _)| i).collect();
    let this = users.last().copied().unwrap_or(0);
    let before = users.iter().rev().nth(1).copied().unwrap_or(this);
    (&messages[this..], &messages[before..this])
}

/// The files read in `messages`, each once.
fn read_in(tools: &Tools, messages: &[Message]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for call in messages.iter().filter(|m| m.role == "assistant").flat_map(|m| parse(&m.content).calls).flatten() {
        let Some(path) = call.arguments.get("path").and_then(Value::as_str).filter(|_| call.name == "read_file") else { continue };
        if tools.resolve(path).is_ok_and(|p| p.is_file()) && !out.iter().any(|p| p == path) {
            out.push(path.to_string());
        }
    }
    out
}

/// The file the message asks to create, when it does not exist yet: "create a file called
/// VERSION", "create docs/notes.md". Only the name right after the verb or "called": a
/// dotted word elsewhere ("create a test for os.path") is not a file to make.
fn new_file(tools: &Tools, question: &str) -> Option<String> {
    let words: Vec<&str> = question.split_whitespace().map(bare).collect();
    let is = |w: &str, list: &[&str]| list.contains(&w.to_lowercase().as_str());
    let at = words.iter().position(|w| is(w, &["create", "make"]))?;
    let rest = &words[at + 1..];
    let named = rest.windows(2).find(|w| is(w[0], &["called", "named"])).map(|w| w[1]).filter(|_| rest.iter().any(|w| is(w, &["file"])));
    let path = named.or_else(|| rest.iter().copied().find(|w| !is(w, &["a", "an", "the", "new", "empty", "file"])).filter(|w| has_ending(w)))?;
    (!path.is_empty() && tools.resolve(path).is_ok_and(|p| !p.exists())).then(|| path.to_string())
}

/// The start of the call that makes the change `question` asks for, when there is a file to
/// write: a new one it names, or one read in this turn or the one before; an addition is
/// started only for a list file, as a line at its end ([`append`]). `again` is for an
/// answer that claimed a change: then an earlier failed write does not stop a second try.
/// A write the person refused is never started again.
pub fn start(tools: &Tools, messages: &[Message], question: &str, again: bool) -> Option<String> {
    if !tools.specs().iter().any(|t| t.name == "edit_file") || !asks_change(question) {
        return None;
    }
    let (turn, before) = recent(messages);
    let mut writes = turn.iter().filter(|m| m.role == "tool" && matches!(m.name.as_deref(), Some("write_file" | "edit_file")));
    if writes.any(|m| !again || wrote(m.name.as_deref().unwrap_or(""), &m.content) || !m.content.starts_with("Error:")) {
        return None;
    }
    if let Some(path) = new_file(tools, question) {
        return Some(format!("{}\"path\": {}, \"content\": \"", prefill("write_file"), json!(path)));
    }
    let mut read = read_in(tools, turn);
    if read.is_empty() {
        read = read_in(tools, before);
    }
    // Of several files read, the one the message names.
    let named: Vec<String> = read.iter().filter(|p| question.contains(p.rsplit('/').next().unwrap_or(p))).cloned().collect();
    if named.len() == 1 {
        read = named;
    }
    let orders = orders(question);
    if orders.iter().any(|v| ADDS.contains(v)) {
        // Added to a list, or left to the model: never a forced replacement.
        return match read.as_slice() {
            [one] if orders.len() == 1 => append(tools, one, question),
            _ => None,
        };
    }
    match read.as_slice() {
        [] => None,
        [one] => Some(format!("{}\"path\": {}, \"old\": \"", prefill("edit_file"), json!(one))),
        _ => Some(format!("{}\"path\": \"", prefill("edit_file"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_to_change_are_told_from_questions() {
        for yes in [
            "change the port in config.py to 9000",
            "turn debug mode off",
            "Can you please rename get_usr to get_user?",
            "in data/settings.json set retries to 5",
            "the total skips the first price. fix it",
            "create a file called VERSION containing just 1.4.0",
        ] {
            assert!(asks_change(yes), "{yes}");
        }
        for no in [
            "what port does config.py use? don't change anything",
            "how do I change the port?",
            "add up the counts in stock.csv",
            "update me on the project",
            "remind me at 5pm to update the README",
            "write a poem about change",
            "did you change it?",
        ] {
            assert!(!asks_change(no), "{no}");
        }
    }

    #[test]
    fn an_addition_is_started_so_that_nothing_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let memory = super::super::memory::Memory::at(&dir.path().join("home"));
        let folder = dir.path().join("p");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("r.txt"), "flask\nrequests\n").unwrap();
        std::fs::write(folder.join("a.py"), "x = 1\n").unwrap();
        let tools = Tools::new(Some(&folder), memory, "c".into(), None, Vec::new()).unwrap();
        let read = |path: &str| {
            [("user", "q".to_string()), ("assistant", format!("<tool_call>\n{{\"name\": \"read_file\", \"arguments\": {{\"path\": \"{path}\"}}}}\n</tool_call>"))]
                .map(|(role, content)| Message { role: role.into(), content, name: None })
        };
        let begun = start(&tools, &read("r.txt"), "add rich to r.txt", false).unwrap();
        // Finished by the model with the one new line.
        let call = parse(&format!("{begun}rich\"}}}}\n</tool_call>")).calls.remove(0).unwrap();
        assert_eq!((call.arguments["old"].as_str(), call.arguments["new"].as_str()), (Some("requests\n"), Some("requests\nrich")));
        // Elsewhere in a list, or in code, adding is left to the model.
        assert_eq!(start(&tools, &read("r.txt"), "add rich before flask in r.txt", false), None);
        assert_eq!(start(&tools, &read("a.py"), "add a function to a.py", false), None);
        assert!(start(&tools, &read("a.py"), "set x to 2 in a.py", false).unwrap().ends_with("\"path\": \"a.py\", \"old\": \""));
    }

    #[test]
    fn only_a_file_asked_for_by_name_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let memory = super::super::memory::Memory::at(&dir.path().join("home"));
        let tools = Tools::new(Some(dir.path()), memory, "c".into(), None, Vec::new()).unwrap();
        for (ask, path) in [("create a file called VERSION", Some("VERSION")), ("create docs/notes.md", Some("docs/notes.md")), ("make a new file notes.txt", Some("notes.txt")), ("create a test for os.path", None)] {
            assert_eq!(new_file(&tools, ask).as_deref(), path, "{ask}");
        }
    }

    #[test]
    fn claims_of_a_change_are_found() {
        assert_eq!(claims_change("I've changed config.py."), Some(Claim::Own));
        assert_eq!(claims_change("I made a mistake."), Some(Claim::Said));
        assert_eq!(claims_change("I have now added rich to the file."), Some(Claim::Own));
        assert_eq!(claims_change("The port has been successfully updated."), Some(Claim::Said));
        assert_eq!(claims_change("Updated config.py so debug is off."), Some(Claim::Said));
        assert_eq!(claims_change("Done! Anything else?"), Some(Claim::Said));
        for none in ["The port is 8000.", "Nothing was changed.", "I have not updated the file.", "If it was changed, restart.", "Here is how:\n```\n# updated\n```", "You can change it in config.py."] {
            assert_eq!(claims_change(none), None, "{none}");
        }
    }
}
