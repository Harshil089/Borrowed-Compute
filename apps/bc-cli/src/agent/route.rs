//! Shortcuts: what the harness does before the model answers when the message's own words
//! say it (a reminder with a time, the time somewhere, arithmetic, the web or a named
//! site, exploit work at a named target, "yes, search it", past conversations, the
//! folder), so a model too small to choose a tool still answers from real results.
//! Messages no shortcut matches go to `pick`, which lets the model choose among the
//! tools that fit.

/// What to do first for a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Web,
    Files,
    Past,
    /// The time somewhere or arithmetic, worked out by code (`facts`).
    Fact,
    /// Exploit work naming a target: the harbor harness's checks go to the model first.
    Harbor,
}

impl Route {
    pub fn name(self) -> &'static str {
        match self {
            Route::Web => "web",
            Route::Files => "files",
            Route::Past => "past conversations",
            Route::Fact => "fact",
            Route::Harbor => "harbor",
        }
    }
}

/// The place whose time the message asks for ("" for here), when it asks for one.
pub fn clock_request(text: &str) -> Option<String> {
    let lower = text.to_lowercase().replace('’', "'");
    let asks = ["time in", "time is it", "what time", "what's the time", "whats the time", "the time there", "time now", "current time", "local time", "time at", "time right now"]
        .iter()
        .any(|p| lower.contains(p));
    // "what time is the meeting" asks when something happens, not the time now.
    let event = ["what time is the ", "what time does ", "what time do ", "what time was ", "what time will ", "what time should ", "what time are ", "what time is my ", "what time is our "]
        .iter()
        .any(|p| lower.contains(p))
        && !lower.contains("time is it");
    if !asks || event {
        return None;
    }
    Some(super::facts::place_in(text).map(|(name, _)| name).unwrap_or_default())
}

/// The arithmetic a message asks to work out, when it does.
pub fn sum_request(text: &str) -> Option<String> {
    let expr = super::facts::expression(text)?;
    let lower = text.to_lowercase();
    // A bare "9-10" is a range or a date as often as a sum.
    let asked = expr.contains(['*', '/', '^', '+']) || ["calculate", "what is", "what's", "whats", "how much is", "="].iter().any(|p| lower.contains(p));
    (asked && super::facts::calculate(&expr).is_ok()).then_some(expr)
}

/// A web address named in the message ("tryzenith.cloud"), opened directly: a search
/// engine knows little about a new site, but the site knows itself.
pub fn domain_in(text: &str) -> Option<String> {
    const ENDINGS: &[&str] = &[
        "com", "org", "net", "io", "ai", "dev", "app", "cloud", "co", "in", "uk", "xyz", "me", "so", "sh", "tech", "site", "info", "gg", "tv", "us", "de", "fr", "jp",
        "edu", "gov", "eu", "ca", "au", "page", "run", "tools", "studio", "online", "store", "blog",
    ];
    text.split_whitespace().find_map(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        let w = w.strip_prefix("https://").or(w.strip_prefix("http://")).unwrap_or(&w).trim_start_matches("www.").split('/').next()?.to_string();
        let (name, end) = w.rsplit_once('.')?;
        let ok = ENDINGS.contains(&end) && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') && !name.starts_with(['-', '.']);
        ok.then_some(w)
    })
}

/// Startpoints of exploit work: a message carrying one is exploit work, so the harbor
/// harness joins the offered tools whatever the ranking thinks, and a named target
/// routes to it before the web shortcut. Matched as substrings, so "hacking",
/// "vulnerable" and "scanning" count too.
const EXPLOIT_WORDS: &[&str] = &[
    "hack", "exploit", "vulnerab", "cve", "xss", "sqli", "inject", "pentest", "payload", "scan", "probe",
    "attack", "harbour", "harness",
];

/// Whether the message starts exploit work (a startpoint of the harbor harness).
pub fn exploit_startpoint(text: &str) -> bool {
    let lower = text.to_lowercase();
    EXPLOIT_WORDS.iter().any(|w| lower.contains(w))
}

/// Whether a short reply says yes to what the model offered last, and the offer was to
/// look something up: "yea so do it" after "I would need to search the web".
pub fn accepts_search(text: &str, last_answer: &str) -> bool {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let yes = words.len() <= 6
        && words.iter().any(|w| ["yes", "yea", "yeah", "yep", "sure", "ok", "okay", "go", "do", "please", "search", "proceed"].contains(w));
    let offered = ["search", "look it up", "look up", "web", "browse", "find out"].iter().any(|p| last_answer.to_lowercase().contains(p));
    yes && offered
}

/// Whether the message points back at something said in another conversation.
pub fn refers_to_past(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    [
        "i mentioned", "i told you", "told you about", "we discussed", "we talked", "we spoke", "did i ask", "did i say", "did i tell", "did i mention", "you said",
        "last time", "previous conversation", "earlier conversation", "other conversation", "remember what", "remember when", "remember the", "what was that",
        "i asked you", "i said", "remind you", "do you remember",
    ]
    .iter()
    .any(|p| lower.contains(p))
        // "yesterday" or "earlier" alone is as often about the world ("how did the market
        // do yesterday"); with a word for talking it is about a conversation.
        || (["yesterday", "last week", "earlier", "before", "last time"].iter().any(|p| lower.contains(p))
            && lower.split(|c: char| !c.is_alphanumeric()).any(|w| SPEECH.contains(&w)))
}

/// Words for something said in a conversation.
const SPEECH: &[&str] = &["ask", "asked", "say", "said", "tell", "told", "mention", "mentioned", "discuss", "discussed", "talk", "talked", "chat", "chatted"];

/// Whether the message is about the chosen folder by its words alone.
pub fn refers_to_folder(text: &str) -> bool {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();
    ["folder", "folders", "file", "files", "directory", "project", "repo", "codebase", "readme"].iter().any(|w| words.contains(w))
        || ["in this", "in here", "this code", "these files"].iter().any(|p| lower.contains(p))
}

/// Whether a message asks or tells to look for something, rather than chats.
pub fn asks_something(text: &str) -> bool {
    const ASKS: &[&str] = &[
        "what", "whats", "which", "who", "where", "when", "how", "why", "does", "do", "is", "are", "can", "find", "show", "list", "explain", "describe", "summarize",
        "read", "look", "check", "review", "tell",
    ];
    let lower = text.to_lowercase();
    lower.contains('?') || lower.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).is_some_and(|w| ASKS.contains(&w))
}

/// The word to look for in the folder when a message starts with an order to find it: its
/// longest, the likeliest to be a name in the code, without its ending.
pub fn finds(text: &str) -> Option<String> {
    let mut words = super::memory::words(text).into_iter();
    ["find", "grep", "locate"].contains(&words.next()?.as_str()).then(|| words.rev().max_by_key(|w| w.len()))?.map(|w| super::memory::stem(&w).to_string())
}

/// What a question names that `results` do not have. Someone asked for by name is there
/// only when one line has the whole name: a page about an Arvin and another about a Tolbeck
/// say nothing of an Arvin Tolbeck. Other names are looked for word by word.
pub fn missing(question: &str, results: &str) -> Vec<String> {
    // The harness's own lines repeat the question's words, and are no evidence of them.
    let results: String = results.lines().filter(|l| !l.contains("of this page about \"") && !l.starts_with("No results")).flat_map(|l| [l, "\n"]).collect::<String>().to_lowercase();
    let who = asked_for(question);
    let whole = who.is_empty() || results.lines().any(|l| who.iter().all(|w| l.contains(w.as_str())));
    let mut out: Vec<String> = if whole { Vec::new() } else { vec![who.join(" ")] };
    out.extend(names(question).into_iter().filter(|n| !who.contains(n) && !results.contains(n.as_str())));
    out
}

/// Whether the question can only be about a person ("who is …", not "tell me about …").
pub fn asks_a_person(text: &str) -> bool {
    text.trim_start().get(..3).is_some_and(|w| w.eq_ignore_ascii_case("who"))
}

/// The words of the name in "who is …".
pub fn asked_for(text: &str) -> Vec<String> {
    // Up to the sentence's end: "who is X. search it" asks for X.
    let first = text.split_inclusive(['.', '?', '!', ',']).next().unwrap_or(text);
    let words = if asks_who(first) { first.split_whitespace().skip(2).collect() } else { Vec::new() };
    words.into_iter().map(|w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).filter(|w| w.len() >= 2 && !["about", "do", "you", "know", "the"].contains(&w.as_str())).collect()
}

/// The names a question is about, in lowercase: who it asks for, and words written with a
/// capital inside a sentence.
pub fn names(text: &str) -> Vec<String> {
    let word = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let mut out = asked_for(text);
    let mut start = true;
    for w in text.split_whitespace() {
        if !start && w.chars().next().is_some_and(char::is_uppercase) {
            out.push(word(w));
        }
        start = w.ends_with(['.', '?', '!', ':']);
    }
    out.retain(|w| w.len() >= 3 && !super::memory::words(w).is_empty() && !["about", "know"].contains(&w.as_str()));
    out.sort();
    out.dedup();
    out
}

/// What to search the web for, when a message asks for something only the web has: news,
/// anything current, or a search outright.
pub fn web_query(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.split(|c: char| !c.is_alphanumeric()).any(|x| x == *w));
    let phrase = |phrases: &[&str]| phrases.iter().any(|p| lower.contains(p));
    let wants = has(&["news", "headlines", "latest", "newest", "weather", "forecast", "google", "internet", "online"])
        || phrase(&[
            "on the web", "search the web", "web search", "look up", "who won", "score of", "price of", "right now", "this week", "today's", "todays", "yesterday's", "currently",
            "updates on", "update on", "stock market", "share price", "stock price", "exchange rate",
        ])
        // Weather asked about a time ("will it snow this weekend"), not a poem about rain.
        || (has(&["rain", "raining", "snow", "snowing", "sunny", "temperature", "storm", "humid", "humidity"])
            && (phrase(&["will it", "is it going to", "going to"]) || has(&["today", "tonight", "tomorrow", "weekend", "now"])));
    wants.then(|| search_words(text))
}

/// What to search for when a message sends an earlier question back to the web: "no,
/// search it around Delft", "i meant arvin tolbeck". `searched` is whether the web was
/// searched for the question before; `asks` are the person's earlier messages, newest first.
/// The names of the last one that had any come along when the message points back at them.
pub fn search_again(text: &str, asks: &[&str], searched: bool) -> Option<String> {
    let lower = text.to_lowercase().replace('’', "'");
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    // A correction names the thing outright.
    if let Some(at) = ["i meant ", "i mean "].iter().find_map(|p| lower.find(p).map(|i| i + p.len())).filter(|_| searched) {
        let meant = lower[at..].trim();
        return (!meant.is_empty()).then(|| if asks.iter().any(|a| asks_who(a)) { format!("who is {meant}") } else { meant.to_string() });
    }
    // "Search" as an order, near the start; the folder has its own search.
    let order = words.iter().take(4).any(|w| *w == "search") && !refers_to_folder(text) && !words.contains(&"code") && !makes_text(&lower);
    if !order {
        return None;
    }
    let back = ["it", "him", "her", "them", "that", "this", "name", "mentioned", "again"].iter().any(|w| words.contains(w));
    let own: Vec<&str> = text.split_whitespace().filter(|w| !["no", "no,", "naa", "nah"].contains(&w.to_lowercase().trim_matches('.'))).collect();
    let own = own.join(" ");
    // Who it was about first: a later message may name only a place.
    let about = asks.iter().find(|a| asks_who(a)).or(asks.iter().find(|a| !names(a).is_empty())).filter(|_| back);
    Some(match about {
        Some(a) if asks_who(a) => format!("{}? {own}", a.trim().trim_end_matches(['?', '.', '!'])),
        Some(a) => format!("{} {own}", names(a).join(" ")),
        None => own,
    })
}

/// The question's own words, less the asking: what goes to the search.
pub fn search_words(text: &str) -> String {
    const ASKING: &[&str] = &[
        "can", "could", "would", "you", "please", "check", "search", "look", "up", "for", "find", "on", "the", "web", "internet", "online", "google", "me", "tell",
        "give", "show", "just", "a", "an", "of", "about", "what", "whats", "what's", "is", "are", "some", "read", "get", "how", "hows", "how's", "i", "do", "does",
        "want", "know", "any", "there", "and", "right",
        // Results are today's already; the word only finds pages about dates.
        "today", "today's", "todays", "now", "currently",
    ];
    let word = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('’', "'");
    let words: Vec<&str> = text.split_whitespace().filter(|w| !ASKING.contains(&word(w).as_str())).collect();
    let query = words.join(" ").trim_matches(|c: char| !c.is_alphanumeric()).to_string();
    if query.is_empty() {
        text.trim().to_string()
    } else {
        query
    }
}

/// Whether a message is about the date or time, so the model needs the clock.
pub fn asks_time(text: &str) -> bool {
    const TIME: &[&str] = &[
        "time", "date", "day", "today", "tonight", "tomorrow", "yesterday", "now", "week", "weekend", "month", "year", "clock", "when", "morning", "evening",
        "afternoon", "hour", "hours", "minutes", "schedule", "remind", "deadline", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
    ];
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| TIME.contains(&w))
}

/// Ways to ask for a reminder.
const REMIND: &[&str] = &["remind me", "ping me", "nudge me", "alert me", "notify me", "set a reminder", "set reminder"];

/// A note the person asks to keep in so many words ("remember that I prefer short
/// answers", "keep in mind I'm vegetarian"): what to note.
/// "who is Deepak Matai": a question about someone by name. A small model makes up an
/// answer about a person it does not know rather than say so, so in auto mode it is looked up.
pub fn asks_who(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    let t = lower.trim().trim_end_matches(['?', '.', '!']).trim();
    let Some(rest) = ["who is ", "who's ", "who was ", "who are ", "tell me about ", "what do you know about "].iter().find_map(|p| t.strip_prefix(p)) else { return false };
    let words: Vec<&str> = rest.split_whitespace().collect();
    const NOT_A_NAME: &[&str] = &["he", "she", "it", "this", "that", "they", "you", "i", "we", "me", "him", "her", "them", "your", "my", "there", "the", "a", "an"];
    !words.is_empty() && words.len() <= 5 && !NOT_A_NAME.contains(&words[0])
}

/// A bare "remember this" keeps the last exchange: `last_ask` and `last_answer`.
pub fn remember_request(text: &str, last_ask: &str, last_answer: &str) -> Option<String> {
    let lower = text.to_lowercase().replace('’', "'");
    let start = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
    let start = ["please ", "can you ", "could you ", "pls ", "ok ", "okay ", "now "].iter().fold(start, |s, p| s.strip_prefix(p).unwrap_or(s));
    const BARE: &[&str] = &[
        "remember this", "remember that", "remember it", "remember this for me", "remember that for me", "remember this for later", "remember that for later",
        "save this", "save that", "save this to memory", "save that to memory", "add this to memory", "add that to memory", "add this to your memory",
        "note this", "note that down", "note this down", "make a note of this", "make a note of that", "keep this in mind", "keep that in mind",
        "memorize this", "memorise this", "memorize that", "memorise that", "don't forget this", "don't forget that",
    ];
    let bare = start.trim_end_matches(|c: char| !c.is_alphanumeric());
    if BARE.contains(&bare) {
        let answer = last_answer.replace("**", "");
        let answer = answer.trim();
        if answer.is_empty() {
            return None;
        }
        let ask = last_ask.trim();
        let ask = if ask.is_empty() { String::new() } else { format!("{}: ", ask.trim_end_matches(['?', '.', '!'])) };
        return Some(format!("{ask}{}", super::format::clip(answer, 600)));
    }
    let offset = lower.len() - start.len();
    let ask = ["remember that ", "remember: ", "keep in mind that ", "keep in mind ", "note that ", "make a note that ", "don't forget that "].into_iter().find(|p| start.starts_with(p))?;
    let note = text[offset + ask.len()..].trim().trim_end_matches(['.', '!']).trim();
    (!note.is_empty() && !note.ends_with('?')).then(|| note.to_string())
}

/// Arithmetic that goes on from the last result ("and times 3?", "divide that by 4"),
/// written out with it.
pub fn follow_up_sum(text: &str, last: &str) -> Option<String> {
    let mut t = text.to_lowercase().trim().trim_end_matches(['?', '.', '!']).trim().to_string();
    if last.is_empty() || t.split_whitespace().count() > 8 {
        return None;
    }
    for p in ["and ", "then ", "now ", "ok ", "okay ", "so ", "what about ", "how about ", "what's ", "what is "] {
        if let Some(rest) = t.strip_prefix(p) {
            t = rest.to_string();
        }
    }
    const OPS: &[(&str, &str)] = &[
        ("multiplied by ", "*"), ("multiply that by ", "*"), ("multiply it by ", "*"), ("that times ", "*"), ("it times ", "*"), ("times ", "*"), ("x ", "*"),
        ("divided by ", "/"), ("divide that by ", "/"), ("divide it by ", "/"), ("that over ", "/"), ("over ", "/"),
        ("plus ", "+"), ("add ", "+"), ("minus ", "-"), ("subtract ", "-"), ("take away ", "-"),
        ("to the power of ", "^"), ("squared", "^ 2"),
    ];
    let (op, sym) = OPS.iter().find(|(op, _)| t.starts_with(op))?;
    let rest = t[op.len()..].trim();
    if *sym == "^ 2" {
        return rest.is_empty().then(|| format!("{last} ^ 2"));
    }
    rest.parse::<f64>().ok()?;
    Some(format!("{last} {sym} {rest}"))
}

/// Whether the message gives any grounds for a call to `tool`: a model too small to
/// choose sets reminders, notes and clocks for a haiku. Tools not named here always may.
pub fn grounds(tool: &str, text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    let phrase = |list: &[&str]| list.iter().any(|p| lower.contains(p));
    match tool {
        "remind" => has(&["remind", "reminder", "reminders"]) || phrase(REMIND),
        "remember" => has(&["remember", "note", "notes", "keep", "save", "forget", "prefer", "my", "i'm", "im"]) || phrase(&["i am ", "call me"]),
        "recall" => refers_to_past(text) || has(&["remember", "before", "earlier", "previous", "previously", "mentioned", "said", "told"]),
        "clock" => clock_request(text).is_some() || has(&["time", "date", "day", "today", "tonight", "tomorrow", "clock", "timezone", "o'clock"]),
        "calculate" => lower.chars().any(|c| c.is_ascii_digit()) || has(&["times", "plus", "minus", "divided", "percent", "sum", "average", "total", "multiply", "divide", "square", "squared"]),
        // A helper is for long work: the folder, research, or a long message.
        "task" => words.len() >= 30 || refers_to_folder(text) || has(&["research", "investigate", "compare", "audit", "review", "analyze", "analyse"]),
        "web_search" | "fetch_url" => !makes_text(&lower) || web_query(text).is_some() || domain_in(text).is_some(),
        _ => true,
    }
}

/// Whether the message asks for writing from what the model knows (a poem, a
/// translation, an explanation) rather than for facts it would look up.
pub fn makes_text(lower: &str) -> bool {
    let start = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
    let start = ["please ", "can you ", "could you ", "pls ", "now ", "ok ", "okay "].iter().fold(start, |s, p| s.strip_prefix(p).unwrap_or(s));
    ["write ", "compose ", "translate ", "rewrite ", "rephrase ", "draft ", "explain ", "summarize ", "summarise ", "tell me a ", "make up ", "give me a name", "suggest a name", "come up with "]
        .iter()
        .any(|p| start.starts_with(p))
        || lower.contains(" in french") || lower.contains(" into french") || lower.contains(" in spanish") || lower.contains(" into spanish")
}

/// The person's own earlier line in this conversation that a question about "my …"
/// asks back ("what's my dog called?" after "my dog's name is Bruno"), newest first.
pub fn said_before<'a>(text: &str, earlier: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let lower = text.to_lowercase().replace('’', "'");
    let asks = lower.contains('?') || ["what", "who", "which", "where", "when", "how"].iter().any(|w| lower.starts_with(w));
    if !asks || !lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == "my") {
        return None;
    }
    const PLAIN: &[&str] = &["what", "whats", "s", "my", "is", "are", "was", "the", "a", "an", "called", "name", "named", "who", "which", "where", "when", "how", "do", "does", "you", "know", "remember", "i", "me", "of", "again", "tell"];
    let stem = |w: &str| w.trim_end_matches("'s").trim_end_matches('s').to_string();
    let content = |t: &str| -> Vec<String> { t.to_lowercase().replace('’', "'").split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty() && !PLAIN.contains(w)).map(stem).filter(|w| !w.is_empty()).collect() };
    let wanted = content(&lower);
    if wanted.is_empty() {
        return None;
    }
    earlier.filter(|m| m.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "my")).find(|m| content(m).iter().any(|w| wanted.contains(w)))
}

/// What kind of answer the question's first word asks for, said to a small model with
/// the results: asked "who scored lowest", it otherwise gives the score, not the name.
pub fn answer_shape(question: &str) -> &'static str {
    let lower = question.trim().to_lowercase();
    let first = lower.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).unwrap_or("");
    match first {
        "who" | "whom" | "whose" => " It asks who: give the name.",
        "when" => " It asks when: give the date or time.",
        "where" => " It asks where: give the place.",
        _ if lower.starts_with("how many") || lower.starts_with("how much") => " It asks how many: give the number.",
        _ => "",
    }
}

/// Words that ask for something recent rather than name it.
pub const RECENT: &[&str] = &["latest", "recent", "news", "headlines", "update", "updates", "new"];

/// A reminder the message asks for, when it says the time: (the message, what to remind).
pub fn reminder_request(text: &str) -> Option<(String, String)> {
    let lower = text.to_lowercase();
    let (i, ask) = REMIND.iter().find_map(|p| lower.find(p).map(|i| (i, *p)))?;
    super::remind::parse_when(text, chrono::Local::now())?;
    let what = text[i + ask.len()..].trim();
    let what = ["to ", "that ", "about ", "of "].iter().find_map(|p| what.strip_prefix(p)).unwrap_or(what).trim_end_matches(['.', '!']);
    Some((text.to_string(), what.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_correction_searches_for_what_was_meant() {
        let ask = ["search something related to delft for him", "who is Joren Vastrik"];
        assert_eq!(search_again("i meant arvin tolbeck", &ask, true).as_deref(), Some("who is arvin tolbeck"));
        assert_eq!(search_again("i meant arvin tolbeck", &ask, false), None);
        let again = search_again("no no. search it revolving around Delft University", &ask, true).unwrap();
        assert_eq!(again, "who is Joren Vastrik? search it revolving around Delft University");
        assert_eq!(names(&again), ["delft", "joren", "university", "vastrik"]);
        assert_eq!(search_again("search for good pizza in Pune", &ask, false).as_deref(), Some("search for good pizza in Pune"));
        assert!(search_again("search the project for TODO", &ask, true).is_none() && search_again("write a search function in python", &ask, true).is_none());
        assert!(search_again("what is a binary search tree", &ask, true).is_none());
    }

    #[test]
    fn names_are_what_a_question_is_about() {
        assert_eq!(names("who is arvin tolbeck"), ["arvin", "tolbeck"]);
        assert_eq!(names("who is Milna Oderkast. search it alongside Delft University"), ["delft", "milna", "oderkast", "university"]);
        assert_eq!(names("What is the weather in Paris?"), ["paris"]);
        let two = "- Joel Tolbeck, actor\n- About Arvin Chahal, swimmer";
        assert_eq!(missing("who is arvin tolbeck", two), ["arvin tolbeck"]);
        let own = "College\n[The 6 passages of this page about \"arvin tolbeck\", in page order]\n\nJoel Tolbeck";
        assert_eq!(missing("who is arvin tolbeck", own), ["arvin tolbeck"]);
        assert!(missing("who is Deepak Matai", "- Deepak J Matai named CEO").is_empty());
        assert!(missing("who is the CEO of Apple", "Apple CEO of the year").is_empty());
        assert_eq!(missing("weather in Paris and Zorblatt", "Paris: sunny"), ["zorblatt"]);
        assert!(names("latest rust release").is_empty() && names("Hello. How are you?").is_empty());
        assert_eq!(finds("find where the password is checked").as_deref(), Some("password"));
        assert_eq!(finds("find the needles").as_deref(), Some("needle"));
        assert!(finds("where is Paris").is_none() && finds("find").is_none());
        assert!(asks_something("Which port?") && asks_something("find the bug") && !asks_something("go on") && !asks_something("thanks"));
    }

    #[test]
    fn a_reminder_with_a_time_is_read_from_the_message() {
        assert_eq!(reminder_request("remind me to call ayush at 9pm"), Some(("remind me to call ayush at 9pm".into(), "call ayush at 9pm".into())));
        assert_eq!(reminder_request("Can you remind me in 20 minutes to stretch."), Some(("Can you remind me in 20 minutes to stretch.".into(), "in 20 minutes to stretch".into())));
        assert_eq!(reminder_request("remind me to call ayush"), None);
        assert_eq!(reminder_request("call ayush at 9pm"), None);
    }

    #[test]
    fn exploit_startpoints_spot_exploit_work() {
        assert!(exploit_startpoint("plan an attack on example.com using harbour harness"));
        assert!(exploit_startpoint("Hack the site for me"));
        assert!(exploit_startpoint("any vulnerabilities in example.com"));
        assert!(exploit_startpoint("scanning that host"));
        assert!(!exploit_startpoint("what is the weather"));
        assert!(!exploit_startpoint("write me a poem about the sea"));
    }

    #[test]
    fn some_messages_route_by_their_words_alone() {
        assert!(refers_to_past("what was that restaurant I mentioned before?"));
        assert!(refers_to_past("remember what we discussed about the deployment last week?"));
        assert!(!refers_to_past("what is a restaurant?"));
        assert!(refers_to_past("what did i remind you of?"));
        assert!(!refers_to_past("Hola!") && !refers_to_past("how are you?"));
        assert!(refers_to_folder("what do you see in this folder?"));
        assert!(refers_to_folder("summarize the README"));
        assert!(!refers_to_folder("write a haiku about rain"));
    }

    #[test]
    fn asking_for_news_or_the_web_gives_a_search_of_the_question() {
        assert_eq!(web_query("can you check for today’s cybersecurity news on the web").as_deref(), Some("cybersecurity news"));
        assert_eq!(web_query("just give me the latest F1 grand prix results").as_deref(), Some("latest F1 grand prix results"));
        assert_eq!(web_query("how about the latest colima pipeline").as_deref(), Some("latest colima pipeline"));
        assert_eq!(web_query("latest news?").as_deref(), Some("latest news"));
        assert_eq!(web_query("what's the weather in Pune?").as_deref(), Some("weather in Pune"));
        assert_eq!(web_query("read the README and fix the build"), None);
        assert_eq!(clock_request("whats the time in england").as_deref(), Some("england"));
        assert_eq!(clock_request("what time is it?").as_deref(), Some(""));
        assert_eq!(clock_request("how much time does rice take in india"), None);
        assert_eq!(clock_request("what time is the meeting?"), None);
        assert_eq!(clock_request("what time does the match start"), None);
        assert_eq!(sum_request("what is 17 times 23?").as_deref(), Some("17 * 23"));
        assert_eq!(sum_request("call me at 9-10"), None);
        assert_eq!(sum_request("the 2026 world cup"), None);
        assert_eq!(domain_in("what do you know about tryzenith.cloud").as_deref(), Some("tryzenith.cloud"));
        assert_eq!(domain_in("open https://www.example.com/a?b"), Some("example.com".into()));
        assert_eq!(domain_in("summarize notes.txt"), None);
        assert!(accepts_search("Yea so do it", "To give you accurate information, I would need to call a web search."));
        assert!(!accepts_search("yes", "Hello! How can I help?"));
        assert!(!accepts_search("do you think search engines are good for privacy and the world", "I can search the web."));
        assert!(asks_time("what day is it?") && asks_time("remind me at 9") && !asks_time("hmmm") && !asks_time("can you code?"));
        assert_eq!(web_query("search the project for TODO"), None);
    }
    #[test]
    fn misroutes_from_the_review_go_where_they_belong() {
        assert!(!refers_to_past("did i break the build?"));
        assert!(!refers_to_past("have i set this up right?"));
        assert!(!refers_to_past("how did the stock market do yesterday"));
        assert!(refers_to_past("what did I ask you yesterday?"));
        assert!(refers_to_past("what was that thing you said before about rust"));
        assert!(web_query("how did the stock market do yesterday").is_some());
        assert!(web_query("is it going to rain in london today").is_some());
        assert!(web_query("will it snow in Toronto this weekend").is_some());
        assert_eq!(web_query("write a haiku about rain"), None);
        assert_eq!(web_query("update the readme"), None);
    }

    #[test]
    fn notes_reminders_and_follow_up_sums_are_read_from_the_message() {
        assert!(asks_who("who is deepak matai"));
        assert!(asks_who("Who's Satya Nadella?"));
        assert!(asks_who("tell me about Ada Lovelace"));
        assert!(!asks_who("who is she"));
        assert!(!asks_who("who is the best at chess in the whole world right now honestly"));
        assert!(!asks_who("what is a closure"));
        let r = |t: &str| remember_request(t, "", "");
        assert_eq!(r("remember that I prefer short answers").as_deref(), Some("I prefer short answers"));
        assert_eq!(r("Please keep in mind that I'm vegetarian.").as_deref(), Some("I'm vegetarian"));
        assert_eq!(r("remember what we discussed?"), None);
        assert_eq!(r("do you remember that film?"), None);
        // A bare "remember this" keeps the last exchange, and needs one.
        assert_eq!(r("remember this"), None);
        let kept = remember_request("Remember this!", "who is deepak matai", "**Deepak J Matai** is the CEO of Bajaj Finserv Health.");
        assert_eq!(kept.as_deref(), Some("who is deepak matai: Deepak J Matai is the CEO of Bajaj Finserv Health."));
        assert!(remember_request("please save this", "q", "a").is_some());
        assert_eq!(remember_request("remember this film?", "q", "a"), None);
        assert!(reminder_request("ping me at 6pm to water the plants").is_some());
        assert_eq!(follow_up_sum("and times 3?", "144").as_deref(), Some("144 * 3"));
        assert_eq!(follow_up_sum("divide that by 4", "120").as_deref(), Some("120 / 4"));
        assert_eq!(follow_up_sum("squared?", "12").as_deref(), Some("12 ^ 2"));
        assert_eq!(follow_up_sum("and times 3?", ""), None);
        assert_eq!(follow_up_sum("tell me a joke", "144"), None);
        assert_eq!(super::super::facts::expression("multiply 125 by 8").as_deref(), Some("125 * 8"));
    }

    #[test]
    fn calls_need_grounds_in_the_message() {
        assert!(!grounds("remind", "translate 'good morning' to French"));
        assert!(!grounds("clock", "translate 'good morning' to French"));
        assert!(!grounds("web_search", "translate 'good morning' to French"));
        assert!(!grounds("web_search", "write a haiku about rain"));
        assert!(!grounds("clock", "how many days are in a leap year?"));
        assert!(!grounds("task", "is it going to rain in london today"));
        assert!(grounds("web_search", "what is the capital of Australia?"));
        assert!(grounds("web_search", "write a summary of today's news"));
        assert!(grounds("clock", "what day is it?"));
        assert!(grounds("calculate", "what is 12 times 12"));
        assert!(grounds("remember", "my favourite colour is teal"));
        assert!(grounds("read_file", "anything"));
    }

    #[test]
    fn a_question_back_finds_the_line_it_asks_about() {
        let said = ["my dog's name is Bruno", "hello there"];
        assert_eq!(said_before("what's my dog called?", said.iter().copied()), Some("my dog's name is Bruno"));
        assert_eq!(said_before("what's my favourite colour?", ["my favourite colour is teal"].into_iter()), Some("my favourite colour is teal"));
        assert_eq!(said_before("what's my cat called?", said.iter().copied()), None);
        assert_eq!(said_before("my dog is great", said.iter().copied()), None);
    }

    #[test]
    fn the_answer_shape_follows_the_question_word() {
        assert!(answer_shape("who scored lowest?").contains("name"));
        assert!(answer_shape("How many days are in a leap year").contains("number"));
        assert_eq!(answer_shape("what is rust"), "");
    }
}
