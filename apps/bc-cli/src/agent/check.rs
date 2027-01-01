//! Stage 4: the answer is checked before the person sees it, by code against what this
//! turn's tools actually returned (the "tool receipts" of arXiv 2603.10060), never by the
//! model judging itself. A small model's usual misses each have a test here: denying
//! abilities it has, promising a lookup without making it, claiming a search or a read
//! that did not happen, numbers that appear in no result, and repeating its last answer.
//! The loop answers each once: the harness does what was promised, or the model hears the
//! exact problem and answers again (Reflexion's retry, with a typed reason instead of the
//! model's own critique). A second miss keeps the answer with a line saying what could not
//! be confirmed, so nothing is hidden.

use super::edits;

/// What is wrong with an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    Empty,
    /// "I cannot browse the web" with web tools at hand.
    Denies,
    /// "Let me search…" with no call.
    Promise,
    /// "I searched" or "the file says" with no such call this turn.
    Unbacked(&'static str),
    /// "I've changed it" with no write that succeeded.
    Unchanged,
    /// Numbers given as found that no result of this turn contains.
    Ungrounded(Vec<String>),
    /// "No results" when this turn's search found some.
    FalseNothing,
    /// Describes someone no search result of this turn has.
    Unfound(String),
    /// Nearly the answer before it, word for word.
    Echo,
    /// "I don't know who that is" with web tools at hand and no search made, in a mode
    /// that searches without asking (`Receipts::search_unknown`).
    Unknown,
}

/// What the answer is checked against.
pub struct Receipts<'a> {
    pub question: &'a str,
    /// The tools the model has.
    pub tools: Vec<String>,
    /// This turn's calls, by tool name, with their results.
    pub calls: Vec<(String, String)>,
    pub last_answer: &'a str,
    /// An answer that says it does not know is a reason to search: auto mode only.
    pub search_unknown: bool,
    /// A file was written earlier in the conversation, which an answer may speak of.
    pub wrote_before: bool,
}

impl Receipts<'_> {
    fn called(&self, tool: &str) -> bool {
        self.calls.iter().any(|(n, _)| n == tool)
    }

    /// Whether `answer` says a file was changed when nothing this turn changed one. Said
    /// of a message that ordered a change, any such words count; otherwise only "I changed
    /// it", and not when an earlier turn did write.
    fn unchanged(&self, answer: &str) -> bool {
        if !self.tools.iter().any(|t| t == "edit_file") {
            return false;
        }
        let asked = edits::asks_change(self.question);
        // A helper or a program of the person's may have written; a note or a reminder
        // backs "added" only when no change was ordered.
        let backed = self.calls.iter().any(|(n, out)| {
            edits::wrote(n, out) || (!out.starts_with("Error:") && (n == "task" || n.contains("__") || (!asked && (n == "remember" || n == "remind"))))
        });
        !backed && edits::claims_change(answer).is_some_and(|c| asked || (c == edits::Claim::Own && !self.wrote_before))
    }
}

impl Problem {
    pub fn name(&self) -> &'static str {
        match self {
            Problem::Empty => "empty",
            Problem::Denies => "denies its tools",
            Problem::Promise => "promised without a call",
            Problem::Unbacked(_) => "claims a call that was not made",
            Problem::Unchanged => "claims a change that was not made",
            Problem::Ungrounded(_) => "numbers in no result",
            Problem::FalseNothing => "says nothing was found",
            Problem::Unfound(_) => "describes someone the search did not find",
            Problem::Echo => "repeats the last answer",
            Problem::Unknown => "does not know",
        }
    }

    /// What the model is told before it answers again.
    pub fn note(&self) -> String {
        match self {
            Problem::Empty => "Answer the person's message.".into(),
            Problem::Denies => "You do have tools for this: web_search and fetch_url reach the web. Use them or the results above; do not say you cannot.".into(),
            Problem::Promise => "Do not say that you will look something up: make the call now, in this answer, or answer from what is above.".into(),
            Problem::Unchanged => "No file was changed: no edit_file or write_file call succeeded for this message. Make the change with one of them now, or say plainly that it is not made and why.".into(),
            Problem::Unbacked(tool) => format!("You made no {tool} call for this message, so do not say you did. Call it, or answer without claiming it."),
            Problem::Ungrounded(n) => format!(
                "These numbers are in none of the results: {}. Give only numbers the results contain, or say the results do not give them.",
                n.join(", ")
            ),
            Problem::FalseNothing => "The search did return results (above). Answer from them, or say what in them does not fit.".into(),
            Problem::Unfound(who) => format!("No result has anyone called \"{who}\". Say that the search did not find them, and describe nobody."),
            Problem::Echo => "Reply to the person's latest message itself, not with what you said before.".into(),
            Problem::Unknown => "Answer from the results above, and say plainly what they do not show.".into(),
        }
    }

    /// The line kept under an answer that still has the problem.
    pub fn caveat(&self) -> String {
        match self {
            Problem::Ungrounded(n) => format!("(Check: {} appear in none of the results; treat them as unconfirmed.)", n.join(", ")),
            Problem::Unbacked(tool) => format!("(Check: no {tool} was made for this answer.)"),
            Problem::Unchanged => "(Check: no file was changed.)".into(),
            Problem::FalseNothing => "(Check: the search did return results; see the calls above.)".into(),
            _ => String::new(),
        }
    }
}

const DENIES: &[&str] = &[
    "cannot browse", "can't browse", "unable to browse", "not able to browse", "cannot access the internet", "can't access the internet", "unable to access the internet",
    "don't have access to the internet", "do not have access to the internet", "cannot access the web", "can't access the web", "no internet access",
    "cannot access external", "can't access external", "unable to access external", "don't have real-time", "do not have real-time", "cannot access real-time",
    "can't access real-time", "cannot access the live", "can't access the live", "cannot access current", "i don't have the ability to search",
];
const UNKNOWN: &[&str] = &[
    "i don't know", "i do not know", "i'm not sure who", "i'm not sure what", "i am not sure who", "i am not sure what", "i'm not familiar with", "i am not familiar with",
    "i'm not aware of", "i am not aware of", "i don't have information", "i do not have information", "i don't have any information", "i do not have any information",
    "i don't have specific information", "i do not have specific information", "i don't have details", "i do not have details", "i couldn't find information",
    "i could not find information", "no information about", "no information on", "beyond my knowledge", "my knowledge cutoff", "as of my last update",
    "i can't provide information about", "i cannot provide information about", "i'm unable to provide information", "i am unable to provide information",
];
const PROMISES: &[&str] = &[
    "let me search", "let me look", "let me check", "let me find", "let me fetch", "i'll search", "i will search", "i'll look", "i will look", "i'll check", "i will check",
    "i'll find", "i will find", "i need to search", "i would need to search", "i would need to call", "i would need to look", "i'll fetch", "i will fetch",
];
const CLAIMS_SEARCH: &[&str] = &["i searched", "i have searched", "i've searched", "i looked up", "i've looked up", "according to my search", "my search shows", "my search found", "the search results show"];
const CLAIMS_READ: &[&str] = &["i read the file", "i've read the file", "i have read the file", "after reading the file"];
const NOTHING: &[&str] = &["no results", "found no results", "search found nothing", "returned nothing", "couldn't find any results", "could not find any results"];

/// How an answer owns up that something was not found.
const ADMITS: &[&str] = &[
    "not find", "n't find", "not found", "no result", "no information", "no mention", "not mention", "n't mention", "none of", "nothing about", "no one", "nobody", "not show", "n't show",
    "not appear", "n't appear", "no specific", "not provide", "not contain", "not available", "unable to", "don't have", "do not have",
];

/// The first problem with `answer`, if any.
pub fn check(answer: &str, r: &Receipts) -> Option<Problem> {
    let text = answer.trim();
    if text.is_empty() {
        return Some(Problem::Empty);
    }
    let lower = text.to_lowercase().replace('’', "'");
    let has = |list: &[&str]| list.iter().any(|p| lower.contains(p));
    let web = r.tools.iter().any(|t| t == "web_search");
    if web && has(DENIES) {
        return Some(Problem::Denies);
    }
    if web && r.search_unknown && !r.called("web_search") && has(UNKNOWN) {
        return Some(Problem::Unknown);
    }
    if has(PROMISES) {
        return Some(Problem::Promise);
    }
    if has(CLAIMS_SEARCH) && !r.called("web_search") {
        return Some(Problem::Unbacked("web_search"));
    }
    if has(CLAIMS_READ) && !r.called("read_file") {
        return Some(Problem::Unbacked("read_file"));
    }
    if r.unchanged(text) {
        return Some(Problem::Unchanged);
    }
    let found = r.calls.iter().any(|(n, out)| n == "web_search" && (out.starts_with("News:") || out.starts_with("Web:")));
    if found && has(NOTHING) {
        return Some(Problem::FalseNothing);
    }
    if r.called("web_search") && super::route::asks_who(r.question.split(['.', '?', '!', ',']).next().unwrap_or("")) && !has(ADMITS) {
        let results: Vec<&str> = r.calls.iter().map(|c| c.1.as_str()).collect();
        // Only the person asked for; a place or a company missing is no reason to doubt.
        if let Some(who) = super::route::missing(r.question, &results.join("\n")).into_iter().next().filter(|w| w.contains(' ')) {
            return Some(Problem::Unfound(who));
        }
    }
    if !r.calls.is_empty() {
        let unseen = ungrounded(text, r);
        if !unseen.is_empty() {
            return Some(Problem::Ungrounded(unseen));
        }
    }
    if echoes(text, r.last_answer) {
        return Some(Problem::Echo);
    }
    None
}

/// Numbers that look like facts (four digits and more, or with a decimal point or digit
/// grouping) in the answer that neither the results nor the question contain. Years are
/// left out: an answer may say the date. So is code: its numbers are not said to be found,
/// and a long program was otherwise written three times over.
fn ungrounded(answer: &str, r: &Receipts) -> Vec<String> {
    let norm = |s: &str| s.replace(',', "");
    let evidence: String = r.calls.iter().map(|(_, out)| norm(out)).chain([norm(r.question)]).collect::<Vec<_>>().join("\n");
    let mut out: Vec<String> = Vec::new();
    // Outside the ``` fences, the last of which may be missing.
    let prose: String = answer.split("```").step_by(2).collect::<Vec<_>>().join("\n");
    for raw in prose.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')) {
        let n = raw.trim_matches(|c: char| c == '.' || c == ',');
        let digits = n.chars().filter(char::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let plain = norm(n);
        let year = digits == 4 && !n.contains(['.', ',']) && plain.parse::<u32>().is_ok_and(|y| (1900..=2100).contains(&y));
        let factual = digits >= 4 || n.contains('.') || n.contains(',');
        if factual && !year && !evidence.contains(&plain) && !out.contains(&n.to_string()) {
            out.push(n.to_string());
        }
    }
    out
}

/// Whether two answers share nearly all their words (and the earlier one says something).
pub fn echoes(answer: &str, last: &str) -> bool {
    let words = |t: &str| t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect::<std::collections::HashSet<_>>();
    let (a, b) = (words(answer), words(last));
    if b.len() < 8 {
        return false;
    }
    let shared = a.intersection(&b).count();
    shared * 10 >= a.union(&b).count() * 9
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipts<'a>(calls: &[(&str, &str)], last: &'a str) -> Receipts<'a> {
        Receipts { question: "q", tools: vec!["web_search".into(), "fetch_url".into()], calls: calls.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), last_answer: last, search_unknown: false, wrote_before: false }
    }

    #[test]
    fn the_answers_seen_in_this_project_are_caught() {
        let none = receipts(&[], "");
        // From real runs on qwen3.5-2b and qwen3-0.6b.
        assert_eq!(check("I cannot determine the current time because I cannot access the web.", &none), Some(Problem::Denies));
        assert_eq!(check("I do not have any information about it because I cannot browse the live web.", &none), Some(Problem::Denies));
        // Not knowing is a problem only where it may search unasked (auto mode), and only
        // before any search.
        let dunno = "I'm not familiar with Deepak Matai.";
        assert_eq!(check(dunno, &none), None);
        let auto = Receipts { search_unknown: true, ..receipts(&[], "") };
        assert_eq!(check(dunno, &auto), Some(Problem::Unknown));
        let searched = Receipts { search_unknown: true, ..receipts(&[("web_search", "Web: nothing useful")], "") };
        assert_eq!(check(dunno, &searched), None);
        assert_eq!(check("To give you accurate information, I would need to call a web search.", &none), Some(Problem::Promise));
        assert_eq!(check("Let me search for that.", &none), Some(Problem::Promise));
        assert_eq!(check("I searched and Bitcoin is at $60,200.", &none), Some(Problem::Unbacked("web_search")));
        assert_eq!(check("  ", &none), Some(Problem::Empty));
        let last = "I'm Qwen3.5, a large language model developed by Tongyi Lab. I understand over 100 languages.";
        assert_eq!(check("I'm Qwen3.5, a large language model developed by Tongyi Lab. I understand over 100 languages.", &receipts(&[], last)), Some(Problem::Echo));
        assert_eq!(check("Hello! How can I help you today?", &none), None);
    }

    #[test]
    fn a_change_is_only_claimed_when_a_write_succeeded() {
        let turn = |question: &'static str, calls: &[(&str, &str)]| Receipts { question, tools: vec!["edit_file".into()], ..receipts(calls, "") };
        let ask = "change the port to 9000";
        let read = [("read_file", "PORT = 8000")];
        assert_eq!(check("The port has been changed.", &turn(ask, &read)), Some(Problem::Unchanged));
        let failed = [("edit_file", "Error: the old text is not in config.py")];
        assert_eq!(check("I've changed the port.", &turn(ask, &failed)), Some(Problem::Unchanged));
        assert_eq!(check("The port has been changed.", &turn(ask, &[("edit_file", "Edited config.py.")])), None);
        assert_eq!(check("I could not change the port: nothing was changed.", &turn(ask, &read)), None);
        // Talk of a change nobody ordered is not a claim, unless it is its own.
        assert_eq!(check("The port was changed in version 2.", &turn("what happened to the port?", &read)), None);
        assert_eq!(check("I changed config.py.", &turn("what happened?", &read)), Some(Problem::Unchanged));
        let wrote = Receipts { wrote_before: true, ..turn("did you?", &[]) };
        assert_eq!(check("Yes, I changed config.py.", &wrote), None);
        // Without file tools there is nothing to have changed.
        assert_eq!(check("I've updated the poem.", &receipts(&[], "")), None);
    }

    #[test]
    fn numbers_must_come_from_the_results() {
        let r = receipts(&[("web_search", "Web:\n- Bitcoin price\n  https://x\n  BTC trades at $60,212.50 today, up 1.2%.")], "");
        assert_eq!(check("Bitcoin is $60,212.50, up 1.2% (as of 2026).", &r), None);
        assert_eq!(check("Bitcoin is $61,900 today.", &r), Some(Problem::Ungrounded(vec!["61,900".into()])));
        assert_eq!(check("The search returned no results for that.", &r), Some(Problem::FalseNothing));
        // Numbers in code are not facts, whether or not the code was finished.
        let code = "Save this:\n```js\nconst speed = 0.75, width = 1280;\n```\nIt draws a car.";
        assert_eq!(check(code, &r), None);
        assert_eq!(check(code.split("\n```\n").next().unwrap(), &r), None);
        assert_eq!(check(&format!("{code} Bitcoin is $61,900."), &r), Some(Problem::Ungrounded(vec!["61,900".into()])));
        // A turn with no results is not held to them.
        assert_eq!(check("17 * 23 is 391, and 2^12 is 4096.", &receipts(&[], "")), None);
        assert!(Problem::Ungrounded(vec!["61,900".into()]).caveat().contains("61,900"));
    }
}
