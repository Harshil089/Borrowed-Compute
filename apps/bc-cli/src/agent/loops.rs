//! Noticing that an answer has started to go round in circles, while it is written.
//!
//! A small model can fall into a stretch it repeats, exactly or with a word changed here
//! and there, until its token limit. The next tokens never get it out, since each time
//! round makes the stretch likelier, so the answer is stopped and cut back to its first
//! time round.

use std::collections::HashMap;

/// Words in a row that count as a repeat.
const RUN: usize = 8;
/// Earlier times a run must have been written: a chorus or a list may say a thing thrice.
const TIMES: u32 = 3;
/// Words looked back over, most of which must be such repeats.
const PROSE: usize = 48;
/// The same inside code or a tool call, where rows of zeros or alike lines are normal.
const CODE: usize = 240;

/// Reads an answer as it is written.
#[derive(Default)]
pub struct Guard {
    text: String,
    /// Bytes of `text` read into words.
    read: usize,
    /// The hash of each word.
    words: Vec<u64>,
    /// For each word: where it ends in `text`, how often the run it ends was seen before,
    /// and whether it is inside code or a tool call.
    seen: Vec<(usize, u32, bool)>,
    runs: HashMap<Vec<u64>, u32>,
}

impl Guard {
    /// Takes the next piece; true once the answer goes round in circles.
    pub fn push(&mut self, piece: &str) -> bool {
        self.text.push_str(piece);
        let before = self.words.len();
        // The last word may go on in the next piece, so only words with an end are read.
        while let Some((start, end)) = next_word(&self.text[self.read..]) {
            let (start, end) = (self.read + start, self.read + end);
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            self.text[start..end].to_lowercase().hash(&mut h);
            self.words.push(h.finish());
            let times = match self.words.len().checked_sub(RUN) {
                Some(from) => {
                    let n = self.runs.entry(self.words[from..].to_vec()).or_default();
                    *n += 1;
                    *n - 1
                }
                None => 0,
            };
            let before = &self.text[..start];
            self.seen.push((end, times, before.matches("```").count() % 2 == 1 || before.contains("<tool_call>")));
            self.read = end;
        }
        self.words.len() > before && self.circling()
    }

    fn circling(&self) -> bool {
        let last = |n: usize| self.seen.len().checked_sub(n).map(|from| &self.seen[from..]);
        let look = if last(PROSE).is_some_and(|w| w.iter().any(|s| s.2)) { CODE } else { PROSE };
        let Some(recent) = last(look) else { return false };
        recent.iter().filter(|s| s.1 >= TIMES).count() * 4 >= look * 3
    }

    /// The answer up to the end of its first time round, at the end of a sentence or line.
    pub fn kept(&self) -> &str {
        // Back over the words that are mostly repeats of any kind.
        let mut at = self.seen.len();
        while at >= PROSE && self.seen[at - PROSE..at].iter().filter(|s| s.1 > 0).count() * 2 >= PROSE {
            at -= 1;
        }
        let upto = &self.text[..at.checked_sub(1).map_or(0, |i| self.seen[i].0)];
        let end = upto.char_indices().rev().find(|(i, c)| *c == '\n' || (matches!(c, '.' | '!' | '?') && upto[i + 1..].starts_with(char::is_whitespace))).map(|(i, c)| i + c.len_utf8());
        end.map_or(upto, |e| &upto[..e]).trim_end()
    }
}

/// The first whole word of `text`, as byte offsets; `None` when it may not be over yet.
fn next_word(text: &str) -> Option<(usize, usize)> {
    let start = text.find(char::is_alphanumeric)?;
    let len = text[start..].find(|c: char| !c.is_alphanumeric())?;
    Some((start, start + len))
}

/// Whether a finished answer goes round in circles.
pub fn circles(text: &str) -> bool {
    let mut guard = Guard::default();
    text.split_inclusive(' ').any(|w| guard.push(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runaway answers in a run log on this computer: `BC_RUNS=<home>/runs cargo test -p
    /// bc-cli --lib real_answers -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_answers() {
        for f in std::fs::read_dir(std::env::var("BC_RUNS").unwrap()).unwrap().flatten().filter(|f| f.path().is_file()) {
            for l in std::fs::read_to_string(f.path()).unwrap().lines() {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                if let (Some("model"), Some(t)) = (v["kind"].as_str(), v["text"].as_str()) {
                    if t.len() > 1500 {
                        println!("{} characters: {:?}", t.len(), stop(t));
                    }
                }
            }
        }
    }

    fn stop(text: &str) -> Option<String> {
        let mut g = Guard::default();
        text.split_inclusive(' ').any(|w| g.push(w)).then(|| g.kept().to_string())
    }

    #[test]
    fn a_looping_answer_is_cut_to_its_first_time_round() {
        let start = "Here is what the person likes. They prefer quiet rooms with good light for work and study.";
        let round = |n: usize| format!(" They value calm spaces without interruptions, where they can focus on task number {n} for hours. They also enjoy comfortable chairs that support good posture during long sessions at the desk.");
        let text = format!("{start}{}", (0..40).map(round).collect::<String>());
        let kept = stop(&text).expect("a loop with a word changed each time");
        assert!(kept.starts_with(start) && kept.ends_with('.') && kept.len() < start.len() + 3 * round(0).len(), "{kept}");
    }

    #[test]
    fn answers_that_repeat_a_little_go_on() {
        let chorus = "\nRow, row, row your boat, gently down the stream, merrily, merrily, merrily, merrily, life is but a dream, and so we sing along.\n";
        let verse = |n: usize| format!("Verse {n} is about something else entirely: {}.", ["the harbor at dawn", "a gull over the mast", "ropes drying in the sun"][n % 3]);
        assert_eq!(stop(&(0..3).map(|n| verse(n) + chorus).collect::<String>()), None);
        let grid = format!("Here it is:\n```python\ngrid = [{}]\n```\nThat is an empty board.", "0, ".repeat(81));
        assert_eq!(stop(&grid), None);
        let list: String = (0..60).map(|n| format!("- File number {n} holds {} settings and {} tests.\n", n * 7 % 11, n * 5 % 13)).collect();
        assert_eq!(stop(&list), None);
    }
}
