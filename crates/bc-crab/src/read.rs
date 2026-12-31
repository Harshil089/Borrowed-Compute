//! What a reply means: one pass for a question with its own labels; for the computers, one
//! for what is being asked and one for each computer.

use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::link::{ambiguous, link, mark, Computer};
use crate::model::Model;

/// The questions as the model learned them; the app asks them in the same words.
pub const USE: (&str, &str) = ("use", "What do you want the model to do?");
pub const PRIORITY: (&str, &str) = ("priority", "Should answers come quickly, or be as good as possible?");
pub const COMPUTERS: &str = "Which computers may I use?";

/// Below these the model is asked nothing of: the person is asked again.
pub const SURE_TEXT: f32 = 0.7;
pub const SURE_COMPUTERS: f32 = 0.9;

#[derive(Debug, Clone, Serialize)]
pub struct Said {
    pub label: String,
    pub confidence: f32,
    pub sure: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    /// "choice", "all", "delegate", "question", "off_topic" or "clarify".
    pub intent: String,
    /// Indexes of the computers to use, for a choice or all.
    pub used: Vec<usize>,
    pub confidence: f32,
    pub sure: bool,
    /// Whether any phrase of the reply meant a computer.
    pub mentioned: bool,
}

pub struct Reader(Model);

impl Reader {
    pub fn load(dir: &Path) -> Result<Self> {
        Model::load(dir).map(Self)
    }

    pub fn text(&mut self, head: &str, question: &str, reply: &str) -> Result<Said> {
        let (label, confidence) = self.0.pick(head, question, reply)?;
        Ok(Said { label, confidence, sure: confidence >= SURE_TEXT })
    }

    pub fn computers(&mut self, reply: &str, computers: &[Computer]) -> Result<Choice> {
        let spans = link(reply, computers);
        let (mut intent, mut confidence) = self.0.pick("intent", COMPUTERS, &mark(reply, &spans, None))?;
        let mut labels = Vec::new();
        let mut lowest = confidence;
        for (i, c) in computers.iter().enumerate() {
            let target = format!("target {} {}{}{}", c.kind, c.os, if c.gpu { " gpu" } else { "" }, if c.this { " this computer" } else { "" });
            let (label, sure) = self.0.pick("pc", &target, &mark(reply, &spans, Some(i)))?;
            lowest = lowest.min(sure);
            labels.push(label);
        }
        if intent == "choice" || intent == "all" {
            confidence = lowest;
        }
        if ambiguous(&spans) {
            intent = "clarify".into();
        }
        let (intent, used) = outcome(intent, &labels);
        Ok(Choice { sure: confidence >= SURE_COMPUTERS, intent, used, confidence, mentioned: !spans.is_empty() })
    }
}

/// What to do with the intent and what was said of each computer.
fn outcome(intent: String, labels: &[String]) -> (String, Vec<usize>) {
    if intent != "choice" && intent != "all" {
        return (intent, Vec::new());
    }
    if intent == "choice" && labels.iter().all(|l| l == "not_mentioned") {
        return ("clarify".into(), Vec::new());
    }
    let with = |wanted: &dyn Fn(&str) -> bool| labels.iter().enumerate().filter(|(_, l)| wanted(l)).map(|(i, _)| i).collect::<Vec<_>>();
    let allowed = with(&|l| l == "allowed");
    let used = if !allowed.is_empty() && intent != "all" { allowed } else { with(&|l| l != "excluded") };
    if used.is_empty() {
        ("clarify".into(), used)
    } else {
        ("choice".into(), used)
    }
}
