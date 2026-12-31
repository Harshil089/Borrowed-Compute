//! Which computers each phrase of a reply means, from what the app knows about them: a
//! name, a maker, laptop or desktop, Mac or Windows, a graphics card, which one is this.
//! The model never learns names; it judges the reply with each phrase replaced by who it
//! means. A port of the linker the model was trained with (`linker.py` on the
//! `crab-weights` branch), held to its results by `tests/parity.rs`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Computer {
    pub name: String,
    /// "Apple", "Dell"…; empty or "custom build" where there is none to speak of.
    #[serde(default)]
    pub maker: String,
    /// "laptop" or "desktop".
    pub kind: String,
    /// "mac" or "windows".
    pub os: String,
    /// A graphics card of its own.
    #[serde(default)]
    pub gpu: bool,
    #[serde(default)]
    pub this: bool,
}

/// A phrase meaning some of the computers. `start` and `end` count characters of
/// [`norm`]'s text.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub computers: BTreeSet<usize>,
    pub plural: bool,
}

/// The reply as the model reads it.
pub fn norm(s: &str) -> String {
    let s: Vec<char> = s.to_lowercase().replace('’', "'").chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        // "studio's" reads as "studios".
        if s[i] == '\'' && s.get(i + 1) == Some(&'s') && !s.get(i + 2).is_some_and(|c| c.is_alphanumeric() || *c == '_') {
            i += 1;
            continue;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

struct Word {
    text: String,
    start: usize,
    end: usize,
}

fn words(s: &str) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut open = false;
    for (i, c) in norm(s).chars().enumerate() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || ('\u{c0}'..='\u{ffff}').contains(&c) {
            match out.last_mut() {
                Some(w) if open => {
                    w.text.push(c);
                    w.end = i + 1;
                }
                _ => out.push(Word { text: c.to_string(), start: i, end: i + 1 }),
            }
            open = true;
        } else {
            open = false;
        }
    }
    out
}

/// Edit distance with swapped neighbours counting once.
fn dist(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut d: Vec<Vec<usize>> = (0..=a.len()).map(|i| (0..=b.len()).map(|j| if i == 0 || j == 0 { i + j } else { 0 }).collect()).collect();
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// The same word, or a small slip of it.
fn near(w: &str, t: &str) -> bool {
    if w == t {
        return true;
    }
    let length = t.chars().count();
    let digit = w.chars().chain(t.chars()).any(char::is_numeric);
    if digit || length < 4 || w.chars().next() != t.chars().next() && length < 6 {
        return false;
    }
    dist(w, t) <= if length >= 8 { 2 } else { 1 }
}

/// Words people use in passing, never read as the start of a name.
const COMMON: &[&str] = &["work", "home", "game", "play", "main", "some", "that", "this", "only", "just", "make", "desk", "down", "back", "free", "fine", "good", "over", "side", "every", "other", "with", "them", "room"];
/// A misspelled name never takes these in: "no reception-pc" is not a typo of reception-pc.
const JOINERS: &[&str] = &["no", "not", "n", "and", "or", "but", "except", "use", "only", "yes", "skip", "a", "the", "on", "is", "my"];
const KIND: &[(&str, &str)] = &[("laptop", "laptop"), ("laptops", "laptop"), ("notebook", "laptop"), ("lappy", "laptop"), ("desktop", "desktop"), ("desktops", "desktop"), ("tower", "desktop")];
const OS: &[(&str, &str)] = &[("mac", "mac"), ("macs", "mac"), ("macbook", "mac"), ("macbooks", "mac"), ("apple", "mac"), ("imac", "mac"), ("windows", "windows"), ("win", "windows")];
const GPU: &[&str] = &["gpu", "gpus", "graphics"];
const PLURAL: &[&str] = &["laptops", "desktops", "macs", "macbooks", "pcs", "computers", "machines", "ones", "boxes"];
const NOUN: &[&str] = &["one", "ones", "computer", "computers", "machine", "machines", "pc", "pcs", "box", "boxes", "rig", "thing", "card"];
/// Words that are part of many names and say nothing on their own.
const STOP: &[&str] = &["the", "a", "my", "s", "of", "in", "on", "to", "and", "or", "pc", "not", "use", "no", "one", "this", "that", "it", "is"];

fn known(table: &[(&str, &str)], w: &str) -> bool {
    table.iter().any(|(k, _)| *k == w)
}

/// What a maker is called in a sentence.
fn maker(c: &Computer) -> String {
    c.maker.to_lowercase().split_whitespace().next().unwrap_or("custom").to_string()
}

/// One thing a descriptive word says of a computer.
#[derive(Debug, Clone, PartialEq)]
enum Says {
    Kind(&'static str),
    Os(&'static str),
    Gpu,
    Maker(String),
    This,
}

impl Says {
    fn fits(&self, c: &Computer) -> bool {
        match self {
            Says::Kind(k) => c.kind == *k,
            Says::Os(o) => c.os == *o,
            Says::Gpu => c.gpu,
            Says::Maker(m) => maker(c) == *m,
            Says::This => c.this,
        }
    }
}

fn describes(w: &str, computers: &[Computer]) -> Option<Says> {
    let close = |k: &str| w == k || k.len() >= 5 && near(w, k);
    if let Some((_, v)) = KIND.iter().find(|(k, _)| close(k)) {
        return Some(Says::Kind(v));
    }
    if let Some((_, v)) = OS.iter().find(|(k, _)| close(k)) {
        return Some(Says::Os(v));
    }
    if GPU.contains(&w) {
        return Some(Says::Gpu);
    }
    let spoken = computers.iter().filter(|c| !c.maker.is_empty() && c.maker != "custom build").any(|c| maker(c) == w || w.chars().count() > 3 && near(w, &maker(c)));
    if spoken && !known(OS, w) {
        return computers.iter().map(maker).find(|m| near(w, m)).map(Says::Maker);
    }
    ["this", "here", "local", "locally", "current", "thi", "tihs", "thsi", "htis"].contains(&w).then_some(Says::This)
}

pub fn link(reply: &str, computers: &[Computer]) -> Vec<Span> {
    let ws = words(reply);
    let text: Vec<char> = norm(reply).chars().collect();
    let toks: Vec<&str> = ws.iter().map(|w| w.text.as_str()).collect();
    let n = toks.len();
    let names: Vec<Vec<String>> = computers.iter().map(|c| words(&c.name).into_iter().map(|w| w.text).collect()).collect();
    let mut taken = vec![false; n];
    // Spans by word: first, last (both inside), who, plural.
    let mut spans: Vec<(usize, usize, BTreeSet<usize>, bool)> = Vec::new();

    // Whole names first, longest first, so "studio 2" is not read as "studio".
    let mut order: Vec<usize> = (0..computers.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(names[i].concat().chars().count()));
    for i in order {
        let t = names[i].concat();
        let others: Vec<String> = names.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, x)| x.concat()).collect();
        for length in (1..=(names[i].len() + 1).min(n)).rev() {
            for a in 0..=n - length {
                if taken[a..a + length].iter().any(|&x| x) {
                    continue;
                }
                let w = toks[a..a + length].concat();
                let slip = || {
                    !toks[a..a + length].iter().any(|x| JOINERS.contains(x) && !names[i].iter().any(|y| y == x))
                        && near(&w, &t)
                        && !others.contains(&w)
                        && !others.iter().any(|o| dist(&w, o) <= dist(&w, &t))
                        && !known(OS, &w)
                        && !known(KIND, &w)
                };
                if w == t || slip() {
                    spans.push((a, a + length - 1, BTreeSet::from([i]), false));
                    taken[a..a + length].fill(true);
                }
            }
        }
    }

    // Parts of names: a word only some names have.
    let plain = |w: &str| !STOP.contains(&w) && !known(KIND, w) && !known(OS, w) && !NOUN.contains(&w);
    for a in 0..n {
        let w = toks[a];
        let length = w.chars().count();
        if taken[a] || !plain(w) || length <= 1 {
            continue;
        }
        let found: BTreeSet<usize> = names
            .iter()
            .enumerate()
            .filter(|(_, parts)| {
                parts.iter().any(|t| {
                    plain(t)
                        && (near(w, t)
                            || length >= 3
                                && t.chars().count() > length
                                && t.starts_with(w)
                                && (t.chars().any(char::is_numeric) || length >= 4 && !COMMON.contains(&w)))
                })
            })
            .map(|(i, _)| i)
            .collect();
        // "happy new year" is not the computer called new-tower.
        let loose = ["new", "old", "big", "main"].contains(&w) && !(a > 0 && ["the", "my", "that"].contains(&toks[a - 1]) || toks.get(a + 1).is_some_and(|x| NOUN.contains(x)));
        if !found.is_empty() && !loose {
            spans.push((a, a, found, false));
            taken[a] = true;
        }
    }

    // Descriptions: a run of words such as "the windows laptop" narrows to what fits all.
    let mut a = 0;
    while a < n {
        let Some(first) = (!taken[a]).then(|| describes(toks[a], computers)).flatten() else {
            a += 1;
            continue;
        };
        let mut b = a;
        let mut all = vec![first];
        while b + 1 < n && !taken[b + 1] {
            match describes(toks[b + 1], computers) {
                Some(more) => all.push(more),
                None if NOUN.contains(&toks[b + 1]) || ["with", "the", "a"].contains(&toks[b + 1]) => {}
                None => break,
            }
            b += 1;
        }
        while ["with", "the", "a"].contains(&toks[b]) {
            b -= 1;
        }
        let only_this = all == [Says::This];
        // "this is", "this time" and the like point at no computer.
        if only_this && toks[a] == "this" && b == a && a + 1 < n && !["and", "or", "only", "too", "as", "but", "pls", "please", "plus"].contains(&toks[a + 1]) {
            a += 1;
            continue;
        }
        // "for this one, ..." means this question, not this computer.
        if a > 0 && toks[a - 1] == "for" && toks[a] == "this" && text.get(ws[b].end) == Some(&',') {
            a = b + 1;
            continue;
        }
        let got: BTreeSet<usize> = computers
            .iter()
            .enumerate()
            .filter(|(_, c)| if all[0] == Says::This { c.this } else { all.iter().all(|s| s.fits(c)) })
            .map(|(i, _)| i)
            .collect();
        if !got.is_empty() {
            spans.push((a, b, got, toks[a..=b].iter().any(|t| PLURAL.contains(t))));
            taken[a..=b].fill(true);
        }
        a = b + 1;
    }

    // "the others", "the rest": everything not otherwise spoken of.
    let named: BTreeSet<usize> = spans.iter().flat_map(|s| s.2.iter().copied()).collect();
    for a in 0..n {
        if !taken[a] && ["others", "rest", "other", "else", "remaining"].contains(&toks[a]) {
            let left: BTreeSet<usize> = (0..computers.len()).filter(|i| if named.is_empty() { !computers[*i].this } else { !named.contains(i) }).collect();
            if !left.is_empty() {
                spans.push((a, a, left, true));
                taken[a] = true;
            }
        }
    }
    spans.sort_by_key(|s| s.0);
    spans.into_iter().map(|(a, b, computers, plural)| Span { start: ws[a].start, end: ws[b].end, computers, plural }).collect()
}

/// A singular phrase that fits several computers, none of which is named elsewhere.
pub fn ambiguous(spans: &[Span]) -> bool {
    let sure: BTreeSet<usize> = spans.iter().filter(|s| s.computers.len() == 1).flat_map(|s| s.computers.iter().copied()).collect();
    spans.iter().any(|s| s.computers.len() > 1 && !s.plural && s.computers.is_disjoint(&sure))
}

/// The reply with each phrase replaced by who it means, from `target`'s point of view.
pub fn mark(reply: &str, spans: &[Span], target: Option<usize>) -> String {
    let s: Vec<char> = norm(reply).chars().collect();
    let (mut out, mut at) = (String::new(), 0);
    for span in spans {
        let word = match target {
            None => "computer",
            Some(i) if span.computers.contains(&i) => "target",
            Some(_) => "other",
        };
        out.extend(&s[at..span.start]);
        out.push_str(word);
        if span.plural {
            out.push('s');
        }
        at = span.end;
    }
    out.extend(&s[at..]);
    out
}
